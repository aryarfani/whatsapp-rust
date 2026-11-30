mod accounts;
mod audio;
mod calls;
mod events;
mod settings;

use std::{path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use tokio::sync::{broadcast, watch};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::{
    accounts::{Accounts, Change, SessionFactory},
    auth::{DashboardAuth, require_auth},
    calls::Calls,
    config::Config,
    db::Store,
    recording::Recordings,
    whatsapp::NativeSessions,
};

#[derive(Clone)]
pub struct App {
    pub accounts: Accounts,
    pub calls: Calls,
    pub recordings: Recordings,
    store: Store,
    changes: broadcast::Sender<Change>,
    shutdown: watch::Sender<bool>,
}

impl App {
    pub fn new(config: Config, store: Store, factory: Arc<dyn SessionFactory>) -> Self {
        Self::build(config, store, |_, _| factory)
    }

    pub fn native(config: Config, store: Store) -> Self {
        Self::build(config, store, |calls, recordings| {
            Arc::new(NativeSessions::new(calls, recordings))
        })
    }

    fn build(
        config: Config,
        store: Store,
        factory: impl FnOnce(Calls, Recordings) -> Arc<dyn SessionFactory>,
    ) -> Self {
        let (changes, _) = broadcast::channel::<Change>(128);
        let calls = Calls::new(store.clone(), changes.clone());
        let recordings = Recordings::new(config.recordings(), calls.clone());
        let factory = factory(calls.clone(), recordings.clone());
        Self {
            accounts: Accounts::new(config, store.clone(), factory, changes.clone()),
            store,
            calls,
            recordings,
            changes,
            shutdown: watch::channel(false).0,
        }
    }
    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
    }
}

pub fn router(app: App, port: u16, auth: DashboardAuth) -> Router {
    with_frontend(app, port, None, None, auth)
}

/// `public_host` is an extra hostname served over HTTPS by a reverse proxy.
pub fn with_frontend(
    app: App,
    port: u16,
    public_host: Option<String>,
    frontend: Option<PathBuf>,
    auth: DashboardAuth,
) -> Router {
    let api = Router::new()
        .route("/health", get(|| async { StatusCode::NO_CONTENT }))
        .merge(accounts::routes())
        .merge(calls::routes())
        .merge(audio::routes())
        .merge(events::routes())
        .merge(settings::routes())
        .method_not_allowed_fallback(|| async {
            ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "Method not allowed.",
            )
        })
        .fallback(|| async { ApiError::missing("Endpoint not found.") });

    let mut router = Router::new().nest("/api", api);
    if let Some(frontend) = frontend {
        let index = ServeFile::new(frontend.join("index.html"));
        router = router
            .route_service("/", index.clone())
            .route_service("/history", index.clone())
            .route_service("/settings", index)
            .nest_service("/assets", ServeDir::new(frontend.join("assets")));
    } else {
        router = router
            .route("/", get(frontend_unavailable))
            .route("/history", get(frontend_unavailable))
            .route("/settings", get(frontend_unavailable));
    }
    router
        .with_state(app)
        .layer(middleware::from_fn_with_state(auth, require_auth))
        .layer(middleware::from_fn_with_state(
            Arc::new(Origins { port, public_host }),
            check_origin,
        ))
        .layer(middleware::from_fn(no_store))
}

async fn frontend_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "frontend_unavailable",
        "Build the dashboard from the web directory with npm ci and npm run build.",
    )
}

async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

struct Origins {
    port: u16,
    public_host: Option<String>,
}

async fn check_origin(
    State(origins_allowed): State<Arc<Origins>>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = hosts.next().and_then(|value| value.to_str().ok());
    let (host, scheme) = match host {
        Some(host) if hosts.next().is_none() => match host_scheme(host, &origins_allowed) {
            Some(scheme) => (host, scheme),
            None => return ApiError::forbidden().into_response(),
        },
        _ => return ApiError::forbidden().into_response(),
    };
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let origin = origins.next();
    let same_origin = origin
        .is_some_and(|value| value.as_bytes() == format!("{scheme}://{host}").as_bytes())
        && origins.next().is_none();
    let path = request.uri().path();
    let private_api = path == "/api" || path.starts_with("/api/");
    if origin.is_some() && !same_origin
        || !request.method().is_safe() && !same_origin
        || private_api
            && headers
                .get("sec-fetch-site")
                .is_some_and(|site| site == "cross-site" || site == "same-site")
    {
        return ApiError::forbidden().into_response();
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        axum::http::HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, axum::http::HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; media-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
    ));
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("DENY"),
    );
    response
}

/// The scheme browsers use for an allowed Host, or `None` when the Host is rejected.
fn host_scheme(host: &str, origins: &Origins) -> Option<&'static str> {
    if origins
        .public_host
        .as_deref()
        .is_some_and(|public| host == public)
    {
        return Some("https");
    }
    let (name, requested_port) = host.split_once(':').unwrap_or((host, "80"));
    (matches!(name, "127.0.0.1" | "localhost") && requested_port.parse::<u16>() == Ok(origins.port))
        .then_some("http")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_host_is_exact_and_https_only() {
        let origins = Origins {
            port: 3030,
            public_host: Some("rec.example.test".into()),
        };
        assert_eq!(host_scheme("rec.example.test", &origins), Some("https"));
        assert_eq!(host_scheme("127.0.0.1:3030", &origins), Some("http"));
        for host in [
            "rec.example.test:3030",
            "evil.example.test",
            "127.0.0.1:3031",
        ] {
            assert_eq!(host_scheme(host, &origins), None, "{host}");
        }
        let local = Origins {
            port: 3030,
            public_host: None,
        };
        assert_eq!(host_scheme("rec.example.test", &local), None);
    }
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

pub struct ApiError(StatusCode, &'static str, String);

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self(status, code, message.into())
    }

    fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "origin_rejected",
            "Open the dashboard from its local address.",
        )
    }

    fn invalid(message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    fn missing(message: &'static str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "The local service could not complete the request.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(ErrorBody {
                code: self.1,
                message: self.2,
            }),
        )
            .into_response()
    }
}

fn id(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| ApiError::missing("The requested resource was not found."))
}
