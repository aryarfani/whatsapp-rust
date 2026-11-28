use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use call_recorder::{
    accounts::{Session, SessionCommand, SessionEvent, SessionFactory},
    api,
    config::Config,
    db::{Database, Store},
};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tower::ServiceExt;
use uuid::Uuid;

mod common;

#[derive(Default)]
struct Fake {
    started: std::sync::Mutex<Vec<Started>>,
}

struct Started {
    events: mpsc::UnboundedSender<SessionEvent>,
    commands: mpsc::UnboundedReceiver<SessionCommand>,
}

#[async_trait]
impl SessionFactory for Fake {
    async fn start(&self, _id: Uuid, _path: PathBuf, _pairing: bool) -> anyhow::Result<Session> {
        let (events, receive) = mpsc::unbounded_channel();
        let (commands, control) = mpsc::unbounded_channel();
        self.started.lock().unwrap().push(Started {
            events,
            commands: control,
        });
        Ok(Session {
            events: receive,
            commands,
        })
    }
}

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    origin: &str,
) -> (StatusCode, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("Host", "127.0.0.1:3030")
                .header("Authorization", common::authorization())
                .header("Origin", origin)
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, String::from_utf8(bytes.into()).unwrap())
}

async fn wait_json(app: &Router, path: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let (status, body) = local(app, "GET", path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let value: Value = serde_json::from_str(&body).unwrap();
        if predicate(&value) {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("state did not change: {path}");
}

async fn local(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, String) {
    request(app, method, path, body, "http://127.0.0.1:3030").await
}

#[tokio::test]
async fn pairing_rotation_cancellation_and_settings() {
    let directory = tempfile::tempdir().unwrap();
    let config = Config {
        bind: "127.0.0.1:3030".parse().unwrap(),
        data_dir: directory.path().into(),
    };
    config.prepare().unwrap();
    let path = config.data_dir.join("metadata.sqlite");
    let factory = Arc::new(Fake::default());
    let app = api::router(
        api::App::new(
            config,
            Store::new(Database::open(&path).unwrap()),
            factory.clone(),
        ),
        3030,
        common::auth(),
    );

    for path in [
        "/",
        "/history",
        "/api/accounts",
        "/api/calls",
        "/api/events",
        "/api/calls/00000000-0000-0000-0000-000000000000/audio",
        "/api/calls/00000000-0000-0000-0000-000000000000/waveform",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("Host", "127.0.0.1:3030")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            response.headers()["WWW-Authenticate"],
            "Basic realm=\"Call Recorder\", charset=\"UTF-8\""
        );
        assert_eq!(response.headers()["Cache-Control"], "no-store");
    }
    for authorization in [
        "Basic !!!",
        "Basic cmVjb3JkZXI6d3Jvbmc=",
        "Basic b3RoZXI6Zml4dHVyZTpwYXNzd29yZA==",
        "Bearer cmVjb3JkZXI6Zml4dHVyZTpwYXNzd29yZA==",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/accounts")
                    .header("Host", "127.0.0.1:3030")
                    .header("Authorization", authorization)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    let (status, body) = local(&app, "POST", "/api/pairings", json!({"label":"Recorder"})).await;
    assert_eq!(status, StatusCode::CREATED);
    let created: Value = serde_json::from_str(&body).unwrap();
    let id = created["id"].as_str().unwrap();
    let pairing = format!("/api/pairings/{id}");
    let qr = format!("{pairing}/qr");
    assert_eq!(
        local(&app, "GET", &qr, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        local(&app, "POST", "/api/pairings", json!({"label":"Second"}))
            .await
            .0,
        StatusCode::CONFLICT
    );

    let events = factory.started.lock().unwrap()[0].events.clone();
    events
        .send(SessionEvent::Qr(
            "fixture-one".into(),
            Duration::from_secs(60),
        ))
        .unwrap();
    wait_json(&app, &pairing, |state| state["qrRevision"] == 1).await;
    let first = local(&app, "GET", &qr, Value::Null).await.1;
    assert!(first.contains("<svg"));
    events
        .send(SessionEvent::Qr(
            "fixture-two".into(),
            Duration::from_secs(60),
        ))
        .unwrap();
    wait_json(&app, &pairing, |state| state["qrRevision"] == 2).await;
    assert_ne!(first, local(&app, "GET", &qr, Value::Null).await.1);

    assert_eq!(
        local(&app, "DELETE", &pairing, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    let _ = events.send(SessionEvent::Connected("15550100101".into()));
    wait_json(&app, "/api/accounts", |accounts| accounts == &json!([])).await;
    assert!(matches!(
        factory.started.lock().unwrap()[0].commands.try_recv(),
        Ok(SessionCommand::Stop)
    ));

    let (_, body) = local(&app, "POST", "/api/pairings", json!({"label":"Second"})).await;
    let created: Value = serde_json::from_str(&body).unwrap();
    let id = created["id"].as_str().unwrap();
    let pairing = format!("/api/pairings/{id}");
    let events = factory.started.lock().unwrap()[1].events.clone();
    events
        .send(SessionEvent::Qr("expired".into(), Duration::ZERO))
        .unwrap();
    wait_json(&app, &pairing, |state| {
        state["qrRevision"] == 1 && state["state"] == "qr_expired"
    })
    .await;
    assert_eq!(
        local(&app, "GET", &format!("{pairing}/qr"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    events
        .send(SessionEvent::Connected("15550100102".into()))
        .unwrap();
    let accounts = wait_json(&app, "/api/accounts", |accounts| {
        accounts.as_array().is_some_and(|list| list.len() == 1)
    })
    .await;
    assert_eq!(accounts[0]["recordingEnabled"], false);
    assert_eq!(accounts[0]["allowAllNumbers"], false);
    assert_eq!(accounts[0]["id"], id);
    let account = format!("/api/accounts/{id}");
    let update = json!({"recordingEnabled":true,"allowedCallers":["+15550100999"]});
    assert_eq!(
        request(
            &app,
            "PATCH",
            &account,
            update.clone(),
            "http://invalid.example"
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        local(
            &app,
            "PATCH",
            &account,
            json!({"recordingEnabled":true,"allowedCallers":["wrong"]})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    wait_json(&app, "/api/accounts", |accounts| {
        accounts[0]["recordingEnabled"] == false
    })
    .await;
    assert_eq!(
        local(&app, "PATCH", &account, update).await.0,
        StatusCode::OK
    );
    let saved = Database::open(&path)
        .unwrap()
        .account(id.parse().unwrap())
        .unwrap()
        .unwrap();
    assert!(saved.recording_enabled);
    assert_eq!(saved.allowed_callers, ["15550100999"]);
    let mut legacy = serde_json::to_value(saved).unwrap();
    legacy.as_object_mut().unwrap().remove("allowAllNumbers");
    let decoded: call_recorder::domain::Account = serde_json::from_value(legacy).unwrap();
    assert!(!decoded.allow_all_numbers);

    for setting in [true, false] {
        let (status, body) =
            local(&app, "PATCH", &account, json!({"allowAllNumbers": setting})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["allowAllNumbers"], setting);
        assert_eq!(body["allowedCallers"], json!(["15550100999"]));
        let mut db = Database::open(&path).unwrap();
        let account = db.account(id.parse().unwrap()).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(account).unwrap()["allowAllNumbers"],
            setting
        );
    }

    let reconnect = format!("{account}/reconnect");
    assert_eq!(
        local(&app, "POST", &reconnect, Value::Null).await.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        local(&app, "POST", &reconnect, Value::Null).await.0,
        StatusCode::ACCEPTED
    );
    let mut started = factory.started.lock().unwrap();
    assert_eq!(started.len(), 2);
    assert!(matches!(
        started[1].commands.try_recv(),
        Ok(SessionCommand::Reconnect)
    ));
    assert!(started[1].commands.try_recv().is_err());
}
