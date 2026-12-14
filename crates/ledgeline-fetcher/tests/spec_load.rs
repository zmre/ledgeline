//! URL specs: downloaded once, cached privately, refreshed on request.
//! Served from loopback, so no network is used.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use ledgeline_fetcher::spec::{self, LoadOptions};

const SPEC: &str = r#"{"openapi": "3.0.0", "servers": [{"url": "/v1"}],
  "paths": {"/x": {"get": {"operationId": "x", "responses": {}}}}}"#;

async fn serve() -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new()
        .route(
            "/api.json",
            get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                async { SPEC }
            }),
        )
        .route(
            "/broken.json",
            get(|| async { (StatusCode::OK, "<html>oops</html>") }),
        )
        .route("/gone.json", get(|| async { StatusCode::NOT_FOUND }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://127.0.0.1:{}", addr.port()), hits)
}

#[tokio::test]
async fn caches_url_specs_and_refreshes() {
    let (base, hits) = serve().await;
    let cache = tempfile::tempdir().unwrap();
    let dir = cache.path().join("specs");
    let options = LoadOptions {
        refresh: false,
        cache_dir: Some(dir.clone()),
    };
    let url = format!("{base}/api.json");

    let spec = spec::load(&url, cache.path(), &options).await.unwrap();
    // Relative servers resolve against the spec's URL.
    assert_eq!(spec.operation("x").unwrap().server, format!("{base}/v1"));
    let file = dir.join(spec::cache_file_name(&url));
    assert!(file.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(&dir), 0o700);
    }

    spec::load(&url, cache.path(), &options).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1, "second load uses the cache");

    let refresh = LoadOptions {
        refresh: true,
        ..options.clone()
    };
    spec::load(&url, cache.path(), &refresh).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    // No temporary files left behind.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[tokio::test]
async fn bad_downloads_are_not_cached() {
    let (base, _) = serve().await;
    let cache = tempfile::tempdir().unwrap();
    let options = LoadOptions {
        refresh: false,
        cache_dir: Some(cache.path().join("specs")),
    };
    let broken = spec::load(&format!("{base}/broken.json"), cache.path(), &options).await;
    assert!(broken.unwrap_err().to_string().contains("isn't JSON"));
    let gone = spec::load(&format!("{base}/gone.json"), cache.path(), &options).await;
    assert!(gone.unwrap_err().to_string().contains("404"));
    assert!(!cache.path().join("specs").exists());
}

#[tokio::test]
async fn plain_http_only_for_loopback() {
    let err = spec::load(
        "http://example.com/api.json",
        std::path::Path::new("."),
        &LoadOptions::default(),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("https"), "{err}");
}
