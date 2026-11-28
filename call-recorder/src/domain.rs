use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: Uuid,
    pub label: String,
    pub phone: String,
    pub connection_state: ConnectionState,
    pub recording_enabled: bool,
    #[serde(default)]
    pub allow_all_numbers: bool,
    pub allowed_callers: Vec<String>,
}

impl Account {
    pub fn new(label: String, phone: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            label,
            phone,
            connection_state: ConnectionState::Disconnected,
            recording_enabled: false,
            allow_all_numbers: false,
            allowed_callers: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    Direct,
    Group,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStatus {
    Joining,
    WaitingForAudio,
    Recording,
    Saving,
    Saved,
    NoAudio,
    Failed,
    Busy,
}

impl CallStatus {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Joining | Self::WaitingForAudio | Self::Recording | Self::Saving
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Participant {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    pub id: Uuid,
    pub account_id: Uuid,
    #[serde(skip)]
    pub upstream_id: String,
    pub caller: String,
    pub kind: CallKind,
    pub group_name: Option<String>,
    pub participants: Option<Vec<Participant>>,
    #[serde(default)]
    pub participants_complete: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined_participants: Vec<Participant>,
    pub started_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub first_audio_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub recording_duration_ms: Option<u64>,
    pub muted: Option<bool>,
    pub status: CallStatus,
    pub end_reason: Option<String>,
}

impl Call {
    pub fn new(
        account_id: Uuid,
        upstream_id: String,
        caller: String,
        kind: CallKind,
        started_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            account_id,
            upstream_id,
            caller,
            kind,
            group_name: None,
            participants: None,
            participants_complete: None,
            joined_participants: Vec::new(),
            started_at,
            accepted_at: None,
            first_audio_at: None,
            ended_at: None,
            duration_ms: None,
            recording_duration_ms: None,
            muted: None,
            status: CallStatus::Joining,
            end_reason: None,
        }
    }
}

pub fn utc_now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(whatsapp_rust::time::now_millis())
        .unwrap_or(DateTime::UNIX_EPOCH)
}
