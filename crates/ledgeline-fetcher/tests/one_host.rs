//! A recipe that logs in may only contact its profile's host. Two fake
//! servers on 127.0.0.1, on different ports: `home` (the profile's host) and
//! `away`. Every refusal must happen before `away` sees a request.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::get;
use ledgeline_fetcher::auth::{MemoryStore, Profiles};
use ledgeline_fetcher::spec::LoadOptions;
use ledgeline_fetcher::{Fetcher, Output, Recipe, RunOptions};
use serde_json::json;

const TOKEN: &str = "one-host-token";

#[derive(Default)]
struct Server {
    addr: String,
    hits: AtomicUsize,
    authorized: AtomicUsize,
    /// Where page 1's `Link: rel="next"` points, if anywhere.
    next: std::sync::OnceLock<String>,
    /// The `link` field each record carries.
    link_base: std::sync::OnceLock<String>,
}

impl Server {
    fn count(&self, headers: &HeaderMap) {
        self.hits.fetch_add(1, Ordering::SeqCst);
        if headers.contains_key("authorization") {
            self.authorized.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn record(server: &Server, id: &str, date: &str) -> serde_json::Value {
    let base = server.link_base.get().cloned().unwrap_or_default();
    json!({"id": id, "date": date, "link": format!("{base}/detail/{id}")})
}

async fn page1(State(s): State<Arc<Server>>, headers: HeaderMap) -> impl IntoResponse {
    s.count(&headers);
    let body = json!({"items": [record(&s, "a", "2026-01-05")]}).to_string();
    let link = s
        .next
        .get()
        .map(|n| format!("<{n}>; rel=\"next\""))
        .unwrap_or_default();
    ([("link", link)], body)
}

async fn page2(State(s): State<Arc<Server>>, headers: HeaderMap) -> impl IntoResponse {
    s.count(&headers);
    json!({"items": [record(&s, "b", "2026-01-06")]}).to_string()
}

async fn detail(
    State(s): State<Arc<Server>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    s.count(&headers);
    json!({"n": id.len()}).to_string()
}

async fn spec(State(s): State<Arc<Server>>, headers: HeaderMap) -> impl IntoResponse {
    s.count(&headers);
    // The operations live on whatever server the test names in --server.
    json!({
        "openapi": "3.0.3",
        "info": {"title": "t", "version": "1"},
        "servers": [{"url": "https://unused.test"}],
        "paths": {"/list": {"get": {"operationId": "list", "responses": {"200": {"description": "ok"}}}}}
    })
    .to_string()
}

async fn serve() -> Arc<Server> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let server = Arc::new(Server {
        addr: listener.local_addr().expect("addr").to_string(),
        ..Server::default()
    });
    let app = Router::new()
        .route("/list", get(page1))
        .route("/list2", get(page2))
        .route("/detail/{id}", get(detail))
        .route("/spec.json", get(spec))
        .with_state(Arc::clone(&server));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    server
}

fn fetcher(home: &Server) -> Fetcher {
    let host = home.addr.clone();
    let profiles = Profiles::new(Arc::new(MemoryStore::new())).with_env(move |key| match key {
        "LEDGELINE_FETCHER_TOKEN_ACME" => Some(TOKEN.to_string()),
        "LEDGELINE_FETCHER_HOST_ACME" => Some(host.clone()),
        _ => None,
    });
    Fetcher::new(profiles)
}

fn recipe(list_url: &str, extra: &[String]) -> Recipe {
    let args: Vec<String> = [
        format!("--url={list_url}"),
        "--paginate=link-header".to_string(),
        "--records=items".to_string(),
        "--date=date".to_string(),
        "--id=id".to_string(),
        "--since=2026-01-01".to_string(),
        "--until=2026-01-31".to_string(),
        "--no-cache".to_string(),
        "--columns=date,id,n=detail.n".to_string(),
    ]
    .into_iter()
    .chain(extra.iter().cloned())
    .collect();
    Recipe::from_args(&args, &std::env::temp_dir()).expect("recipe")
}

async fn run(home: &Server, recipe: &Recipe) -> ledgeline_fetcher::Result<Output> {
    fetcher(home).run(recipe, &RunOptions::default()).await
}

fn auth() -> String {
    "--auth=acme".to_string()
}

fn refused(err: &ledgeline_fetcher::Error, away: &Server) {
    let msg = err.to_string();
    assert!(msg.contains("refused to contact"), "{msg}");
    assert!(msg.contains(&away.addr), "{msg}");
    assert!(msg.contains("`acme` profile"), "{msg}");
    assert_eq!(away.hits(), 0, "the other host was contacted");
}

#[tokio::test]
async fn a_same_host_run_passes() {
    let home = serve().await;
    home.next
        .set(format!("http://{}/list2", home.addr))
        .expect("once");
    let list = format!("http://{}/list", home.addr);
    let detail = format!("--detail-url=http://{}/detail/${{id}}", home.addr);
    let out = run(&home, &recipe(&list, &[auth(), detail]))
        .await
        .expect("run");
    assert_eq!(out.rows.len(), 2);
    // Two pages and two details, all with the login.
    assert_eq!(home.hits(), 4);
    assert_eq!(home.authorized.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_detail_call_to_another_port_is_refused_up_front() {
    let home = serve().await;
    let away = serve().await;
    let list = format!("http://{}/list", home.addr);
    let detail = format!("--detail-url=http://{}/detail/${{id}}", away.addr);
    let err = run(&home, &recipe(&list, &[auth(), detail]))
        .await
        .expect_err("refused");
    refused(&err, &away);
    assert!(err.to_string().contains("the detail call"), "{err}");
    // Known before any data arrived, so nothing was fetched at all.
    assert_eq!(home.hits(), 0);
}

#[tokio::test]
async fn a_detail_url_from_the_response_is_refused() {
    let home = serve().await;
    let away = serve().await;
    home.link_base
        .set(format!("http://{}", away.addr))
        .expect("once");
    let list = format!("http://{}/list", home.addr);
    let err = run(
        &home,
        &recipe(&list, &[auth(), "--detail-url=${link}".into()]),
    )
    .await
    .expect_err("refused");
    refused(&err, &away);
    assert_eq!(home.hits(), 1);
}

#[tokio::test]
async fn a_next_link_to_another_host_is_refused() {
    let home = serve().await;
    let away = serve().await;
    home.next
        .set(format!("http://{}/list2", away.addr))
        .expect("once");
    let list = format!("http://{}/list", home.addr);
    let err = run(&home, &recipe(&list, &[auth()]))
        .await
        .expect_err("refused");
    refused(&err, &away);
    assert!(err.to_string().contains("the next page"), "{err}");
}

#[tokio::test]
async fn a_list_call_to_another_host_is_refused_up_front() {
    let home = serve().await;
    let away = serve().await;
    let list = format!("http://{}/list", away.addr);
    let err = run(&home, &recipe(&list, &[auth()]))
        .await
        .expect_err("refused");
    refused(&err, &away);
}

#[tokio::test]
async fn without_a_login_any_host_is_fine() {
    let home = serve().await;
    let away = serve().await;
    home.next
        .set(format!("http://{}/list2", away.addr))
        .expect("once");
    let list = format!("http://{}/list", home.addr);
    let detail = format!("--detail-url=http://{}/detail/${{id}}", away.addr);
    let out = run(&home, &recipe(&list, &[detail])).await.expect("run");
    assert_eq!(out.rows.len(), 2);
    assert_eq!(home.authorized.load(Ordering::SeqCst), 0);
    assert_eq!(away.authorized.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_spec_may_come_from_elsewhere_without_credentials() {
    let home = serve().await;
    let away = serve().await;
    let specs = tempfile::tempdir().expect("tempdir");
    let args: Vec<String> = [
        format!("--spec=http://{}/spec.json", away.addr),
        format!("--server=http://{}", home.addr),
        "--op=list".to_string(),
        auth(),
        "--records=items".to_string(),
        "--date=date".to_string(),
        "--id=id".to_string(),
        "--since=2026-01-01".to_string(),
        "--until=2026-01-31".to_string(),
        "--columns=date,id".to_string(),
    ]
    .into();
    let recipe = Recipe::from_args(&args, &std::env::temp_dir()).expect("recipe");
    let out = fetcher(&home)
        .with_spec_options(LoadOptions {
            refresh: true,
            cache_dir: Some(specs.path().to_path_buf()),
        })
        .run(&recipe, &RunOptions::default())
        .await
        .expect("run");
    assert_eq!(out.rows.len(), 1);
    assert_eq!(away.hits(), 1);
    assert_eq!(away.authorized.load(Ordering::SeqCst), 0);
    assert_eq!(home.authorized.load(Ordering::SeqCst), 1);
}
