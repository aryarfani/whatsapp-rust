use base64::{Engine as _, engine::general_purpose::STANDARD};
use call_recorder::auth::DashboardAuth;

pub fn auth() -> DashboardAuth {
    DashboardAuth::new("fixture:password").unwrap()
}

pub fn authorization() -> String {
    format!("Basic {}", STANDARD.encode(b"recorder:fixture:password"))
}
