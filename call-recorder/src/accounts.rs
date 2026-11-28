use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use qrcode::{QrCode, render::svg};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast, mpsc};
use uuid::Uuid;
use whatsapp_rust::Jid;

use crate::{
    config::Config,
    db::Store,
    domain::{Account, ConnectionState},
};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    #[serde(skip)]
    pub event: &'static str,
    pub id: Uuid,
    pub account_id: Option<Uuid>,
}

pub enum SessionCommand {
    Reconnect,
    Stop,
}

pub enum SessionEvent {
    Qr(String, Duration),
    QrExhausted,
    Connected(String),
    Disconnected,
    Failed,
}

pub struct Session {
    pub events: mpsc::UnboundedReceiver<SessionEvent>,
    pub commands: mpsc::UnboundedSender<SessionCommand>,
}

#[async_trait]
pub trait SessionFactory: Send + Sync {
    async fn start(&self, id: Uuid, path: PathBuf, pairing: bool) -> anyhow::Result<Session>;
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("The label must contain 1 to 80 characters.")]
    InvalidLabel,
    #[error("Use international phone numbers or WhatsApp LID identifiers.")]
    InvalidAllowlist,
    #[error("A pairing attempt is already in progress.")]
    PairingInProgress,
    #[error("The pairing attempt has already finished.")]
    PairingFinished,
    #[error("The pairing or account was not found.")]
    NotFound,
    #[error("The WhatsApp client could not be started.")]
    StartFailed,
    #[error("Account storage is unavailable.")]
    Storage(#[from] anyhow::Error),
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingState {
    Starting,
    WaitingForScan,
    QrExpired,
    Connected,
    Cancelled,
    Failed,
}

impl PairingState {
    fn pending(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::WaitingForScan | Self::QrExpired
        )
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingStatus {
    pub id: Uuid,
    pub state: PairingState,
    pub qr_revision: u32,
    pub expires_at: Option<DateTime<Utc>>,
    pub message: Option<&'static str>,
}

struct Pairing {
    label: String,
    state: PairingState,
    qr: Option<String>,
    revision: u32,
    expires_at: Option<DateTime<Utc>>,
    qr_deadline: Option<tokio::time::Instant>,
    message: Option<&'static str>,
}

impl Pairing {
    fn status(&self, id: Uuid) -> PairingStatus {
        let expired = self
            .qr_deadline
            .is_some_and(|end| end <= tokio::time::Instant::now());
        let state = if expired && self.state == PairingState::WaitingForScan {
            PairingState::QrExpired
        } else {
            self.state
        };
        PairingStatus {
            id,
            state,
            qr_revision: self.revision,
            expires_at: self.expires_at,
            message: self.message,
        }
    }

    fn finish(&mut self, state: PairingState, message: Option<&'static str>) {
        self.state = state;
        self.message = message;
        self.qr = None;
        self.expires_at = None;
        self.qr_deadline = None;
    }
}

struct RunningSession {
    generation: Uuid,
    commands: mpsc::UnboundedSender<SessionCommand>,
}

#[derive(Default)]
struct Runtime {
    reconnect_requested: HashSet<Uuid>,
    pairings: HashMap<Uuid, Pairing>,
    sessions: HashMap<Uuid, RunningSession>,
    connections: HashMap<Uuid, ConnectionState>,
}

#[derive(Clone)]
pub struct Accounts(Arc<Inner>);

struct Inner {
    config: Config,
    store: Store,
    factory: Arc<dyn SessionFactory>,
    changes: broadcast::Sender<Change>,
    runtime: Mutex<Runtime>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountPatch {
    recording_enabled: Option<bool>,
    allow_all_numbers: Option<bool>,
    allowed_callers: Option<Vec<String>>,
}

impl Accounts {
    pub fn new(
        config: Config,
        store: Store,
        factory: Arc<dyn SessionFactory>,
        changes: broadcast::Sender<Change>,
    ) -> Self {
        Self(Arc::new(Inner {
            config,
            store,
            factory,
            changes,
            runtime: Mutex::default(),
        }))
    }

    pub async fn restore(&self) -> anyhow::Result<()> {
        for account in self.0.store.run(|db| db.accounts()).await? {
            let mut runtime = self.0.runtime.lock().await;
            if !runtime.sessions.contains_key(&account.id) {
                let _ = self.start(&mut runtime, account.id, false).await;
            }
        }
        Ok(())
    }

    async fn start(
        &self,
        runtime: &mut Runtime,
        id: Uuid,
        pairing: bool,
    ) -> Result<(), AccountError> {
        let Session {
            mut events,
            commands,
        } = self
            .0
            .factory
            .start(id, self.0.config.session(id), pairing)
            .await
            .map_err(|_| AccountError::StartFailed)?;
        let generation = Uuid::new_v4();
        runtime.reconnect_requested.remove(&id);
        runtime.sessions.insert(
            id,
            RunningSession {
                generation,
                commands,
            },
        );
        if !pairing {
            runtime.connections.insert(id, ConnectionState::Connecting);
            self.changed("accounts.changed", id);
        }
        let inner = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let Some(inner) = inner.upgrade() else { return };
                Accounts(inner).session_event(id, generation, event).await;
            }
            if let Some(inner) = inner.upgrade() {
                Accounts(inner).session_closed(id, generation).await;
            }
        });
        Ok(())
    }

    pub async fn start_pairing(&self, label: String) -> Result<PairingStatus, AccountError> {
        let label = label.trim().to_owned();
        if label.is_empty() || label.chars().count() > 80 || label.chars().any(char::is_control) {
            return Err(AccountError::InvalidLabel);
        }
        let mut runtime = self.0.runtime.lock().await;
        if runtime
            .pairings
            .values()
            .any(|attempt| attempt.state.pending())
        {
            return Err(AccountError::PairingInProgress);
        }
        runtime.pairings.clear();
        let id = Uuid::new_v4();
        let pairing = Pairing {
            label,
            state: PairingState::Starting,
            qr: None,
            revision: 0,
            expires_at: None,
            qr_deadline: None,
            message: None,
        };
        let status = pairing.status(id);
        self.start(&mut runtime, id, true).await?;
        runtime.pairings.insert(id, pairing);
        self.changed("pairing.changed", id);
        let inner = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
            if let Some(inner) = inner.upgrade() {
                Accounts(inner).expire_attempt(id).await;
            }
        });
        Ok(status)
    }

    pub async fn pairing(&self, id: Uuid) -> Result<PairingStatus, AccountError> {
        self.0
            .runtime
            .lock()
            .await
            .pairings
            .get(&id)
            .map(|pairing| pairing.status(id))
            .ok_or(AccountError::NotFound)
    }

    pub async fn qr(&self, id: Uuid) -> Result<String, AccountError> {
        let runtime = self.0.runtime.lock().await;
        let pairing = runtime.pairings.get(&id).ok_or(AccountError::NotFound)?;
        if pairing.status(id).state != PairingState::WaitingForScan {
            return Err(AccountError::NotFound);
        }
        pairing.qr.clone().ok_or(AccountError::NotFound)
    }

    pub async fn cancel_pairing(&self, id: Uuid) -> Result<(), AccountError> {
        let mut runtime = self.0.runtime.lock().await;
        let pairing = runtime
            .pairings
            .get_mut(&id)
            .ok_or(AccountError::NotFound)?;
        if !pairing.state.pending() {
            return Err(AccountError::PairingFinished);
        }
        pairing.finish(PairingState::Cancelled, None);
        stop(&mut runtime, id);
        self.changed("pairing.changed", id);
        Ok(())
    }

    async fn expire_attempt(&self, id: Uuid) {
        let mut runtime = self.0.runtime.lock().await;
        if let Some(pairing) = runtime.pairings.get_mut(&id)
            && pairing.state.pending()
        {
            pairing.finish(
                PairingState::Failed,
                Some("Pairing timed out. Start a new attempt."),
            );
            stop(&mut runtime, id);
            self.changed("pairing.changed", id);
        }
    }

    async fn session_closed(&self, id: Uuid, generation: Uuid) {
        let mut runtime = self.0.runtime.lock().await;
        if !is_current(&runtime, id, generation) {
            return;
        }
        runtime.sessions.remove(&id);
        runtime.reconnect_requested.remove(&id);
        if let Some(pairing) = runtime.pairings.get_mut(&id)
            && pairing.state.pending()
        {
            pairing.finish(
                PairingState::Failed,
                Some("The pairing connection closed. Start a new attempt."),
            );
            self.changed("pairing.changed", id);
        }
        if let Some(connection) = runtime.connections.get_mut(&id) {
            *connection = ConnectionState::Disconnected;
            self.changed("accounts.changed", id);
        }
    }

    async fn session_event(&self, id: Uuid, generation: Uuid, event: SessionEvent) {
        let mut runtime = self.0.runtime.lock().await;
        if !is_current(&runtime, id, generation) {
            return;
        }
        if let Some(pairing) = runtime.pairings.get_mut(&id)
            && pairing.state.pending()
        {
            match event {
                SessionEvent::Qr(code, lifetime) => {
                    let Ok(qr) = QrCode::new(code.as_bytes()) else {
                        return;
                    };
                    pairing.qr = Some(qr.render::<svg::Color>().min_dimensions(248, 248).build());
                    pairing.revision += 1;
                    pairing.state = PairingState::WaitingForScan;
                    pairing.expires_at = chrono::Duration::from_std(lifetime)
                        .ok()
                        .and_then(|time| crate::domain::utc_now().checked_add_signed(time));
                    pairing.qr_deadline = tokio::time::Instant::now().checked_add(lifetime);
                }
                SessionEvent::Connected(phone) => {
                    let mut account = Account::new(pairing.label.clone(), phone);
                    account.id = id;
                    if self
                        .0
                        .store
                        .run(move |db| db.insert_account(&account))
                        .await
                        .is_ok()
                    {
                        pairing.finish(PairingState::Connected, None);
                        runtime.connections.insert(id, ConnectionState::Connected);
                        self.changed("accounts.changed", id);
                    } else {
                        pairing.finish(
                            PairingState::Failed,
                            Some("Could not save the account. It may already be linked."),
                        );
                        stop(&mut runtime, id);
                    }
                }
                SessionEvent::QrExhausted | SessionEvent::Failed => {
                    let message = if matches!(event, SessionEvent::QrExhausted) {
                        "QR expired. Start a new attempt."
                    } else {
                        "The account could not connect. Start a new attempt."
                    };
                    pairing.finish(PairingState::Failed, Some(message));
                    stop(&mut runtime, id);
                }
                SessionEvent::Disconnected => return,
            }
            self.changed("pairing.changed", id);
            return;
        }

        if matches!(event, SessionEvent::Connected(_) | SessionEvent::Failed) {
            runtime.reconnect_requested.remove(&id);
        }
        if let Some(connection) = runtime.connections.get_mut(&id) {
            *connection = match event {
                SessionEvent::Connected(_) => ConnectionState::Connected,
                SessionEvent::Disconnected => ConnectionState::Reconnecting,
                SessionEvent::Failed => ConnectionState::Disconnected,
                _ => return,
            };
            self.changed("accounts.changed", id);
        }
    }

    pub async fn list(&self) -> Result<Vec<Account>, AccountError> {
        let mut accounts = self.0.store.run(|db| db.accounts()).await?;
        let runtime = self.0.runtime.lock().await;
        for account in &mut accounts {
            account.connection_state = runtime
                .connections
                .get(&account.id)
                .copied()
                .unwrap_or(ConnectionState::Disconnected);
        }
        Ok(accounts)
    }

    pub async fn patch(&self, id: Uuid, patch: AccountPatch) -> Result<Account, AccountError> {
        let allowlist = patch.allowed_callers.map(normalize_allowlist).transpose()?;
        let mut account = self
            .0
            .store
            .run(move |db| {
                let Some(mut account) = db.account(id)? else {
                    return Ok(None);
                };
                if let Some(enabled) = patch.recording_enabled {
                    account.recording_enabled = enabled;
                }
                if let Some(allow_all_numbers) = patch.allow_all_numbers {
                    account.allow_all_numbers = allow_all_numbers;
                }
                if let Some(allowlist) = allowlist {
                    account.allowed_callers = allowlist;
                }
                db.save_account(&account)?;
                Ok(Some(account))
            })
            .await?
            .ok_or(AccountError::NotFound)?;
        account.connection_state = self
            .0
            .runtime
            .lock()
            .await
            .connections
            .get(&id)
            .copied()
            .unwrap_or(ConnectionState::Disconnected);
        self.changed("accounts.changed", id);
        Ok(account)
    }

    pub async fn reconnect(&self, id: Uuid) -> Result<(), AccountError> {
        self.0
            .store
            .run(move |db| db.account(id))
            .await?
            .ok_or(AccountError::NotFound)?;
        let mut runtime = self.0.runtime.lock().await;
        if let Some(session) = runtime.sessions.get(&id)
            && !session.commands.is_closed()
        {
            if !runtime.reconnect_requested.contains(&id) {
                session
                    .commands
                    .send(SessionCommand::Reconnect)
                    .map_err(|_| AccountError::StartFailed)?;
                runtime.reconnect_requested.insert(id);
                runtime
                    .connections
                    .insert(id, ConnectionState::Reconnecting);
                self.changed("accounts.changed", id);
            }
            return Ok(());
        }
        self.start(&mut runtime, id, false).await
    }

    fn changed(&self, event: &'static str, id: Uuid) {
        let _ = self.0.changes.send(Change {
            event,
            id,
            account_id: None,
        });
    }
}

fn is_current(runtime: &Runtime, id: Uuid, generation: Uuid) -> bool {
    runtime
        .sessions
        .get(&id)
        .is_some_and(|session| session.generation == generation)
}

fn stop(runtime: &mut Runtime, id: Uuid) {
    if let Some(sender) = runtime.sessions.remove(&id) {
        let _ = sender.commands.send(SessionCommand::Stop);
    }
}

pub fn normalize_caller(value: &str) -> Option<String> {
    let value = value.trim();
    let phone = value.strip_prefix('+').unwrap_or(value);
    if (5..=15).contains(&phone.len()) && phone.bytes().all(|digit| digit.is_ascii_digit()) {
        return Some(phone.to_owned());
    }
    let jid: Jid = value.parse().ok()?;
    if jid.user.is_empty() || !jid.user.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    if jid.is_pn() {
        let phone = jid.user.as_str();
        return (5..=15).contains(&phone.len()).then(|| phone.to_owned());
    }
    jid.is_lid().then(|| format!("{}@lid", jid.user))
}

fn normalize_allowlist(entries: Vec<String>) -> Result<Vec<String>, AccountError> {
    if entries.len() > 200 {
        return Err(AccountError::InvalidAllowlist);
    }
    let mut normalized = entries
        .iter()
        .map(|entry| normalize_caller(entry).ok_or(AccountError::InvalidAllowlist))
        .collect::<Result<Vec<_>, _>>()?;
    normalized.sort_unstable();
    normalized.dedup();
    Ok(normalized)
}
