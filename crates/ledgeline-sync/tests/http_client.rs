//! The HTTP client against a local server: retries, rate-limit headers,
//! pacing, errors and credentials. A fake clock makes every wait instant and
//! records it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use chrono::{DateTime, TimeDelta, Utc};
use futures::future::BoxFuture;
use ledgeline_sync::Error;
use ledgeline_sync::auth::{Credential, Profile, Secret};
use ledgeline_sync::config::Rate;
use ledgeline_sync::http::{Client, Clock, PreparedRequest, RetryPolicy, USER_AGENT};
use url::Url;

/// A fixed point in time both the fake clock and the server's reset
/// headers use.
const EPOCH: i64 = 1_800_000_000;

#[derive(Default)]
struct FakeClock {
    offset: Mutex<Duration>,
    sleeps: Mutex<Vec<Duration>>,
}

impl FakeClock {
    fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.lock().expect("lock").clone()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        let offset = *self.offset.lock().expect("lock");
        DateTime::from_timestamp(EPOCH, 0).expect("epoch")
            + TimeDelta::from_std(offset).expect("delta")
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        *self.offset.lock().expect("lock") += duration;
        self.sleeps.lock().expect("lock").push(duration);
        Box::pin(async {})
    }
}

async fn serve(app: Router) -> Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    Url::parse(&format!("http://{addr}/")).expect("url")
}

fn client(clock: &Arc<FakeClock>) -> Client {
    Client::new(None)
        .expect("client")
        .with_clock(Arc::clone(clock) as Arc<dyn Clock>)
        .with_retry(RetryPolicy {
            max_attempts: 4,
            max_total_wait: Duration::from_secs(120),
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
        })
}

/// A route that answers with `fail` for the first `failures` calls, then
/// 200 `ok`.
fn flaky(
    failures: usize,
    fail: impl Fn() -> axum::response::Response + Clone + Send + Sync + 'static,
) -> (Router, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let app = Router::new().route(
        "/r",
        get(move || {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            let fail = fail.clone();
            async move {
                if n < failures {
                    fail()
                } else {
                    (StatusCode::OK, "{\"ok\":true}").into_response()
                }
            }
        }),
    );
    (app, calls)
}

fn get_req(base: &Url, path: &str) -> PreparedRequest {
    PreparedRequest::get(base.join(path).expect("join"))
}

#[tokio::test]
async fn retry_after_seconds_is_honoured() {
    let (app, calls) = flaky(1, || {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "3")],
            "slow down",
        )
            .into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let response = client(&clock).send(get_req(&base, "r")).await.expect("ok");
    assert_eq!(response.status, 200);
    assert_eq!(response.json().expect("json")["ok"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(3)]);
}

#[tokio::test]
async fn retry_after_http_date_is_honoured() {
    // EPOCH + 20s as an HTTP date.
    let at = DateTime::from_timestamp(EPOCH + 20, 0)
        .expect("date")
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let (app, _) = flaky(1, move || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [("retry-after", at.clone())],
            "",
        )
            .into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    client(&clock).send(get_req(&base, "r")).await.expect("ok");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(20)]);
}

#[tokio::test]
async fn gateway_errors_back_off_exponentially() {
    let (app, calls) = flaky(3, || StatusCode::BAD_GATEWAY.into_response());
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    client(&clock).send(get_req(&base, "r")).await.expect("ok");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(clock.sleeps(), [1, 2, 4].map(Duration::from_secs).to_vec());
}

#[tokio::test]
async fn github_quota_reset_on_403_and_secondary_limit() {
    let reset = (EPOCH + 10).to_string();
    let (app, _) = flaky(1, move || {
        (
            StatusCode::FORBIDDEN,
            [
                ("x-ratelimit-remaining", "0".to_string()),
                ("x-ratelimit-reset", reset.clone()),
            ],
            "API rate limit exceeded",
        )
            .into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    client(&clock).send(get_req(&base, "r")).await.expect("ok");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(11)]);

    let (app, _) = flaky(1, || {
        (
            StatusCode::FORBIDDEN,
            [("retry-after", "60")],
            "secondary rate limit",
        )
            .into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    client(&clock).send(get_req(&base, "r")).await.expect("ok");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(60)]);
}

#[tokio::test]
async fn plain_403_fails_at_once_with_status_and_body() {
    let (app, calls) = flaky(9, || {
        (StatusCode::FORBIDDEN, "Resource not accessible").into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let err = client(&clock)
        .send(get_req(&base, "r"))
        .await
        .expect_err("403");
    let msg = err.to_string();
    assert!(matches!(err, Error::LoginRefused(_)), "{msg}");
    assert!(
        msg.contains("403") && msg.contains("Resource not accessible"),
        "{msg}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(clock.sleeps().is_empty());
}

/// A rate limit that outlasts the retries is no reason to replace a login.
#[tokio::test]
async fn a_rate_limits_403_is_not_a_refused_login() {
    let (app, _) = flaky(99, || {
        (
            StatusCode::FORBIDDEN,
            [("retry-after", "3600")],
            "slow down",
        )
            .into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let err = client(&clock)
        .send(get_req(&base, "r"))
        .await
        .expect_err("limited");
    assert!(matches!(err, Error::Http(_)), "{err}");
}

#[tokio::test]
async fn gives_up_after_max_attempts() {
    let (app, calls) = flaky(99, || StatusCode::TOO_MANY_REQUESTS.into_response());
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let msg = client(&clock)
        .send(get_req(&base, "r"))
        .await
        .expect_err("gives up")
        .to_string();
    assert!(
        msg.contains("429") && msg.contains("gave up after 4 attempts"),
        "{msg}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(clock.sleeps().len(), 3);
}

#[tokio::test]
async fn a_wait_beyond_the_cap_fails_without_waiting() {
    let (app, calls) = flaky(99, || {
        (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "3600")], "").into_response()
    });
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let msg = client(&clock)
        .send(get_req(&base, "r"))
        .await
        .expect_err("too long")
        .to_string();
    assert!(msg.contains("3600s"), "{msg}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(clock.sleeps().is_empty());
}

#[tokio::test]
async fn connection_errors_are_retried_then_reported() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let clock = Arc::new(FakeClock::default());
    let url = Url::parse(&format!("http://{addr}/x")).expect("url");
    let msg = client(&clock)
        .send(PreparedRequest::get(url))
        .await
        .expect_err("refused")
        .to_string();
    assert!(msg.contains("could not connect"), "{msg}");
    assert_eq!(clock.sleeps(), [1, 2, 4].map(Duration::from_secs).to_vec());
}

#[tokio::test]
async fn long_error_bodies_are_truncated_and_never_show_credentials() {
    let body = "x".repeat(5000);
    let app = Router::new().route(
        "/r",
        get(move || async move { (StatusCode::NOT_FOUND, body) }),
    );
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let profile = Profile::new(
        base.host_str()
            .map(|h| format!("{h}:{}", base.port().unwrap_or(80)))
            .expect("host"),
        Credential::Bearer {
            token: Secret::new("tok-supersecret"),
        },
    );
    let err = client(&clock)
        .with_profile(profile)
        .send(get_req(&base, "r"))
        .await
        .expect_err("404");
    let msg = err.to_string();
    assert!(msg.contains("404"), "{msg}");
    assert!(msg.len() < 600, "{} chars", msg.len());
    assert!(!msg.contains("supersecret"));
    assert!(!format!("{err:?}").contains("supersecret"));
}

#[tokio::test]
async fn an_error_body_that_echoes_the_credential_is_redacted() {
    let app = Router::new().route(
        "/r",
        get(|headers: HeaderMap| async move {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let token = auth.strip_prefix("Bearer ").unwrap_or_default().to_string();
            (
                StatusCode::BAD_REQUEST,
                format!("bad request; you sent {auth} (token {token})"),
            )
        }),
    );
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let profile = Profile::new(
        bound(&base),
        Credential::Bearer {
            token: Secret::new("tok-echoed"),
        },
    );
    let err = client(&clock)
        .with_profile(profile)
        .send(get_req(&base, "r"))
        .await
        .expect_err("400");
    let msg = err.to_string();
    assert!(msg.contains("400") && msg.contains("bad request"), "{msg}");
    assert!(!msg.contains("tok-echoed"), "{msg}");
    assert!(
        msg.contains("you sent [redacted] (token [redacted])"),
        "{msg}"
    );
}

#[tokio::test]
async fn send_raw_returns_other_statuses() {
    let app = Router::new().route("/r", get(|| async { (StatusCode::NOT_FOUND, "nope") }));
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let response = client(&clock)
        .send_raw(get_req(&base, "r"))
        .await
        .expect("raw");
    assert_eq!(response.status, 404);
    assert_eq!(response.body, b"nope");
}

/// Echoes the request headers that matter as JSON.
fn echo() -> Router {
    Router::new().route(
        "/echo",
        any(|headers: HeaderMap| async move {
            let h = |n: &str| {
                headers
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string()
            };
            serde_json::json!({
                "ua": h("user-agent"),
                "authorization": h("authorization"),
                "x-api-key": h("x-api-key"),
                "content-type": h("content-type"),
            })
            .to_string()
        }),
    )
}

fn bound(base: &Url) -> String {
    format!(
        "{}:{}",
        base.host_str().expect("host"),
        base.port().expect("port")
    )
}

#[tokio::test]
async fn sends_the_user_agent_and_applies_each_credential_kind() {
    let base = serve(echo()).await;
    let clock = Arc::new(FakeClock::default());
    let plain = client(&clock)
        .send(get_req(&base, "echo"))
        .await
        .expect("ok")
        .json()
        .expect("json");
    assert_eq!(plain["ua"], USER_AGENT);
    assert!(USER_AGENT.starts_with("ledgeline-fetcher/"));
    assert_eq!(plain["authorization"], "");

    let kinds = [
        (
            Credential::Bearer {
                token: Secret::new("t1"),
            },
            "authorization",
            "Bearer t1",
        ),
        (
            Credential::Header {
                name: "X-Api-Key".into(),
                value: Secret::new("k1"),
            },
            "x-api-key",
            "k1",
        ),
        (
            Credential::Basic {
                username: "user".into(),
                password: Secret::new("pa55"),
            },
            "authorization",
            "Basic dXNlcjpwYTU1",
        ),
    ];
    for (credential, header, expected) in kinds {
        let got = client(&clock)
            .with_profile(Profile::new(bound(&base), credential))
            .send(get_req(&base, "echo"))
            .await
            .expect("ok")
            .json()
            .expect("json");
        assert_eq!(got[header], expected);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn command_profiles_run_once_without_a_shell() {
    let base = serve(echo()).await;
    let clock = Arc::new(FakeClock::default());
    let profile = Profile::new(
        bound(&base),
        Credential::Command {
            // `$HOME` would expand in a shell; argv passes it literally.
            argv: vec!["echo".into(), "  tok-$HOME  ".into()],
        },
    );
    let got = client(&clock)
        .with_profile(profile)
        .send(get_req(&base, "echo"))
        .await
        .expect("ok")
        .json()
        .expect("json");
    assert_eq!(got["authorization"], "Bearer tok-$HOME");

    let failing = Profile::new(
        bound(&base),
        Credential::Command {
            argv: vec!["false".into()],
        },
    );
    let err = client(&clock)
        .with_profile(failing)
        .send(get_req(&base, "echo"))
        .await
        .expect_err("fails");
    assert!(matches!(err, Error::Auth(_)), "{err}");
}

/// A route that accepts only `Bearer <accepted>` (401 otherwise), counting
/// calls; `accepted` changes as the test goes.
fn gated(accepted: Arc<Mutex<String>>) -> (Router, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let app = Router::new().route(
        "/r",
        get(move |headers: HeaderMap| {
            counter.fetch_add(1, Ordering::SeqCst);
            let want = format!("Bearer {}", accepted.lock().expect("lock"));
            let ok = headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&want);
            async move {
                if ok {
                    (StatusCode::OK, "{}").into_response()
                } else {
                    (StatusCode::UNAUTHORIZED, "bad credentials").into_response()
                }
            }
        }),
    );
    (app, calls)
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_token_is_rerun_once_on_a_401() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("token");
    std::fs::write(&file, "old-token\n").expect("write");
    let accepted = Arc::new(Mutex::new("old-token".to_string()));
    let (app, calls) = gated(Arc::clone(&accepted));
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    // `cat FILE`: the token is whatever the file holds when it runs.
    let profile = Profile::new(
        bound(&base),
        Credential::Command {
            argv: vec!["cat".into(), file.display().to_string()],
        },
    );
    let c = client(&clock).with_profile(profile);
    assert_eq!(c.send(get_req(&base, "r")).await.expect("ok").status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The token is rotated: the kept one gets a 401, the command runs again
    // and the request is retried once with its new output.
    std::fs::write(&file, "new-token\n").expect("write");
    *accepted.lock().expect("lock") = "new-token".to_string();
    assert_eq!(c.send(get_req(&base, "r")).await.expect("ok").status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    // The new token is kept: one call.
    assert_eq!(c.send(get_req(&base, "r")).await.expect("ok").status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    // A second 401 is final.
    *accepted.lock().expect("lock") = "nothing-matches".to_string();
    let response = c.send_raw(get_req(&base, "r")).await.expect("response");
    assert_eq!(response.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), 6, "one retry, no more");
    let err = c.send(get_req(&base, "r")).await.expect_err("401");
    assert!(err.to_string().contains("401"), "{err}");
    assert!(!err.to_string().contains("new-token"), "{err}");
}

#[tokio::test]
async fn a_static_token_is_not_retried_on_a_401() {
    let accepted = Arc::new(Mutex::new("right".to_string()));
    let (app, calls) = gated(accepted);
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let profile = Profile::new(
        bound(&base),
        Credential::Bearer {
            token: Secret::new("wrong"),
        },
    );
    let response = client(&clock)
        .with_profile(profile)
        .send_raw(get_req(&base, "r"))
        .await
        .expect("response");
    assert_eq!(response.status, 401);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn credentials_are_refused_for_another_host() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let app = Router::new().route(
        "/echo",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { "" }
        }),
    );
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let profile = Profile::new(
        "api.example.test",
        Credential::Bearer {
            token: Secret::new("t"),
        },
    );
    let err = client(&clock)
        .with_profile(profile)
        .send(get_req(&base, "echo"))
        .await
        .expect_err("refused");
    assert!(matches!(err, Error::Auth(_)), "{err}");
    assert!(err.to_string().contains("api.example.test"));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "nothing was sent");

    // Same host, other port: also refused.
    let other_port = Profile::new(
        format!("{}:1", base.host_str().expect("host")),
        Credential::Bearer {
            token: Secret::new("t"),
        },
    );
    assert!(
        client(&clock)
            .with_profile(other_port)
            .send(get_req(&base, "echo"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn json_bodies_get_a_content_type() {
    let base = serve(echo()).await;
    let clock = Arc::new(FakeClock::default());
    let req = PreparedRequest::new(
        ledgeline_sync::http::Method::POST,
        base.join("echo").expect("join"),
    )
    .with_json_body(&serde_json::json!({"q": 1}));
    let got = client(&clock)
        .send(req)
        .await
        .expect("ok")
        .json()
        .expect("json");
    assert_eq!(got["content-type"], "application/json");
}

#[tokio::test]
async fn requests_are_paced_to_the_rate() {
    let base = serve(echo()).await;
    let clock = Arc::new(FakeClock::default());
    let paced = Client::new(Some(Rate {
        requests: 2,
        per_seconds: 1,
    }))
    .expect("client")
    .with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    for _ in 0..3 {
        paced.send(get_req(&base, "echo")).await.expect("ok");
    }
    assert_eq!(
        clock.sleeps(),
        vec![Duration::from_millis(500), Duration::from_millis(500)]
    );
}

#[tokio::test]
async fn a_spent_quota_holds_the_next_request_until_reset() {
    let reset = (EPOCH + 30).to_string();
    let app = Router::new().route(
        "/r",
        get(move || {
            let reset = reset.clone();
            async move {
                (
                    [
                        ("x-ratelimit-remaining", "0".to_string()),
                        ("x-ratelimit-reset", reset),
                    ],
                    "{}",
                )
            }
        }),
    );
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let c = client(&clock);
    c.send(get_req(&base, "r")).await.expect("first");
    assert!(clock.sleeps().is_empty());
    c.send(get_req(&base, "r")).await.expect("second");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(31)]);
}

#[tokio::test]
async fn not_modified_is_not_an_error() {
    let app = Router::new().route(
        "/r",
        get(|headers: HeaderMap| async move {
            if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some("\"v1\"") {
                StatusCode::NOT_MODIFIED.into_response()
            } else {
                ([("etag", "\"v1\"")], "{\"n\":1}").into_response()
            }
        }),
    );
    let base = serve(app).await;
    let clock = Arc::new(FakeClock::default());
    let c = client(&clock);
    let first = c.send(get_req(&base, "r")).await.expect("first");
    assert_eq!(first.header("etag"), Some("\"v1\""));
    let again = c
        .send(get_req(&base, "r").with_header("If-None-Match", "\"v1\""))
        .await
        .expect("304 is fine");
    assert!(again.is_not_modified());
}
