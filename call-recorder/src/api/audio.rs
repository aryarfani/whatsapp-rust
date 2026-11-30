use std::{io::SeekFrom, sync::LazyLock, time::Duration};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::Semaphore,
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use super::{ApiError, App, id, settings::transcription_settings};
use crate::{db::Store, domain::CallStatus};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/calls/{id}/audio", get(audio))
        .route("/calls/{id}/waveform", get(waveform))
        .route(
            "/calls/{id}/transcript",
            get(get_transcript).post(transcript),
        )
}

const TRANSCRIPTION_URL: &str = "https://openrouter.ai/api/v1/audio/transcriptions";
const MAX_TRANSCRIPTION_BYTES: u64 = 25_000_000;
static TRANSCRIPTION_SLOT: Semaphore = Semaphore::const_new(1);
static OPENROUTER: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(75)))
        .build()
        .into()
});

#[derive(Deserialize, Serialize)]
struct Transcript {
    text: String,
}

#[derive(Deserialize)]
struct TranscriptQuery {
    #[serde(default)]
    regenerate: bool,
}

async fn get_transcript(
    State(app): State<App>,
    Path(path): Path<String>,
) -> Result<Json<Option<Transcript>>, ApiError> {
    let id = saved_call(&app, &path).await?;
    stored_transcript(&app, id).await.map(Json)
}

async fn stored_transcript(app: &App, id: Uuid) -> Result<Option<Transcript>, ApiError> {
    let text = app
        .store
        .run(move |db| db.call_transcript(id))
        .await
        .map_err(|_| ApiError::internal())?;
    Ok(text.map(|text| Transcript { text }))
}

async fn transcript(
    State(app): State<App>,
    Path(path): Path<String>,
    query: Result<Query<TranscriptQuery>, QueryRejection>,
) -> Result<Json<Transcript>, ApiError> {
    let Query(query) =
        query.map_err(|_| ApiError::invalid("Provide a valid transcription option."))?;
    let id = saved_call(&app, &path).await?;
    if !query.regenerate
        && let Some(transcript) = stored_transcript(&app, id).await?
    {
        return Ok(Json(transcript));
    }
    let permit = TRANSCRIPTION_SLOT.try_acquire().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "transcription_busy",
            "Another transcript is being generated. Try again when it finishes.",
        )
    })?;
    // Another request may have saved the transcript before we acquired the slot.
    if !query.regenerate
        && let Some(transcript) = stored_transcript(&app, id).await?
    {
        return Ok(Json(transcript));
    }
    let (mut file, size, _) = app
        .recordings
        .open_wave(id)
        .await
        .map_err(|_| unavailable())?;
    if size > MAX_TRANSCRIPTION_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "recording_too_large",
            "This recording exceeds the 25 MB transcription limit.",
        ));
    }
    let settings = transcription_settings(&app.store).await?;
    let key = settings.api_key.ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "transcription_unconfigured",
            "Add an OpenRouter API key in Settings to transcribe this recording.",
        )
    })?;
    // open_wave validates the header and leaves the file positioned at the PCM data.
    file.rewind().await.map_err(|_| unavailable())?;
    let mut wave = vec![0; size as usize];
    file.read_exact(&mut wave)
        .await
        .map_err(|_| unavailable())?;
    let store = app.store;
    // Hold the slot until SQLite saves the result, even if the browser disconnects.
    tokio::spawn(async move {
        let _permit = permit;
        generate_and_save(store, id, move || {
            transcribe(&OPENROUTER, TRANSCRIPTION_URL, &key, &settings.model, &wave)
        })
        .await
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map(Json)
}

async fn generate_and_save(
    store: Store,
    id: Uuid,
    generate: impl FnOnce() -> anyhow::Result<Transcript> + Send + 'static,
) -> Result<Transcript, ApiError> {
    let transcript = tokio::task::spawn_blocking(generate)
        .await
        .map_err(|_| ApiError::internal())?
        .map_err(|_| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "transcription_failed",
                "OpenRouter could not transcribe this recording. Try again.",
            )
        })?;
    store
        .run(move |db| {
            db.save_call_transcript(id, &transcript.text)?;
            Ok(transcript)
        })
        .await
        .map_err(|_| ApiError::internal())
}

fn transcribe(
    agent: &ureq::Agent,
    url: &str,
    key: &str,
    model: &str,
    wave: &[u8],
) -> anyhow::Result<Transcript> {
    let payload = serde_json::to_vec(&serde_json::json!({
        "model": model,
        "input_audio": { "data": STANDARD.encode(wave), "format": "wav" },
    }))?;
    let response = agent
        .post(url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send(payload.as_slice())?;
    anyhow::ensure!(
        response.status().is_success(),
        "transcription request failed"
    );
    let body = response
        .into_body()
        .into_with_config()
        .limit(1_000_000)
        .read_to_vec()?;
    Ok(serde_json::from_slice(&body)?)
}

#[derive(Deserialize)]
struct AudioQuery {
    download: Option<u8>,
}

async fn audio(
    State(app): State<App>,
    Path(path): Path<String>,
    query: Result<Query<AudioQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Query(query) = query.map_err(|_| ApiError::invalid("Provide a valid download option."))?;
    let id = saved_call(&app, &path).await?;
    let (mut file, size, _) = app
        .recordings
        .open_wave(id)
        .await
        .map_err(|_| unavailable())?;
    let mut response = Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "audio/wav");
    if query.download == Some(1) {
        response = response.header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{id}.wav\""),
        );
    }

    let mut ranges = headers.get_all(header::RANGE).iter();
    let (status, start, end) = if let Some(value) = ranges.next() {
        let range = value
            .to_str()
            .ok()
            .and_then(|range| byte_range(range, size))
            .filter(|_| ranges.next().is_none());
        let Some((start, end)) = range else {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::CONTENT_RANGE, format!("bytes */{size}")),
                    (header::ACCEPT_RANGES, "bytes".into()),
                ],
            )
                .into_response());
        };
        response = response.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        (StatusCode::PARTIAL_CONTENT, start, end)
    } else {
        (StatusCode::OK, 0, size - 1)
    };
    let length = end - start + 1;
    file.seek(SeekFrom::Start(start))
        .await
        .map_err(|_| ApiError::internal())?;
    response
        .status(status)
        .header(header::CONTENT_LENGTH, length)
        .body(Body::from_stream(ReaderStream::new(file.take(length))))
        .map_err(|_| ApiError::internal())
}

async fn waveform(
    State(app): State<App>,
    Path(path): Path<String>,
) -> Result<Json<Vec<u16>>, ApiError> {
    let id = saved_call(&app, &path).await?;
    app.recordings
        .waveform(id)
        .await
        .map(Json)
        .map_err(|_| unavailable())
}

async fn saved_call(app: &App, path: &str) -> Result<uuid::Uuid, ApiError> {
    let id = id(path)?;
    if !app
        .calls
        .details(id)
        .await
        .map_err(|_| ApiError::internal())?
        .is_some_and(|call| call.status == CallStatus::Saved)
    {
        return Err(unavailable());
    }
    Ok(id)
}

fn unavailable() -> ApiError {
    ApiError::missing("Recording unavailable.")
}

fn byte_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = header.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let count: u64 = end.parse().ok()?;
        return (count != 0).then(|| (size.saturating_sub(count), size - 1));
    }
    let start = start.parse().ok()?;
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Database,
        domain::{Account, Call, CallKind, utc_now},
    };
    use axum::routing::post;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn sends_wav_to_the_transcription_endpoint_and_saves_text() {
        const WAVE: &[u8] = b"RIFF synthetic audio";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "http://{}/api/v1/audio/transcriptions",
            listener.local_addr().unwrap()
        );
        let provider = Router::new().route(
            "/api/v1/audio/transcriptions",
            post(
                |headers: HeaderMap, Json(payload): Json<serde_json::Value>| async move {
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer fixture-key");
                    assert_eq!(payload["model"], "openai/whisper-1");
                    assert_eq!(payload["input_audio"]["format"], "wav");
                    assert_eq!(
                        STANDARD
                            .decode(payload["input_audio"]["data"].as_str().unwrap())
                            .unwrap(),
                        WAVE
                    );
                    assert!(payload.get("language").is_none());
                    Json(serde_json::json!({"text": "Fixture transcript", "usage": {"seconds": 1}}))
                },
            ),
        );
        let server = tokio::spawn(async move { axum::serve(listener, provider).await });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.sqlite");
        let mut database = Database::open(&path).unwrap();
        let account = Account::new("Fixture recorder".into(), "15550100101".into());
        database.insert_account(&account).unwrap();
        let mut call = Call::new(
            account.id,
            "fixture-call".into(),
            "15550100999".into(),
            CallKind::Direct,
            utc_now(),
        );
        call.status = CallStatus::Saved;
        assert!(database.insert_call(&call).unwrap());
        let id = call.id;
        database
            .save_call_transcript(id, "Previous transcript")
            .unwrap();
        let store = Store::new(database);
        let failure = generate_and_save(store.clone(), id, || {
            anyhow::bail!("fixture provider failure")
        })
        .await;
        assert!(matches!(failure, Err(error) if error.0 == StatusCode::BAD_GATEWAY));
        assert_eq!(
            store
                .run(move |db| db.call_transcript(id))
                .await
                .unwrap()
                .as_deref(),
            Some("Previous transcript")
        );
        let result = generate_and_save(store, id, move || {
            let agent = ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(5)))
                .build()
                .into();
            transcribe(&agent, &endpoint, "fixture-key", "openai/whisper-1", WAVE)
        })
        .await;
        server.abort();
        assert_eq!(
            result.map_err(|error| error.0).unwrap().text,
            "Fixture transcript"
        );
        assert_eq!(
            Database::open(&path)
                .unwrap()
                .call_transcript(id)
                .unwrap()
                .as_deref(),
            Some("Fixture transcript")
        );
    }
}
