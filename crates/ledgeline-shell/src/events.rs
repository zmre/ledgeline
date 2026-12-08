//! Live change events (`GET /api/events`, server-sent events), shared by the
//! apps that show files which change on disk: the invoicer and Reporter
//! (plan 57 R3). The SPA half is `packages/ui/src/events/live.ts`.
//!
//! - `ready` (`{}`), first: the stream is live. A reconnecting SPA reloads
//!   what it shows, since it may have missed changes meanwhile.
//! - `changed` (`{"paths": [...]}`): files changed on disk and the app has
//!   re-read them ([`Changed`]). `paths` is empty when this listener fell
//!   behind and missed some: "reload everything".
//! - a comment every 15 s keeps it open.
//!
//! The route stays token-gated like the rest of `/api`, so the SPA reads it
//! with `fetch` (an `EventSource` can't send the header). The stream ends
//! when the sender is dropped (the app opened other books or another
//! folder), and the SPA reconnects.

use axum::http::header;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::{self, StreamExt as _};
use serde::Serialize;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::security::no_store;

/// How many events a slow listener may fall behind by before it is told only
/// that something changed.
pub const BACKLOG: usize = 64;

/// One settled change on disk, after the app re-read what it shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Changed {
    /// The files that changed, relative to the open folder (a file outside it
    /// by its name or its spelling from the folder): never a full local path.
    /// Empty when a listener fell behind and missed some.
    pub paths: Vec<String>,
}

/// A fresh channel for [`Changed`] events.
#[must_use]
pub fn channel() -> broadcast::Sender<Changed> {
    broadcast::channel(BACKLOG).0
}

/// The `GET /api/events` response over `receiver`: `ready`, then one
/// `changed` per event, until the sender goes. Marked `no-store`.
///
/// The caller subscribes and then drops whatever owns the sender, so the
/// stream never keeps old books alive.
pub fn response(receiver: broadcast::Receiver<Changed>) -> Response {
    let ready = stream::once(async {
        Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"))
    });
    let changes = stream::unfold(receiver, |mut receiver| async move {
        let changed = match receiver.recv().await {
            Ok(changed) => changed,
            Err(RecvError::Lagged(_)) => Changed { paths: Vec::new() },
            Err(RecvError::Closed) => return None,
        };
        Some((
            Ok(Event::default().event("changed").data(data(&changed))),
            receiver,
        ))
    });
    let mut response = Sse::new(ready.chain(changes))
        .keep_alive(KeepAlive::default())
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, no_store());
    response
}

/// A `changed` event's data.
fn data(changed: &Changed) -> String {
    serde_json::to_string(changed).unwrap_or_else(|_| "{\"paths\":[]}".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_is_paths_only() {
        let changed = Changed {
            paths: vec!["reports/a.md".to_string()],
        };
        assert_eq!(data(&changed), r#"{"paths":["reports/a.md"]}"#);
    }

    #[tokio::test]
    async fn the_stream_says_ready_then_each_change_then_ends() {
        use http_body_util::BodyExt as _;

        let sender = channel();
        let response = response(sender.subscribe());
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream"
        );
        sender
            .send(Changed {
                paths: vec!["x.journal".to_string()],
            })
            .unwrap();
        drop(sender);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.starts_with("event: ready\ndata: {}\n\n"), "{text}");
        assert!(
            text.contains("event: changed\ndata: {\"paths\":[\"x.journal\"]}\n\n"),
            "{text}"
        );
    }
}
