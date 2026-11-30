use std::{
    env,
    sync::{Arc, RwLock},
};

use anyhow::{Context, Result, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

use crate::db::Store;

const PASSWORD_VAR: &str = "CALL_RECORDER_PASSWORD";
const USERNAME: &[u8] = b"recorder";
const CHALLENGE: &str = "Basic realm=\"Call Recorder\", charset=\"UTF-8\"";

#[derive(Clone)]
pub struct DashboardAuth(Arc<AuthState>);

struct AuthState {
    credential: RwLock<Credential>,
    rotation: watch::Sender<()>,
}

struct Credential {
    hash: Option<String>,
    verified_digest: Option<[u8; 32]>,
}

static PASSWORD_WORK: Semaphore = Semaphore::const_new(2);

impl DashboardAuth {
    pub async fn load(store: &Store) -> Result<Self> {
        if let Some(hash) = store.run(|db| db.dashboard_password_hash()).await? {
            PasswordHash::new(&hash)
                .map_err(|_| anyhow::anyhow!("Invalid saved dashboard password hash"))?;
            return Ok(Self::with_credential(Credential {
                hash: Some(hash),
                verified_digest: None,
            }));
        }
        let password = env::var(PASSWORD_VAR)
            .context("Set CALL_RECORDER_PASSWORD before starting Call Recorder")?;
        Self::new(&password)
    }

    pub fn new(password: &str) -> Result<Self> {
        ensure!(
            valid_password(password),
            "CALL_RECORDER_PASSWORD must be nonblank and contain no control characters"
        );
        Ok(Self::with_credential(Credential {
            hash: None,
            verified_digest: Some(digest(password.as_bytes())),
        }))
    }

    fn with_credential(credential: Credential) -> Self {
        Self(Arc::new(AuthState {
            credential: RwLock::new(credential),
            rotation: watch::channel(()).0,
        }))
    }

    async fn accepts(&self, password: Vec<u8>) -> bool {
        let candidate = digest(&password);
        let hash = {
            let Ok(credential) = self.0.credential.read() else {
                return false;
            };
            if credential.verified_digest.is_some() {
                return credential.matches(&candidate);
            }
            credential.hash.clone()
        };
        let (Some(hash), Ok(permit)) = (hash, PASSWORD_WORK.try_acquire()) else {
            return false;
        };
        let auth = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let Ok(parsed) = PasswordHash::new(&hash) else {
                return false;
            };
            if Argon2::default()
                .verify_password(&password, &parsed)
                .is_err()
            {
                return false;
            }
            let Ok(mut credential) = auth.0.credential.write() else {
                return false;
            };
            // A concurrent password change invalidates an in-flight check of the old hash.
            if credential.hash.as_deref() != Some(&hash) {
                return false;
            }
            credential.verified_digest = Some(candidate);
            true
        })
        .await
        .unwrap_or(false)
    }

    pub(crate) async fn change_password(
        &self,
        store: &Store,
        current: &str,
        new: String,
    ) -> Result<bool> {
        let current = digest(current.as_bytes());
        let next = digest(new.as_bytes());
        if !self
            .0
            .credential
            .read()
            .map_err(|_| anyhow::anyhow!("dashboard auth lock poisoned"))?
            .matches(&current)
        {
            return Ok(false);
        }
        let permit = PASSWORD_WORK.acquire().await?;
        let hash = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes())
                .map_err(|_| anyhow::anyhow!("Could not encode dashboard password salt"))?;
            Argon2::default()
                .hash_password(new.as_bytes(), &salt)
                .map(|hash| hash.to_string())
                .map_err(|_| anyhow::anyhow!("Could not hash dashboard password"))
        })
        .await??;
        let auth = self.clone();
        store
            .run(move |db| {
                let mut credential = auth
                    .0
                    .credential
                    .write()
                    .map_err(|_| anyhow::anyhow!("dashboard auth lock poisoned"))?;
                if !credential.matches(&current) {
                    return Ok(false);
                }
                db.save_dashboard_password_hash(&hash)?;
                *credential = Credential {
                    hash: Some(hash),
                    verified_digest: Some(next),
                };
                auth.0.rotation.send_replace(());
                Ok(true)
            })
            .await
    }
}

impl Credential {
    fn matches(&self, candidate: &[u8; 32]) -> bool {
        self.verified_digest
            .is_some_and(|value| bool::from(value.ct_eq(candidate)))
    }
}

pub(crate) fn valid_password(password: &str) -> bool {
    !password.trim().is_empty() && !password.bytes().any(|byte| byte.is_ascii_control())
}

fn digest(password: &[u8]) -> [u8; 32] {
    Sha256::digest(password).into()
}

fn basic_password(headers: &HeaderMap) -> Option<Vec<u8>> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let mut parts = value.split_ascii_whitespace();
    let (scheme, encoded) = parts.next().zip(parts.next())?;
    if !scheme.eq_ignore_ascii_case("Basic") || parts.next().is_some() {
        return None;
    }
    let credentials = STANDARD.decode(encoded).ok()?;
    let password = credentials.strip_prefix(USERNAME)?.strip_prefix(b":")?;
    Some(password.to_vec())
}

pub(crate) async fn require_auth(
    State(auth): State<DashboardAuth>,
    mut request: Request,
    next: Next,
) -> Response {
    let rotation = auth.0.rotation.subscribe();
    let accepted = if let Some(password) = basic_password(request.headers()) {
        auth.accepts(password).await
    } else {
        false
    };
    if !accepted || rotation.has_changed().unwrap_or(true) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, CHALLENGE)],
            "Sign in to Call Recorder.",
        )
            .into_response();
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    request.extensions_mut().insert(auth);
    request.extensions_mut().insert(rotation);
    next.run(request).await
}
