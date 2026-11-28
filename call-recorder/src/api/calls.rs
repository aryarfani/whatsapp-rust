use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, header},
    routing::get,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    diagnostics::Diagnostics,
    domain::{Call, CallKind, CallStatus},
    recording::SAMPLE_RATE,
};
use chrono::{DateTime, Utc};

use super::{ApiError, App, id};

const PAGE_SIZE: usize = 50;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/calls", get(history))
        .route("/calls/active", get(active))
        .route("/calls/{id}/diagnostics", get(diagnostics))
        .route("/calls/{id}/level", get(level))
        .route("/calls/{id}", get(details))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Filter {
    account_id: Option<Uuid>,
    cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    calls: Vec<Call>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u8,
    app_version: &'static str,
    call_id: Uuid,
    kind: CallKind,
    started_at: DateTime<Utc>,
    accepted_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    duration_ms: Option<u64>,
    recording_duration_ms: Option<u64>,
    sample_rate: u32,
    muted: Option<bool>,
    status: CallStatus,
    end_reason: Option<String>,
    diagnostics: Option<Diagnostics>,
}

#[derive(Deserialize)]
struct ReportOptions {
    download: Option<u8>,
}

async fn diagnostics(
    State(app): State<App>,
    Path(path): Path<String>,
    query: Result<Query<ReportOptions>, QueryRejection>,
) -> Result<(HeaderMap, Json<Report>), ApiError> {
    let Query(options) =
        query.map_err(|_| ApiError::invalid("Provide a valid download option."))?;
    let (call, diagnostics) = app
        .calls
        .diagnostics(id(&path)?)
        .await
        .map_err(|_| ApiError::internal())?
        .ok_or_else(|| ApiError::missing("Call not found."))?;
    let mut headers = HeaderMap::new();
    if options.download == Some(1) {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!(
                "attachment; filename=\"{}-diagnostics.json\"",
                call.id
            ))
            .map_err(|_| ApiError::internal())?,
        );
    }
    Ok((
        headers,
        Json(Report {
            schema_version: 1,
            app_version: env!("CARGO_PKG_VERSION"),
            call_id: call.id,
            kind: call.kind,
            started_at: call.started_at,
            accepted_at: call.accepted_at,
            ended_at: call.ended_at,
            duration_ms: call.duration_ms,
            recording_duration_ms: call.recording_duration_ms,
            sample_rate: SAMPLE_RATE,
            muted: call.muted,
            status: call.status,
            end_reason: call.end_reason,
            diagnostics,
        }),
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioLevel {
    peak_dbfs: Option<f64>,
}

async fn level(
    State(app): State<App>,
    Path(path): Path<String>,
) -> Result<Json<AudioLevel>, ApiError> {
    Ok(Json(AudioLevel {
        peak_dbfs: app.recordings.level(id(&path)?),
    }))
}

async fn active(
    State(app): State<App>,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<Vec<Call>>, ApiError> {
    let Query(filter) = query.map_err(|_| ApiError::invalid("Choose a valid account."))?;
    Ok(Json(
        app.calls
            .active(filter.account_id)
            .await
            .map_err(|_| ApiError::internal())?,
    ))
}

async fn history(
    State(app): State<App>,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<Page>, ApiError> {
    let Query(filter) =
        query.map_err(|_| ApiError::invalid("Provide a valid account and history cursor."))?;
    let cursor = filter.cursor.as_deref().map(parse_cursor).transpose()?;
    let mut calls = app
        .calls
        .history(filter.account_id, cursor, (PAGE_SIZE + 1) as i64)
        .await
        .map_err(|_| ApiError::internal())?;
    let next_cursor = if calls.len() > PAGE_SIZE {
        calls.truncate(PAGE_SIZE);
        calls
            .last()
            .map(|call| format!("{}:{}", call.started_at.timestamp_micros(), call.id))
    } else {
        None
    };
    Ok(Json(Page { calls, next_cursor }))
}

async fn details(State(app): State<App>, Path(path): Path<String>) -> Result<Json<Call>, ApiError> {
    let call = app
        .calls
        .details(id(&path)?)
        .await
        .map_err(|_| ApiError::internal())?
        .ok_or_else(|| ApiError::missing("Call not found."))?;
    Ok(Json(call))
}

fn parse_cursor(value: &str) -> Result<(i64, Uuid), ApiError> {
    let cursor = value
        .split_once(':')
        .and_then(|(time, id)| Some((time.parse().ok()?, Uuid::parse_str(id).ok()?)));
    cursor.ok_or_else(|| ApiError::invalid("Provide a valid history cursor."))
}
