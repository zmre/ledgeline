//! `POST /api/client-log`: the SPA's uncaught errors reach the server's log
//! only with the token, within the size cap.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::fixture_journal;
use ledgeline::{AccessToken, AppState, Security, router_with_security};
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:5099";
const TOKEN: &str = "client-log-token";

async fn post(body: String, token: Option<&str>) -> StatusCode {
    let security = Security::local(AccessToken::parse(TOKEN).expect("token"), 5099);
    let router = router_with_security(AppState::from_journal(&fixture_journal()), security);
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/client-log")
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = builder.body(Body::from(body)).expect("request builds");
    router
        .oneshot(request)
        .await
        .expect("router responds")
        .status()
}

fn report(message: &str) -> String {
    serde_json::json!({
        "source": "handleError",
        "message": message,
        "route": "/settings",
        "stack": "Error: boom\n    at render (app.js:1:2)",
        "futureField": true,
    })
    .to_string()
}

#[tokio::test]
async fn a_report_needs_the_token() {
    assert_eq!(post(report("boom"), None).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_report_with_the_token_is_logged() {
    assert_eq!(
        post(report("boom"), Some(TOKEN)).await,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn an_oversized_report_is_refused() {
    let huge = "x".repeat(ledgeline_shell::client_log::MAX_BODY_BYTES + 1);
    assert_eq!(
        post(report(&huge), Some(TOKEN)).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[tokio::test]
async fn a_report_without_a_message_is_a_client_error() {
    let status = post("{\"source\":\"error\"}".into(), Some(TOKEN)).await;
    assert!(status.is_client_error(), "{status}");
}
