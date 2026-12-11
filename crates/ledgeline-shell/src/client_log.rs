//! `POST /api/client-log`: the SPA's uncaught errors, written to the server's
//! stderr log.
//!
//! The desktop app's webview has no inspector in a release build, so an
//! exception in the UI used to vanish into a console nobody could open. The
//! SPA now posts each one here (its error hook, `window.onerror` and
//! `unhandledrejection`), and the server logs it at `error` level beside its
//! own errors: launching the app from a terminal shows what went wrong.
//!
//! Token-gated like every `/api` route (register it above
//! [`crate::security::protect`]). The body is capped at [`MAX_BODY_BYTES`] and
//! the route at [`MAX_PER_WINDOW`] reports per [`WINDOW`], so a render loop
//! that throws on every frame cannot flood the log.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::routing::{MethodRouter, post};
use serde::Deserialize;

/// The largest report accepted; a bigger one is a `413`. The SPA truncates
/// its stack to fit.
pub const MAX_BODY_BYTES: usize = 8 * 1024;

/// How many reports are logged per [`WINDOW`]; the rest are counted and the
/// count logged when the window rolls over.
pub const MAX_PER_WINDOW: u32 = 20;

/// The rate limit's window.
pub const WINDOW: Duration = Duration::from_secs(60);

/// One uncaught client error. Every field is optional except the message, and
/// unknown fields are ignored, so an SPA from another version still gets its
/// report through.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientError {
    /// Where it came from: `handleError`, `error`, `unhandledrejection`,
    /// `boundary`.
    #[serde(default)]
    pub source: Option<String>,
    /// The error's message.
    pub message: String,
    /// The route (path only) the user was on.
    #[serde(default)]
    pub route: Option<String>,
    /// The JavaScript stack, if there was one.
    #[serde(default)]
    pub stack: Option<String>,
    /// The SPA's version, when it knows it.
    #[serde(default)]
    pub version: Option<String>,
}

/// The fixed-window limiter behind the route: process-wide, because there is
/// one log.
struct Limiter {
    window_start: Instant,
    logged: u32,
    dropped: u32,
}

static LIMITER: Mutex<Option<Limiter>> = Mutex::new(None);

/// Whether a report arriving `now` may be logged. When a window closes with
/// reports dropped, says how many.
fn admit(now: Instant) -> bool {
    let mut guard = LIMITER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let limiter = guard.get_or_insert(Limiter {
        window_start: now,
        logged: 0,
        dropped: 0,
    });
    if now.duration_since(limiter.window_start) >= WINDOW {
        if limiter.dropped > 0 {
            tracing::warn!(
                target: "client",
                "{} more client errors were not logged (over {MAX_PER_WINDOW} a minute)",
                limiter.dropped
            );
        }
        *limiter = Limiter {
            window_start: now,
            logged: 0,
            dropped: 0,
        };
    }
    if limiter.logged < MAX_PER_WINDOW {
        limiter.logged += 1;
        true
    } else {
        limiter.dropped += 1;
        false
    }
}

/// Collapse a field to one line of at most `max` characters, so a report can
/// never forge extra log lines.
fn one_line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    flat.trim().to_string()
}

/// The handler: log the report and answer `204`, or `429` past the limit.
pub async fn handler(Json(report): Json<ClientError>) -> StatusCode {
    if !admit(Instant::now()) {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    let source = one_line(report.source.as_deref().unwrap_or("client"), 40);
    let route = one_line(report.route.as_deref().unwrap_or("?"), 200);
    let version = one_line(report.version.as_deref().unwrap_or("?"), 40);
    let message = one_line(&report.message, 1000);
    let stack = report
        .stack
        .as_deref()
        .map(|stack| {
            stack
                .lines()
                .take(30)
                .map(|line| format!("\n    {}", one_line(line, 300)))
                .collect::<String>()
        })
        .unwrap_or_default();
    tracing::error!(
        target: "client",
        "UI error ({source}) on {route} [spa {version}]: {message}{stack}"
    );
    StatusCode::NO_CONTENT
}

/// The route, with its body cap. Register as
/// `.route("/api/client-log", client_log::route())`.
pub fn route<S>() -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    post(handler).route_layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_strips_newlines_and_caps() {
        assert_eq!(one_line("a\nb\r\nc", 80), "a b  c");
        assert_eq!(one_line("abcdef", 3), "abc");
    }

    #[test]
    fn the_limiter_admits_a_window_then_refuses_then_resets() {
        let start = Instant::now();
        // The limiter is process-wide: start from a known state.
        *LIMITER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        for _ in 0..MAX_PER_WINDOW {
            assert!(admit(start));
        }
        assert!(!admit(start + Duration::from_secs(1)));
        assert!(admit(start + WINDOW + Duration::from_secs(1)));
    }
}
