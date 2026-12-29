//! `ReporterApp` driven the way the Swift shell drives it: requests through
//! [`ReporterApp::handle`], awaited from an executor that is NOT tokio
//! (`futures::executor::block_on`, standing in for UniFFI's), over a sample
//! folder on disk.

use std::sync::Mutex;

use futures::executor::block_on;
use serde_json::{Value, json};

use super::*;

const TODAY: &str = "2026-12-08";

/// A Swift host that "prints" a stub PDF and records what it was asked.
#[derive(Default)]
struct MockHost {
    printed: Mutex<Vec<PrintRequest>>,
    shared: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl ReporterHost for MockHost {
    fn capabilities(&self) -> ReporterCapabilities {
        ReporterCapabilities {
            pdf: true,
            share: true,
            open_ledgeline: false,
        }
    }

    async fn print_pdf(&self, request: PrintRequest) -> Result<PrintResult, HostError> {
        std::fs::write(&request.output_path, b"%PDF-1.7 stub").map_err(|e| HostError::Failed {
            message: e.to_string(),
        })?;
        self.printed.lock().unwrap().push(request);
        Ok(PrintResult {
            bytes: 13,
            warnings: Vec::new(),
        })
    }

    async fn share(&self, path: String) -> Result<(), HostError> {
        self.shared.lock().unwrap().push(path);
        Ok(())
    }

    async fn open_in_ledgeline(&self, _journal: String) -> Result<(), HostError> {
        Ok(())
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    books: PathBuf,
    report: String,
    host: Arc<MockHost>,
    app: Arc<ReporterApp>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let books = dir.path().join("health");
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let report = write_sample_reports(text(&books), "health".into(), TODAY.into()).expect("sample");
    let host = Arc::new(MockHost::default());
    let app = ReporterApp::open(
        text(&books),
        None,
        Some(text(&dir.path().join("cache"))),
        Some(text(&dir.path().join("config"))),
        None,
        Some(Arc::clone(&host) as Arc<dyn ReporterHost>),
        HashMap::new(),
    )
    .expect("opens");
    Fixture {
        books,
        report,
        host,
        app,
        _dir: dir,
    }
}

struct Reply {
    status: u16,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.text()))
    }
}

/// One request as the scheme handler makes it, with the token.
fn send(app: &ReporterApp, method: &str, path: &str, accept: &str, body: Option<&Value>) -> Reply {
    let mut headers = vec![
        Header::new("Accept", accept),
        Header::new("Authorization", &format!("Bearer {}", app.access_token())),
    ];
    let bytes = body.map_or_else(Vec::new, |body| {
        headers.push(Header::new("Content-Type", "application/json"));
        serde_json::to_vec(body).unwrap()
    });
    block_on(async {
        let response = app
            .handle(
                method.to_string(),
                format!("{ORIGIN}{path}"),
                headers,
                bytes,
            )
            .await
            .unwrap();
        Reply {
            status: response.status(),
            body: response.read_all().await.unwrap(),
        }
    })
}

fn api(app: &ReporterApp, method: &str, path: &str, body: Option<&Value>) -> Reply {
    send(app, method, path, "application/json", body)
}

fn render(app: &ReporterApp, report: &str) -> Value {
    api(
        app,
        "POST",
        "/api/blocks/render-all",
        Some(&json!({"path": report, "width": 390})),
    )
    .json()
}

#[test]
fn a_sample_opens_and_every_block_draws_without_hledger() {
    let f = fixture();
    assert_eq!(f.app.name(), "health");
    assert!(f.app.not_downloaded().is_empty());
    let rendered = render(&f.app, &f.report);
    let blocks = rendered["blocks"].as_array().expect("blocks");
    assert!(!blocks.is_empty());
    for block in blocks {
        assert_eq!(block["error"], Value::Null, "{block}");
    }
}

#[test]
fn a_report_page_and_the_app_are_served_on_the_scheme() {
    let f = fixture();
    let page = format!("/{}/", f.report.trim_end_matches(".md"));
    let shown = send(&f.app, "GET", &page, "text/html", None);
    assert_eq!(shown.status, 200, "{page}: {}", shown.text());
    assert!(shown.text().contains("/.ledgeline-reporter/widget.js"));
    assert_eq!(send(&f.app, "GET", "/app/", "text/html", None).status, 200);
}

#[test]
fn a_refresh_finds_another_devices_edit() {
    let f = fixture();
    let first = block_on(f.app.refresh()).unwrap();
    assert_eq!(first.outcome, RefreshOutcome::Unchanged, "{first:?}");
    std::fs::write(f.books.join("new.md"), "---\ntype: report\n---\n\n# New\n").unwrap();
    let second = block_on(f.app.refresh()).unwrap();
    assert_eq!(second.outcome, RefreshOutcome::Reloaded);
    assert_eq!(second.changed, vec!["new.md"]);
    let listing = api(&f.app, "GET", "/api/folder", None).text();
    assert!(listing.contains("new.md"), "{listing}");
}

#[test]
fn the_last_report_is_there_when_the_folder_opens_again() {
    let f = fixture();
    let last =
        |app: &ReporterApp| api(app, "GET", "/api/folder/last-report", None).json()["path"].clone();
    assert_eq!(last(&f.app), Value::Null);
    let seen = api(
        &f.app,
        "PUT",
        "/api/folder/last-report",
        Some(&json!({"path": f.report})),
    );
    assert_eq!(seen.status, 204, "{}", seen.text());

    let again = ReporterApp::open(
        f.books.to_string_lossy().into_owned(),
        None,
        None,
        Some(
            f.books
                .with_file_name("config")
                .to_string_lossy()
                .into_owned(),
        ),
        None,
        None,
        HashMap::new(),
    )
    .expect("opens again");
    assert_eq!(last(&again), json!(f.report));
}

#[test]
fn widget_files_are_written_and_then_left_alone() {
    let f = fixture();
    let out = f.books.with_file_name("widgets").join("health");
    let write = || block_on(f.app.write_widget_files(out.to_string_lossy().into_owned())).unwrap();
    let first = write();
    assert!(first.changed, "{first:?}");
    assert!(first.blocks > 5 && first.trackers > 5, "{first:?}");
    let index: Value =
        serde_json::from_slice(&std::fs::read(out.join("index.json")).unwrap()).unwrap();
    assert_eq!(index["version"], 1);

    let again = write();
    // (Midnight may fall between the two.)
    assert_eq!(
        (again.blocks, again.trackers),
        (first.blocks, first.trackers)
    );
    let now: Value =
        serde_json::from_slice(&std::fs::read(out.join("index.json")).unwrap()).unwrap();
    assert_eq!(again.changed, now["today"] != index["today"]);

    let nowhere = f.books.join("health.journal").join("widgets");
    let refused = block_on(
        f.app
            .write_widget_files(nowhere.to_string_lossy().into_owned()),
    );
    assert!(
        matches!(refused, Err(MobileError::Internal { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_preview_is_not_followed_as_a_write() {
    let reads = |path: &str, body: Value| {
        only_reads(path, asks_only_a_preview(body.to_string().as_bytes()))
    };
    for path in ["/api/track/quick", "/api/track/entry"] {
        assert!(reads(path, json!({"line": "3 run"})), "{path}");
        assert!(
            reads(path, json!({"line": "3 run", "log": false})),
            "{path}"
        );
        assert!(
            !reads(path, json!({"line": "3 run", "log": true})),
            "{path}"
        );
    }
    let rename = "/api/accounts/rename";
    assert!(reads(rename, json!({"from": "a", "to": "b"})));
    assert!(!reads(
        rename,
        json!({"from": "a", "to": "b", "apply": true})
    ));
    // The rest write whatever they say, and what can't be read may have.
    assert!(!reads("/api/track/log", json!({"tracker": "run"})));
    assert!(!only_reads("/api/track/quick", asks_only_a_preview(b"")));
}

#[test]
fn a_pdf_is_printed_from_the_apps_scheme_and_shared() {
    let f = fixture();
    let exported = api(
        &f.app,
        "POST",
        "/api/export/pdf",
        Some(&json!({"path": f.report})),
    );
    assert_eq!(exported.status, 200, "{}", exported.text());
    assert_eq!(exported.json()["shared"], true);
    let printed = f.host.printed.lock().unwrap();
    assert!(
        printed[0]
            .url
            .starts_with("ledgeline-reporter://localhost/.ledgeline-reporter/export/"),
        "{}",
        printed[0].url
    );
    let shared = f.host.shared.lock().unwrap();
    assert_eq!(*shared, vec![printed[0].output_path.clone()]);
    assert!(shared[0].ends_with(".pdf"));
    assert!(
        !Path::new(&shared[0]).starts_with(&f.books),
        "never into the books"
    );
}

#[test]
fn folders_and_samples_that_cant_be_used_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    assert!(
        ReporterApp::open(
            text(&dir.path().join("gone")),
            None,
            None,
            None,
            None,
            None,
            HashMap::new(),
        )
        .is_err()
    );
    std::fs::write(dir.path().join("mine.journal"), "").unwrap();
    let refused = write_sample_reports(text(dir.path()), "health".into(), TODAY.into());
    assert!(matches!(refused, Err(MobileError::InvalidRequest { .. })));
    assert!(dir.path().join("mine.journal").is_file());
}

#[test]
fn health_is_set_up_and_kept_without_opening_the_books() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.journal"), "; mine\n").unwrap();
    let open = |main: &str| {
        HealthBooks::open(
            dir.path().to_string_lossy().into_owned(),
            main.into(),
            None,
            HashMap::new(),
        )
    };
    let books = open("main.journal").unwrap();
    assert_eq!(books.settings(), Ok(None));
    assert_eq!(books.journals(), Ok(vec!["main.journal".to_string()]));
    let setup = HealthSetup {
        folder: "health".into(),
        journal: "main.journal".into(),
        data: health_data_types()
            .into_iter()
            .filter(|d| d.suggested)
            .map(|d| d.id)
            .collect(),
        units: HealthUnits::Metric,
        start: "2026-12-01".into(),
        steps_goal: Some(8000),
        exercise_goal: None,
        writer: "iPhone".into(),
        feed: HealthFeed::Include,
    };
    assert_eq!(
        books.plan(setup.clone()).unwrap().include,
        "include health/health.journal"
    );
    let steps = |value: f64| {
        vec![HealthPart {
            data: "steps".into(),
            from: "2026-12-01".into(),
            through: TODAY.into(),
            rows: vec![HealthRow {
                metric: "steps".into(),
                day: TODAY.into(),
                start: None,
                value,
                note: String::new(),
            }],
        }]
    };
    assert_eq!(
        books.set_up(setup.clone(), vec![]),
        Err(HealthError::Nothing)
    );
    let set = books.set_up(setup, steps(1200.0)).unwrap();
    assert_eq!(books.settings(), Ok(Some(set)));
    assert_eq!(books.write("iPhone".into(), steps(1200.0)), Ok(false));
    assert_eq!(books.write("iPhone".into(), steps(9000.0)), Ok(true));
    assert_eq!(
        books.write("iPad".into(), steps(1.0)),
        Err(HealthError::OtherDevice {
            writer: "iPhone".into()
        })
    );
    books.remove().unwrap();
    assert_eq!(
        books.write("iPhone".into(), steps(1.0)),
        Err(HealthError::NotSetUp)
    );
    assert!(open("../main.journal").is_err());
}
