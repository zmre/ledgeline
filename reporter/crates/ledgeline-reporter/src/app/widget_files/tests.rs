//! The widget files over the `widgets` fixture: the committed examples (which
//! the iOS app's tests read too), midnight, and what happens to a folder that
//! was written to before.
//!
//! `REPORTER_BLESS=1 cargo test -p ledgeline-reporter widget_files` rewrites
//! the examples.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ledgeline_core::ui_prefs::Favourite;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::super::folder::{OpenFolder, Target, ThemeName};
use super::*;

const TODAY: &str = "2026-12-23";
const TOMORROW: &str = "2026-12-24";
const WRITTEN: &str = "2026-12-23T14:02:11-07:00";
const LATER: &str = "2026-12-23T18:30:00-07:00";

struct Books {
    dir: TempDir,
    folder: OpenFolder,
}

impl Books {
    /// A scratch copy of the fixture, opened.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/widgets");
        let root = dir.path().join("books");
        std::fs::create_dir_all(root.join("reports")).expect("mkdir");
        for name in [
            "widgets.journal",
            "reports/kinds.md",
            "reports/edges.md",
            "reports/lost.md",
        ] {
            std::fs::copy(fixture.join(name), root.join(name)).expect("copy");
        }
        let folder = open(&root);
        Self { dir, folder }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("books")
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out/books")
    }

    /// Edit a file of the books, as the app hears of it.
    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.root().join(name), text).expect("write");
        self.folder.forget_inputs();
    }

    fn journal(&self) -> String {
        std::fs::read_to_string(self.root().join("widgets.journal")).expect("journal")
    }

    fn write_at(&self, days: &[&str], written: &str) -> WidgetFiles {
        self.write_with(days, written, &[], &[])
    }

    fn write_with(
        &self,
        days: &[&str],
        written: &str,
        pinned: &[Favourite],
        away: &[String],
    ) -> WidgetFiles {
        let days: Vec<String> = days.iter().map(ToString::to_string).collect();
        let request = Request {
            pinned,
            away,
            days: &days,
            written,
        };
        write(&self.folder, &request, &self.out()).expect("writes")
    }

    fn write(&self) -> WidgetFiles {
        self.write_at(&[TODAY, TOMORROW], WRITTEN)
    }

    fn read(&self, name: &str) -> Value {
        read(&self.out().join(name))
    }

    /// The file of the block written with `id=`.
    fn block(&self, id: &str) -> Value {
        self.read(self.block_entry(id)["file"].as_str().expect("a file"))
    }

    fn block_entry(&self, id: &str) -> Value {
        let index = self.read(INDEX);
        index["reports"]
            .as_array()
            .expect("reports")
            .iter()
            .flat_map(|r| r["blocks"].as_array().expect("blocks"))
            .find(|b| b["id"] == format!("lr-{id}"))
            .unwrap_or_else(|| panic!("no block {id}"))
            .clone()
    }

    fn tracker(&self, day: usize, account: &str) -> Value {
        let file = self.read(TRACKERS);
        file["days"][day]["trackers"]
            .as_array()
            .expect("trackers")
            .iter()
            .find(|t| t["account"] == account)
            .unwrap_or_else(|| panic!("no tracker {account}"))
            .clone()
    }

    /// Every file of the output folder, by name.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(self.out())
            .expect("out")
            .map(|entry| {
                let entry = entry.expect("entry");
                (
                    entry.file_name().into_string().expect("a name"),
                    std::fs::read(entry.path()).unwrap_or_default(),
                )
            })
            .collect()
    }
}

/// The folder at `root`, opened. MBR starts tasks on a runtime; nothing here
/// needs them, so it is dropped.
fn open(root: &Path) -> OpenFolder {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let _in = runtime.enter();
    let target = Target::of(root).expect("a folder");
    OpenFolder::open(&target, false, ThemeName::default(), None).expect("opens")
}

fn read(path: &Path) -> Value {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_slice(&bytes).expect("JSON")
}

// ---------------------------------------------------------------------------
// The committed examples
// ---------------------------------------------------------------------------

/// `block-<hash>.json` files under readable names (`block-bar.json`), and
/// `index.json` naming them so.
fn readable(books: &Books) -> BTreeMap<String, Value> {
    let mut index = books.read(INDEX);
    let mut files = BTreeMap::from([(TRACKERS.to_string(), books.read(TRACKERS))]);
    for report in index["reports"].as_array_mut().expect("reports") {
        for block in report["blocks"].as_array_mut().expect("blocks") {
            let Some(file) = block["file"].as_str().map(str::to_string) else {
                continue;
            };
            let id = block["id"].as_str().expect("an id");
            let name = format!("block-{}.json", id.trim_start_matches("lr-"));
            files.insert(name.clone(), books.read(&file));
            block["file"] = json!(name);
        }
    }
    files.insert(INDEX.to_string(), index);
    files
}

#[test]
fn the_files_are_the_examples_the_ios_tests_read() {
    let books = Books::new();
    let pinned = [
        Favourite::new("fitness:run", None, None).expect("a favourite"),
        Favourite::new("expenses:coffee", None, Some("assets:cash")).expect("a favourite"),
        Favourite::new("habits:floss", None, None).expect("a favourite"),
    ];
    books.write_with(&[TODAY, TOMORROW], WRITTEN, &pinned, &[]);
    let files = readable(&books);

    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../apple/ios/LedgelineTests/Fixtures/widgets");
    if std::env::var_os("REPORTER_BLESS").is_some() {
        std::fs::create_dir_all(&examples).expect("mkdir");
        for old in std::fs::read_dir(&examples).expect("examples") {
            let old = old.expect("entry");
            let name = old.file_name().into_string().expect("a name");
            if name.ends_with(".json") && !files.contains_key(&name) {
                std::fs::remove_file(old.path()).expect("removes");
            }
        }
        for (name, value) in &files {
            let text = serde_json::to_string_pretty(value).expect("JSON") + "\n";
            std::fs::write(examples.join(name), text).expect("writes");
        }
    }
    let committed: BTreeMap<String, Value> = std::fs::read_dir(&examples)
        .expect("the examples are committed")
        .map(|entry| entry.expect("entry"))
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
        .map(|entry| {
            let name = entry.file_name().into_string().expect("a name");
            (name, read(&entry.path()))
        })
        .collect();
    let stale: Vec<&String> = files
        .keys()
        .chain(committed.keys())
        .filter(|name| files.get(*name) != committed.get(*name))
        .collect();
    assert!(
        stale.is_empty(),
        "these examples differ (REPORTER_BLESS=1 rewrites them): {stale:?}"
    );
}

/// The same account in a second journal: both are named, and the favourite is
/// the one it was pinned as.
#[test]
fn trackers_of_one_account_in_two_journals_are_told_apart() {
    let books = Books::new();
    books.put(
        "home.journal",
        "account fitness:run  ; track:sum, unit:mi\n\n2026-12-22 loop\n    (fitness:run)  2 mi\n",
    );
    books.folder.report_root().forget_journals();
    let seen = |pin: Favourite| -> Vec<(String, Value, Value)> {
        books.write_with(&[TODAY], WRITTEN, &[pin], &[]);
        books.read(TRACKERS)["days"][0]["trackers"]
            .as_array()
            .expect("trackers")
            .iter()
            .filter(|t| t["account"] == "fitness:run" || !t["place"].is_null())
            .map(|t| {
                (
                    t["journal"].as_str().expect("a journal").to_string(),
                    t["place"].clone(),
                    t["pinned"].clone(),
                )
            })
            .collect()
    };
    let run = |journal| {
        Favourite::new("fitness:run", None, None)
            .and_then(|f| f.in_journal(journal))
            .expect("a favourite")
    };
    let (home, main) = ("home.journal".to_string(), "widgets.journal".to_string());
    for (pin, slots) in [
        (run(Some("widgets.journal")), [Value::Null, json!(1)]),
        (run(Some("home.journal")), [json!(1), Value::Null]),
        (run(None), [json!(1), Value::Null]),
    ] {
        let [first, second] = slots;
        assert_eq!(
            seen(pin),
            [
                (home.clone(), json!("home"), first),
                (main.clone(), json!("widgets"), second)
            ]
        );
    }
}

#[test]
fn a_block_has_a_file_or_says_why_not() {
    let books = Books::new();
    let written = books.write();
    let index = books.read(INDEX);
    let blocks: Vec<&Value> = index["reports"]
        .as_array()
        .expect("reports")
        .iter()
        .flat_map(|r| r["blocks"].as_array().expect("blocks"))
        .collect();
    let mut kinds = Vec::new();
    for block in &blocks {
        assert_ne!(
            block["file"].is_null(),
            block["unavailable"].is_null(),
            "{block}"
        );
        if let Some(file) = block["file"].as_str() {
            assert!(is_block_file(file), "{file}");
            assert_eq!(books.read(file)["id"], block["id"]);
            kinds.push(block["kind"].as_str().expect("a kind"));
        }
    }
    assert_eq!(written.blocks, kinds.len());
    for kind in [
        "value", "change", "average", "top", "bar", "line", "goal", "streak", "calendar",
    ] {
        assert!(kinds.contains(&kind), "no {kind}: {kinds:?}");
    }
    assert_eq!(
        blocks.iter().filter(|b| b["file"].is_null()).count(),
        2,
        "the pie and the table"
    );
    assert_eq!(written.trackers, 5);
}

// ---------------------------------------------------------------------------
// Days
// ---------------------------------------------------------------------------

#[test]
fn a_check_done_today_is_not_yet_done_tomorrow() {
    let books = Books::new();
    books.write();
    let (today, tomorrow) = (
        books.tracker(0, "habits:floss"),
        books.tracker(1, "habits:floss"),
    );
    assert_eq!(today["done"], true, "{today}");
    assert_eq!(today["today"], "done");
    assert_eq!(tomorrow["done"], false, "{tomorrow}");
    assert_eq!(tomorrow["today"], Value::Null);
    assert_eq!(tomorrow["dots"][6]["day"], TOMORROW);
    assert_eq!(tomorrow["dots"][6]["state"], "notYet");
    assert_eq!(tomorrow["dots"][5]["state"], "done");
    assert_eq!(today["streak"], tomorrow["streak"], "still intact");
    assert_eq!(today["streak"]["current"], 9);

    // The report's own streak agrees.
    let block = books.block("streak");
    let row = |day: usize| block["days"][day]["figures"][0]["rows"][0].clone();
    assert_eq!(row(0)["count"], 9);
    assert_eq!(row(1)["count"], 9);
    let last = |day: usize| row(day)["dots"].as_array().expect("dots").last().cloned();
    assert_eq!(last(0), Some(json!("done")));
    assert_eq!(last(1), Some(json!("notYet")));
}

#[test]
fn a_new_year_starts_on_its_own_day() {
    let books = Books::new();
    let text = std::fs::read_to_string(books.root().join("reports/edges.md")).expect("report");
    books.put(
        "reports/edges.md",
        &format!(
            "{text}\n```ledgeline-report\nbal expenses:rent -b \"this year\"\n\nValue\n  \
             id=year\n```\n"
        ),
    );
    books.write_at(&["2026-12-31", "2027-01-01"], WRITTEN);
    let block = books.block("year");
    assert_eq!(block["days"][0]["figures"][0]["value"], "$5,800.00");
    let after = &block["days"][1];
    assert_ne!(after["figures"][0]["value"], "$5,800.00", "{after}");
}

// ---------------------------------------------------------------------------
// Failures
// ---------------------------------------------------------------------------

#[test]
fn a_journal_that_cant_be_read_affects_only_its_own_blocks() {
    let books = Books::new();
    books.write();
    let lost = books.block("lost");
    for day in lost["days"].as_array().expect("days") {
        let problem = day["problem"].as_str().expect("a problem");
        assert!(problem.contains("gone.journal"), "{problem}");
        assert!(!problem.contains("hledger"), "{problem}");
        assert_eq!(day["figures"], json!([]));
    }
    let fine = books.block("value");
    assert_eq!(fine["days"][0]["problem"], Value::Null);
    assert_eq!(books.read(TRACKERS)["problem"], Value::Null);

    // The books themselves break: those blocks and the trackers say so, and
    // the files are still written.
    books.put("widgets.journal", "2026-13-45 not a date\n    nowhere\n");
    books.write_at(&[TODAY, TOMORROW], LATER);
    let broken = books.block("value");
    let problem = broken["days"][0]["problem"].as_str().expect("a problem");
    assert!(problem.contains("widgets.journal"), "{problem}");
    assert!(!problem.contains("hledger"), "{problem}");
    let trackers = books.read(TRACKERS);
    assert!(trackers["problem"].is_string(), "{trackers}");
    assert_eq!(trackers["days"][1]["trackers"], json!([]));
}

#[test]
fn a_block_with_nothing_to_draw_says_so() {
    let books = Books::new();
    books.write();
    let empty = books.block("empty");
    assert_eq!(empty["days"][0]["problem"], "No data");
    assert_eq!(empty["days"][0]["figures"], json!([]));
    let two = books.block("two");
    assert_eq!(two["days"][0]["figures"][0]["kind"], "value");
    assert_eq!(two["days"][0]["figures"][1]["kind"], "bar");
}

#[test]
fn a_block_that_isnt_valid_says_why_and_the_rest_are_drawn() {
    let books = Books::new();
    let text = std::fs::read_to_string(books.root().join("reports/edges.md")).expect("report");
    books.put(
        "reports/edges.md",
        &format!("{text}\n```ledgeline-report\nbal --no-such-option\n\nValue\n  id=wrong\n```\n"),
    );
    books.write();
    let wrong = books.block("wrong");
    assert!(wrong["days"][0]["problem"].is_string(), "{wrong}");
    assert_eq!(books.block("two")["days"][0]["problem"], Value::Null);
}

#[test]
fn a_panic_is_a_problem_in_words() {
    let caught = guarded::<()>(|| panic!("a bug, on purpose"));
    assert_eq!(caught, Err("This couldn't be worked out.".to_string()));
}

// ---------------------------------------------------------------------------
// The output folder
// ---------------------------------------------------------------------------

#[test]
fn what_hasnt_changed_is_not_written_again() {
    let books = Books::new();
    let first = books.write();
    let before = books.files();
    assert_eq!(
        first.changed.iter().cloned().collect::<BTreeSet<_>>(),
        before.keys().cloned().collect(),
        "every file, and nothing else is left behind"
    );
    let again = books.write_at(&[TODAY, TOMORROW], LATER);
    assert_eq!(again.changed, Vec::<String>::new());
    assert_eq!(books.files(), before, "`written` alone is no change");
    assert_eq!(
        (again.blocks, again.trackers),
        (first.blocks, first.trackers)
    );

    // One more entry: only what shows it, and the index's time.
    books.put(
        "widgets.journal",
        &format!(
            "{}\n2026-12-23 cafe\n    expenses:coffee  $4.50\n    assets:cash\n",
            books.journal()
        ),
    );
    let logged = books.write_at(&[TODAY, TOMORROW], LATER);
    let name = |id: &str| {
        books.block_entry(id)["file"]
            .as_str()
            .expect("a file")
            .to_string()
    };
    assert!(logged.changed.contains(&name("change")), "{logged:?}");
    assert!(logged.changed.contains(&INDEX.to_string()));
    assert!(!logged.changed.contains(&name("streak")), "{logged:?}");
    assert!(!logged.changed.contains(&TRACKERS.to_string()));
    assert_eq!(books.read(INDEX)["written"], LATER);
}

#[test]
fn a_new_day_is_a_change() {
    let books = Books::new();
    books.write();
    let next = books.write_at(&[TOMORROW, "2026-12-25"], LATER);
    assert!(next.changed.contains(&INDEX.to_string()));
    assert_eq!(books.read(INDEX)["today"], TOMORROW);
    assert_eq!(books.tracker(0, "habits:floss")["done"], false);
}

#[test]
fn only_files_written_here_are_deleted() {
    let books = Books::new();
    let first = books.write();
    let out = books.out();
    let foreign = [
        "notes.txt",
        "block-readable.json",
        "block-0123456789abcdef.json.bak",
        "block-0123456789ABCDEF.json",
        "xblock-0123456789abcdef.json",
    ];
    for name in foreign {
        std::fs::write(out.join(name), "mine").expect("write");
    }
    std::fs::create_dir(out.join("block-00000000000000aa.json")).expect("a folder");
    std::fs::write(out.join("block-00000000000000bb.json"), "{}").expect("write");
    let gone = books.block_entry("two")["file"]
        .as_str()
        .expect("a file")
        .to_string();
    std::fs::remove_file(books.root().join("reports/edges.md")).expect("removes");

    let next = books.write();
    let files = books.files();
    for name in foreign {
        assert_eq!(
            files.get(name).map(Vec::as_slice),
            Some(&b"mine"[..]),
            "{name}"
        );
    }
    assert!(out.join("block-00000000000000aa.json").is_dir());
    assert!(!files.contains_key("block-00000000000000bb.json"));
    assert!(!files.contains_key(&gone));
    assert!(next.changed.contains(&gone), "{next:?}");
    assert_eq!(next.blocks, first.blocks - 2);
}

#[test]
fn a_report_not_on_the_device_keeps_its_files() {
    let books = Books::new();
    let first = books.write();
    let entry = books.block_entry("two");
    std::fs::remove_file(books.root().join("reports/edges.md")).expect("removes");
    let away = ["reports/edges.md".to_string()];
    let next = books.write_with(&[TODAY, TOMORROW], LATER, &[], &away);
    assert_eq!(next.changed, Vec::<String>::new());
    assert_eq!(next.blocks, first.blocks);
    assert_eq!(books.block_entry("two"), entry);
    assert_eq!(books.block("two")["title"], "Miles");
}

#[test]
fn a_file_that_isnt_ours_to_read_is_replaced() {
    let books = Books::new();
    books.write();
    let before = books.files();
    std::fs::write(books.out().join(INDEX), "not JSON").expect("write");
    std::fs::write(books.out().join(TRACKERS), "{").expect("write");
    books.write();
    assert_eq!(books.files(), before);
}

#[test]
fn a_folder_that_cant_be_written_is_an_error() {
    let books = Books::new();
    let file = books.dir.path().join("file");
    std::fs::write(&file, "").expect("write");
    let request = Request {
        pinned: &[],
        away: &[],
        days: &[TODAY.to_string()],
        written: WRITTEN,
    };
    let error = write(&books.folder, &request, &file.join("out")).expect_err("not a folder");
    assert!(error.starts_with("out: "), "{error}");
}

#[test]
fn books_with_no_reports_or_journals_are_empty_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    std::fs::create_dir_all(&root).expect("mkdir");
    let folder = open(&root);
    let out = dir.path().join("out");
    let request = Request {
        pinned: &[],
        away: &[],
        days: &[TODAY.to_string()],
        written: WRITTEN,
    };
    let written = write(&folder, &request, &out).expect("writes");
    assert_eq!((written.blocks, written.trackers), (0, 0));
    assert_eq!(read(&out.join(INDEX))["reports"], json!([]));
    assert_eq!(
        read(&out.join(TRACKERS))["problem"],
        "There is no journal in this folder yet."
    );
}

#[test]
fn work_done_in_parallel_keeps_its_order() {
    assert_eq!(
        in_parallel(50, |at| at * 2),
        (0..50).map(|at| at * 2).collect::<Vec<_>>()
    );
    assert_eq!(in_parallel(0, |at| at), Vec::<usize>::new());
}

#[test]
fn a_block_file_is_named_by_its_report_and_id() {
    let name = block_file("reports/a.md", "lr-1");
    assert!(is_block_file(&name), "{name}");
    assert_eq!(name, block_file("reports/a.md", "lr-1"));
    assert_ne!(name, block_file("reports/b.md", "lr-1"));
    assert_ne!(name, block_file("reports/a.md", "lr-2"));
}
