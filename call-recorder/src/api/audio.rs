use std::io::SeekFrom;

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use super::{ApiError, App, id};
use crate::domain::CallStatus;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/calls/{id}/audio", get(audio))
        .route("/calls/{id}/waveform", get(waveform))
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
