//! `InvoicerApp` driven the way the Swift shell drives it (plan 51 spike
//! S1): requests through [`InvoicerApp::handle`], awaited from an executor
//! that is NOT tokio (`futures::executor::block_on`, standing in for
//! UniFFI's), over a private copy of the accrual fixture written through a
//! [`FileCoordinator`], as the app's `NSFileCoordinator` would.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::executor::block_on;
use ledgeline_core::vault::Fingerprint;
use ledgeline_ffi::CoordinatorError;
use ledgeline_ffi::coordinator::hash_hex;
use serde_json::{Value, json};

use super::*;

const INVOICE_105: &str = "invoices/2026-11-10 Customer X Invoice 105.md";
const PAGE_105: &str = "/invoices/2026-11-10%20Customer%20X%20Invoice%20105/";

/// MBR's policies, as `ledgeline-invoicer`'s `app::mbr` sets them: the
/// sandbox on the books' content, none on the page a PDF export prints.
const SANDBOX: &str = "sandbox allow-same-origin";

/// The app's coordinator, in Rust: the contract's conditional replace and
/// exclusive create on `std::fs`, every call recorded.
#[derive(Default)]
struct FakeCoordinator {
    calls: Mutex<Vec<String>>,
}

impl FakeCoordinator {
    fn record(&self, call: &str, path: &str) {
        self.calls.lock().unwrap().push(format!("{call} {path}"));
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

fn failed(error: &std::io::Error) -> CoordinatorError {
    CoordinatorError::Failed {
        message: error.to_string(),
    }
}

impl FileCoordinator for FakeCoordinator {
    fn coordinated_replace(
        &self,
        path: String,
        contents: Vec<u8>,
        expected_len: u64,
        expected_hash: String,
    ) -> Result<(), CoordinatorError> {
        self.record("replace", &path);
        let current = std::fs::read(&path).map_err(|e| CoordinatorError::Changed {
            message: e.to_string(),
        })?;
        if current.len() as u64 != expected_len
            || hash_hex(&Fingerprint::of_bytes(&current)) != expected_hash
        {
            return Err(CoordinatorError::Changed {
                message: path.clone(),
            });
        }
        std::fs::write(&path, contents).map_err(|e| failed(&e))
    }

    fn coordinated_create(&self, path: String, contents: Vec<u8>) -> Result<(), CoordinatorError> {
        self.record("create", &path);
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => CoordinatorError::AlreadyExists {
                    message: path.clone(),
                },
                _ => failed(&e),
            })?;
        file.write_all(&contents).map_err(|e| failed(&e))
    }

    fn coordinated_create_directory(&self, path: String) -> Result<(), CoordinatorError> {
        self.record("mkdir", &path);
        std::fs::create_dir_all(&path).map_err(|e| failed(&e))
    }

    fn coordinated_remove(&self, path: String) -> Result<(), CoordinatorError> {
        self.record("remove", &path);
        std::fs::remove_file(&path).map_err(|e| failed(&e))
    }

    fn request_download(&self, paths: Vec<String>) {
        for path in paths {
            self.record("download", &path);
        }
    }
}

/// A Swift host that "prints" a stub PDF and records what it was asked.
#[derive(Default)]
struct MockHost {
    printed: Mutex<Vec<PrintRequest>>,
}

#[async_trait::async_trait]
impl InvoicerHost for MockHost {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities {
            pdf: true,
            ..HostCapabilities::default()
        }
    }

    async fn print_pdf(&self, request: PrintRequest) -> Result<PrintResult, HostError> {
        let body = format!("%PDF-1.7 stub for {}\n", request.url);
        std::fs::write(&request.output_path, &body).map_err(|e| HostError::Failed {
            message: e.to_string(),
        })?;
        self.printed.lock().unwrap().push(request);
        Ok(PrintResult {
            bytes: body.len() as u64,
            warnings: Vec::new(),
        })
    }

    async fn share(&self, _path: String, _anchor: Option<ShareAnchor>) -> Result<(), HostError> {
        Ok(())
    }

    async fn copy_file(&self, _path: String) -> Result<(), HostError> {
        Ok(())
    }

    fn open_url(&self, _url: String) -> Result<(), HostError> {
        Ok(())
    }

    fn open_file(&self, _path: String) -> Result<(), HostError> {
        Ok(())
    }

    async fn pick_file(&self, _start: String, _title: String) -> Result<Option<String>, HostError> {
        Ok(None)
    }

    async fn open_in_ledgeline(&self, _journal: String) -> Result<(), HostError> {
        Ok(())
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    app: Arc<InvoicerApp>,
    coordinator: Arc<FakeCoordinator>,
}

fn copy_tree(src: &Path, dest: &Path) {
    std::fs::create_dir_all(dest).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dest.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A copy of `invoicer/fixtures/accrual`, opened as the app opens a folder.
fn fixture_with(host: Option<Arc<dyn InvoicerHost>>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/accrual");
    let root = dir.path().join("books");
    copy_tree(&src, &root);
    let coordinator = Arc::new(FakeCoordinator::default());
    let app = InvoicerApp::open(
        root.to_string_lossy().into_owned(),
        "books.journal".to_string(),
        Some(dir.path().join("cache").to_string_lossy().into_owned()),
        Some(dir.path().join("config").to_string_lossy().into_owned()),
        Some(Arc::clone(&coordinator) as Arc<dyn FileCoordinator>),
        host,
        HashMap::new(),
    )
    .expect("opens");
    Fixture {
        root: root.canonicalize().unwrap(),
        _dir: dir,
        app,
        coordinator,
    }
}

fn fixture() -> Fixture {
    fixture_with(None)
}

struct Reply {
    status: u16,
    headers: Vec<Header>,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text()))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }
}

/// One request as the scheme handler makes it: the full URL on the app's
/// scheme, the bearer token added unless `authorized` is false (V7).
fn send(
    app: &InvoicerApp,
    method: &str,
    url: &str,
    accept: &str,
    body: Option<&Value>,
    authorized: bool,
) -> Reply {
    let mut headers = vec![Header::new("Accept", accept)];
    if authorized {
        headers.push(Header::new(
            "Authorization",
            &format!("Bearer {}", app.access_token()),
        ));
    }
    let bytes = body.map_or_else(Vec::new, |b| {
        headers.push(Header::new("Content-Type", "application/json"));
        serde_json::to_vec(b).unwrap()
    });
    let url = if url.starts_with('/') {
        format!("{ORIGIN}{url}")
    } else {
        url.to_string()
    };
    block_on(async {
        let response = app
            .handle(method.to_string(), url, headers, bytes)
            .await
            .unwrap();
        Reply {
            status: response.status(),
            headers: response.headers(),
            body: response.read_all().await.unwrap(),
        }
    })
}

fn api(app: &InvoicerApp, path: &str) -> Reply {
    send(app, "GET", path, "application/json", None, true)
}

fn page(app: &InvoicerApp, path: &str, authorized: bool) -> Reply {
    send(
        app,
        "GET",
        path,
        "text/html,application/xhtml+xml",
        None,
        authorized,
    )
}

#[test]
fn the_spa_shell_is_served_under_app_without_a_token() {
    let f = fixture();
    let shell = page(&f.app, "/app/", false);
    assert_eq!(shell.status, 200, "{}", shell.text());
    assert!(
        shell
            .header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    assert!(
        shell.text().contains("__LEDGELINE_EMBEDDED__"),
        "{}",
        shell.text()
    );
    assert!(
        !shell.text().contains(&f.app.access_token()),
        "no token in the shell"
    );
    // Never compressed: WebKit would hand the gzip bytes to the page as-is.
    assert_eq!(shell.header("content-encoding"), None);
    let script = f.app.token_init_script(None);
    assert!(
        script.contains("\"ledgeline-invoicer://localhost\""),
        "{script}"
    );
    assert!(script.contains("startsWith(\"/app/\")"), "{script}");
    assert!(script.contains(&f.app.access_token()));
}

#[test]
fn the_api_needs_the_token_and_answers_with_it() {
    let f = fixture();
    let refused = send(&f.app, "GET", "/api/books", "application/json", None, false);
    assert_eq!(refused.status, 401);
    let books = api(&f.app, "/api/books");
    assert_eq!(books.status, 200, "{}", books.text());
    assert_eq!(books.json()["journal"], "books.journal");
    assert_eq!(books.json()["nextNumber"], "2005");
    let list = api(&f.app, "/api/invoices?today=2026-11-22");
    assert_eq!(list.status, 200, "{}", list.text());
    let list = list.json();
    let numbers: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["number"].as_str())
        .collect();
    assert!(numbers.contains(&"105"), "{numbers:?}");
    let dashboard = api(&f.app, "/api/dashboard?today=2026-11-22");
    assert_eq!(dashboard.status, 200, "{}", dashboard.text());
}

/// The books' name the native bar shows is what the SPA's sidebar shows:
/// the journal's title, else its file name.
#[test]
fn the_books_name_is_the_sidebars() {
    let f = fixture();
    let books = api(&f.app, "/api/books").json();
    let shown = books["title"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or_else(|| books["journal"].as_str())
        .unwrap();
    assert_eq!(f.app.books_name(), shown);
}

/// MBR's pages pass the gate with the bearer token alone (V7: the scheme
/// handler adds it; no cookie), under MBR's policies, and nothing else on
/// the custom origin breaks them.
#[test]
fn mbr_pages_and_assets_take_the_bearer_token() {
    let f = fixture();
    let refused = page(&f.app, PAGE_105, false);
    assert_eq!(refused.status, 401);
    let invoice = page(&f.app, PAGE_105, true);
    assert_eq!(invoice.status, 200, "{}", invoice.text());
    let html = invoice.text();
    assert!(html.contains("Bill to Customer X"), "{html}");
    assert!(
        invoice
            .header("content-security-policy")
            .unwrap()
            .starts_with(SANDBOX)
    );

    // Its own assets, under `/.mbr/` (Tera 2 leaves `/` unescaped; Tera 1
    // wrote `&#x2F;`).
    for asset in ["mbr-bootstrap.js", "pico.min.css"] {
        assert!(html.contains(&format!("\"/.mbr/{asset}\"")), "{asset}");
        let path = format!("/.mbr/{asset}");
        let served = send(&f.app, "GET", &path, "*/*", None, true);
        assert_eq!(served.status, 200, "{path}: {}", served.text());
        assert_eq!(send(&f.app, "GET", &path, "*/*", None, false).status, 401);
    }

    // The slashless URL: MBR's redirect, replayed as a page (WebKit does not
    // follow a scheme handler's 3xx). MBR's `Location` is the decoded path;
    // the page's navigation encodes it, as a browser does with any URL.
    let slashless = page(&f.app, PAGE_105.trim_end_matches('/'), true);
    assert_eq!(slashless.status, 200, "{}", slashless.text());
    assert!(
        slashless
            .text()
            .contains("location.replace(\"/invoices/2026-11-10 Customer X Invoice 105/\")"),
        "{}",
        slashless.text()
    );
    // A fetch of it is left alone: only page loads are replayed.
    let fetched = send(
        &f.app,
        "GET",
        PAGE_105.trim_end_matches('/'),
        "*/*",
        None,
        true,
    );
    assert!((300..400).contains(&fetched.status), "{}", fetched.status);
}

#[test]
fn a_draft_saved_through_the_api_is_written_through_the_coordinator() {
    let f = fixture();
    let created = send(
        &f.app,
        "POST",
        "/api/invoices",
        "application/json",
        Some(&json!({"customer": "Contoso", "date": "2026-11-20"})),
        true,
    );
    assert_eq!(created.status, 200, "{}", created.text());
    let path = created.json()["path"]
        .as_str()
        .unwrap_or_else(|| panic!("a path: {}", created.text()))
        .to_string();
    let on_disk = std::fs::read_to_string(f.root.join(&path)).expect("on disk");
    assert!(on_disk.contains("Contoso"), "{on_disk}");
    let wanted = format!("create {}", f.root.join(&path).display());
    assert!(
        f.coordinator.calls().contains(&wanted),
        "{wanted} in {:?}",
        f.coordinator.calls()
    );
    // The API sees it at once.
    let list = api(&f.app, "/api/invoices");
    assert!(list.text().contains(&path), "{}", list.text());
}

/// The app's own write is followed a moment later, as the desktop watcher
/// sees one: `GET /api/events` gets its `Changed` event with no refresh
/// asked for.
#[test]
fn an_own_write_is_followed_like_the_watcher() {
    let f = fixture();
    // A runtime of the test's own for the timeouts: not the app's, which
    // the app keeps to itself, as from Swift.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(own_write_is_an_event(&f));
}

async fn own_write_is_an_event(f: &Fixture) {
    let events = f
        .app
        .handle(
            "GET".to_string(),
            format!("{ORIGIN}/api/events"),
            vec![
                Header::new("Accept", "text/event-stream"),
                Header::new("Authorization", &format!("Bearer {}", f.app.access_token())),
            ],
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(events.status(), 200);
    let next = || async {
        let chunk = tokio::time::timeout(std::time::Duration::from_secs(10), events.next_chunk())
            .await
            .expect("an event in time")
            .unwrap()
            .expect("the stream is open");
        String::from_utf8(chunk).unwrap()
    };
    assert!(next().await.contains("event: ready"));
    let app = Arc::clone(&f.app);
    let created = tokio::task::spawn_blocking(move || {
        send(
            &app,
            "POST",
            "/api/invoices",
            "application/json",
            Some(&json!({"customer": "Contoso", "date": "2026-11-20"})),
            true,
        )
    })
    .await
    .unwrap();
    assert_eq!(created.status, 200, "{}", created.text());
    let path = created.json()["path"].as_str().unwrap().to_string();
    let mut changed = next().await;
    while !changed.contains("event: changed") {
        changed = next().await;
    }
    assert!(changed.contains(&path), "{changed}");
}

#[test]
fn a_refresh_with_nothing_changed_is_unchanged() {
    let f = fixture();
    let refreshed = block_on(f.app.refresh()).unwrap();
    assert_eq!(
        refreshed.outcome,
        RefreshOutcome::Unchanged,
        "{refreshed:?}"
    );
    assert!(refreshed.changed.is_empty());
    assert!(refreshed.not_downloaded.is_empty());
}

#[test]
fn a_refresh_after_an_edit_elsewhere_reloads_and_the_api_shows_it() {
    let f = fixture();
    let file = f.root.join(INVOICE_105);
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("Senior architect hours", "Principal architect hours"),
    )
    .unwrap();
    let refreshed = block_on(f.app.refresh()).unwrap();
    assert_eq!(refreshed.outcome, RefreshOutcome::Reloaded, "{refreshed:?}");
    assert_eq!(refreshed.changed, vec![INVOICE_105.to_string()]);
    let detail = api(&f.app, "/api/invoices/105");
    assert!(
        detail.text().contains("Principal architect hours"),
        "{}",
        detail.text()
    );
    let again = block_on(f.app.refresh()).unwrap();
    assert_eq!(again.outcome, RefreshOutcome::Unchanged, "{again:?}");
}

#[test]
fn without_a_host_nothing_native_is_offered() {
    let f = fixture();
    let delivery = api(&f.app, "/api/invoices/105/pdf");
    assert_eq!(delivery.status, 200, "{}", delivery.text());
    let caps = &delivery.json()["capabilities"];
    for (name, value) in caps.as_object().unwrap() {
        assert_eq!(value, false, "{name}");
    }
    let export = send(
        &f.app,
        "POST",
        "/api/invoices/105/pdf",
        "application/json",
        Some(&json!({})),
        true,
    );
    assert_eq!(export.status, 503, "{}", export.text());
}

/// The PDF route asks the host to print the export link on the app's own
/// scheme; loading that link through the scheme handler (with the token it
/// adds) lands on the invoice's page with the export pass: MBR's scripts
/// may run there, as they must for its export-ready signal.
#[test]
fn the_host_prints_the_export_link_on_the_apps_scheme() {
    let host = Arc::new(MockHost::default());
    let f = fixture_with(Some(Arc::clone(&host) as Arc<dyn InvoicerHost>));
    let delivery = api(&f.app, "/api/invoices/105/pdf");
    assert_eq!(delivery.json()["capabilities"]["pdf"], true);
    assert_eq!(delivery.json()["capabilities"]["share"], false);
    let export = send(
        &f.app,
        "POST",
        "/api/invoices/105/pdf",
        "application/json",
        Some(&json!({})),
        true,
    );
    assert_eq!(export.status, 200, "{}", export.text());
    let request = host
        .printed
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("printed");
    assert!(
        request
            .url
            .starts_with("ledgeline-invoicer://localhost/.ledgeline-invoicer/export/"),
        "{}",
        request.url
    );
    assert_eq!(request.margin, "0.6in 0.5in", "MBR's default");
    assert!(!request.landscape);

    let link = page(&f.app, &request.url, true);
    assert_eq!(link.status, 200, "{}", link.text());
    let replay = link.text();
    let target = replay
        .split("location.replace(\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("a self-navigating page: {replay}"))
        .to_string();
    assert!(
        target.starts_with(&format!("{PAGE_105}?ledgeline-invoicer-export=")),
        "{target}"
    );
    let printed = page(&f.app, &target, true);
    assert_eq!(printed.status, 200, "{}", printed.text());
    let policy = printed.header("content-security-policy").unwrap();
    assert!(!policy.contains("sandbox"), "scripts may run: {policy}");
    // Spent: the link is good once.
    assert_eq!(page(&f.app, &request.url, true).status, 401);
}

#[test]
fn opening_what_is_not_there_is_an_open_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = InvoicerApp::open(
        dir.path().join("nope").to_string_lossy().into_owned(),
        "books.journal".to_string(),
        None,
        None,
        None,
        None,
        HashMap::new(),
    );
    assert!(matches!(missing, Err(MobileError::Open { .. })));
    let no_journal = InvoicerApp::open(
        dir.path().to_string_lossy().into_owned(),
        "books.journal".to_string(),
        None,
        None,
        None,
        None,
        HashMap::new(),
    );
    assert!(matches!(no_journal, Err(MobileError::Open { .. })));
}

/// The books include a file through a link out of the granted folder: the
/// invoicer asks for it as Ledgeline's app does (the picks are shared on the
/// books entry), and opens once it is located.
#[cfg(unix)]
#[test]
fn an_include_outside_the_folder_is_asked_for_then_served_once_located() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("books");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(base.join("elsewhere")).unwrap();
    std::fs::write(root.join("books.journal"), "include shared.journal\n").unwrap();
    std::fs::write(
        base.join("elsewhere/shared.journal"),
        "2026-01-02 rent\n    expenses:rent    $900.00\n    assets:checking\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        base.join("elsewhere/shared.journal"),
        root.join("shared.journal"),
    )
    .unwrap();
    let open = |located: HashMap<String, String>| {
        InvoicerApp::open(
            root.to_string_lossy().into_owned(),
            "books.journal".to_string(),
            Some(base.join("cache").to_string_lossy().into_owned()),
            None,
            None,
            None,
            located,
        )
    };
    let Err(MobileError::NeedsLocate { items, .. }) = open(HashMap::new()) else {
        panic!("expected NeedsLocate");
    };
    assert_eq!(
        items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
        vec!["shared.journal"]
    );
    let located = HashMap::from([(
        "shared.journal".to_string(),
        base.join("elsewhere/shared.journal")
            .to_string_lossy()
            .into_owned(),
    )]);
    assert!(open(located).is_ok());
}

/// The sample books (plan 51) as the Swift shell opens them: written into
/// the app's own folder by `write_sample_books`, opened with no coordinator
/// (the app's container), and served: the dashboard tells the story, and an
/// invoice's MBR page renders with the bearer token. The books move by
/// whole months, so on the 3rd, their reference day of the month, they read
/// exactly as written.
#[test]
fn the_sample_books_open_and_serve_the_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Sample");
    let today = "2026-11-03";
    let main = write_sample_books(folder.to_string_lossy().into_owned(), today.to_string())
        .expect("writes");
    assert_eq!(main, "books.journal");
    let open = || {
        InvoicerApp::open(
            folder.to_string_lossy().into_owned(),
            main.clone(),
            Some(dir.path().join("cache").to_string_lossy().into_owned()),
            None,
            None,
            None,
            HashMap::new(),
        )
        .expect("opens")
    };
    let app = open();
    let dashboard = api(&app, &format!("/api/dashboard?today={today}"));
    assert_eq!(dashboard.status, 200, "{}", dashboard.text());
    let dashboard = dashboard.json();
    let dollars = &dashboard["commodities"][0];
    assert_eq!(dollars["outstanding"]["text"], "$2,740.00", "{dollars:#}");
    assert_eq!(dollars["overdue"]["text"], "$830.00");
    assert_eq!(dashboard["drafts"]["count"], 1);
    let list = api(&app, &format!("/api/invoices?today={today}")).json();
    assert_eq!(list.as_array().map(Vec::len), Some(8), "{list:#}");
    let books = api(&app, "/api/books").json();
    assert_eq!(books["nextNumber"], "1009", "{books:#}");
    // 1006, dated T-21: MBR's page through the gate.
    let invoice = page(
        &app,
        "/invoices/2026-10-12%20Northwind%20Traders%20Invoice%201006/",
        true,
    );
    assert_eq!(invoice.status, 200, "{}", invoice.text());
    assert!(invoice.text().contains("Northwind Traders"));
    assert!(invoice.text().contains("$3,570.00"));
    drop(app);
    // Opened again later: rewritten over itself, and still opens.
    write_sample_books(
        folder.to_string_lossy().into_owned(),
        "2025-01-03".to_string(),
    )
    .expect("rewrites");
    let app = open();
    let again = api(&app, "/api/dashboard?today=2025-01-03").json();
    assert_eq!(again["commodities"][0]["outstanding"]["text"], "$2,740.00");
}

#[test]
fn the_sample_refuses_a_bad_day_and_other_books() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_string_lossy().into_owned();
    assert!(matches!(
        write_sample_books(folder.clone(), "29/11/2026".to_string()),
        Err(MobileError::InvalidRequest { .. })
    ));
    std::fs::write(dir.path().join("books.journal"), "; mine\n").unwrap();
    assert!(matches!(
        write_sample_books(folder, "2026-11-29".to_string()),
        Err(MobileError::InvalidRequest { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("books.journal")).unwrap(),
        "; mine\n"
    );
}
