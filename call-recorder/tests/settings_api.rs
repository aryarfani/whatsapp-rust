use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use call_recorder::{
    accounts::{Session, SessionFactory},
    api::{self, App},
    auth::DashboardAuth,
    config::Config,
    db::{Database, Store},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

struct Offline;

#[async_trait]
impl SessionFactory for Offline {
    async fn start(&self, _: Uuid, _: PathBuf, _: bool) -> anyhow::Result<Session> {
        anyhow::bail!("settings fixtures never contact WhatsApp")
    }
}

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    password: Option<&str>,
    origin: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:3030")
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(password) = password {
        request = request.header(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode(format!("recorder:{password}"))),
        );
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, 16_384).await.unwrap();
    (
        parts.status,
        serde_json::from_slice(&body).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn settings_are_private_and_password_rotation_survives_restart() {
    const ORIGIN: &str = "http://127.0.0.1:3030";
    const SETTINGS: &str = "/api/settings/transcription";
    const PASSWORD: &str = "/api/settings/password";
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        bind: "127.0.0.1:3030".parse().unwrap(),
        data_dir: dir.path().into(),
    };
    config.prepare().unwrap();
    let path = config.data_dir.join("metadata.sqlite");
    let store = Store::new(Database::open(&path).unwrap());
    let router = api::router(
        App::new(config.clone(), store, Arc::new(Offline)),
        3030,
        DashboardAuth::new("fixture-old-password").unwrap(),
    );
    let old = Some("fixture-old-password");
    let new = Some("fixture-new-password");

    assert_eq!(
        send(&router, Method::GET, SETTINGS, None, ORIGIN, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&router, Method::GET, SETTINGS, old, ORIGIN, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    let transcription = json!({"apiKey":"fixture-api-key", "model":"openai/whisper-1"});
    assert_eq!(
        send(
            &router,
            Method::PUT,
            SETTINGS,
            old,
            "https://elsewhere.example",
            transcription.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let expected = json!({"keyConfigured":true,"model":"openai/whisper-1"});
    assert_eq!(
        send(&router, Method::PUT, SETTINGS, old, ORIGIN, transcription).await,
        (StatusCode::OK, expected)
    );
    let expected = json!({"keyConfigured":true,"model":"openai/whisper-large-v3"});
    assert_eq!(
        send(
            &router,
            Method::PUT,
            SETTINGS,
            old,
            ORIGIN,
            json!({"model":"openai/whisper-large-v3"})
        )
        .await,
        (StatusCode::OK, expected.clone())
    );

    let rotate = |current: &str, confirm: &str| json!({"currentPassword":current,"newPassword":"fixture-new-password","confirmPassword":confirm});
    assert_eq!(
        send(
            &router,
            Method::PUT,
            PASSWORD,
            old,
            ORIGIN,
            rotate("wrong", "fixture-new-password")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let events = router
        .clone()
        .oneshot(
            Request::get("/api/events")
                .header(header::HOST, "127.0.0.1:3030")
                .header(
                    header::AUTHORIZATION,
                    format!(
                        "Basic {}",
                        STANDARD.encode(b"recorder:fixture-old-password")
                    ),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(events.status(), StatusCode::OK);
    let mut stream = events.into_body();
    assert!(stream.frame().await.unwrap().unwrap().is_data());
    assert_eq!(
        send(
            &router,
            Method::PUT,
            PASSWORD,
            old,
            ORIGIN,
            rotate("fixture-old-password", "different")
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(
            &router,
            Method::PUT,
            PASSWORD,
            old,
            ORIGIN,
            rotate("fixture-old-password", "fixture-new-password")
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), stream.frame())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        send(&router, Method::GET, SETTINGS, old, ORIGIN, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&router, Method::GET, SETTINGS, new, ORIGIN, Value::Null).await,
        (StatusCode::OK, expected.clone())
    );
    drop(router);

    let store = Store::new(Database::open(&path).unwrap());
    let auth = DashboardAuth::load(&store).await.unwrap();
    let restarted = api::router(App::new(config, store, Arc::new(Offline)), 3030, auth);
    assert_eq!(
        send(&restarted, Method::GET, SETTINGS, old, ORIGIN, Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&restarted, Method::GET, SETTINGS, new, ORIGIN, Value::Null).await,
        (StatusCode::OK, expected)
    );
}
