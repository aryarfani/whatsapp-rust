use call_recorder::{
    accounts::Change,
    calls::{Admission, Calls, Offer},
    db::{Database, Store},
    domain::{Account, CallKind, CallStatus, Participant},
};
use tokio::sync::broadcast;
use uuid::Uuid;

fn offer(account_id: Uuid, upstream: &str, caller: &str) -> Offer {
    Offer {
        account_id,
        upstream_id: upstream.into(),
        caller: caller.into(),
        aliases: vec![caller.into()],
        kind: CallKind::Direct,
        started_at: call_recorder::domain::utc_now(),
    }
}

#[tokio::test]
async fn admission_is_atomic_per_account_and_tracks_one_promoted_call() {
    let directory = tempfile::tempdir().unwrap();
    let mut db = Database::open(&directory.path().join("metadata.sqlite")).unwrap();
    let mut first = Account::new("First".into(), "15550100101".into());
    let mut second = Account::new("Second".into(), "15550100102".into());
    second.recording_enabled = true;
    second.allowed_callers = vec!["12345@lid".into()];
    db.insert_account(&first).unwrap();
    db.insert_account(&second).unwrap();

    let store = Store::new(db);
    let (changes, _) = broadcast::channel::<Change>(16);
    let calls = Calls::new(store.clone(), changes);
    assert_eq!(
        calls
            .admit(offer(first.id, "off", "15550100999"))
            .await
            .unwrap(),
        Admission::Ignore
    );
    first.recording_enabled = true;
    first.allowed_callers = vec!["15550100999".into()];
    let first_id = first.id;
    store.run(move |db| db.save_account(&first)).await.unwrap();
    assert_eq!(
        calls
            .admit(offer(first_id, "unauthorized", "15550100888"))
            .await
            .unwrap(),
        Admission::Ignore
    );

    let (a, b) = tokio::join!(
        calls.admit(offer(first_id, "A", "15550100999")),
        calls.admit(offer(first_id, "B", "15550100999")),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    let (Admission::Accept(active), Admission::Busy(busy)) = (match (a, b) {
        (Admission::Busy(busy), Admission::Accept(active)) => {
            (Admission::Accept(active), Admission::Busy(busy))
        }
        pair => pair,
    }) else {
        panic!("one invitation must be busy")
    };
    let busy = calls.details(busy).await.unwrap().unwrap();
    assert_eq!(busy.status, CallStatus::Busy);
    assert_eq!(busy.accepted_at, None);
    let active_call = calls.details(active).await.unwrap().unwrap();
    assert_eq!(
        calls
            .admit(offer(first_id, &active_call.upstream_id, "15550100999"))
            .await
            .unwrap(),
        Admission::Ignore
    );

    let mut lid_offer = offer(second.id, "other-account", "15550100999");
    lid_offer.aliases.push("12345@lid".into());
    let Admission::Accept(other) = calls.admit(lid_offer).await.unwrap() else {
        panic!("second account should accept")
    };
    assert_eq!(calls.active(None).await.unwrap().len(), 2);

    assert!(calls.accepted(active).await.unwrap());
    calls.ready(active).await.unwrap();
    calls
        .group(
            active,
            Some("Fixture team".into()),
            Some(vec![Participant {
                id: "12345@lid".into(),
                name: None,
            }]),
            true,
        )
        .await
        .unwrap();
    let promoted = calls.details(active).await.unwrap().unwrap();
    assert_eq!(promoted.kind, CallKind::Group);
    assert_eq!(promoted.participants_complete, Some(true));
    assert_eq!(promoted.group_name.as_deref(), Some("Fixture team"));
    assert_eq!(promoted.status, CallStatus::WaitingForAudio);
    calls
        .group(
            active,
            None,
            Some(vec![Participant {
                id: "15550100888".into(),
                name: None,
            }]),
            true,
        )
        .await
        .unwrap();
    let updated = calls.details(active).await.unwrap().unwrap();
    assert_eq!(updated.participants.unwrap()[0].id, "15550100888");
    assert!(
        updated
            .joined_participants
            .iter()
            .any(|person| person.id == "12345@lid")
    );

    store
        .run(move |db| {
            let mut account = db.account(first_id)?.unwrap();
            account.recording_enabled = false;
            db.save_account(&account)
        })
        .await
        .unwrap();
    assert_eq!(calls.active(Some(first_id)).await.unwrap()[0].id, active);
    assert!(calls.saving(active, "ended").await.unwrap());
    calls
        .finish(active, CallStatus::NoAudio, None, None)
        .await
        .unwrap();
    assert!(!calls.saving(active, "duplicate_event").await.unwrap());
    assert_eq!(calls.active(None).await.unwrap()[0].id, other);
    assert_eq!(
        calls
            .details(active)
            .await
            .unwrap()
            .unwrap()
            .end_reason
            .as_deref(),
        Some("ended")
    );
    let history = calls.history(None, None, 50).await.unwrap();
    assert_eq!(history.len(), 2);
    let completed = history.iter().find(|call| call.id == active).unwrap();
    assert!(
        completed
            .joined_participants
            .iter()
            .any(|person| person.id == "12345@lid")
    );

    for (upstream, recording_enabled, allow_all_numbers, admitted) in [
        ("recording-off", false, true, false),
        ("allow-all-on", true, true, true),
        ("allow-all-off", true, false, false),
    ] {
        store
            .run(move |db| {
                let mut account = db.account(first_id)?.unwrap();
                account.recording_enabled = recording_enabled;
                account.allow_all_numbers = allow_all_numbers;
                db.save_account(&account)
            })
            .await
            .unwrap();
        let result = calls
            .admit(offer(first_id, upstream, "15550100888"))
            .await
            .unwrap();
        assert_eq!(matches!(result, Admission::Accept(_)), admitted);
        if let Admission::Accept(id) = result {
            calls.saving(id, "ended").await.unwrap();
            calls
                .finish(id, CallStatus::NoAudio, None, None)
                .await
                .unwrap();
        } else {
            assert_eq!(result, Admission::Ignore);
        }
    }
    assert!(matches!(
        calls
            .admit(offer(first_id, "allowlist-restored", "15550100999"))
            .await
            .unwrap(),
        Admission::Accept(_)
    ));
}
