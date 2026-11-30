use anyhow::Result;
use call_recorder::{
    api::{self, App},
    auth::DashboardAuth,
    config::Config,
    db::{Database, Store},
};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::from_env()?;
    config.prepare()?;
    let _lock = config.lock_data()?;
    let frontend = config.frontend()?;
    let public_host = public_host()?;
    let store = Store::new(Database::open(&config.data_dir.join("metadata.sqlite"))?);
    let auth = DashboardAuth::load(&store).await?;
    let listener = TcpListener::bind(config.bind).await?;
    let address = listener.local_addr()?;
    let app = App::native(config, store);
    app.recordings.recover().await?;
    app.accounts.restore().await?;
    println!("Call Recorder is listening at http://{address}");
    axum::serve(
        listener,
        api::with_frontend(app.clone(), address.port(), public_host, frontend, auth),
    )
    .with_graceful_shutdown(async move {
        let _ = tokio::signal::ctrl_c().await;
        app.begin_shutdown();
    })
    .await?;
    Ok(())
}

/// Optional hostname a reverse proxy serves over HTTPS, e.g. `recorder.example.com`.
fn public_host() -> Result<Option<String>> {
    let Ok(host) = std::env::var("CALL_RECORDER_PUBLIC_HOST") else {
        return Ok(None);
    };
    anyhow::ensure!(
        !host.is_empty()
            && host.bytes().all(|byte| byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || b".-".contains(&byte)),
        "CALL_RECORDER_PUBLIC_HOST must be a lowercase hostname without scheme, port or path"
    );
    Ok(Some(host))
}
