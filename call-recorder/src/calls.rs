use anyhow::Result;
use chrono::{DateTime, Utc};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    accounts::{Change, normalize_caller},
    db::Store,
    diagnostics::Diagnostics,
    domain::{Call, CallKind, CallStatus, Participant},
};

#[derive(Clone)]
pub struct Calls {
    store: Store,
    changes: broadcast::Sender<Change>,
}

pub struct Offer {
    pub account_id: Uuid,
    pub upstream_id: String,
    pub caller: String,
    pub aliases: Vec<String>,
    pub kind: CallKind,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Ignore,
    Accept(Uuid),
    Busy(Uuid),
}

impl Calls {
    pub fn new(store: Store, changes: broadcast::Sender<Change>) -> Self {
        Self { store, changes }
    }

    pub async fn admit(&self, offer: Offer) -> Result<Admission> {
        let account_id = offer.account_id;
        let admission = self
            .store
            .run(move |db| {
                let Some(account) = db.account(offer.account_id)? else {
                    return Ok(Admission::Ignore);
                };
                if !account.recording_enabled {
                    return Ok(Admission::Ignore);
                }
                if !account.allow_all_numbers
                    && !offer
                        .aliases
                        .iter()
                        .filter_map(|alias| normalize_caller(alias))
                        .any(|alias| account.allowed_callers.contains(&alias))
                {
                    return Ok(Admission::Ignore);
                }

                let mut call = Call::new(
                    offer.account_id,
                    offer.upstream_id,
                    offer.caller,
                    offer.kind,
                    offer.started_at,
                );
                let admission = if db.calls(true, Some(account.id), None, 1)?.is_empty() {
                    Admission::Accept(call.id)
                } else {
                    call.status = CallStatus::Busy;
                    call.ended_at = Some(crate::domain::utc_now());
                    call.end_reason = Some("account_busy".into());
                    Admission::Busy(call.id)
                };
                Ok(if db.insert_call(&call)? {
                    admission
                } else {
                    Admission::Ignore
                })
            })
            .await?;
        if let Admission::Accept(id) | Admission::Busy(id) = admission {
            self.changed(id, account_id);
        }
        Ok(admission)
    }

    pub async fn details(&self, id: Uuid) -> Result<Option<Call>> {
        self.store.run(move |db| db.call(id)).await
    }

    pub async fn diagnostics(&self, id: Uuid) -> Result<Option<(Call, Option<Diagnostics>)>> {
        self.store
            .run(move |db| {
                let Some(call) = db.call(id)? else {
                    return Ok(None);
                };
                Ok(Some((call, db.diagnostics(id)?)))
            })
            .await
    }

    pub async fn update_diagnostics(
        &self,
        id: Uuid,
        update: impl FnOnce(&mut Diagnostics) + Send + 'static,
    ) -> Result<()> {
        self.store
            .run(move |db| {
                let mut diagnostics = db.diagnostics(id)?.unwrap_or_default();
                update(&mut diagnostics);
                db.save_diagnostics(id, &diagnostics)
            })
            .await
    }

    pub async fn active(&self, account: Option<Uuid>) -> Result<Vec<Call>> {
        self.store
            .run(move |db| db.calls(true, account, None, -1))
            .await
    }

    pub async fn history(
        &self,
        account: Option<Uuid>,
        before: Option<(i64, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Call>> {
        self.store
            .run(move |db| db.calls(false, account, before, limit))
            .await
    }

    async fn change(
        &self,
        id: Uuid,
        update: impl FnOnce(&mut Call) -> bool + Send + 'static,
    ) -> Result<bool> {
        let changed = self
            .store
            .run(move |db| {
                let Some(mut call) = db.call(id)? else {
                    return Ok(None);
                };
                if !update(&mut call) {
                    return Ok(None);
                }
                db.save_call(&call)?;
                Ok(Some(call.account_id))
            })
            .await?;
        if let Some(account) = changed {
            self.changed(id, account);
        }
        Ok(changed.is_some())
    }

    pub async fn accepted(&self, id: Uuid) -> Result<bool> {
        self.change(id, |call| {
            if call.status != CallStatus::Joining || call.accepted_at.is_some() {
                return false;
            }
            call.accepted_at = Some(crate::domain::utc_now());
            if call.kind == CallKind::Direct {
                call.joined_participants.push(Participant {
                    id: call.caller.clone(),
                    name: None,
                });
            }
            true
        })
        .await
    }

    pub async fn ready(&self, id: Uuid) -> Result<bool> {
        self.change(id, |call| {
            if call.status != CallStatus::Joining || call.accepted_at.is_none() {
                return false;
            }
            call.status = CallStatus::WaitingForAudio;
            true
        })
        .await
    }

    pub async fn muted(&self, id: Uuid) -> Result<bool> {
        self.change(id, |call| {
            if !call.status.is_active() || call.muted == Some(true) {
                return false;
            }
            call.muted = Some(true);
            true
        })
        .await
    }

    pub async fn first_audio(&self, id: Uuid, written_at: DateTime<Utc>) -> Result<bool> {
        self.change(id, move |call| {
            if !call.status.is_active()
                || call.accepted_at.is_none()
                || call.first_audio_at.is_some()
            {
                return false;
            }
            call.first_audio_at = Some(written_at);
            if call.status != CallStatus::Saving {
                call.status = CallStatus::Recording;
            }
            true
        })
        .await
    }

    pub async fn group(
        &self,
        id: Uuid,
        name: Option<String>,
        participants: Option<Vec<Participant>>,
        complete: bool,
    ) -> Result<bool> {
        self.change(id, move |call| {
            if !call.status.is_active() {
                return false;
            }
            if call.kind == CallKind::Group
                && name
                    .as_ref()
                    .is_none_or(|name| Some(name) == call.group_name.as_ref())
                && participants == call.participants
                && call.participants_complete == Some(complete)
            {
                return false;
            }
            call.kind = CallKind::Group;
            if let Some(name) = name {
                call.group_name = Some(name);
            }
            for participant in participants.iter().flatten() {
                if !call
                    .joined_participants
                    .iter()
                    .any(|person| person.id == participant.id)
                {
                    call.joined_participants.push(participant.clone());
                }
            }
            call.participants = participants;
            call.participants_complete = Some(complete);
            true
        })
        .await
    }

    pub async fn name_group(&self, id: Uuid, name: String) -> Result<bool> {
        self.change(id, move |call| {
            if call.kind != CallKind::Group || call.group_name.as_ref() == Some(&name) {
                return false;
            }
            call.group_name = Some(name);
            true
        })
        .await
    }

    pub async fn saving(&self, id: Uuid, reason: &'static str) -> Result<bool> {
        self.change(id, |call| {
            if !call.status.is_active() || call.status == CallStatus::Saving {
                return false;
            }
            let ended = crate::domain::utc_now();
            call.status = CallStatus::Saving;
            call.ended_at = Some(ended);
            call.duration_ms = call
                .accepted_at
                .and_then(|accepted| u64::try_from((ended - accepted).num_milliseconds()).ok());
            call.end_reason = Some(reason.into());
            true
        })
        .await
    }

    pub async fn interrupt(&self, id: Uuid) -> Result<bool> {
        self.change(id, |call| {
            if !call.status.is_active() {
                return false;
            }
            call.status = CallStatus::Failed;
            call.end_reason = Some("interrupted".into());
            true
        })
        .await
    }

    pub async fn finish(
        &self,
        id: Uuid,
        status: CallStatus,
        audio_ms: Option<u64>,
        reason: Option<&'static str>,
    ) -> Result<bool> {
        anyhow::ensure!(
            matches!(
                status,
                CallStatus::Saved | CallStatus::NoAudio | CallStatus::Failed
            ),
            "invalid final call status"
        );
        anyhow::ensure!(
            (status == CallStatus::Saved) == audio_ms.is_some(),
            "inconsistent recording duration"
        );
        self.change(id, move |call| {
            if call.status != CallStatus::Saving {
                return false;
            }
            call.status = status;
            call.recording_duration_ms = audio_ms;
            if let Some(reason) = reason {
                call.end_reason = Some(reason.into());
            }
            true
        })
        .await
    }

    fn changed(&self, id: Uuid, account_id: Uuid) {
        let _ = self.changes.send(Change {
            event: "calls.changed",
            id,
            account_id: Some(account_id),
        });
    }
}
