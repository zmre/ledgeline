//! OAuth client credentials against a fake token endpoint and API on
//! 127.0.0.1: the token fetch, bearer calls, expiry, the 401 retry, both
//! client authentication styles, GET token requests (TriNet's), refused
//! token URLs, and errors that never show the secret. Profiles live in a `MemoryStore`, never the keychain.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use chrono::TimeDelta;
use common::FakeClock;
use ledgeline_sync::auth::{Credential, MemoryStore, Profile, Profiles, SecretStore};
use ledgeline_sync::config::ProfileName;
use ledgeline_sync::http::{Client, PreparedRequest, RetryPolicy};
use ledgeline_sync::oauth::{ClientAuth, ClientCredentials, TokenMethod};
use ledgeline_sync::{Fetcher, Recipe, RunOptions};
use serde_json::json;
use url::Url;

const CLIENT_ID: &str = "client 1";
const SECRET: &str = "s3cr3t/x";
/// base64 of the form-encoded `client+1:s3cr3t%2Fx` (RFC 6749 §2.3.1).
const BASIC: &str = "Basic Y2xpZW50KzE6czNjcjN0JTJGeA==";

#[derive(Default)]
struct Server {
    addr: String,
    /// Tokens handed out; token N is `tok-N`.
    fetches: AtomicUsize,
    /// `expires_in` to answer with; negative leaves it out.
    expires_in: AtomicI64,
    /// Each token request's `Authorization` header and form body.
    token_requests: Mutex<Vec<(Option<String>, String)>>,
    /// Answer token requests with this status and body instead.
    token_error: Mutex<Option<(StatusCode, String)>>,
    /// Every API request's `Authorization` header.
    api_auth: Mutex<Vec<String>>,
    /// Tokens the API refuses with 401.
    revoked: Mutex<HashSet<String>>,
    /// Refuse every API call with 401.
    always_401: AtomicBool,
    /// Each GET token request's method-free view: `Authorization` and query.
    get_token_requests: Mutex<Vec<(Option<String>, String)>>,
    /// Each API request's `grant_type` header.
    api_grant: Mutex<Vec<Option<String>>>,
}

impl Server {
    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }

    fn api_auth(&self) -> Vec<String> {
        self.api_auth.lock().expect("lock").clone()
    }

    fn token_requests(&self) -> Vec<(Option<String>, String)> {
        self.token_requests.lock().expect("lock").clone()
    }
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

async fn token(
    State(s): State<Arc<Server>>,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    s.token_requests
        .lock()
        .expect("lock")
        .push((header(&headers, "authorization"), body));
    if let Some((status, body)) = s.token_error.lock().expect("lock").clone() {
        return (status, body);
    }
    let n = s.fetches.fetch_add(1, Ordering::SeqCst) + 1;
    let expires_in = s.expires_in.load(Ordering::SeqCst);
    let body = if expires_in < 0 {
        json!({"access_token": format!("tok-{n}"), "token_type": "Bearer"})
    } else {
        json!({"access_token": format!("tok-{n}"), "token_type": "Bearer", "expires_in": expires_in})
    };
    (StatusCode::OK, body.to_string())
}

/// TriNet's token call: a GET, answered Apigee-style, with `BearerToken`
/// and `expires_in` as a string.
async fn get_token(
    State(s): State<Arc<Server>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> String {
    s.get_token_requests
        .lock()
        .expect("lock")
        .push((header(&headers, "authorization"), query.unwrap_or_default()));
    let n = s.fetches.fetch_add(1, Ordering::SeqCst) + 1;
    json!({
        "access_token": format!("tok-{n}"),
        "token_type": "BearerToken",
        "expires_in": s.expires_in.load(Ordering::SeqCst).to_string()
    })
    .to_string()
}

/// Any API route: 401 unless a live bearer token came with it.
async fn api(State(s): State<Arc<Server>>, headers: HeaderMap) -> (StatusCode, String) {
    s.api_grant
        .lock()
        .expect("lock")
        .push(header(&headers, "grant_type"));
    let auth = header(&headers, "authorization").unwrap_or_default();
    s.api_auth.lock().expect("lock").push(auth.clone());
    let token = auth.strip_prefix("Bearer ").unwrap_or_default();
    let refused = s.always_401.load(Ordering::SeqCst)
        || token.is_empty()
        || s.revoked.lock().expect("lock").contains(token);
    if refused {
        (StatusCode::UNAUTHORIZED, "{}".to_string())
    } else {
        (StatusCode::OK, json!({"ok": true}).to_string())
    }
}

async fn list(State(s): State<Arc<Server>>, headers: HeaderMap) -> (StatusCode, String) {
    let (status, _) = api(State(Arc::clone(&s)), headers).await;
    let body = json!({"items": [
        {"id": "a", "date": "2026-01-05"},
        {"id": "b", "date": "2026-01-06"}
    ]});
    (status, body.to_string())
}

async fn serve() -> Arc<Server> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let server = Arc::new(Server {
        addr: listener.local_addr().expect("addr").to_string(),
        expires_in: AtomicI64::new(3600),
        ..Server::default()
    });
    let app = Router::new()
        .route("/oauth/token", post(token))
        .route("/oauth/accesstoken", get(get_token))
        .route("/api", get(api))
        .route("/list", get(list))
        .route("/detail/{id}", get(api))
        .with_state(Arc::clone(&server));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    server
}

fn creds(token_server: &Server, client_auth: ClientAuth) -> ClientCredentials {
    ClientCredentials {
        client_id: CLIENT_ID.into(),
        client_secret: ledgeline_sync::auth::Secret::new(SECRET),
        token_url: format!("http://{}/oauth/token", token_server.addr),
        scope: Some("read write".into()),
        client_auth,
        token_method: TokenMethod::Post,
        token_host: None,
    }
}

fn profile(api: &Server, creds: ClientCredentials) -> Profile {
    Profile::new(api.addr.clone(), Credential::ClientCredentials(creds))
}

fn client(clock: &Arc<FakeClock>, profile: Profile) -> Client {
    Client::new(None)
        .expect("client")
        .with_clock(Arc::clone(clock) as Arc<dyn ledgeline_sync::http::Clock>)
        .with_retry(RetryPolicy {
            max_attempts: 2,
            ..RetryPolicy::default()
        })
        .with_profile(profile)
}

fn clock() -> Arc<FakeClock> {
    FakeClock::at("2026-01-10T12:00:00Z")
}

fn get_api(server: &Server) -> PreparedRequest {
    PreparedRequest::get(Url::parse(&format!("http://{}/api", server.addr)).expect("url"))
}

// -------------------------------------------------------------------- tests

#[tokio::test]
async fn a_token_is_fetched_with_basic_auth_then_sent_as_bearer() {
    let s = serve().await;
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
    c.send(get_api(&s)).await.expect("first");
    c.send(get_api(&s)).await.expect("second");
    assert_eq!(s.fetches(), 1, "the token is reused within its life");
    assert_eq!(s.api_auth(), ["Bearer tok-1", "Bearer tok-1"]);
    let requests = s.token_requests();
    assert_eq!(requests.len(), 1);
    let (auth, body) = &requests[0];
    assert_eq!(auth.as_deref(), Some(BASIC));
    assert_eq!(body, "grant_type=client_credentials&scope=read+write");
}

#[tokio::test]
async fn body_style_puts_the_client_in_the_form() {
    let s = serve().await;
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Body)));
    c.send(get_api(&s)).await.expect("call");
    let requests = s.token_requests();
    let (auth, body) = &requests[0];
    assert_eq!(auth, &None, "no Basic header");
    assert_eq!(
        body,
        "grant_type=client_credentials&scope=read+write&client_id=client+1&client_secret=s3cr3t%2Fx"
    );
    assert_eq!(s.api_auth(), ["Bearer tok-1"]);
}

#[tokio::test]
async fn a_get_token_request_carries_the_grant_in_the_query() {
    let s = serve().await;
    let trinet = ClientCredentials {
        token_url: format!("http://{}/oauth/accesstoken", s.addr),
        token_method: TokenMethod::Get,
        scope: None,
        ..creds(&s, ClientAuth::Basic)
    };
    let clock = clock();
    let c = client(&clock, profile(&s, trinet));
    // TriNet wants this header on every API call, as the recipe sends it.
    let call = || get_api(&s).with_header("grant_type", "client_credentials");
    c.send(call()).await.expect("first");
    c.send(call()).await.expect("second");
    assert!(s.token_requests().is_empty(), "no POST");
    assert_eq!(
        s.get_token_requests.lock().expect("lock").clone(),
        [(
            Some(BASIC.to_string()),
            "grant_type=client_credentials".to_string()
        )]
    );
    assert_eq!(s.api_auth(), ["Bearer tok-1", "Bearer tok-1"]);
    assert_eq!(
        s.api_grant.lock().expect("lock").clone(),
        vec![Some("client_credentials".to_string()); 2]
    );
    // `expires_in: "3600"` counts as an hour: replaced a minute early.
    clock.advance(TimeDelta::seconds(3539));
    c.send(call()).await.expect("still fresh");
    clock.advance(TimeDelta::seconds(2));
    c.send(call()).await.expect("refreshed");
    assert_eq!(s.fetches(), 2);
    assert_eq!(s.api_auth()[3], "Bearer tok-2");
}

#[tokio::test]
async fn a_get_token_request_with_a_scope_and_body_auth() {
    let s = serve().await;
    let scoped = ClientCredentials {
        token_url: format!("http://{}/oauth/accesstoken", s.addr),
        token_method: TokenMethod::Get,
        ..creds(&s, ClientAuth::Basic)
    };
    let c = client(&clock(), profile(&s, scoped.clone()));
    c.send(get_api(&s)).await.expect("call");
    let requests = s.get_token_requests.lock().expect("lock").clone();
    assert_eq!(
        requests[0].1,
        "grant_type=client_credentials&scope=read+write"
    );
    assert!(!requests[0].1.contains("s3cr3t"));
    // The secret never goes in a URL: GET with body auth is refused before
    // any request.
    let body = ClientCredentials {
        client_auth: ClientAuth::Body,
        ..scoped
    };
    let p = profile(&s, body);
    let err = p.validate().expect_err("get + body");
    assert!(err.to_string().contains("Basic"), "{err}");
    client(&clock(), p)
        .send(get_api(&s))
        .await
        .expect_err("refused");
    assert_eq!(s.fetches(), 1);
}

#[tokio::test]
async fn token_types_and_expiry_strings_are_read_leniently() {
    let s = serve().await;
    for body in [
        json!({"access_token": "t", "token_type": "BearerToken", "expires_in": "3599"}),
        json!({"access_token": "t", "token_type": "bearertoken", "expires_in": " 60 "}),
        json!({"access_token": "t", "token_type": "BEARER", "expires_in": 3600}),
        json!({"access_token": "t", "expires_in": "not a number"}),
        json!({"access_token": "t"}),
    ] {
        *s.token_error.lock().expect("lock") = Some((StatusCode::OK, body.to_string()));
        let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
        if let Err(e) = c.send(get_api(&s)).await {
            panic!("{body}: {e}");
        }
    }
    assert_eq!(s.api_auth(), vec!["Bearer t"; 5]);
}

#[tokio::test]
async fn an_expiring_token_is_replaced_a_minute_early() {
    let s = serve().await;
    s.expires_in.store(120, Ordering::SeqCst);
    let clock = clock();
    let c = client(&clock, profile(&s, creds(&s, ClientAuth::Basic)));
    c.send(get_api(&s)).await.expect("first");
    clock.advance(TimeDelta::seconds(59));
    c.send(get_api(&s)).await.expect("still fresh");
    clock.advance(TimeDelta::seconds(2));
    c.send(get_api(&s)).await.expect("refreshed");
    assert_eq!(s.fetches(), 2);
    assert_eq!(
        s.api_auth(),
        ["Bearer tok-1", "Bearer tok-1", "Bearer tok-2"]
    );
}

#[tokio::test]
async fn a_token_without_expiry_lasts_until_a_401() {
    let s = serve().await;
    s.expires_in.store(-1, Ordering::SeqCst);
    let clock = clock();
    let c = client(&clock, profile(&s, creds(&s, ClientAuth::Basic)));
    c.send(get_api(&s)).await.expect("first");
    clock.advance(TimeDelta::days(30));
    c.send(get_api(&s)).await.expect("second");
    assert_eq!(s.fetches(), 1);
}

#[tokio::test]
async fn a_401_is_retried_once_with_a_new_token() {
    let s = serve().await;
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
    c.send(get_api(&s)).await.expect("first");
    s.revoked.lock().expect("lock").insert("tok-1".into());
    c.send(get_api(&s)).await.expect("retried");
    assert_eq!(s.fetches(), 2);
    assert_eq!(
        s.api_auth(),
        ["Bearer tok-1", "Bearer tok-1", "Bearer tok-2"]
    );
}

#[tokio::test]
async fn a_second_401_is_final() {
    let s = serve().await;
    s.always_401.store(true, Ordering::SeqCst);
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
    let response = c.send_raw(get_api(&s)).await.expect("raw");
    assert_eq!(response.status, 401);
    assert_eq!(s.fetches(), 2, "one fresh token, no more");
    assert_eq!(s.api_auth().len(), 2);
    let err = c.send(get_api(&s)).await.expect_err("401");
    assert!(err.to_string().contains("401"), "{err}");
}

#[tokio::test]
async fn a_refused_token_request_shows_only_error_fields() {
    let s = serve().await;
    *s.token_error.lock().expect("lock") = Some((
        StatusCode::UNAUTHORIZED,
        json!({
            "error": "invalid_client",
            "error_description": format!("client secret {SECRET} is wrong"),
            "request": format!("grant_type=client_credentials&client_secret={SECRET}")
        })
        .to_string(),
    ));
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Body)));
    let err = c.send(get_api(&s)).await.expect_err("refused");
    assert!(
        matches!(err, ledgeline_sync::Error::LoginRefused(_)),
        "{err}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("401") && msg.contains("invalid_client"),
        "{msg}"
    );
    assert!(msg.contains("client secret [redacted] is wrong"), "{msg}");
    assert!(
        !msg.contains(SECRET) && !msg.contains("grant_type"),
        "{msg}"
    );
    assert!(!format!("{err:?}").contains(SECRET));
    assert!(s.api_auth().is_empty(), "no API call without a token");
}

#[tokio::test]
async fn a_failing_token_endpoint_never_echoes_its_body() {
    let s = serve().await;
    *s.token_error.lock().expect("lock") = Some((
        StatusCode::SERVICE_UNAVAILABLE,
        format!("<html>you sent client_secret={SECRET}</html>"),
    ));
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Body)));
    let err = c.send(get_api(&s)).await.expect_err("down");
    let msg = err.to_string();
    assert!(msg.contains("503"), "{msg}");
    assert!(!msg.contains(SECRET) && !msg.contains("html"), "{msg}");
    // Not JSON and not retryable: the status alone.
    *s.token_error.lock().expect("lock") =
        Some((StatusCode::BAD_REQUEST, format!("bad request {SECRET}")));
    let err = c.send(get_api(&s)).await.expect_err("bad");
    let msg = err.to_string();
    assert!(msg.contains("400") && !msg.contains(SECRET), "{msg}");
}

#[tokio::test]
async fn an_unusable_token_response_is_refused() {
    let s = serve().await;
    for body in [
        json!({"token_type": "Bearer"}).to_string(),
        json!({"access_token": "t", "token_type": "mac"}).to_string(),
        "not json".to_string(),
    ] {
        *s.token_error.lock().expect("lock") = Some((StatusCode::OK, body.clone()));
        let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
        let err = c.send(get_api(&s)).await.expect_err("unusable");
        assert!(err.to_string().contains("token response"), "{body}: {err}");
    }
    assert!(s.api_auth().is_empty());
}

#[tokio::test]
async fn a_plain_http_token_url_off_loopback_is_refused() {
    let creds = ClientCredentials {
        token_url: "http://api.example.test/oauth/token".into(),
        ..creds(&Server::default(), ClientAuth::Basic)
    };
    let p = Profile::new("api.example.test", Credential::ClientCredentials(creds));
    let err = p.validate().expect_err("http");
    assert!(err.to_string().contains("https"), "{err}");
    // Nothing is stored...
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    assert!(profiles.add(&ProfileName("x".into()), &p).await.is_err());
    assert_eq!(store.raw("x"), None);
    // ...and a profile that got in some other way never sends the secret.
    let req = PreparedRequest::get(Url::parse("https://api.example.test/x").expect("url"));
    let err = client(&clock(), p).send(req).await.expect_err("refused");
    assert!(err.to_string().contains("https"), "{err}");
}

#[tokio::test]
async fn a_token_url_on_another_host_needs_naming() {
    let home = serve().await;
    let away = serve().await;
    let p = profile(&home, creds(&away, ClientAuth::Basic));
    let err = p.validate().expect_err("other host");
    assert!(err.to_string().contains("--token-host"), "{err}");
    let err = client(&clock(), p)
        .send(get_api(&home))
        .await
        .expect_err("refused");
    assert!(err.to_string().contains(&away.addr), "{err}");
    assert!(away.token_requests().is_empty(), "the secret never left");
    assert!(home.api_auth().is_empty());

    // Named when the profile was added, it is allowed.
    let named = ClientCredentials {
        token_host: Some(away.addr.clone()),
        ..creds(&away, ClientAuth::Basic)
    };
    let p = profile(&home, named);
    p.validate().expect("named host");
    client(&clock(), p)
        .send(get_api(&home))
        .await
        .expect("call");
    assert_eq!(away.fetches(), 1);
    assert_eq!(home.api_auth(), ["Bearer tok-1"]);
}

#[tokio::test]
async fn profiles_store_client_credentials_as_json() {
    let s = serve().await;
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    let p = profile(&s, creds(&s, ClientAuth::Basic));
    let name = ProfileName("ramp".into());
    profiles.add(&name, &p).await.expect("add");
    let raw: serde_json::Value =
        serde_json::from_str(&store.raw("ramp").expect("item")).expect("json");
    assert_eq!(
        raw,
        json!({
            "host": s.addr,
            "kind": "client_credentials",
            "client_id": CLIENT_ID,
            "client_secret": SECRET,
            "token_url": format!("http://{}/oauth/token", s.addr),
            "scope": "read write",
            "client_auth": "basic"
        })
    );
    assert_eq!(profiles.get(&name).await.expect("get"), Some(p.clone()));
    // Older fields stay optional.
    store
        .set(
            "min",
            &json!({"host": "h.test", "kind": "client_credentials", "client_id": "i",
                    "client_secret": "s", "token_url": "https://h.test/t"})
            .to_string(),
        )
        .expect("set");
    let min = profiles
        .get(&ProfileName("min".into()))
        .await
        .expect("get")
        .expect("some");
    assert!(matches!(
        min.credential,
        Credential::ClientCredentials(ClientCredentials {
            client_auth: ClientAuth::Basic,
            token_method: TokenMethod::Post,
            scope: None,
            token_host: None,
            ..
        })
    ));
    assert!(!format!("{p:?}").contains(SECRET));
}

#[tokio::test]
async fn debug_output_never_shows_the_token_or_secret() {
    let s = serve().await;
    let c = client(&clock(), profile(&s, creds(&s, ClientAuth::Basic)));
    c.send(get_api(&s)).await.expect("call");
    let shown = format!("{c:?}");
    assert!(
        !shown.contains(SECRET) && !shown.contains("tok-1"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_run_shares_one_token_between_list_and_detail_calls() {
    let s = serve().await;
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    profiles
        .add(
            &ProfileName("acme".into()),
            &profile(&s, creds(&s, ClientAuth::Basic)),
        )
        .await
        .expect("add");
    let args: Vec<String> = [
        format!("--url=http://{}/list", s.addr),
        format!("--detail-url=http://{}/detail/${{id}}", s.addr),
        // Its own pace, so detail calls go through a second client.
        "--detail-rate=100/s".to_string(),
        "--auth=acme".to_string(),
        "--records=items".to_string(),
        "--date=date".to_string(),
        "--id=id".to_string(),
        "--since=2026-01-01".to_string(),
        "--until=2026-01-31".to_string(),
        "--no-cache".to_string(),
        "--columns=date,id,ok=detail.ok".to_string(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &std::env::temp_dir()).expect("recipe");
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        Fetcher::new(profiles)
            .with_clock(clock())
            .run(&recipe, &RunOptions::default()),
    )
    .await
    .expect("in time")
    .expect("run");
    assert_eq!(out.rows.len(), 2);
    assert!(out.rows.iter().all(|r| r[2] == "true"), "{:?}", out.rows);
    assert_eq!(s.fetches(), 1);
    assert_eq!(s.api_auth(), ["Bearer tok-1"; 3]);
}

// ------------------------------------------------- tokens kept in the store

const TOKEN_ACCOUNT: &str = ".token.acme";

async fn stored_profiles(s: &Server) -> (Arc<MemoryStore>, Profiles) {
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    profiles
        .add(
            &ProfileName("acme".into()),
            &profile(s, creds(s, ClientAuth::Basic)),
        )
        .await
        .expect("add");
    (store, profiles)
}

/// One run of a list recipe logged in as `acme`.
async fn run_list(
    s: &Server,
    profiles: &Profiles,
    clock: &Arc<FakeClock>,
) -> ledgeline_sync::Output {
    let args: Vec<String> = [
        format!("--url=http://{}/list", s.addr),
        "--auth=acme".to_string(),
        "--records=items".to_string(),
        "--date=date".to_string(),
        "--id=id".to_string(),
        "--since=2026-01-01".to_string(),
        "--until=2026-01-31".to_string(),
        "--no-cache".to_string(),
        "--columns=date,id".to_string(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &std::env::temp_dir()).expect("recipe");
    tokio::time::timeout(
        Duration::from_secs(30),
        Fetcher::new(profiles.clone())
            .with_clock(Arc::clone(clock) as Arc<dyn ledgeline_sync::http::Clock>)
            .run(&recipe, &RunOptions::default()),
    )
    .await
    .expect("in time")
    .expect("run")
}

fn stored(store: &MemoryStore) -> Option<serde_json::Value> {
    store
        .raw(TOKEN_ACCOUNT)
        .map(|raw| serde_json::from_str(&raw).expect("json"))
}

#[tokio::test]
async fn a_stored_token_is_reused_across_runs_until_a_minute_before_expiry() {
    let s = serve().await;
    let (store, profiles) = stored_profiles(&s).await;
    let clock = clock();
    let first = run_list(&s, &profiles, &clock).await;
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    assert_eq!(s.fetches(), 1);
    let item = stored(&store).expect("kept");
    assert_eq!(item["access_token"], "tok-1");
    // 12:00 plus an hour, less the minute's margin.
    let use_until = item["use_until"].as_i64().expect("use_until");
    assert_eq!(
        chrono::DateTime::from_timestamp(use_until, 0)
            .expect("time")
            .to_rfc3339(),
        "2026-01-10T12:59:00+00:00"
    );
    assert!(item["profile"].as_str().is_some_and(|p| p.len() == 64));

    // A later run, a new Fetcher and Login: the stored token is used.
    clock.advance(TimeDelta::seconds(3539));
    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 1);
    assert_eq!(s.api_auth(), ["Bearer tok-1"; 2]);

    // Past 12:59: a new token, which replaces the stored one.
    clock.advance(TimeDelta::seconds(2));
    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 2);
    assert_eq!(stored(&store).expect("kept")["access_token"], "tok-2");
}

#[tokio::test]
async fn a_401_replaces_the_stored_token() {
    let s = serve().await;
    let (store, profiles) = stored_profiles(&s).await;
    let clock = clock();
    run_list(&s, &profiles, &clock).await;
    s.revoked.lock().expect("lock").insert("tok-1".into());
    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 2);
    assert_eq!(
        s.api_auth(),
        ["Bearer tok-1", "Bearer tok-1", "Bearer tok-2"]
    );
    assert_eq!(stored(&store).expect("kept")["access_token"], "tok-2");

    // Both refused: the run fails and the refused token isn't kept.
    s.always_401.store(true, Ordering::SeqCst);
    let args: Vec<String> = [
        format!("--url=http://{}/list", s.addr),
        "--auth=acme".to_string(),
        "--records=items".to_string(),
        "--since=2026-01-01".to_string(),
        "--columns=id".to_string(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &std::env::temp_dir()).expect("recipe");
    let err = Fetcher::new(profiles.clone())
        .with_clock(Arc::clone(&clock) as Arc<dyn ledgeline_sync::http::Clock>)
        .run(&recipe, &RunOptions::default())
        .await
        .expect_err("401");
    assert!(err.to_string().contains("401"), "{err}");
    assert!(!err.to_string().contains("tok-"), "{err}");
    assert_eq!(s.fetches(), 3);
    assert_eq!(stored(&store), None, "tok-3 was refused, so it's dropped");
}

#[tokio::test]
async fn a_token_without_expiry_is_kept_until_a_401() {
    let s = serve().await;
    s.expires_in.store(-1, Ordering::SeqCst);
    let (store, profiles) = stored_profiles(&s).await;
    let clock = clock();
    run_list(&s, &profiles, &clock).await;
    let item = stored(&store).expect("kept");
    assert_eq!(item.get("use_until"), None);
    clock.advance(TimeDelta::days(400));
    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 1);
}

#[tokio::test]
async fn replacing_or_removing_a_profile_deletes_its_token() {
    let s = serve().await;
    let (store, profiles) = stored_profiles(&s).await;
    let clock = clock();
    let name = ProfileName("acme".into());
    run_list(&s, &profiles, &clock).await;
    assert!(stored(&store).is_some());
    // The index lists profiles only.
    assert_eq!(
        profiles.list().await.expect("list"),
        std::slice::from_ref(&name)
    );

    profiles
        .add(&name, &profile(&s, creds(&s, ClientAuth::Body)))
        .await
        .expect("replace");
    assert_eq!(stored(&store), None);

    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 2);
    assert!(stored(&store).is_some());
    profiles.remove(&name).await.expect("remove");
    assert_eq!(stored(&store), None);
    assert_eq!(store.raw("acme"), None);
}

#[tokio::test]
async fn a_token_stored_for_other_credentials_is_ignored() {
    let s = serve().await;
    let (store, profiles) = stored_profiles(&s).await;
    // Same account, but bought with something else (or damaged).
    for planted in [
        json!({"access_token": "planted", "profile": "0".repeat(64)}).to_string(),
        "not json".to_string(),
    ] {
        store.set(TOKEN_ACCOUNT, &planted).expect("set");
        run_list(&s, &profiles, &clock()).await;
    }
    assert_eq!(s.fetches(), 2);
    assert!(s.api_auth().iter().all(|a| a != "Bearer planted"));
}

#[tokio::test]
async fn a_failing_token_store_is_a_warning_not_an_error() {
    struct ReadOnly(MemoryStore);
    impl SecretStore for ReadOnly {
        fn check(&self) -> Result<(), ledgeline_sync::auth::SecretError> {
            Ok(())
        }
        fn get(&self, a: &str) -> Result<Option<String>, ledgeline_sync::auth::SecretError> {
            self.0.get(a)
        }
        fn set(&self, a: &str, v: &str) -> Result<(), ledgeline_sync::auth::SecretError> {
            if a.starts_with(".token.") {
                Err(ledgeline_sync::auth::SecretError::Failed(
                    "the keychain refused: locked".into(),
                ))
            } else {
                self.0.set(a, v)
            }
        }
        fn delete(&self, a: &str) -> Result<(), ledgeline_sync::auth::SecretError> {
            self.0.delete(a)
        }
    }
    let s = serve().await;
    let profiles = Profiles::new(Arc::new(ReadOnly(MemoryStore::new())) as Arc<dyn SecretStore>)
        .with_env(|_| None);
    profiles
        .add(
            &ProfileName("acme".into()),
            &profile(&s, creds(&s, ClientAuth::Basic)),
        )
        .await
        .expect("add");
    let out = run_list(&s, &profiles, &clock()).await;
    assert_eq!(out.rows.len(), 2);
    assert_eq!(
        out.warnings,
        ["could not keep the access token in the keychain: auth: the keychain refused: locked"]
    );
    assert!(!out.warnings.concat().contains("tok-1"));
}

#[tokio::test]
async fn checking_a_login_fetches_and_keeps_a_token() {
    let s = serve().await;
    let (store, profiles) = stored_profiles(&s).await;
    let clock = clock();
    let fetcher = Fetcher::new(profiles.clone())
        .with_clock(Arc::clone(&clock) as Arc<dyn ledgeline_sync::http::Clock>);
    let check = fetcher
        .check_login(&ProfileName("acme".into()))
        .await
        .expect("check");
    assert_eq!(check, ledgeline_sync::auth::LoginCheck::TokenReady);
    assert_eq!(s.fetches(), 1);
    assert!(s.api_auth().is_empty(), "the API wasn't called");
    assert_eq!(stored(&store).expect("kept")["access_token"], "tok-1");
    // The run after it uses that token.
    run_list(&s, &profiles, &clock).await;
    assert_eq!(s.fetches(), 1);

    s.token_error.lock().expect("lock").replace((
        StatusCode::UNAUTHORIZED,
        json!({"error": "invalid_client"}).to_string(),
    ));
    store.delete(TOKEN_ACCOUNT).expect("delete");
    let err = Fetcher::new(profiles)
        .with_clock(clock as Arc<dyn ledgeline_sync::http::Clock>)
        .check_login(&ProfileName("acme".into()))
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("invalid_client"), "{err}");
    assert!(!err.to_string().contains(SECRET), "{err}");
}
