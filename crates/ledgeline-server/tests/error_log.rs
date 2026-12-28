//! What a failed request leaves in the log.
//!
//! One test, in a binary of its own, on purpose. `tracing` decides once per
//! process whether anything listens to a log line, the first time any thread
//! reaches it, and while there is only one subscriber it asks the thread that
//! got there. `set_default` covers one thread, so beside a test that also
//! causes a `500` (`error_surface.rs` has several) that test could get there
//! first, find no subscriber, and turn the line off for this one too.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use tower::ServiceExt;

/// A shared buffer a test subscriber writes its lines into.
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(
            &self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
        .into_owned()
    }
}

/// Every `500` is logged at the default level with its method and path and the
/// first line of its message, but never the query string (which can carry
/// account names) — that, and the rest of the message, is `debug`.
#[tokio::test]
async fn a_500_is_logged_with_its_request_but_not_its_query() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let router = axum::Router::new()
        .route(
            "/fails",
            axum::routing::get(|| async {
                let message = "Internal error: first line\nsecret second line".to_string();
                let mut response =
                    (StatusCode::INTERNAL_SERVER_ERROR, message.clone()).into_response();
                response
                    .extensions_mut()
                    .insert(ledgeline_shell::logging::ErrorMessage(message));
                response
            }),
        )
        .layer(axum::middleware::from_fn(
            ledgeline_shell::security::log_server_errors,
        ));
    let request = Request::builder()
        .uri("/fails?account=Assets:Secret")
        .body(Body::empty())
        .expect("request builds");
    let response = router.oneshot(request).await.expect("router responds");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let log = captured.text();
    assert!(log.contains("GET /fails -> 500"), "{log}");
    assert!(log.contains("Internal error: first line"), "{log}");
    assert!(!log.contains("Assets:Secret"), "{log}");
    assert!(!log.contains("secret second line"), "{log}");
}
