use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, patch, post},
};
use serde::Deserialize;

use crate::{
    accounts::{AccountError, AccountPatch},
    domain::Account,
};

use super::{ApiError, App, id};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/accounts", get(accounts))
        .route("/accounts/{id}", patch(update))
        .route("/accounts/{id}/reconnect", post(reconnect))
        .route("/pairings", post(start))
        .route("/pairings/{id}", get(status).delete(cancel))
        .route("/pairings/{id}/qr", get(qr))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartPairing {
    label: String,
}

async fn accounts(State(app): State<App>) -> Result<Json<Vec<Account>>, ApiError> {
    Ok(Json(app.accounts.list().await?))
}

async fn start(
    State(app): State<App>,
    body: Result<Json<StartPairing>, JsonRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::invalid("Provide an account label."))?;
    Ok((
        StatusCode::CREATED,
        Json(app.accounts.start_pairing(body.label).await?),
    ))
}

async fn status(
    State(app): State<App>,
    Path(path): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(app.accounts.pairing(id(&path)?).await?),
    ))
}

async fn qr(State(app): State<App>, Path(path): Path<String>) -> impl IntoResponse {
    let image = match id(&path) {
        Ok(id) => app.accounts.qr(id).await.map_err(ApiError::from),
        Err(error) => Err(error),
    };
    let response = match image {
        Ok(image) => ([(header::CONTENT_TYPE, "image/svg+xml")], image).into_response(),
        Err(error) => error.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response)
}

async fn cancel(State(app): State<App>, Path(path): Path<String>) -> Result<StatusCode, ApiError> {
    app.accounts.cancel_pairing(id(&path)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update(
    State(app): State<App>,
    Path(path): Path<String>,
    body: Result<Json<AccountPatch>, JsonRejection>,
) -> Result<Json<Account>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::invalid("Provide valid account settings."))?;
    Ok(Json(app.accounts.patch(id(&path)?, body).await?))
}

async fn reconnect(
    State(app): State<App>,
    Path(path): Path<String>,
) -> Result<StatusCode, ApiError> {
    app.accounts.reconnect(id(&path)?).await?;
    Ok(StatusCode::ACCEPTED)
}

impl From<AccountError> for ApiError {
    fn from(error: AccountError) -> Self {
        let (status, code) = match error {
            AccountError::InvalidLabel => (StatusCode::BAD_REQUEST, "invalid_label"),
            AccountError::InvalidAllowlist => (StatusCode::BAD_REQUEST, "invalid_allowlist"),
            AccountError::PairingInProgress => (StatusCode::CONFLICT, "pairing_in_progress"),
            AccountError::PairingFinished => (StatusCode::CONFLICT, "pairing_finished"),
            AccountError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            AccountError::StartFailed => (StatusCode::SERVICE_UNAVAILABLE, "client_unavailable"),
            AccountError::Storage(_) => return Self::internal(),
        };
        Self::new(status, code, error.to_string())
    }
}
