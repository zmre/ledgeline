//! The detail cache on disk, and an ETag revalidation round trip through a
//! local server.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use chrono::{DateTime, TimeDelta, Utc};
use ledgeline_fetcher::cache::{Cache, CacheKey, Entry, Lookup};
use ledgeline_fetcher::config::{CacheSettings, ProfileName, Ttl};
use ledgeline_fetcher::http::{Client, PreparedRequest};
use serde_json::json;
use url::Url;

fn req(url: &str) -> PreparedRequest {
    PreparedRequest::get(Url::parse(url).expect("url"))
}

fn t0() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).expect("t0")
}

fn profile() -> ProfileName {
    ProfileName("github".into())
}

#[tokio::test]
async fn round_trips_and_lays_out_by_profile_and_host() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::at(dir.path().join("c"));
    let key = CacheKey::for_request(
        &req("https://api.example.test/commits/abc"),
        Some(&profile()),
    );
    assert_eq!(cache.get_at(&key, Ttl::Forever, t0()).await, Lookup::Miss);

    let entry = Entry::new(t0(), None, 200, json!({"sha": "abc"}));
    cache.put(&key, &entry).await.expect("put");
    assert_eq!(
        cache
            .get_at(&key, Ttl::Forever, t0() + TimeDelta::days(3650))
            .await,
        Lookup::Fresh(entry)
    );

    let path = dir.path().join("c").join(key.relative_path());
    assert!(path.starts_with(dir.path().join("c/github/api.example.test")));
    assert!(path.exists());
    // Only the entry: the temp file was renamed away.
    let names: Vec<_> = std::fs::read_dir(path.parent().expect("parent"))
        .expect("read_dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 1);

    let anon = CacheKey::for_request(&req("https://api.example.test/commits/abc"), None);
    assert_ne!(anon, key);
    assert!(anon.relative_path().starts_with("anonymous"));
}

#[tokio::test]
async fn ttl_expiry_revalidates_with_an_etag_or_misses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::at(dir.path());
    let with_tag = CacheKey::for_request(&req("https://h.test/a"), None);
    let without = CacheKey::for_request(&req("https://h.test/b"), None);
    let tagged = Entry::new(t0(), Some("\"v1\"".into()), 200, json!(1));
    cache.put(&with_tag, &tagged).await.expect("put");
    cache
        .put(&without, &Entry::new(t0(), None, 200, json!(2)))
        .await
        .expect("put");
    let day = Ttl::Seconds(86_400);
    let later = t0() + TimeDelta::hours(25);

    assert!(matches!(
        cache
            .get_at(&with_tag, day, t0() + TimeDelta::hours(1))
            .await,
        Lookup::Fresh(_)
    ));
    assert_eq!(
        cache.get_at(&with_tag, day, later).await,
        Lookup::Revalidate(tagged.clone())
    );
    assert_eq!(cache.get_at(&without, day, later).await, Lookup::Miss);

    // A 304 refreshes it.
    cache
        .put(&with_tag, &tagged.refreshed(later))
        .await
        .expect("put");
    assert!(matches!(
        cache.get_at(&with_tag, day, later).await,
        Lookup::Fresh(_)
    ));
}

#[tokio::test]
async fn corrupt_entries_are_misses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::at(dir.path());
    let key = CacheKey::for_request(&req("https://h.test/a"), None);
    cache
        .put(&key, &Entry::new(t0(), None, 200, json!(1)))
        .await
        .expect("put");
    std::fs::write(dir.path().join(key.relative_path()), b"{not json").expect("corrupt");
    assert_eq!(cache.get_at(&key, Ttl::Forever, t0()).await, Lookup::Miss);
    // And it can be overwritten.
    cache
        .put(&key, &Entry::new(t0(), None, 200, json!(2)))
        .await
        .expect("put");
    assert!(matches!(
        cache.get_at(&key, Ttl::Forever, t0()).await,
        Lookup::Fresh(_)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn folders_and_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("root");
    let cache = Cache::at(&root);
    let key = CacheKey::for_request(&req("https://h.test/a"), Some(&profile()));
    cache
        .put(&key, &Entry::new(t0(), None, 200, json!(1)))
        .await
        .expect("put");
    let mode =
        |p: &std::path::Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(&root), 0o700);
    assert_eq!(mode(&root.join("github")), 0o700);
    assert_eq!(mode(&root.join("github/h.test")), 0o700);
    assert_eq!(mode(&root.join(key.relative_path())), 0o600);
}

#[tokio::test]
async fn settings_choose_or_disable_the_folder() {
    assert_eq!(
        Cache::from_settings(&CacheSettings {
            dir: Some("/x/y".into()),
            disabled: true
        }),
        None
    );
    let chosen = Cache::from_settings(&CacheSettings {
        dir: Some("/x/y".into()),
        disabled: false,
    })
    .expect("cache");
    assert_eq!(chosen.root(), std::path::Path::new("/x/y"));
    if let Some(default) = Cache::from_settings(&CacheSettings::default()) {
        assert!(default.root().ends_with("ledgeline-fetcher"));
    }
}

#[tokio::test]
async fn removing_a_profile_removes_its_folder_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::at(dir.path());
    let gh = CacheKey::for_request(&req("https://h.test/a"), Some(&profile()));
    let other = CacheKey::for_request(&req("https://h.test/a"), Some(&ProfileName("work".into())));
    for key in [&gh, &other] {
        cache
            .put(key, &Entry::new(t0(), None, 200, json!(1)))
            .await
            .expect("put");
    }
    cache.remove_profile(&profile()).await.expect("remove");
    cache
        .remove_profile(&profile())
        .await
        .expect("again is fine");
    assert_eq!(cache.get_at(&gh, Ttl::Forever, t0()).await, Lookup::Miss);
    assert!(matches!(
        cache.get_at(&other, Ttl::Forever, t0()).await,
        Lookup::Fresh(_)
    ));
}

#[test]
fn keys_cover_method_and_body() {
    let get = req("https://h.test/s");
    let post = PreparedRequest::new(ledgeline_fetcher::http::Method::POST, get.url.clone());
    let a = CacheKey::for_request(&post.clone().with_json_body(&json!({"q": 1})), None);
    let b = CacheKey::for_request(&post.with_json_body(&json!({"q": 2})), None);
    assert_ne!(a, b);
    assert_ne!(CacheKey::for_request(&get, None), a);
}

/// The engine's flow: stale entry with an ETag → `If-None-Match` → 304 →
/// use and refresh the cached body.
#[tokio::test]
async fn etag_revalidation_round_trip() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let app = Router::new().route(
        "/bill/1",
        get(move |headers: HeaderMap| {
            counter.fetch_add(1, Ordering::SeqCst);
            async move {
                if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some("\"b1\"") {
                    StatusCode::NOT_MODIFIED.into_response()
                } else {
                    ([("etag", "\"b1\"")], json!({"id": 1}).to_string()).into_response()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });

    let dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::at(dir.path());
    let client = Client::new(None).expect("client");
    let request = req(&format!("http://{addr}/bill/1"));
    let key = CacheKey::for_request(&request, None);
    let ttl = Ttl::Seconds(60);

    let first = client.send(request.clone()).await.expect("first");
    let entry = Entry::new(
        t0(),
        first.header("etag").map(str::to_string),
        first.status,
        first.json().expect("json"),
    );
    cache.put(&key, &entry).await.expect("put");

    let later = t0() + TimeDelta::minutes(5);
    let Lookup::Revalidate(stale) = cache.get_at(&key, ttl, later).await else {
        panic!("expected a revalidation");
    };
    let etag = stale.etag.clone().expect("etag");
    let answer = client
        .send(request.with_header("If-None-Match", etag))
        .await
        .expect("304");
    assert!(answer.is_not_modified());
    cache
        .put(&key, &stale.clone().refreshed(later))
        .await
        .expect("refresh");
    let Lookup::Fresh(fresh) = cache.get_at(&key, ttl, later).await else {
        panic!("expected fresh");
    };
    assert_eq!(fresh.body, json!({"id": 1}));
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}
