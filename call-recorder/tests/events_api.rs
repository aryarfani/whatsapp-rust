use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use call_recorder::{
    accounts::{Session, SessionFactory},
    api::{self, App},
    calls::{Admission, Offer},
    config::Config,
    db::{Database, Store},
    domain::{Account, CallKind, CallStatus},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

mod common;

struct Offline;

#[async_trait]
impl SessionFactory for Offline {
    async fn start(&self, _: Uuid, _: PathBuf, _: bool) -> anyhow::Result<Session> {
        anyhow::bail!("offline fixtures must not call WhatsApp")
    }
}

async fn get(router: &Router, path: &str) -> Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header(header::HOST, "127.0.0.1:3030")
                .header(header::AUTHORIZATION, common::authorization())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn next(body: &mut Body) -> String {
    let frame = tokio::time::timeout(Duration::from_secs(2), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn stream_invalidations_follow_commits_and_reconnect_can_read_current_snapshots() {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        bind: "127.0.0.1:3030".parse().unwrap(),
        data_dir: directory.path().into(),
    };
    config.prepare().unwrap();
    let mut db = Database::open(&config.data_dir.join("metadata.sqlite")).unwrap();
    let mut account = Account::new("Fixture".into(), "15550100101".into());
    account.recording_enabled = true;
    account.allowed_callers = vec!["15550100999".into()];
    db.insert_account(&account).unwrap();
    let app = App::new(config, Store::new(db), Arc::new(Offline));
    let router = api::router(app.clone(), 3030, common::auth());

    for (path, expected) in [
        ("/", StatusCode::SERVICE_UNAVAILABLE),
        ("/api/accounts", StatusCode::FORBIDDEN),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header(header::HOST, "127.0.0.1:3030")
                    .header(header::AUTHORIZATION, common::authorization())
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }

    let stream = get(&router, "/api/events").await;
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(stream.headers()[header::CONTENT_TYPE], "text/event-stream");
    let mut body = stream.into_body();
    assert!(next(&mut body).await.starts_with(':'));
    let Admission::Accept(id) = app
        .calls
        .admit(Offer {
            account_id: account.id,
            upstream_id: "fixture".into(),
            caller: "15550100999".into(),
            aliases: account.allowed_callers,
            kind: CallKind::Direct,
            started_at: call_recorder::domain::utc_now(),
        })
        .await
        .unwrap()
    else {
        panic!("expected admission")
    };
    let change = next(&mut body).await;
    assert!(change.contains("event: calls.changed"), "{change}");
    assert!(change.contains(&id.to_string()), "{change}");
    assert!(change.contains(&account.id.to_string()), "{change}");
    assert_eq!(app.calls.active(None).await.unwrap()[0].id, id);
    drop(body);

    app.calls.accepted(id).await.unwrap();
    app.calls.saving(id, "ended").await.unwrap();
    app.calls
        .finish(id, CallStatus::Saved, Some(1500), None)
        .await
        .unwrap();
    let mut reopened = get(&router, "/api/events").await.into_body();
    assert!(next(&mut reopened).await.starts_with(':'));
    let active = get(&router, "/api/calls/active").await;
    assert_eq!(
        to_bytes(active.into_body(), 1024).await.unwrap().as_ref(),
        b"[]"
    );
    let history = get(&router, "/api/calls").await;
    let history: Value =
        serde_json::from_slice(&to_bytes(history.into_body(), 2048).await.unwrap()).unwrap();
    assert_eq!(history["calls"][0]["id"], id.to_string());
    assert_eq!(history["calls"][0]["status"], "saved");
}
