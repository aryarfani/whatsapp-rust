use std::{convert::Infallible, time::Duration};

use axum::{
    Extension, Router,
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
    routing::get,
};
use tokio::sync::{broadcast::error::RecvError, watch};

use super::App;

pub fn routes() -> Router<App> {
    Router::new().route("/events", get(events))
}

async fn events(
    State(app): State<App>,
    Extension(mut rotation): Extension<watch::Receiver<()>>,
) -> impl axum::response::IntoResponse {
    let mut changes = app.changes.subscribe();
    let mut shutdown = app.shutdown.subscribe();
    let stream = async_stream::stream! {
        yield Ok::<_, Infallible>(Event::default().comment("connected").retry(Duration::from_millis(1000)));
        while !*shutdown.borrow_and_update() {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = rotation.changed() => break,
                change = changes.recv() => match change {
                    Ok(change) => {
                        if let Ok(event) = Event::default().event(change.event).json_data(change) {
                            yield Ok(event);
                        }
                    }
                    // A new stream open tells the browser to read fresh snapshots.
                    Err(RecvError::Lagged(_) | RecvError::Closed) => break,
                }
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
