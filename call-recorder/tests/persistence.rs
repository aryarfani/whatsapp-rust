use call_recorder::{
    db::Database,
    domain::{Account, Call, CallKind, CallStatus, ConnectionState},
};
use chrono::{DateTime, Utc};
use diesel::{Connection, SqliteConnection, connection::SimpleConnection};
use uuid::Uuid;

#[test]
fn persists_settings_and_call_identity_across_restarts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("metadata.sqlite");
    {
        let mut legacy = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
        legacy
            .batch_execute(concat!(
                include_str!("../migrations/001_initial.sql"),
                "\nPRAGMA user_version = 1;"
            ))
            .unwrap();
    }
    let mut db = Database::open(&path).unwrap();
    let mut account = Account::new("Recorder A".into(), "15550100101".into());
    assert!(!account.recording_enabled);
    assert!(account.allowed_callers.is_empty());
    assert_eq!(account.connection_state, ConnectionState::Disconnected);
    db.insert_account(&account).unwrap();

    let second = Account::new("Recorder B".into(), "15550100102".into());
    db.insert_account(&second).unwrap();
    account.recording_enabled = true;
    account.allowed_callers = vec!["15550100999".into()];
    db.save_account(&account).unwrap();

    let started_at = DateTime::parse_from_rfc3339("2026-11-27T15:03:09+07:00")
        .unwrap()
        .with_timezone(&Utc);
    let call = Call::new(
        account.id,
        "upstream-call".into(),
        "15550100999".into(),
        CallKind::Direct,
        started_at,
    );
    assert!(db.insert_call(&call).unwrap());
    let mut repeat = call.clone();
    repeat.id = Uuid::new_v4();
    assert!(!db.insert_call(&repeat).unwrap());
    repeat.account_id = second.id;
    assert!(db.insert_call(&repeat).unwrap());
    assert!(db.diagnostics(call.id).unwrap().is_none());
    let mut diagnostics = call_recorder::diagnostics::Diagnostics::default();
    diagnostics.event("invite_admitted", serde_json::Value::Null);
    db.save_diagnostics(call.id, &diagnostics).unwrap();
    drop(db);

    let mut db = Database::open(&path).unwrap();
    assert_eq!(db.account(account.id).unwrap(), Some(account));
    let restored = db.call(call.id).unwrap().unwrap();
    assert_eq!(restored.status, CallStatus::Joining);
    assert_eq!(
        restored.started_at.to_rfc3339(),
        "2026-11-27T08:03:09+00:00"
    );
    assert_eq!(restored.accepted_at, None);
    assert_eq!(restored.upstream_id, "upstream-call");
    assert_eq!(db.call(repeat.id).unwrap(), Some(repeat));
    assert_eq!(
        db.diagnostics(call.id).unwrap().unwrap().events[0].code,
        "invite_admitted"
    );
}
