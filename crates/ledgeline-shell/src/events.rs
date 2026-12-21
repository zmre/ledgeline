//! Live change events (`GET /api/events`, server-sent events), shared by the
//! apps that show files which change on disk: the invoicer and Reporter.
//! The SPA half is `packages/ui/src/events/live.ts`.
//!
//! - `ready` (`{}`), first: the stream is live. A reconnecting SPA reloads
//!   what it shows, since it may have missed changes meanwhile.
//! - `changed` (`{"paths": [...]}`): files changed on disk and the app has
//!   re-read them ([`Changed`]). `paths` is empty when this listener fell
//!   behind and missed some: "reload everything".
//! - `prefs` (`{}`): this computer's shared preferences file
//!   (`ui-prefs.toml`) changed on disk, so the SPA reads its preferences
//!   again ([`PrefsChanged`]). Only an app that watches that file sends it
//!   ([`response_with_prefs`]: the invoicer's desktop window); Reporter's
//!   stream never carries it.
//! - a comment every 15 s keeps it open.
//!
//! The route stays token-gated like the rest of `/api`, so the SPA reads it
//! with `fetch` (an `EventSource` can't send the header). The stream ends
//! when the sender is dropped (the app opened other books or another
//! folder), and the SPA reconnects.

use axum::http::header;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::{self, Stream, StreamExt as _};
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

/// This computer's shared preferences file changed on disk (another app,
/// such as Ledgeline Timer, saved it; or this one did): the `prefs` event.
/// It carries nothing, since the SPA reads the preferences afresh anyway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefsChanged;

/// A fresh channel for [`Changed`] (or [`PrefsChanged`]) events.
#[must_use]
pub fn channel<T: Clone>() -> broadcast::Sender<T> {
    broadcast::channel(BACKLOG).0
}

/// The `GET /api/events` response over `receiver`: `ready`, then one
/// `changed` per event, until the sender goes. Marked `no-store`.
///
/// The caller subscribes and then drops whatever owns the sender, so the
/// stream never keeps old books alive.
pub fn response(receiver: broadcast::Receiver<Changed>) -> Response {
    sse(changes(receiver))
}

/// [`response`], with a `prefs` event for each of `prefs` too. The two
/// senders belong together (the same open books own both), so the stream
/// ends when both have gone.
pub fn response_with_prefs(
    receiver: broadcast::Receiver<Changed>,
    prefs: broadcast::Receiver<PrefsChanged>,
) -> Response {
    sse(stream::select(changes(receiver), prefs_events(prefs)))
}

type Sent = Result<Event, std::convert::Infallible>;

/// `ready`, then `events`, as a `no-store` server-sent events response.
fn sse(events: impl Stream<Item = Sent> + Send + 'static) -> Response {
    let ready = stream::once(async {
        Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"))
    });
    let mut response = Sse::new(ready.chain(events))
        .keep_alive(KeepAlive::default())
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, no_store());
    response
}

/// One `changed` per event on `receiver`, until its sender goes.
fn changes(receiver: broadcast::Receiver<Changed>) -> impl Stream<Item = Sent> + Send {
    stream::unfold(receiver, |mut receiver| async move {
        let changed = match receiver.recv().await {
            Ok(changed) => changed,
            Err(RecvError::Lagged(_)) => Changed { paths: Vec::new() },
            Err(RecvError::Closed) => return None,
        };
        Some((
            Ok(Event::default().event("changed").data(data(&changed))),
            receiver,
        ))
    })
}

/// One `prefs` per event on `receiver` (several missed are one), until its
/// sender goes.
fn prefs_events(receiver: broadcast::Receiver<PrefsChanged>) -> impl Stream<Item = Sent> + Send {
    stream::unfold(receiver, |mut receiver| async move {
        match receiver.recv().await {
            Ok(PrefsChanged) | Err(RecvError::Lagged(_)) => {
                Some((Ok(Event::default().event("prefs").data("{}")), receiver))
            }
            Err(RecvError::Closed) => None,
        }
    })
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

    /// The whole body of `response` once every sender is gone.
    async fn body(response: Response) -> String {
        use http_body_util::BodyExt as _;

        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn the_stream_says_ready_then_each_change_then_ends() {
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
        let text = body(response).await;
        assert!(text.starts_with("event: ready\ndata: {}\n\n"), "{text}");
        assert!(
            text.contains("event: changed\ndata: {\"paths\":[\"x.journal\"]}\n\n"),
            "{text}"
        );
        assert!(!text.contains("event: prefs"), "{text}");
    }

    /// The invoicer's stream: a prefs change is its own event, beside the
    /// files' changes, and the stream ends once both senders have gone.
    #[tokio::test]
    async fn a_prefs_change_is_its_own_event() {
        let changes = channel();
        let prefs = channel();
        let response = response_with_prefs(changes.subscribe(), prefs.subscribe());
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&no_store())
        );
        prefs.send(PrefsChanged).unwrap();
        changes
            .send(Changed {
                paths: vec!["ledgeline.toml".to_string()],
            })
            .unwrap();
        drop(prefs);
        drop(changes);
        let text = body(response).await;
        assert!(text.starts_with("event: ready\ndata: {}\n\n"), "{text}");
        assert!(text.contains("event: prefs\ndata: {}\n\n"), "{text}");
        assert!(
            text.contains("event: changed\ndata: {\"paths\":[\"ledgeline.toml\"]}\n\n"),
            "{text}"
        );
    }

    /// A listener that fell behind on prefs changes is told once for the
    /// ones it missed, and the stream goes on.
    #[tokio::test]
    async fn missed_prefs_changes_are_one_event() {
        let changes = channel::<Changed>();
        let prefs = channel();
        let response = response_with_prefs(changes.subscribe(), prefs.subscribe());
        for _ in 0..BACKLOG + 5 {
            prefs.send(PrefsChanged).unwrap();
        }
        drop(prefs);
        drop(changes);
        let text = body(response).await;
        // The five missed are one event; the BACKLOG kept are one each.
        assert_eq!(text.matches("event: prefs").count(), BACKLOG + 1, "{text}");
    }
}
