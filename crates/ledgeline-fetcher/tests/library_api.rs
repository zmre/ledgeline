//! The library as a host app (Ledgeline) uses it: recipes from a file or an
//! editor buffer, the date range without fetching, progress events,
//! cancellation by dropping the run, `Send` futures, and profile management
//! with secrets passed as values. Profiles live in a `MemoryStore`.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path as UrlPath, RawQuery, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use chrono::NaiveDate;
use common::FakeClock;
use ledgeline_fetcher::auth::{
    Credential, CredentialKind, LoginCheck, MemoryStore, Profile, ProfileStatus, Profiles, Secret,
    SecretStore,
};
use ledgeline_fetcher::config::{ProfileName, Since};
use ledgeline_fetcher::http::{Clock, RetryPolicy};
use ledgeline_fetcher::{Fetcher, Progress, Recipe, RunOptions, WaitReason, since};
use serde_json::json;

#[derive(Default)]
struct Fake {
    addr: String,
    /// The list answers 503 this many times first.
    list_failures: AtomicUsize,
    detail_calls: AtomicUsize,
}

async fn list(State(f): State<Arc<Fake>>, RawQuery(q): RawQuery) -> axum::response::Response {
    if f.list_failures
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .is_ok()
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "later").into_response();
    }
    let body = if q.unwrap_or_default().contains("after=b") {
        json!({"items": [{"id": "c", "date": "2026-01-07"}], "next": null})
    } else {
        json!({"items": [{"id": "a", "date": "2026-01-05"}, {"id": "b", "date": "2026-01-06"}], "next": "b"})
    };
    body.to_string().into_response()
}

async fn detail(State(f): State<Arc<Fake>>, UrlPath(id): UrlPath<String>) -> String {
    f.detail_calls.fetch_add(1, Ordering::SeqCst);
    if id == "hang" {
        futures::future::pending::<()>().await;
    }
    json!({"note": format!("detail of {id}")}).to_string()
}

async fn hang_list() -> String {
    json!({"items": [
        {"id": "a", "date": "2026-01-05"},
        {"id": "hang", "date": "2026-01-06"},
        {"id": "c", "date": "2026-01-07"}
    ]})
    .to_string()
}

async fn serve() -> Arc<Fake> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let fake = Arc::new(Fake {
        addr: listener.local_addr().expect("addr").to_string(),
        ..Fake::default()
    });
    let app = Router::new()
        .route("/list", get(list))
        .route("/hang-list", get(hang_list))
        .route("/detail/{id}", get(detail))
        .with_state(Arc::clone(&fake));
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    fake
}

fn recipe_text(addr: &str, list: &str, cache: &Path) -> String {
    format!(
        "# A list with a detail call per record.\n\
         --url=http://{addr}/{list}\n\
         --paginate=cursor:next:after\n\
         --records=items\n\
         --date=date\n\
         --id=id\n\
         --detail-url=http://{addr}/detail/${{id}}\n\
         --cache-dir={}\n\
         --since=2026-01-01\n\
         --until=2026-01-31\n\
         --columns=date,id,note=detail.note\n",
        cache.display()
    )
}

fn profiles() -> (Arc<MemoryStore>, Profiles) {
    let store = Arc::new(MemoryStore::new());
    let profiles = Profiles::new(Arc::clone(&store) as Arc<dyn SecretStore>).with_env(|_| None);
    (store, profiles)
}

fn fetcher(profiles: Profiles) -> Fetcher {
    Fetcher::new(profiles)
        .with_clock(FakeClock::at("2026-02-01T12:00:00Z") as Arc<dyn Clock>)
        .with_retry(RetryPolicy {
            max_attempts: 3,
            ..RetryPolicy::default()
        })
}

fn assert_send<T: Send>(_: &T) {}

// -------------------------------------------------------------------- tests

#[test]
fn a_recipe_from_text_is_the_same_as_from_its_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("shared.largs"),
        "--header=Accept: application/json\n--rate=10/s\n",
    )
    .expect("write");
    let text = "@shared.largs\n--url=https://api.example.test/x\n--records=items\n--date=d\n\
                --columns=date,id\n";
    let file = dir.path().join("x.largs");
    std::fs::write(&file, text).expect("write");
    let extra = vec!["--since=2026-01-01".to_string()];
    let from_file = Recipe::from_file(&file, &extra).expect("file");
    let from_text = Recipe::from_text(text, dir.path(), &extra).expect("text");
    assert_eq!(from_file, from_text);
    assert_eq!(from_text.base_dir, dir.path());
    assert_eq!(
        from_text.since,
        Since::Date(NaiveDate::from_ymd_opt(2026, 1, 1).expect("date"))
    );
    assert_eq!(from_text.request.headers.len(), 1);
    // Recipe errors are plain recipe errors.
    let err = Recipe::from_text("--nope=1\n", dir.path(), &[]).expect_err("bad flag");
    assert!(err.to_string().contains("--nope"), "{err}");
}

#[test]
fn a_recipe_names_the_hosts_it_contacts_before_it_runs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = "--records=items\n--date=d\n--columns=date,id\n";
    let hosts = |text: &str| {
        Recipe::from_text(&format!("{text}{base}"), dir.path(), &[])
            .expect("recipe")
            .known_hosts()
    };

    let plain =
        hosts("--url=https://API.example.test/list\n--detail-url=http://127.0.0.1:8080/d/${id}\n");
    assert_eq!(plain.hosts, ["127.0.0.1:8080", "api.example.test"]);
    assert!(!plain.more);

    // A host built from a placeholder is only known when it runs.
    let built = hosts("--url=https://api.example.test/list\n--detail-url=${link}\n");
    assert_eq!(built.hosts, ["api.example.test"]);
    assert!(built.more);

    // A local spec gives the operation its server; `--server` replaces it.
    std::fs::write(
        dir.path().join("api.json"),
        json!({
            "openapi": "3.0.0",
            "servers": [{"url": "https://spec.example.test/v1"}],
            "paths": {"/list": {"get": {"operationId": "list"}}}
        })
        .to_string(),
    )
    .expect("write");
    let local = hosts("--spec=api.json\n--op=list\n");
    assert_eq!(local.hosts, ["spec.example.test"]);
    assert!(!local.more);
    let served = hosts("--spec=api.json\n--op=list\n--server=https://ghe.example.test\n");
    assert_eq!(served.hosts, ["ghe.example.test"]);

    // A downloaded spec: its host, and an operation server not known yet.
    let remote = hosts("--spec=https://specs.example.test/api.json\n--op=list\n");
    assert_eq!(remote.hosts, ["specs.example.test"]);
    assert!(remote.more);
}

#[test]
fn rules_files_follow_the_recipe_file() {
    let cwd = Path::new("/books");
    let args = vec!["@imports/x.largs".to_string(), "--since=latest".to_string()];
    assert_eq!(
        since::rules_file_for_args(&args, cwd),
        Some(cwd.join("imports/x.rules"))
    );
    assert_eq!(since::rules_file_for_args(&["--url=x".into()], cwd), None);
    assert_eq!(
        RunOptions::for_recipe_file(&cwd.join("imports/x.largs")).rules_file,
        Some(cwd.join("imports/x.rules"))
    );
}

#[tokio::test]
async fn the_date_range_comes_from_hledgers_progress_without_fetching() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("x.largs");
    // Nothing listens here: the range must not send anything.
    std::fs::write(
        &file,
        "--url=http://127.0.0.1:9/x\n--date=d\n--lookback=2d\n--tz=utc\n--columns=date\n",
    )
    .expect("write");
    std::fs::write(
        dir.path().join(".latest.x.rules"),
        "2026-01-10\n2026-01-10\n",
    )
    .expect("write");
    let recipe = Recipe::from_file(&file, &[]).expect("recipe");
    let (_, profiles) = profiles();
    let f = fetcher(profiles);
    let range = f
        .date_range(&recipe, &RunOptions::for_recipe_file(&file))
        .await
        .expect("range");
    assert_eq!(range.start, NaiveDate::from_ymd_opt(2026, 1, 8));
    assert_eq!(
        range.until,
        NaiveDate::from_ymd_opt(2026, 2, 1).expect("date")
    );
    assert!(range.warnings.is_empty(), "{:?}", range.warnings);
    // Without a rules file, `latest` means everything, with a warning.
    let everything = f
        .date_range(&recipe, &RunOptions::default())
        .await
        .expect("range");
    assert_eq!(everything.start, None);
    assert_eq!(everything.warnings.len(), 1);
}

#[tokio::test]
async fn a_run_reports_pages_details_waits_and_cache_hits() {
    let fake = serve().await;
    fake.list_failures.store(1, Ordering::SeqCst);
    let cache = tempfile::tempdir().expect("tempdir");
    let recipe = Recipe::from_text(
        &recipe_text(&fake.addr, "list", cache.path()),
        cache.path(),
        &[],
    )
    .expect("recipe");
    let (_, profiles) = profiles();
    let f = fetcher(profiles);
    let run = |seen: Arc<Mutex<Vec<Progress>>>| {
        let opts = RunOptions::default().with_progress(move |p| {
            seen.lock().expect("lock").push(p.clone());
        });
        let f = f.clone();
        let recipe = recipe.clone();
        async move { f.run(&recipe, &opts).await }
    };

    let first = Arc::new(Mutex::new(Vec::new()));
    let out = run(Arc::clone(&first)).await.expect("run");
    assert_eq!(out.rows.len(), 3);
    let first = first.lock().expect("lock").clone();
    assert!(
        matches!(
            first[0],
            Progress::Waiting {
                reason: WaitReason::Retry,
                ..
            }
        ),
        "{first:?}"
    );
    assert_eq!(
        first[1..],
        [
            Progress::Page {
                pages: 1,
                records: 2
            },
            Progress::Page {
                pages: 2,
                records: 3
            },
            Progress::Detail {
                done: 1,
                total: 3,
                cached: 0
            },
            Progress::Detail {
                done: 2,
                total: 3,
                cached: 0
            },
            Progress::Detail {
                done: 3,
                total: 3,
                cached: 0
            },
        ]
    );

    // Again: every detail from the cache.
    let second = Arc::new(Mutex::new(Vec::new()));
    run(Arc::clone(&second)).await.expect("run");
    let last = second.lock().expect("lock").last().cloned();
    assert_eq!(
        last,
        Some(Progress::Detail {
            done: 3,
            total: 3,
            cached: 3
        })
    );
    assert_eq!(fake.detail_calls.load(Ordering::SeqCst), 3);

    // The CSV goes to any writer.
    let mut written = Vec::new();
    out.write_csv(&mut written).expect("write");
    assert_eq!(written, out.to_csv().expect("csv"));
}

#[tokio::test]
async fn dropping_a_run_stops_it_and_leaves_only_whole_cache_entries() {
    let fake = serve().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let recipe = Recipe::from_text(
        &recipe_text(&fake.addr, "hang-list", cache.path()),
        cache.path(),
        &[],
    )
    .expect("recipe");
    let (_, profiles) = profiles();
    let f = fetcher(profiles);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let opts = RunOptions::default().with_progress(move |p| {
        let _ = tx.send(p.clone());
    });
    let future = {
        let f = f.clone();
        async move { f.run(&recipe, &opts).await }
    };
    assert_send(&future);
    // Spawned on the multi-thread runtime, as Ledgeline would.
    let task = tokio::spawn(future);
    // Wait until two details are in (`a` and `c`; `hang` never answers).
    let done = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match rx.recv().await {
                Some(Progress::Detail { done: 2, .. }) | None => break,
                _ => {}
            }
        }
    })
    .await;
    assert!(done.is_ok(), "details arrived");
    task.abort();
    let joined = task.await;
    assert!(joined.is_err_and(|e| e.is_cancelled()));
    // The cache holds whole entries only, and no temporary files.
    let files: Vec<_> = walk(cache.path());
    assert_eq!(files.len(), 2, "{files:?}");
    for file in files {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(!name.starts_with('.'), "{file:?}");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(
            serde_json::from_str::<serde_json::Value>(&text).is_ok(),
            "{file:?}"
        );
    }
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .flat_map(|e| {
                    let path = e.path();
                    if path.is_dir() {
                        walk(&path)
                    } else {
                        vec![path]
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn profiles_are_managed_with_secrets_as_values() {
    let (store, profiles) = profiles();
    let cache = tempfile::tempdir().expect("tempdir");
    let f = fetcher(profiles.clone()).with_cache_root(cache.path());
    let gh = ProfileName("gh".into());
    let stripe = ProfileName("stripe".into());
    profiles
        .add(
            &gh,
            &Profile::new("api.github.com", Credential::command("gh auth token")),
        )
        .await
        .expect("add");
    profiles
        .add(
            &stripe,
            &Profile::new(
                "API.stripe.com",
                Credential::Bearer {
                    token: Secret::new("rk_test_value"),
                },
            ),
        )
        .await
        .expect("add");
    store
        .set(".profiles", &json!(["gh", "stripe", "gone"]).to_string())
        .expect("set");
    let summaries = profiles.summaries().await.expect("summaries");
    let shown: Vec<(&str, &ProfileStatus)> = summaries
        .iter()
        .map(|s| (s.name.0.as_str(), &s.status))
        .collect();
    let stored = |kind, host: &str| ProfileStatus::Stored {
        kind,
        host: host.into(),
    };
    assert_eq!(
        shown,
        [
            ("gh", &stored(CredentialKind::Command, "api.github.com")),
            ("gone", &ProfileStatus::Missing),
            ("stripe", &stored(CredentialKind::Bearer, "api.stripe.com")),
        ]
    );
    assert!(!format!("{summaries:?}").contains("rk_test_value"));
    // A damaged item's error doesn't quote it.
    store.set("damaged", "{}").expect("set");
    let err = profiles
        .get(&ProfileName("damaged".into()))
        .await
        .expect_err("damaged");
    assert!(err.to_string().contains("damaged"), "{err}");

    // Removing a profile clears its cache folder (in the app's root) too.
    let cached = cache.path().join("stripe").join("api.stripe.com");
    std::fs::create_dir_all(&cached).expect("mkdir");
    std::fs::write(cached.join("x.json"), "{}").expect("write");
    f.remove_profile(&stripe).await.expect("remove");
    assert!(!cache.path().join("stripe").exists());
    assert_eq!(store.raw("stripe"), None);
    assert_eq!(profiles.list().await.expect("list").len(), 2);
}

#[test]
fn validation_names_the_problem_without_the_secret() {
    let cases = [
        (
            Profile::new(
                "api.x.test",
                Credential::Bearer {
                    token: Secret::new(" "),
                },
            ),
            "token is empty",
        ),
        (
            Profile::new(
                "api.x.test",
                Credential::Header {
                    name: "X Api Key".into(),
                    value: Secret::new("k-secret"),
                },
            ),
            "header name",
        ),
        (
            Profile::new(
                "api.x.test",
                Credential::Basic {
                    username: String::new(),
                    password: Secret::new("p-secret"),
                },
            ),
            "user name",
        ),
        (
            Profile::new("api.x.test", Credential::command("  ")),
            "command is empty",
        ),
        (
            Profile::new(
                "https://api.x.test/v1",
                Credential::Bearer {
                    token: Secret::new("t-secret"),
                },
            ),
            "plain host",
        ),
    ];
    for (profile, why) in cases {
        let err = profile.validate().expect_err(why).to_string();
        assert!(err.contains(why), "{err}");
        assert!(!err.contains("secret"), "{err}");
    }
    assert!(
        Profile::new("localhost:8080", Credential::command("gh auth token"))
            .validate()
            .is_ok()
    );
}

#[tokio::test]
async fn logins_can_be_checked_without_calling_the_api() {
    let (_, profiles) = profiles();
    let f = fetcher(profiles.clone());
    let key = ProfileName("key".into());
    profiles
        .add(
            &key,
            &Profile::new(
                "api.x.test",
                Credential::Bearer {
                    token: Secret::new("t"),
                },
            ),
        )
        .await
        .expect("add");
    assert_eq!(
        f.check_login(&key).await.expect("check"),
        LoginCheck::Stored
    );
    #[cfg(unix)]
    {
        let cmd = ProfileName("cmd".into());
        profiles
            .add(
                &cmd,
                &Profile::new(
                    "api.x.test",
                    Credential::command("echo library-check-token"),
                ),
            )
            .await
            .expect("add");
        assert_eq!(
            f.check_login(&cmd).await.expect("check"),
            LoginCheck::CommandRan
        );
        let broken = ProfileName("broken".into());
        profiles
            .add(
                &broken,
                &Profile::new("api.x.test", Credential::command("false")),
            )
            .await
            .expect("add");
        assert!(f.check_login(&broken).await.is_err());
    }
    assert!(f.check_login(&ProfileName("none".into())).await.is_err());
}
