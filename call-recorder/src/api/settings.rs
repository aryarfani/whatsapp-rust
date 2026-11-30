use std::env;

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};

use super::{ApiError, App};
use crate::{
    auth::{DashboardAuth, valid_password},
    db::Store,
};

const DEFAULT_MODEL: &str = "openai/whisper-large-v3-turbo";

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/settings/transcription",
            get(get_transcription).put(save_transcription),
        )
        .route("/settings/password", put(change_password))
        .layer(DefaultBodyLimit::max(16_384))
}

pub(super) struct TranscriptionSettings {
    pub api_key: Option<String>,
    pub model: String,
}

pub(super) async fn transcription_settings(
    store: &Store,
) -> Result<TranscriptionSettings, ApiError> {
    let (api_key, model) = store
        .run(|db| db.transcription_settings())
        .await
        .map_err(|_| ApiError::internal())?;
    Ok(TranscriptionSettings {
        api_key: api_key.or_else(|| {
            env::var("OPENROUTER_API_KEY")
                .ok()
                .map(|key| key.trim().to_owned())
                .filter(|key| !key.is_empty())
        }),
        model: model.unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptionView {
    key_configured: bool,
    model: String,
}

async fn get_transcription(State(app): State<App>) -> Result<Json<TranscriptionView>, ApiError> {
    let settings = transcription_settings(&app.store).await?;
    Ok(Json(TranscriptionView {
        key_configured: settings.api_key.is_some(),
        model: settings.model,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptionUpdate {
    api_key: Option<String>,
    model: String,
}

async fn save_transcription(
    State(app): State<App>,
    payload: Result<Json<TranscriptionUpdate>, JsonRejection>,
) -> Result<Json<TranscriptionView>, ApiError> {
    let Json(update) =
        payload.map_err(|_| ApiError::invalid("Provide valid transcription settings."))?;
    let model = update.model.trim().to_owned();
    if model.len() > 200
        || !model.split_once('/').is_some_and(|(provider, name)| {
            !provider.is_empty()
                && !name.is_empty()
                && model.bytes().filter(|&byte| byte == b'/').count() == 1
                && model
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/".contains(&byte))
        })
    {
        return Err(ApiError::invalid(
            "Enter an OpenRouter model ID in provider/model format.",
        ));
    }
    let key = update
        .api_key
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty());
    if key
        .as_ref()
        .is_some_and(|key| key.len() > 512 || !key.bytes().all(|byte| byte.is_ascii_graphic()))
    {
        return Err(ApiError::invalid("Enter a valid OpenRouter API key."));
    }
    app.store
        .run(move |db| db.save_transcription_settings(key.as_deref(), &model))
        .await
        .map_err(|_| ApiError::internal())?;
    get_transcription(State(app)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasswordUpdate {
    current_password: String,
    new_password: String,
    confirm_password: String,
}

async fn change_password(
    State(app): State<App>,
    Extension(auth): Extension<DashboardAuth>,
    payload: Result<Json<PasswordUpdate>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(update) =
        payload.map_err(|_| ApiError::invalid("Provide the current and new passwords."))?;
    if update.new_password != update.confirm_password {
        return Err(ApiError::invalid("The new passwords do not match."));
    }
    if !valid_password(&update.new_password) || update.new_password.len() > 1024 {
        return Err(ApiError::invalid(
            "Enter a nonblank password without control characters (up to 1,024 bytes).",
        ));
    }
    if update.current_password == update.new_password {
        return Err(ApiError::invalid(
            "Choose a password different from the current one.",
        ));
    }
    if !auth
        .change_password(&app.store, &update.current_password, update.new_password)
        .await
        .map_err(|_| ApiError::internal())?
    {
        return Err(ApiError::invalid("The current password is incorrect."));
    }
    Ok(StatusCode::NO_CONTENT)
}
