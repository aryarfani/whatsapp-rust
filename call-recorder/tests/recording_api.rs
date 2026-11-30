use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode, header},
};
use call_recorder::{
    accounts::{Session, SessionFactory},
    api::{self, App},
    calls::{Admission, Offer},
    config::Config,
    db::{Database, Store},
    domain::{Account, CallKind, CallStatus},
};
use tower::ServiceExt;
use uuid::Uuid;
use whatsapp_rust::async_channel;

mod common;

struct Offline;

#[async_trait]
impl SessionFactory for Offline {
    async fn start(&self, _: Uuid, _: PathBuf, _: bool) -> anyhow::Result<Session> {
        anyhow::bail!("offline fixtures must not call WhatsApp")
    }
}

async fn admit(app: &App, account_id: Uuid, upstream: &str) -> Uuid {
    let Admission::Accept(id) = app
        .calls
        .admit(Offer {
            account_id,
            upstream_id: upstream.into(),
            caller: "15550100999".into(),
            aliases: vec!["15550100999".into()],
            kind: CallKind::Direct,
            started_at: call_recorder::domain::utc_now(),
        })
        .await
        .unwrap()
    else {
        panic!("fixture call should be admitted")
    };
    assert!(app.calls.accepted(id).await.unwrap());
    assert!(app.calls.ready(id).await.unwrap());
    id
}

async fn get(router: &Router, path: &str, range: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .uri(path)
        .header(header::HOST, "127.0.0.1:3030")
        .header(header::AUTHORIZATION, common::authorization());
    if let Some(range) = range {
        request = request.header(header::RANGE, range);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    (
        parts.status,
        parts.headers,
        to_bytes(body, 100_000).await.unwrap().to_vec(),
    )
}

async fn post_transcript(
    router: &Router,
    path: &str,
    origin: &str,
    authorized: bool,
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::post(path)
        .header(header::HOST, "127.0.0.1:3030")
        .header(header::ORIGIN, origin);
    if authorized {
        request = request.header(header::AUTHORIZATION, common::authorization());
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    (
        parts.status,
        to_bytes(body, 100_000).await.unwrap().to_vec(),
    )
}

#[tokio::test]
async fn publishes_only_complete_recordings_and_supports_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        bind: "127.0.0.1:3030".parse().unwrap(),
        data_dir: dir.path().into(),
    };
    config.prepare().unwrap();
    let db_path = config.data_dir.join("metadata.sqlite");
    let mut db = Database::open(&db_path).unwrap();
    let mut account = Account::new("Recorder".into(), "15550100101".into());
    account.recording_enabled = true;
    account.allowed_callers = vec!["15550100999".into()];
    db.insert_account(&account).unwrap();
    let app = App::new(config.clone(), Store::new(db), Arc::new(Offline));
    let router = api::router(app.clone(), 3030, common::auth());

    let id = admit(&app, account.id, "normal").await;
    let path = format!("/api/calls/{id}/audio");
    let waveform = format!("/api/calls/{id}/waveform");
    let transcript = format!("/api/calls/{id}/transcript");
    assert_eq!(get(&router, &path, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&router, &waveform, None).await.0, StatusCode::NOT_FOUND);
    let origin = "http://127.0.0.1:3030";
    assert_eq!(
        post_transcript(&router, &transcript, origin, false).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_transcript(&router, &transcript, "https://example.test", true)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post_transcript(&router, &transcript, origin, true).await.0,
        StatusCode::NOT_FOUND
    );

    let (send, receive) = async_channel::bounded(3);
    send.send(vec![-100; 960]).await.unwrap();
    send.send(vec![200; 960]).await.unwrap();
    send.close();
    let captured = app.recordings.capture(id, receive).await;
    let (status, _, body) = get(&router, &format!("/api/calls/{id}/level"), None).await;
    assert_eq!(status, StatusCode::OK);
    let level: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!((level["peakDbfs"].as_f64().unwrap() + 44.29).abs() < 0.1);
    let live = app.calls.details(id).await.unwrap().unwrap();
    assert_eq!(live.status, CallStatus::Recording);
    assert!(live.first_audio_at >= live.accepted_at);
    assert!(
        app.recordings
            .complete(id, "ended", false, captured)
            .await
            .unwrap()
    );
    assert!(
        !app.recordings
            .complete(id, "duplicate", false, Ok(None))
            .await
            .unwrap()
    );
    let saved = app.calls.details(id).await.unwrap().unwrap();
    assert_eq!(saved.status, CallStatus::Saved);
    assert_eq!(saved.recording_duration_ms, Some(120));
    let (status, _, body) = get(&router, &transcript, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"null");
    let (status, _, body) = get(&router, &waveform, None).await;
    assert_eq!(status, StatusCode::OK);
    let peaks: Vec<u16> = serde_json::from_slice(&body).unwrap();
    assert_eq!(peaks, [vec![100; 80], vec![200; 80]].concat());
    assert!(app.recordings.level(id).is_none());

    let (status, headers, full) = get(&router, &format!("{path}?download=1"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "audio/wav");
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"{id}.wav\"")
    );
    assert_eq!(&full[..4], b"RIFF");
    assert_eq!(full.len(), 44 + 3840);
    assert_eq!(&full[44..46], &(-100_i16).to_le_bytes());
    let (status, headers, bytes) = get(&router, &path, Some("bytes=44-45")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 44-45/3884");
    assert_eq!(bytes, full[44..46]);
    assert_eq!(get(&router, &path, Some("bytes=-2")).await.2, full[3882..]);
    assert_eq!(
        get(&router, &path, Some("bytes=100000-")).await.0,
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        get(&router, &path, Some("bytes=8-4")).await.0,
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        get(&router, "/api/calls/unknown/audio", None).await.0,
        StatusCode::NOT_FOUND
    );

    let silent = admit(&app, account.id, "silent").await;
    app.calls
        .update_diagnostics(silent, |report| {
            report.event("media_connected", serde_json::Value::Null);
            report.snapshot(whatsapp_rust::voip_control::MediaStats::default());
        })
        .await
        .unwrap();
    let (send, receive) = async_channel::bounded(1);
    send.send(vec![0; 960]).await.unwrap();
    drop(send);
    let captured = app.recordings.capture(silent, receive).await;
    app.recordings
        .complete(silent, "ended", false, captured)
        .await
        .unwrap();
    assert_eq!(
        app.calls.details(silent).await.unwrap().unwrap().status,
        CallStatus::NoAudio
    );
    assert!(
        app.calls
            .details(silent)
            .await
            .unwrap()
            .unwrap()
            .first_audio_at
            .is_none()
    );
    assert!(!app.recordings.path(silent).exists());
    let (status, headers, body) = get(
        &router,
        &format!("/api/calls/{silent}/diagnostics?download=1"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"{silent}-diagnostics.json\"")
    );
    let report: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["status"], "no_audio");
    assert_eq!(report["diagnostics"]["capture"]["samples"], 960);
    assert_eq!(report["diagnostics"]["capture"]["nonzeroSamples"], 0);
    assert_eq!(report["diagnostics"]["capture"]["zeroBuffers"], 1);
    assert_eq!(
        report["diagnostics"]["snapshots"][0]["counters"]["rtp_received"],
        0
    );
    assert_eq!(
        report["diagnostics"]["events"][0]["code"],
        "media_connected"
    );
    let encoded = String::from_utf8(body).unwrap();
    assert!(!encoded.contains("15550100"));
    assert!(report.get("accountId").is_none());
    assert_eq!(
        get(
            &router,
            &format!("/api/calls/{}/diagnostics", Uuid::new_v4()),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&router, &format!("/api/calls/{silent}/audio"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&router, &format!("/api/calls/{silent}/waveform"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let interrupted = admit(&app, account.id, "interrupted").await;
    let (send, receive) = async_channel::bounded(1);
    send.send(vec![10; 960]).await.unwrap();
    drop(send);
    drop(app.recordings.capture(interrupted, receive).await.unwrap());
    app.calls.saving(interrupted, "ended").await.unwrap();
    app.recordings.recover().await.unwrap();
    assert_eq!(
        app.calls
            .details(interrupted)
            .await
            .unwrap()
            .unwrap()
            .status,
        CallStatus::Failed
    );

    let abrupt = admit(&app, account.id, "abrupt-before-saving").await;
    app.calls
        .first_audio(abrupt, call_recorder::domain::utc_now())
        .await
        .unwrap();
    app.recordings.recover().await.unwrap();
    let recovered = app.calls.details(abrupt).await.unwrap().unwrap();
    assert_eq!(recovered.status, CallStatus::Failed);
    assert_eq!(recovered.duration_ms, None);
    assert_eq!(recovered.ended_at, None);

    let recovery = admit(&app, account.id, "after-rename").await;
    app.calls
        .first_audio(recovery, call_recorder::domain::utc_now())
        .await
        .unwrap();
    app.calls.saving(recovery, "ended").await.unwrap();
    tokio::fs::copy(app.recordings.path(id), app.recordings.path(recovery))
        .await
        .unwrap();
    app.recordings.recover().await.unwrap();
    assert_eq!(
        app.calls.details(recovery).await.unwrap().unwrap().status,
        CallStatus::Saved
    );

    let failed = admit(&app, account.id, "write-failure").await;
    let (send, receive) = async_channel::bounded(1);
    send.send(vec![10; 960]).await.unwrap();
    drop(send);
    let capture = app.recordings.capture(failed, receive).await;
    tokio::fs::create_dir(app.recordings.path(failed))
        .await
        .unwrap();
    app.recordings
        .complete(failed, "ended", false, capture)
        .await
        .unwrap();
    assert_eq!(
        app.calls.details(failed).await.unwrap().unwrap().status,
        CallStatus::Failed
    );
    assert_eq!(
        get(&router, &format!("/api/calls/{failed}/audio"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let mut reopened = Database::open(&db_path).unwrap();
    reopened
        .save_call_transcript(id, "Thanks for joining the demo call.")
        .unwrap();
    drop(reopened);
    let restarted = App::new(
        config,
        Store::new(Database::open(&db_path).unwrap()),
        Arc::new(Offline),
    );
    let restarted = api::router(restarted, 3030, common::auth());
    let (status, _, body) = get(&restarted, &transcript, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"text":"Thanks for joining the demo call."})
    );
    // Repeated generation returns the saved text before inspecting the recording or provider.
    tokio::fs::remove_file(app.recordings.path(id))
        .await
        .unwrap();
    assert_eq!(
        post_transcript(&restarted, &transcript, origin, true).await,
        (StatusCode::OK, body.clone())
    );
    assert_eq!(
        post_transcript(
            &restarted,
            &format!("{transcript}?regenerate=true"),
            origin,
            true
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(&restarted, &transcript, None).await.2, body);
}

#[tokio::test]
#[ignore = "started by the abrupt-process integration test"]
async fn crash_recovery_fixture() {
    let Some(data_dir) = std::env::var_os("CALL_RECORDER_CRASH_FIXTURE") else {
        return;
    };
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: data_dir.into(),
    };
    config.prepare().unwrap();
    let mut db = Database::open(&config.data_dir.join("metadata.sqlite")).unwrap();
    let mut account = Account::new("Crash fixture".into(), "15550100101".into());
    account.recording_enabled = true;
    account.allowed_callers = vec!["15550100999".into()];
    db.insert_account(&account).unwrap();
    let directory = config.data_dir.clone();
    let app = App::new(config, Store::new(db), Arc::new(Offline));
    let id = admit(&app, account.id, "crash-fixture").await;
    let (send, receive) = async_channel::bounded(1);
    send.send(vec![150; 960]).await.unwrap();
    let recorder = app.recordings.clone();
    let capture = tokio::spawn(async move { recorder.capture(id, receive).await });
    while app
        .calls
        .details(id)
        .await
        .unwrap()
        .unwrap()
        .first_audio_at
        .is_none()
    {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    std::fs::write(directory.join("ready"), id.to_string()).unwrap();
    // The parent kills the process with the input channel and draft file open.
    let _open_sender = send;
    let _ = capture.await;
}

#[tokio::test]
async fn killed_recording_process_recovers_as_failed_without_a_playable_file() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "crash_recovery_fixture"])
        .env("CALL_RECORDER_CRASH_FIXTURE", directory.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let marker = directory.path().join("ready");
    let ready = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Ok(value) = tokio::fs::read_to_string(&marker).await
                && let Ok(id) = Uuid::parse_str(&value)
            {
                break id;
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "capture process exited early"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    child.kill().unwrap();
    let _ = child.wait().unwrap();
    let id = ready.expect("fixture must reach first audio before termination");

    let config = Config {
        bind: "127.0.0.1:3030".parse().unwrap(),
        data_dir: directory.path().into(),
    };
    let db = Database::open(&config.data_dir.join("metadata.sqlite")).unwrap();
    let app = App::new(config, Store::new(db), Arc::new(Offline));
    assert_eq!(
        app.calls.details(id).await.unwrap().unwrap().status,
        CallStatus::Recording
    );
    app.recordings.recover().await.unwrap();
    let history = app.calls.details(id).await.unwrap().unwrap();
    assert_eq!(history.status, CallStatus::Failed);
    assert_eq!(history.end_reason.as_deref(), Some("interrupted"));
    assert_eq!(history.duration_ms, None);
    assert_eq!(
        get(
            &api::router(app, 3030, common::auth()),
            &format!("/api/calls/{id}/audio"),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}
