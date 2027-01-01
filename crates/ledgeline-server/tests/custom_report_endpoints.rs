//! `/api/custom-report`: one block of a Ledgeline Reporter report, chosen and
//! shown, driven through the real router with a fake native shell over the
//! invented books in `fixtures/custom-report`.
//!
//! What is pinned here: the page can only ask for reports this server offered
//! it, by id, and a path from it is refused; nothing it can save names a file
//! either; the choice is kept per set of books in the (test's own) global
//! `ui-prefs.toml` and found again after the report is edited; and every way
//! there can be no chart is an answer with a kind and a sentence.

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{
    AccessToken, AppDirs, AppState, DesktopHost, Security, router_with_security, router_with_state,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tower::ServiceExt;

/// The native shell, faked: hands over `pick`, and records what it is asked
/// to open Reporter on.
#[derive(Default)]
struct FakeHost {
    pick: Mutex<Option<PathBuf>>,
    asked_in: Mutex<Vec<Option<PathBuf>>>,
    installed: bool,
    opened: Mutex<Vec<(PathBuf, Option<PathBuf>)>>,
}

impl DesktopHost for FakeHost {
    fn pick_folder(&self) -> Option<PathBuf> {
        None
    }

    fn journal_opened(&self, _main: &Path) {}

    fn can_open_invoicer(&self) -> bool {
        false
    }

    fn open_invoicer(&self, _journal: &Path) -> Result<(), String> {
        Err("no".to_string())
    }

    fn pick_report(&self, folder: Option<&Path>) -> Option<PathBuf> {
        self.asked_in
            .lock()
            .unwrap()
            .push(folder.map(Path::to_path_buf));
        self.pick.lock().unwrap().clone()
    }

    fn can_open_reporter(&self) -> bool {
        true
    }

    fn open_reporter(&self, books: &Path, report: Option<&Path>) -> Result<(), String> {
        self.opened
            .lock()
            .unwrap()
            .push((books.to_path_buf(), report.map(Path::to_path_buf)));
        if self.installed {
            Ok(())
        } else {
            Err("Ledgeline Reporter isn't installed on this Mac".to_string())
        }
    }
}

/// A copy of the fixture books, and the state serving them with settings of
/// its own.
struct Books {
    dir: TempDir,
    root: PathBuf,
    state: AppState,
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

impl Books {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let books = dir.path().join("books");
        copy(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/custom-report"),
            &books,
        );
        let root = books.canonicalize().unwrap();
        let state = Self::state(&root, dir.path());
        Self { dir, root, state }
    }

    /// A session over the books in `root`, its settings under `dir`.
    fn state(root: &Path, dir: &Path) -> AppState {
        AppState::from_journal_path(root.join("books.journal"))
            .expect("opens")
            .with_app_dirs(AppDirs::under(dir.join("app")))
    }

    fn with_host(&self, host: &Arc<FakeHost>) -> AppState {
        self.state.clone().with_desktop(host.clone())
    }

    fn settings(&self) -> String {
        let mut found = Vec::new();
        find(self.dir.path(), "ui-prefs.toml", &mut found);
        match found.as_slice() {
            [] => String::new(),
            [file] => std::fs::read_to_string(file).unwrap(),
            many => panic!("{many:?}"),
        }
    }

    fn rewrite(&self, report: &str, from: &str, to: &str) {
        let file = self.root.join(report);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(from), "{from}");
        std::fs::write(file, text.replace(from, to)).unwrap();
    }
}

fn find(dir: &Path, name: &str, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            find(&path, name, found);
        } else if path.file_name().is_some_and(|n| n == name) {
            found.push(path);
        }
    }
}

async fn call(state: &AppState, method: &str, uri: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(if method == "GET" {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })
        .expect("request builds");
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn ok(state: &AppState, method: &str, uri: &str, body: Value) -> Value {
    let (status, answer) = call(state, method, uri, &body).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
    answer
}

async fn shown(state: &AppState) -> Value {
    ok(state, "GET", "/api/custom-report", Value::Null).await["shown"].clone()
}

/// The id offered for the report titled `title`.
async fn offered(state: &AppState, title: &str) -> String {
    let list = ok(state, "GET", "/api/custom-report/reports", Value::Null).await;
    list["reports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["title"] == title)
        .unwrap_or_else(|| panic!("{title} in {list}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn choose(state: &AppState, title: &str, index: usize) {
    let report = offered(state, title).await;
    let answer = ok(
        state,
        "POST",
        "/api/custom-report/choose",
        json!({"report": report, "index": index}),
    )
    .await;
    assert_eq!(answer, json!({"kept": null}));
}

#[tokio::test]
async fn a_block_is_chosen_from_the_reports_near_the_books_and_shown() {
    let books = Books::new();
    let state = &books.state;
    let first = ok(state, "GET", "/api/custom-report", Value::Null).await;
    assert_eq!(
        first,
        json!({"canBrowse": false, "canOpen": false, "shown": null})
    );

    let list = ok(state, "GET", "/api/custom-report/reports", Value::Null).await;
    assert_eq!(list["truncated"], false);
    let listed: Vec<(&str, &str)> = list["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["title"].as_str().unwrap(), r["file"].as_str().unwrap()))
        .collect();
    assert_eq!(
        listed,
        [
            ("Allotment club", "reports/allotment.md"),
            ("Spending", "reports/spending.md"),
            ("Unfinished", "reports/unfinished.md"),
        ]
    );
    let report = offered(state, "Spending").await;
    let blocks = ok(
        state,
        "POST",
        "/api/custom-report/blocks",
        json!({"report": report}),
    )
    .await;
    assert_eq!(blocks["title"], "Spending");
    assert_eq!(
        blocks["blocks"][1],
        json!({"index": 1, "title": "Top payees"})
    );
    assert_eq!(blocks["blocks"].as_array().unwrap().len(), 5);

    let preview = ok(
        state,
        "POST",
        "/api/custom-report/preview",
        json!({"report": report, "index": 1, "width": 500}),
    )
    .await;
    assert_eq!(preview["title"], "Top payees");
    assert_eq!(preview["problem"], Value::Null);
    let svg = preview["svg"].as_str().unwrap();
    assert!(svg.contains("Tallow &amp; Rye"), "{svg}");
    assert!(shown(state).await.is_null(), "a preview chooses nothing");

    choose(state, "Spending", 1).await;
    let now = shown(state).await;
    assert_eq!(now["report"], "Spending");
    assert_eq!(now["file"], "reports/spending.md");
    assert_eq!(now["title"], "Top payees");
    assert_eq!(now["journals"], Value::Null, "it reads the open books");
    assert_eq!(now["problem"], Value::Null);
    assert_eq!(now["block"]["hasTable"], true);
    assert!(!now.to_string().contains(books.root.to_str().unwrap()));
}

/// The workbook at `uri`: its file name and bytes.
async fn workbook(state: &AppState, uri: &str) -> (String, Vec<u8>) {
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{uri}");
    let name = response.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .to_string();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (name, bytes.to_vec())
}

fn has_chart(bytes: &[u8]) -> bool {
    zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .unwrap()
        .by_name("xl/charts/chart1.xml")
        .is_ok()
}

/// The block shown, as an Excel workbook: its table and where it is from, and
/// its chart only when asked.
#[tokio::test]
async fn the_block_shown_is_exported_as_a_workbook() {
    use calamine::{Data, Reader, Xlsx};
    const URI: &str = "/api/custom-report/workbook";
    let books = Books::new();
    let state = &books.state;
    let (status, _) = call(state, "GET", URI, &Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing is chosen");

    choose(state, "Spending", 1).await;
    let (name, bytes) = workbook(state, URI).await;
    assert_eq!(name, "attachment; filename*=UTF-8''top-payees.xlsx");
    let mut book: Xlsx<_> = Xlsx::new(std::io::Cursor::new(&bytes)).unwrap();
    assert_eq!(book.sheet_names(), ["Cover", "Top payees"]);
    let cover = book.worksheet_range("Cover").unwrap();
    assert_eq!(
        cover.get_value((2, 1)),
        Some(&Data::String("Spending (reports/spending.md)".to_string()))
    );
    let table = book.worksheet_range("Top payees").unwrap();
    assert_eq!(
        table.get_value((1, 0)),
        Some(&Data::String("Birch Hardware".to_string()))
    );
    assert_eq!(table.get_value((1, 1)), Some(&Data::Float(1021.56)));
    assert_eq!(table.width(), 2, "the table alone");
    assert!(!has_chart(&bytes));
    let (_, bytes) = workbook(state, "/api/custom-report/workbook?chart=true").await;
    assert!(has_chart(&bytes));

    // What only hledger can answer has no workbook, and says so.
    choose(state, "Spending", 4).await;
    let (status, answer) = call(state, "GET", URI, &Value::Null).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(answer.to_string().contains("Only hledger"), "{answer}");
}

/// "Include the chart" is off at first, kept for these books, and stays as it
/// is when another block is chosen.
#[tokio::test]
async fn including_the_chart_is_remembered() {
    let books = Books::new();
    let state = &books.state;
    let include = |include: bool| {
        ok(
            state,
            "POST",
            "/api/custom-report/include-chart",
            json!({"include": include}),
        )
    };
    let (status, _) = call(
        state,
        "POST",
        "/api/custom-report/include-chart",
        &json!({"include": true}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing is chosen");
    choose(state, "Spending", 1).await;
    let now = shown(state).await;
    assert_eq!(now["includeChart"], false);
    assert_eq!(now["block"]["inExcel"], true, "a ranking is bars there");
    assert_eq!(include(true).await, json!({"kept": null}));
    assert_eq!(shown(state).await["includeChart"], true);

    choose(state, "Spending", 3).await;
    let now = shown(state).await;
    assert_eq!(now["title"], "Last quarter");
    assert_eq!(now["includeChart"], true, "still asked for");
    assert_eq!(now["block"]["inExcel"], false, "a table has no chart");
    include(false).await;
    assert_eq!(shown(state).await["includeChart"], false);
}

/// The page never names a file: not to read, not to choose, not to save.
#[tokio::test]
async fn a_path_from_the_page_is_refused() {
    let books = Books::new();
    let state = &books.state;
    let outside = books.dir.path().join("secret.md");
    std::fs::write(
        &outside,
        "---\ntype: report\ntitle: Secret\n---\n\n```ledgeline-report\nbal\n```\n",
    )
    .unwrap();
    let inside = books.root.join("reports/spending.md");
    let paths = [
        "reports/spending.md".to_string(),
        "../secret.md".to_string(),
        outside.display().to_string(),
        inside.display().to_string(),
        format!("file://{}", inside.display()),
        String::new(),
    ];
    for path in &paths {
        for (route, body) in [
            ("blocks", json!({"report": path})),
            ("preview", json!({"report": path, "index": 0})),
            ("choose", json!({"report": path, "index": 0})),
        ] {
            let uri = format!("/api/custom-report/{route}");
            let (status, answer) = call(state, "POST", &uri, &body).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{route} {path}: {answer}");
        }
    }
    // A path beside a good id is refused too, not ignored.
    let report = offered(state, "Spending").await;
    for extra in ["file", "path", "root", "journal"] {
        for (route, mut body) in [
            ("blocks", json!({"report": report})),
            ("preview", json!({"report": report, "index": 0})),
            ("choose", json!({"report": report, "index": 0})),
        ] {
            body[extra] = json!(outside);
            let uri = format!("/api/custom-report/{route}");
            let (status, answer) = call(state, "POST", &uri, &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{route} {extra}: {answer}");
        }
    }
    // Nor can it be saved as a setting.
    let body = json!({"customReport": {"file": outside, "block": "x", "title": "x"}});
    let (status, answer) = call(state, "PATCH", "/api/ui-prefs", &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(books.settings(), "");
    assert!(shown(state).await.is_null());
}

#[tokio::test]
async fn an_id_is_good_only_for_the_books_it_was_offered_for() {
    let books = Books::new();
    let report = offered(&books.state, "Spending").await;
    let other = Books::new();
    let (status, _) = call(
        &other.state,
        "POST",
        "/api/custom-report/blocks",
        &json!({"report": report}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The same report keeps its id when the list is asked for again.
    assert_eq!(report, offered(&books.state, "Spending").await);
}

#[tokio::test]
async fn the_choice_is_kept_for_these_books_in_the_settings_file() {
    let books = Books::new();
    choose(&books.state, "Spending", 1).await;
    let main = books.root.join("books.journal");
    let settings = books.settings();
    assert!(
        settings.contains(
            "customReport = { file = \"reports/spending.md\", block = \"lr-top-payees\", \
             index = 1, others = [\""
        ) && settings.contains("\"], title = \"Top payees\", text = \"lr-")
            && settings.contains("\", ownTitle = \"Top payees\" }"),
        "{settings}"
    );
    let document: toml_edit::DocumentMut = settings.parse().unwrap();
    let ledgers = document["ledgers"].as_table_like().unwrap();
    assert!(
        ledgers.contains_key(&ledgeline_core::ui_prefs::ledger_key(&main)),
        "{settings}"
    );
    assert!(!books.root.join("ledgeline.toml").exists());
    // Another session finds it; other books don't have it.
    let later = Books::state(&books.root, books.dir.path());
    assert_eq!(shown(&later).await["title"], "Top payees");
    std::fs::copy(&main, books.root.join("second.journal")).unwrap();
    let second = AppState::from_journal_path(books.root.join("second.journal"))
        .unwrap()
        .with_app_dirs(AppDirs::under(books.dir.path().join("app")));
    assert!(shown(&second).await.is_null());
}

#[cfg(unix)]
#[tokio::test]
async fn a_settings_file_managed_elsewhere_keeps_the_choice_for_the_session() {
    let books = Books::new();
    // Made by a first save, then moved away and linked back.
    choose(&books.state, "Spending", 0).await;
    let mut found = Vec::new();
    find(books.dir.path(), "ui-prefs.toml", &mut found);
    let real = books.dir.path().join("managed.toml");
    std::fs::rename(&found[0], &real).unwrap();
    std::os::unix::fs::symlink(&real, &found[0]).unwrap();
    let before = std::fs::read_to_string(&real).unwrap();

    let report = offered(&books.state, "Spending").await;
    let answer = ok(
        &books.state,
        "POST",
        "/api/custom-report/choose",
        json!({"report": report, "index": 1}),
    )
    .await;
    assert!(
        answer["kept"].as_str().unwrap().contains("symbolic link"),
        "{answer}"
    );
    assert_eq!(shown(&books.state).await["title"], "Top payees");
    assert_eq!(std::fs::read_to_string(&real).unwrap(), before);
}

#[tokio::test]
async fn an_edited_report_still_shows_the_same_chart_or_asks_again() {
    let books = Books::new();
    let state = &books.state;
    choose(state, "Spending", 1).await;
    // Its id changed: found by its title.
    books.rewrite("reports/spending.md", "id=top-payees", "id=payees");
    let now = shown(state).await;
    assert_eq!(
        (&now["title"], &now["problem"]),
        (&json!("Top payees"), &Value::Null)
    );
    // Taken out: said, with the report's name, and no other chart instead.
    let file = books.root.join("reports/spending.md");
    let text = std::fs::read_to_string(&file).unwrap();
    let from = text
        .find("```ledgeline-report\nbal expenses --pivot")
        .unwrap();
    let to = from + text[from..].find("\n```\n").unwrap() + 5;
    std::fs::write(&file, format!("{}{}", &text[..from], &text[to..])).unwrap();
    let now = shown(state).await;
    assert_eq!(now["report"], "Spending");
    assert_eq!(
        now["problem"],
        json!({"kind": "changed", "message": "That chart has changed. Choose it again."})
    );
    assert_eq!(now["block"], Value::Null);
}

#[tokio::test]
async fn every_way_there_is_no_chart_says_so() {
    let books = Books::new();
    let state = &books.state;

    // Only hledger can compute it, and Ledgeline doesn't start it for this.
    choose(state, "Spending", 4).await;
    let problem = shown(state).await["problem"].clone();
    assert_eq!(problem["kind"], "needsReporter");
    let message = problem["message"].as_str().unwrap();
    assert!(
        message.contains("Ledgeline Reporter can show it"),
        "{message}"
    );

    // No journal named, and more than one to pick from.
    choose(state, "Unfinished", 0).await;
    let now = shown(state).await;
    assert_eq!(now["problem"]["kind"], "noJournal");
    assert_eq!(now["report"], "Unfinished");

    // Something not allowed in a report: refused by the same list Reporter has.
    choose(state, "Spending", 0).await;
    books.rewrite(
        "reports/spending.md",
        "bal expenses -M -b 2026-01-01 -e 2027-01-01\n\nBar",
        "bal expenses -f /etc/passwd\n\nBar",
    );
    let now = shown(state).await;
    assert_eq!(now["problem"]["kind"], "failed", "{now}");

    // The file is gone.
    std::fs::remove_file(books.root.join("reports/spending.md")).unwrap();
    let now = shown(state).await;
    assert_eq!(
        now["problem"],
        json!({"kind": "missing", "message": "reports/spending.md isn't there any more."})
    );
    assert_eq!(now["title"], "Spending by month", "still named");
}

#[tokio::test]
async fn a_report_over_another_journal_says_which() {
    let books = Books::new();
    choose(&books.state, "Allotment club", 0).await;
    let now = shown(&books.state).await;
    assert_eq!(now["journals"], json!(["club/club.journal"]));
    assert_eq!(now["problem"], Value::Null);
    assert!(now["block"]["svg"].as_str().is_some());
}

#[tokio::test]
async fn the_desktop_browses_to_a_report_anywhere() {
    let books = Books::new();
    let elsewhere = books.dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let elsewhere = elsewhere.canonicalize().unwrap();
    let file = elsewhere.join("rent.md");
    std::fs::write(
        &file,
        "---\ntype: report\ntitle: Rent\njournal: rent.journal\n---\n\n\
         ```ledgeline-report\nbal expenses\n\nPie title=\"Rent\"\n```\n",
    )
    .unwrap();
    std::fs::write(
        elsewhere.join("rent.journal"),
        "2026-01-01 x\n    expenses:rent  $1\n    a\n",
    )
    .unwrap();
    let host = Arc::new(FakeHost::default());
    let state = &books.with_host(&host);
    let browse = || ok(state, "POST", "/api/custom-report/browse", json!({}));

    let status = ok(state, "GET", "/api/custom-report", Value::Null).await;
    assert_eq!(
        (&status["canBrowse"], &status["canOpen"]),
        (&json!(true), &json!(true))
    );
    // Cancelled.
    assert_eq!(browse().await, json!({"report": null}));
    assert_eq!(*host.asked_in.lock().unwrap(), [Some(books.root.clone())]);

    *host.pick.lock().unwrap() = Some(file.clone());
    let picked = browse().await["report"].clone();
    assert_eq!(picked["title"], "Rent");
    let verbatim = |file: &Value| file.as_str().expect("a path").starts_with(r"\\?\");
    assert!(!verbatim(&picked["file"]), "{picked}");
    let id = picked["id"].clone();
    ok(
        state,
        "POST",
        "/api/custom-report/choose",
        json!({"report": id, "index": 0}),
    )
    .await;
    let now = shown(state).await;
    assert_eq!(now["title"], "Rent");
    assert!(!verbatim(&now["file"]), "{now}");
    let settings = books.settings();
    assert!(!settings.contains(r"\\?\"), "{settings}");
    assert_eq!(now["journals"], json!(["rent.journal"]));
    assert_eq!(now["problem"], Value::Null, "{now}");

    // One of the books' own, picked instead of listed, is the same report.
    *host.pick.lock().unwrap() = Some(books.root.join("reports/spending.md"));
    let own = browse().await["report"].clone();
    assert_eq!(own["file"], "reports/spending.md");
    assert_eq!(own["id"], offered(state, "Spending").await);

    // Not a report.
    for (name, text) in [("note.md", "# A note\n"), ("rent.journal", "")] {
        let other = elsewhere.join(name);
        if !other.exists() {
            std::fs::write(&other, text).unwrap();
        }
        *host.pick.lock().unwrap() = Some(other);
        let (status, answer) = call(state, "POST", "/api/custom-report/browse", &json!({})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            answer.as_str().unwrap().contains("isn't a report"),
            "{answer}"
        );
    }

    // Without the desktop app there is nothing to browse with.
    let (status, _) = call(
        &books.state,
        "POST",
        "/api/custom-report/browse",
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn reporter_opens_at_the_report_shown() {
    let books = Books::new();
    let host = Arc::new(FakeHost::default());
    let state = &books.with_host(&host);
    let open = |state: AppState| async move {
        call(&state, "POST", "/api/custom-report/open", &json!({})).await
    };
    let (status, _) = open(state.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "nothing chosen");
    choose(state, "Spending", 0).await;
    let (status, body) = open(state.clone()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, "Ledgeline Reporter isn't installed on this Mac");

    let host = Arc::new(FakeHost {
        installed: true,
        ..FakeHost::default()
    });
    let state = &books.with_host(&host);
    let (status, body) = open(state.clone()).await;
    assert_eq!((status, body), (StatusCode::OK, json!({"done": true})));
    assert_eq!(
        *host.opened.lock().unwrap(),
        [(
            books.root.join("books.journal"),
            Some(books.root.join("reports/spending.md"))
        )]
    );
    // A browser has no window to open.
    let (status, _) = open(books.state.clone()).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn without_books_there_is_nothing_to_choose_from() {
    let empty = ledgeline_core::parse_journal("", "").expect("empty parses");
    let dir = TempDir::new().unwrap();
    let state = AppState::from_journal(&empty).with_app_dirs(AppDirs::under(dir.path()));
    assert!(shown(&state).await.is_null());
    let (status, _) = call(&state, "GET", "/api/custom-report/reports", &Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn every_custom_report_route_requires_the_token() {
    const PORT: u16 = 5098;
    let books = Books::new();
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");
    for (method, route) in [
        ("GET", ""),
        ("GET", "/workbook"),
        ("POST", "/include-chart"),
        ("GET", "/reports"),
        ("POST", "/browse"),
        ("POST", "/blocks"),
        ("POST", "/preview"),
        ("POST", "/choose"),
        ("POST", "/open"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/custom-report{route}"))
            .header(HeaderName::from_static("host"), "127.0.0.1:5098")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let status =
            router_with_security(books.state.clone(), Security::local(token.clone(), PORT))
                .oneshot(request)
                .await
                .unwrap()
                .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {route}");
    }
}
