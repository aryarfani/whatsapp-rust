use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;
use whatsapp_rust::{
    CallError, Jid, Server, async_channel,
    prelude::*,
    types::{
        call::{CallAction, IncomingCall},
        events::{Event, EventKind},
        group_call::GroupCallUpdate,
    },
    voip::{CallEvent, CallHandle},
    voip_control::MediaCloseReason,
};

use crate::{
    accounts::{Session, SessionCommand, SessionEvent, SessionFactory, normalize_caller},
    calls::{Admission, Calls, Offer},
    diagnostics::Diagnostics,
    domain::{CallKind, Participant},
    recording::Recordings,
};

#[derive(Clone)]
pub struct NativeSessions {
    calls: Calls,
    recordings: Recordings,
}

impl NativeSessions {
    pub fn new(calls: Calls, recordings: Recordings) -> Self {
        Self { calls, recordings }
    }
}

#[async_trait]
impl SessionFactory for NativeSessions {
    async fn start(&self, id: Uuid, path: PathBuf, pairing: bool) -> Result<Session> {
        anyhow::ensure!(
            pairing || path.is_file(),
            "account session database is missing"
        );
        let store =
            SqliteStore::open(path.to_str().context("session path must be Unicode")?).await?;
        let (send, events) = mpsc::unbounded_channel();
        let qr = send.clone();
        let connected = send.clone();
        let adapter = self.clone();
        let bot = Bot::builder()
            .with_backend(store)
            .with_event_delivery(EventDelivery::Ordered { capacity: 256 })
            .on_qr_code(move |code, lifetime| {
                if pairing {
                    let _ = qr.send(SessionEvent::Qr(code, lifetime));
                }
                std::future::ready(())
            })
            .on_connected(move |client| {
                let connected = connected.clone();
                async move {
                    let persistence = client.persistence_manager();
                    let phone = persistence.get_device_snapshot().pn.as_ref().map(|jid| jid.user.to_string());
                    let event = match phone {
                        Some(phone) if !pairing || persistence.flush().await.is_ok() => SessionEvent::Connected(phone),
                        _ => SessionEvent::Failed,
                    };
                    let _ = connected.send(event);
                }
            })
            .on_event_for(&[EventKind::Disconnected, EventKind::LoggedOut, EventKind::PairingQrCodesExhausted], move |event, _| {
                let state = match &*event {
                    Event::Disconnected(_) => SessionEvent::Disconnected,
                    Event::PairingQrCodesExhausted(_) => SessionEvent::QrExhausted,
                    _ => SessionEvent::Failed,
                };
                let _ = send.send(state);
                std::future::ready(())
            })
            .on_event_for(&[EventKind::IncomingCall], move |event, client| {
                if matches!(&*event, Event::IncomingCall(incoming) if matches!(incoming.action, CallAction::Offer { .. })) {
                    let adapter = adapter.clone();
                    let started_at = crate::domain::utc_now();
                    tokio::spawn(async move {
                        if let Event::IncomingCall(incoming) = &*event {
                            adapter.incoming(id, client, incoming, started_at).await;
                        }
                    });
                }
                std::future::ready(())
            })
            .build().await?;

        let (commands, mut control) = mpsc::unbounded_channel();
        let mut handle = bot.spawn();
        let client = handle.client();
        tokio::spawn(async move {
            let retired_pairing = loop {
                tokio::select! {
                    _ = &mut handle => return,
                    command = control.recv() => match command {
                        Some(SessionCommand::Reconnect) => client.reconnect_immediately().await,
                        Some(SessionCommand::Stop) => break pairing,
                        None => break false,
                    },
                }
            };
            let release = client.store_release();
            drop(client);
            let _ = handle.shutdown().await;
            if retired_pairing
                && tokio::time::timeout(Duration::from_secs(5), release.wait())
                    .await
                    .is_ok()
            {
                for suffix in ["", "-wal", "-shm", "-journal"] {
                    let mut file = path.as_os_str().to_os_string();
                    file.push(suffix);
                    let _ = tokio::fs::remove_file(file).await;
                }
            }
        });
        Ok(Session { events, commands })
    }
}

impl NativeSessions {
    async fn incoming(
        &self,
        account_id: Uuid,
        client: Arc<Client>,
        invite: &IncomingCall,
        started_at: chrono::DateTime<chrono::Utc>,
    ) {
        let CallAction::Offer {
            call_id, group_jid, ..
        } = &invite.action
        else {
            return;
        };
        let Some(peer) = offer_peer(invite) else {
            return;
        };
        let mapping = client.get_lid_pn_entry(peer).await.ok().flatten();
        let alias = mapping
            .as_ref()
            .map(|entry| (entry.lid.as_ref(), entry.phone_number.as_ref()));
        let Some((caller, aliases)) = caller_addresses(peer, alias) else {
            return;
        };
        let kind = if invite.group.is_some() || group_jid.is_some() {
            CallKind::Group
        } else {
            CallKind::Direct
        };
        let offer = Offer {
            account_id,
            upstream_id: call_id.clone(),
            caller,
            aliases,
            kind,
            started_at,
        };
        match self.calls.admit(offer).await {
            Ok(Admission::Accept(id)) => {
                self.record_call(id, client, invite, group_jid.clone())
                    .await
            }
            Ok(Admission::Busy(id)) => {
                let rejected = client.voip().reject(invite).await.is_ok();
                let _ = self
                    .calls
                    .update_diagnostics(id, move |report| {
                        report.event("account_busy", json!({ "rejectionSent": rejected }));
                    })
                    .await;
            }
            Ok(Admission::Ignore) | Err(_) => {}
        }
    }

    async fn record_call(
        &self,
        id: Uuid,
        client: Arc<Client>,
        invite: &IncomingCall,
        offered_group: Option<Jid>,
    ) {
        let mut tracker = CallTracker {
            id,
            calls: self.calls.clone(),
            recordings: self.recordings.clone(),
            client: client.clone(),
            group: None,
            media_failed: false,
            report: Diagnostics::default(),
            reception_stalled: false,
            last_rtp: 0,
        };
        let detail = match &invite.action {
            CallAction::Offer {
                joinable,
                is_video,
                audio,
                ..
            } => {
                let formats: Vec<_> = audio.iter().take(16).map(|format| json!({
                    "codec": match format.enc.as_str() { "opus" => "opus", "mlow" => "mlow", _ => "other" },
                    "sampleRate": format.rate
                })).collect();
                json!({
                    "joinable": joinable, "videoOffered": is_video,
                    "audioFormatCount": audio.len(), "audioFormats": formats
                })
            }
            _ => Value::Null,
        };
        tracker.report.event("invite_admitted", detail);
        tracker.persist().await;
        let (mic, silent) = async_channel::bounded(2);
        let source = tokio::spawn(async move {
            let mut clock = tokio::time::interval(Duration::from_millis(60));
            clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            while !mic.is_closed() {
                clock.tick().await;
                if mic.send(vec![0; 960]).await.is_err() {
                    break;
                }
            }
        });
        let (sink, pcm) = async_channel::bounded(64);
        let voip = client.voip();
        let accepted = tokio::time::timeout(
            Duration::from_secs(30),
            voip.accept(invite).audio(silent, sink).start(),
        )
        .await;
        let handle = match accepted {
            Ok(Ok(handle)) => handle,
            failure => {
                source.abort();
                let (code, detail) = match failure {
                    Err(_) => ("acceptance_timed_out", Value::Null),
                    Ok(Err(error)) => (
                        "acceptance_failed",
                        json!({
                            "reason": match error {
                                CallError::Send(_) => "signaling_send_failed",
                                CallError::AudioFormatNotOffered(_) => "audio_format_not_offered",
                                CallError::CallEndedDuringSetup => "call_ended_during_setup",
                                CallError::Decrypt(_) => "offer_decrypt_failed",
                                CallError::Setup(_) => "call_setup_failed",
                                CallError::Connect(_) => "relay_connect_failed",
                                CallError::Media(_) => "media_offer_invalid",
                                CallError::Response(_) => "call_service_rejected",
                                CallError::ResponseTimeout => "call_service_timeout",
                                _ => "other",
                            }
                        }),
                    ),
                    Ok(Ok(_)) => unreachable!(),
                };
                tracker.report.event(code, detail);
                tracker.persist().await;
                let _ = self.recordings.complete(id, code, true, Ok(None)).await;
                return;
            }
        };
        tracker.report.event("invite_accepted", Value::Null);
        if !matches!(self.calls.accepted(id).await, Ok(true)) {
            source.abort();
            let _ = handle.terminate().await;
            tracker.report.event("metadata_write_failed", Value::Null);
            tracker.persist().await;
            let _ = self
                .recordings
                .complete(id, "metadata_write_failed", true, Ok(None))
                .await;
            return;
        }

        let recording = self.recordings.clone();
        let capture_pcm = pcm.clone();
        let mut capture = tokio::spawn(async move { recording.capture(id, capture_pcm).await });
        let mut events = handle.take_events();
        if handle.media_connected() {
            tracker.ready().await;
        }
        if let Some(group) = handle
            .group_state()
            .and_then(|state| state.snapshot().cloned())
            .or_else(|| invite.group.as_deref().cloned())
        {
            tracker.roster(&group).await;
        }
        if let Some(group) = offered_group {
            tracker.group_name(group);
        }
        let mute_handle = handle.clone();
        let mute_calls = self.calls.clone();
        let mut mute = tokio::spawn(async move {
            let muted = mute_handle.set_muted(true).await.is_ok();
            if muted {
                let _ = mute_calls.muted(id).await;
            }
            muted
        });

        let mut mute_result = None;
        let captured = {
            let waiting = tracker.wait(&handle, &mut events, &mut mute, &mut mute_result);
            tokio::pin!(waiting);
            tokio::select! {
                _ = &mut waiting => {
                    pcm.close();
                    capture.await
                }
                result = &mut capture => {
                    if !matches!(result, Ok(Ok(_))) {
                        let _ = handle.terminate().await;
                    }
                    waiting.await;
                    result
                }
            }
        };
        source.abort();
        if mute_result.is_none() {
            if mute.is_finished() {
                tracker.mute_result(mute.await.unwrap_or(false));
            } else {
                mute.abort();
                tracker.report.event("mute_unconfirmed", Value::Null);
            }
        }
        let reason = if tracker.media_failed {
            "media_failed"
        } else {
            "ended"
        };
        let result = captured
            .map_err(anyhow::Error::from)
            .and_then(|result| result);
        tracker.snapshot(&handle);
        tracker
            .report
            .event("call_ended", json!({ "reason": reason }));
        tracker.persist().await;
        let _ = self
            .recordings
            .complete(id, reason, tracker.media_failed, result)
            .await;
    }
}

struct CallTracker {
    id: Uuid,
    calls: Calls,
    recordings: Recordings,
    client: Arc<Client>,
    group: Option<Jid>,
    media_failed: bool,
    report: Diagnostics,
    reception_stalled: bool,
    last_rtp: u32,
}

impl CallTracker {
    async fn wait(
        &mut self,
        handle: &CallHandle,
        events: &mut Option<whatsapp_rust::voip::CallEvents>,
        mute: &mut tokio::task::JoinHandle<bool>,
        mute_result: &mut Option<bool>,
    ) {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = handle.wait_ended() => break,
                result = &mut *mute, if mute_result.is_none() => {
                    let muted = result.unwrap_or(false);
                    *mute_result = Some(muted);
                    self.mute_result(muted);
                },
                event = async {
                    if let Some(events) = events.as_mut() { events.recv().await.ok() }
                    else { std::future::pending().await }
                } => match event {
                    Some(event) => self.event(handle, event).await,
                    None => *events = None,
                },
                _ = ticker.tick() => {
                    self.snapshot(handle);
                    self.persist().await;
                }
            }
        }
        if let Some(events) = events.as_mut() {
            while let Ok(event) = events.try_recv() {
                self.event(handle, event).await;
            }
        }
    }

    async fn persist(&mut self) {
        self.report.capture = self.recordings.capture_summary(self.id);
        let report = self.report.clone();
        if self
            .calls
            .update_diagnostics(self.id, move |saved| *saved = report)
            .await
            .is_err()
        {
            eprintln!(
                "Call Recorder could not persist call diagnostics for {}",
                self.id
            );
        }
    }

    fn mute_result(&mut self, muted: bool) {
        self.report
            .event(if muted { "bot_muted" } else { "mute_failed" }, Value::Null);
    }

    fn snapshot(&mut self, handle: &CallHandle) {
        let stats = handle.media_stats();
        if self.reception_stalled && stats.rtp_received > self.last_rtp {
            self.report.event("audio_reception_resumed", Value::Null);
            self.reception_stalled = false;
        }
        self.last_rtp = stats.rtp_received;
        self.report.snapshot(stats);
    }

    async fn ready(&mut self) {
        if self.report.media_ready_at.is_none() {
            self.report.media_ready_at = Some(crate::domain::utc_now());
            self.report.event("media_connected", Value::Null);
        }
        let _ = self.calls.ready(self.id).await;
    }

    async fn event(&mut self, handle: &CallHandle, event: CallEvent) {
        match event {
            CallEvent::MediaConnected => self.ready().await,
            CallEvent::RelayAllocated => {
                self.report.event("relay_allocated", Value::Null);
                let _ = self.calls.ready(self.id).await;
            }
            CallEvent::GroupUpdated(group) => self.roster(&group).await,
            CallEvent::RelayAllocateFailed(code) => {
                self.failure("relay_allocation_failed", json!({ "relayCode": code }))
            }
            CallEvent::RelayAllocateTimedOut => {
                self.failure("relay_allocation_timed_out", Value::Null)
            }
            CallEvent::RelayReconnectTimedOut => {
                self.failure("relay_reconnect_timed_out", Value::Null)
            }
            CallEvent::MediaSetupFailed(_) => self.failure("media_setup_failed", Value::Null),
            CallEvent::AudioFormatMismatch {
                expected_rate,
                received_rates,
            } => self.failure(
                "audio_format_mismatch",
                json!({ "expectedRate": expected_rate, "receivedRates": received_rates }),
            ),
            CallEvent::Closed(reason) => match reason {
                MediaCloseReason::RelayDisconnected => {
                    self.failure("relay_disconnected", Value::Null)
                }
                MediaCloseReason::SendFailed(_) => self.failure("relay_send_failed", Value::Null),
                MediaCloseReason::SetupFailed(_) => self.failure("media_setup_failed", Value::Null),
                _ => self.report.event("media_closed", Value::Null),
            },
            CallEvent::AudioSilent {
                silent_for_ms,
                rtp_received,
                frames_produced,
                dominant_reason,
            } => self.report.event(
                "audio_decode_stalled",
                json!({
                    "durationMs": silent_for_ms, "packetsInWindow": rtp_received,
                    "framesProduced": frames_produced, "reason": format!("{dominant_reason:?}")
                }),
            ),
            CallEvent::AudioReceptionStalled { silent_for_ms } => {
                self.last_rtp = handle.media_stats().rtp_received;
                self.reception_stalled = true;
                self.report.event(
                    "audio_reception_stalled",
                    json!({ "durationMs": silent_for_ms }),
                );
            }
            CallEvent::AudioCodecSwitched {
                from,
                to,
                source,
                packets_observed,
            } => self.report.event(
                "audio_codec_switched",
                json!({
                    "from": format!("{from:?}"), "to": format!("{to:?}"),
                    "source": format!("{source:?}"), "packetsObserved": packets_observed
                }),
            ),
            CallEvent::AudioCodecSourceIsFixed {
                sending,
                peer_expects,
                source,
            } => self.report.event(
                "audio_codec_source_mismatch",
                json!({
                    "sending": format!("{sending:?}"), "peerExpects": format!("{peer_expects:?}"),
                    "source": format!("{source:?}")
                }),
            ),
            CallEvent::GroupRekeyFailed => self.report.event("group_rekey_failed", Value::Null),
            CallEvent::GroupControlRejected { control } => self.report.event(
                "group_control_rejected",
                json!({ "control": format!("{control:?}") }),
            ),
            CallEvent::OutboundMediaDropped {
                video_access_units,
                packets,
            } => self.report.event(
                "outbound_media_dropped",
                json!({ "videoAccessUnits": video_access_units, "packets": packets }),
            ),
            CallEvent::RtcpReceived {
                reports_audio: true,
                report_blocks,
                ..
            } if !report_blocks.is_empty() => {
                self.report.event("peer_audio_rtcp_report", json!({
                    "reportBlocks": report_blocks.len(),
                    "maxReportedJitterTimestampUnits": report_blocks.iter().map(|block| block.jitter).max(),
                    "maxReportedLossFraction256": report_blocks.iter().map(|block| block.fraction_lost).max(),
                }));
            }
            _ => {}
        }
    }

    fn failure(&mut self, code: &str, detail: Value) {
        self.media_failed = true;
        self.report.event(code, detail);
    }

    async fn roster(&mut self, group: &GroupCallUpdate) {
        let own_pn = self.client.pn();
        let own_lid = self.client.lid();
        let mut people = BTreeMap::new();
        let known = !group.participants.is_empty()
            && group
                .participants
                .iter()
                .all(|participant| participant.state.is_some() || participant.error.is_some());
        for participant in group
            .participants
            .iter()
            .filter(|participant| participant.is_connected() && participant.error.is_none())
        {
            let jid = &participant.jid;
            let is_bot = own_lid
                .as_ref()
                .is_some_and(|own| own.to_non_ad() == jid.to_non_ad())
                || own_pn.as_ref().is_some_and(|own| {
                    own.to_non_ad() == jid.to_non_ad()
                        || participant
                            .pn
                            .as_ref()
                            .is_some_and(|pn| pn.to_non_ad() == own.to_non_ad())
                });
            let canonical = if is_bot {
                own_pn.as_ref().and_then(identity)
            } else {
                participant
                    .pn
                    .as_ref()
                    .filter(|jid| jid.is_pn())
                    .and_then(identity)
            };
            let canonical = match canonical {
                Some(id) => id,
                None if jid.is_lid() => match self.client.get_lid_pn_entry(jid).await {
                    Ok(Some(entry)) => entry.phone_number.to_string(),
                    _ => jid.to_non_ad_string(),
                },
                None => identity(jid).unwrap_or_else(|| jid.to_non_ad_string()),
            };
            people.entry(canonical.clone()).or_insert(Participant {
                id: canonical,
                name: None,
            });
        }
        if (known || !people.is_empty())
            && let Some(bot) = own_pn.as_ref().or(own_lid.as_ref()).and_then(identity)
        {
            people.entry(bot.clone()).or_insert(Participant {
                id: bot,
                name: None,
            });
        }
        self.report.event(
            "group_roster_updated",
            json!({
                "count": people.len(), "complete": known,
            }),
        );
        let roster = (!people.is_empty()).then(|| people.into_values().collect());
        let _ = self.calls.group(self.id, None, roster, known).await;
        if let Some(group) = &group.group_jid {
            self.group_name(group.clone());
        }
    }

    fn group_name(&mut self, jid: Jid) {
        if jid.server != Server::Group || self.group.as_ref() == Some(&jid) {
            return;
        }
        self.group = Some(jid.clone());
        let (client, calls, id) = (self.client.clone(), self.calls.clone(), self.id);
        tokio::spawn(async move {
            if let Ok(Ok(metadata)) =
                tokio::time::timeout(Duration::from_secs(5), client.groups().fetch_metadata(&jid))
                    .await
                && let Some(subject) = metadata.subject.filter(|name| !name.is_empty())
            {
                let _ = calls.name_group(id, subject).await;
            }
        });
    }
}

fn identity(jid: &Jid) -> Option<String> {
    normalize_caller(&jid.to_non_ad_string())
}

fn offer_peer(invite: &IncomingCall) -> Option<&Jid> {
    if invite.offline {
        return None;
    }
    let from = &invite.from;
    if from.server == Server::Call && from.user.as_str() == invite.action.call_id() {
        invite.participant.as_ref()
    } else {
        Some(from)
    }
}

fn caller_addresses(peer: &Jid, alias: Option<(&str, &str)>) -> Option<(String, Vec<String>)> {
    let peer_id = identity(peer)?;
    // The SDK reconciles the offered PN before this callback. The call creator
    // and the raw phone hint can identify someone other than the invite sender.
    match alias {
        Some((lid, phone))
            if peer.is_lid() && peer.user.as_str() == lid
                || peer.is_pn() && peer.user.as_str() == phone =>
        {
            Some((phone.into(), vec![phone.into(), format!("{lid}@lid")]))
        }
        _ => Some((peer_id.clone(), vec![peer_id])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_invite_sender_and_its_reconciled_alias_can_authorize_recording() {
        let sender = Jid::new("12345", Server::Lid);
        let creator = Jid::pn("15550100888");
        let offered_hint = Jid::pn("15550100999");
        let invite = IncomingCall::builder()
            .from(Jid::new("fixture", Server::Call))
            .participant(sender.clone())
            .stanza_id("fixture".into())
            .offline(false)
            .action(CallAction::Offer {
                call_id: "fixture".into(),
                call_creator: creator,
                caller_pn: Some(offered_hint),
                caller_country_code: None,
                device_class: None,
                joinable: true,
                is_video: false,
                audio: Vec::new(),
                group_jid: None,
            })
            .build();
        let peer = offer_peer(&invite).unwrap();
        assert_eq!(peer, &sender);
        assert_eq!(
            caller_addresses(peer, Some(("12345", "15550100111"))).unwrap(),
            (
                "15550100111".into(),
                vec!["15550100111".into(), "12345@lid".into()]
            )
        );
        assert_eq!(
            caller_addresses(peer, Some(("55555", "15550100999"))).unwrap(),
            ("12345@lid".into(), vec!["12345@lid".into()])
        );
    }
}
