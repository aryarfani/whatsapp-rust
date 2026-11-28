use std::env;

use anyhow::{Context, Result, ensure};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const PASSWORD_VAR: &str = "CALL_RECORDER_PASSWORD";
const USERNAME: &[u8] = b"recorder";
const CHALLENGE: &str = "Basic realm=\"Call Recorder\", charset=\"UTF-8\"";

#[derive(Clone)]
pub struct DashboardAuth {
    password_digest: [u8; 32],
}

impl DashboardAuth {
    pub fn from_env() -> Result<Self> {
        let password = env::var(PASSWORD_VAR)
            .context("Set CALL_RECORDER_PASSWORD before starting Call Recorder")?;
        Self::new(&password)
    }

    pub fn new(password: &str) -> Result<Self> {
        ensure!(
            !password.trim().is_empty() && !password.bytes().any(|byte| byte.is_ascii_control()),
            "CALL_RECORDER_PASSWORD must be nonblank and contain no control characters"
        );
        Ok(Self {
            password_digest: Sha256::digest(password.as_bytes()).into(),
        })
    }

    fn accepts(&self, headers: &HeaderMap) -> bool {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let Some(value) = values.next().and_then(|value| value.to_str().ok()) else {
            return false;
        };
        if values.next().is_some() {
            return false;
        }
        let mut parts = value.split_ascii_whitespace();
        let Some((scheme, encoded)) = parts.next().zip(parts.next()) else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("Basic") || parts.next().is_some() {
            return false;
        }
        let Ok(credentials) = STANDARD.decode(encoded) else {
            return false;
        };
        let Some(separator) = credentials.iter().position(|byte| *byte == b':') else {
            return false;
        };
        let (username, password) = credentials.split_at(separator);
        let digest: [u8; 32] = Sha256::digest(&password[1..]).into();
        username == USERNAME && bool::from(self.password_digest.ct_eq(&digest))
    }
}

pub(crate) async fn require_auth(
    State(auth): State<DashboardAuth>,
    mut request: Request,
    next: Next,
) -> Response {
    if !auth.accepts(request.headers()) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, CHALLENGE)],
            "Sign in to Call Recorder.",
        )
            .into_response();
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    next.run(request).await
}
