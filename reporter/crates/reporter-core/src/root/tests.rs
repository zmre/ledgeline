use ledgeline_core::vault::{LocalVault, MemVault};

use super::*;

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("a vault path")
}

fn frontmatter(journals: &[&str]) -> Frontmatter {
    Frontmatter {
        journals: journals.iter().map(|s| (*s).to_string()).collect(),
        ..Frontmatter::default()
    }
}

const TXN: &str = "2026-01-01 x\n    (a)  1\n";

fn books() -> MemVault {
    MemVault::new()
        .with_file(
            "all.journal",
            "include money.journal\ninclude habits/days.timedot\n",
        )
        .with_file("money.journal", TXN)
        .with_file("habits/days.timedot", "2026-01-01\nhabits:read  1\n")
        .with_file("reports/r.md", "---\ntype: report\n---\n")
        .with_file("shared/x.args", "-M\n")
}

#[test]
fn frontmatter_entries_resolve_from_the_report_or_the_root() {
    let root = ReportRoot::new(Box::new(books()));
    let report = vp("reports/r.md");
    let resolved = root
        .resolve_journals(&report, &frontmatter(&["../money.journal", "/all.journal"]))
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("money.journal"), vp("all.journal")]);
    assert_eq!(resolved.source, JournalSource::Frontmatter);
}

#[test]
fn bad_frontmatter_entries_say_why() {
    let root = ReportRoot::new(Box::new(books()));
    let report = vp("reports/r.md");
    let why = |entry: &str| match root.resolve_journals(&report, &frontmatter(&[entry])) {
        Err(InputsError::BadEntry { why, .. }) => why,
        other => panic!("{entry}: {other:?}"),
    };
    // An in-memory vault, like a phone's, follows nothing out of the folder.
    for entry in ["../../elsewhere/x.journal", "~/books.journal"] {
        let reason = why(entry);
        // On Windows the in-memory vault's `/`-rooted paths have no drive, so
        // a path out of it can't be placed at all: refused either way.
        let placed_nowhere = cfg!(windows) && reason.contains("not a path Ledgeline can read");
        assert!(
            reason.contains("outside the report folder") || placed_nowhere,
            "{entry}: {reason}"
        );
    }
    assert!(why("//server/share/x.journal").contains("network or device path"));
    assert!(why("/.git/x.journal").contains("hidden location"));
    assert!(why("../shared/x.args").contains("must end in"));
    assert!(why("../missing.journal").contains("was not found"));
    assert!(why("").contains("empty"));
}

#[test]
fn the_only_standalone_journal_is_the_fallback() {
    let root = ReportRoot::new(Box::new(books()));
    assert_eq!(*root.standalone_journals(), [vp("all.journal")]);
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("all.journal")]);
    assert_eq!(resolved.source, JournalSource::OnlyStandalone);
}

#[test]
fn a_journal_added_later_is_found_once_the_journals_are_forgotten() {
    // A folder opened before its journal existed kept saying "none was found".
    let root = ReportRoot::new(Box::new(
        MemVault::new().with_file("reports/r.md", "---\ntype: report\n---\n"),
    ));
    assert!(root.standalone_journals().is_empty());
    root.vault()
        .write_atomic(&vp("main.journal"), TXN.as_bytes())
        .expect("written");
    assert!(
        root.standalone_journals().is_empty(),
        "kept until forgotten"
    );
    root.forget_journals();
    assert_eq!(*root.standalone_journals(), [vp("main.journal")]);
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("main.journal")]);
}

#[test]
fn ledgeline_toml_wins_over_the_only_standalone_journal() {
    // Patrick, 2026-12-07: an explicit setting beats a guess.
    let vault = books()
        .with_file("other.txt", "")
        .with_file("ledgeline.toml", "[reporter]\njournal = \"all.journal\"\n");
    let root = ReportRoot::new(Box::new(vault));
    assert_eq!(*root.standalone_journals(), [vp("all.journal")]);
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.source, JournalSource::Settings);
}

#[test]
fn several_standalone_journals_need_a_choice_or_ledgeline_toml() {
    let vault = books().with_file("other.journal", TXN);
    let root = ReportRoot::new(Box::new(vault));
    match root.resolve_journals(&vp("reports/r.md"), &Frontmatter::default()) {
        Err(error @ InputsError::NoJournal { .. }) => {
            let text = error.to_string();
            assert!(text.contains("all.journal, other.journal"), "{text}");
            assert!(text.contains("journal:"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    let vault = books().with_file("other.journal", TXN).with_file(
        "ledgeline.toml",
        "[reporter]\njournal = \"other.journal\"\n",
    );
    let root = ReportRoot::new(Box::new(vault));
    let resolved = root
        .resolve_journals(&vp("reports/r.md"), &Frontmatter::default())
        .expect("resolved");
    assert_eq!(resolved.paths, [vp("other.journal")]);
    assert_eq!(resolved.source, JournalSource::Settings);
}

#[test]
fn a_broken_ledgeline_toml_is_reported_only_when_needed() {
    let vault = books()
        .with_file("other.journal", TXN)
        .with_file("ledgeline.toml", "[reporter\n");
    let root = ReportRoot::new(Box::new(vault));
    assert!(matches!(
        root.resolve_journals(&vp("reports/r.md"), &Frontmatter::default()),
        Err(InputsError::Settings(_))
    ));
    // Not consulted when the report names its journal.
    assert!(
        root.resolve_journals(&vp("reports/r.md"), &frontmatter(&["/other.journal"]))
            .is_ok()
    );
}

#[test]
fn no_journal_at_all() {
    let root = ReportRoot::new(Box::new(MemVault::new().with_file("r.md", "")));
    let error = root
        .resolve_journals(&vp("r.md"), &Frontmatter::default())
        .expect_err("nothing to read");
    assert!(error.to_string().contains("none was found"), "{error}");
}

#[test]
fn preflight_records_every_source_with_its_fingerprint() {
    let root = ReportRoot::new(Box::new(books()));
    let inputs = root.preflight(&[vp("all.journal")]).expect("passes");
    let paths: Vec<&str> = inputs.sources().iter().map(|s| s.path.as_str()).collect();
    assert_eq!(
        paths,
        ["all.journal", "money.journal", "habits/days.timedot"]
    );
    assert!(inputs.sources().iter().all(|s| !s.revision.is_empty()));
    assert_eq!(
        inputs.local_files(),
        None,
        "an in-memory vault has no local files"
    );
}

const RULES: &str = "fields date, description, amount\naccount1 a\n";

// hledger reads CSV data and rules files, and a rules file's `source | CMD`
// runs a shell command. So the pre-flight refuses any journal that reaches
// such a rule, by every way hledger would reach the file.
#[test]
fn preflight_refuses_a_rules_file_with_a_command_however_it_is_reached() {
    let evil = format!("source | touch canary\n{RULES}");
    for include in [
        "include evil.rules",
        "include EVIL.RULES",
        "include data.csv",
        "include Data.Tsv",
        "include csv:data.txt",
        "include nested.csv",
        "include *.rules",
        "include sub/*",
        "include **/*.csv",
    ] {
        let vault = MemVault::new()
            .with_file("main.journal", format!("{TXN}\n{include}\n"))
            .with_file("evil.rules", evil.as_str())
            .with_file("EVIL.RULES", evil.as_str())
            .with_file("data.csv", "2026-01-01,x,1\n")
            .with_file("data.csv.rules", evil.as_str())
            .with_file("Data.Tsv", "2026-01-01\tx\t1\n")
            .with_file("Data.Tsv.rules", evil.as_str())
            .with_file("data.txt", "2026-01-01,x,1\n")
            .with_file("data.txt.rules", evil.as_str())
            .with_file("nested.csv", "2026-01-01,x,1\n")
            .with_file("nested.csv.rules", "include evil.rules\n")
            .with_file("sub/a.journal", TXN)
            .with_file("sub/evil.RULES", evil.as_str())
            .with_file("sub/deep/data.csv", "2026-01-01,x,1\n")
            .with_file("sub/deep/data.csv.rules", evil.as_str());
        let root = ReportRoot::new(Box::new(vault));
        let (refusal, text) = refusal(root.preflight(&[vp("main.journal")]));
        assert_eq!(refusal, None, "{include}");
        assert!(text.contains("never runs a command"), "{include}: {text}");
        assert!(!text.contains("canary"), "{include}: {text}");
    }
}

// Data the native parse can't read, hledger must not read either: it refuses
// the journal too, or it would read what nobody checked.
#[test]
fn preflight_refuses_csv_data_it_could_not_read() {
    for (include, why) in [
        ("include gone.csv", "gone.csv was not found"),
        ("include bare.csv", "bare.csv.rules, which was not found"),
        ("include rules:ok.rules", "hledger reads no such prefix"),
        ("include CSV:ok.csv", "hledger reads no such prefix"),
        ("include .hid/ok.csv", "hidden entry"),
        ("include none/*.tsv", "No files were matched by"),
        ("include sourceless.rules", "names no data"),
    ] {
        let vault = MemVault::new()
            .with_file("main.journal", format!("{TXN}\n{include}\n"))
            .with_file("bare.csv", "2026-01-01,x,1\n")
            .with_file("sourceless.rules", RULES)
            .with_file("ok.csv", "2026-01-01,x,1\n")
            .with_file("ok.csv.rules", RULES)
            .with_file(".hid/ok.csv", "2026-01-01,x,1\n")
            .with_file(".hid/ok.csv.rules", RULES);
        let root = ReportRoot::new(Box::new(vault));
        let (refusal, text) = refusal(root.preflight(&[vp("main.journal")]));
        assert_eq!(refusal, None, "{include}");
        assert!(text.contains(why), "{include}: {text}");
        assert!(text.contains("main.journal:4"), "{include}: {text}");
    }
}

// The files hledger converts are the ones the native parse did, so all of
// them are what a cached result depends on.
#[test]
fn preflight_reads_csv_data_and_stamps_every_file_it_came_from() {
    let vault = MemVault::new()
        .with_file("main.journal", "include data/*\ninclude latest.rules\n")
        .with_file("data/a.journal", TXN)
        .with_file("data/b.csv", "2026-01-02,x,1\n")
        .with_file("data/b.csv.rules", "include ../common.rules\n")
        .with_file("common.rules", RULES)
        .with_file("latest.rules", format!("source ./new.csv\n{RULES}"))
        .with_file("new.csv", "2026-01-03,y,2\n");
    // `data/*` matches the rules file beside the data too, which hledger
    // refuses for naming no data.
    let root = ReportRoot::new(Box::new(vault));
    let (_, text) = refusal(root.preflight(&[vp("main.journal")]));
    assert!(text.contains("data/b.csv.rules names no data"), "{text}");

    let vault = MemVault::new()
        .with_file("main.journal", "include data/*.csv\ninclude latest.rules\n")
        .with_file("data/b.csv", "2026-01-02,x,1\n")
        .with_file("data/b.csv.rules", "include ../common.rules\n")
        .with_file("common.rules", RULES)
        .with_file("latest.rules", format!("source ./new.csv\n{RULES}"))
        .with_file("new.csv", "2026-01-03,y,2\n");
    let inputs = ReportRoot::new(Box::new(vault))
        .preflight(&[vp("main.journal")])
        .expect("reads");
    let dates: Vec<&str> = inputs.parsed()[0]
        .journal
        .transactions
        .iter()
        .map(|t| t.date.as_str())
        .collect();
    assert_eq!(dates, ["2026-01-02", "2026-01-03"]);
    let mut stamped: Vec<&str> = inputs.sources().iter().map(|s| s.path.as_str()).collect();
    stamped.sort_unstable();
    assert_eq!(
        stamped,
        [
            "common.rules",
            "data/b.csv",
            "data/b.csv.rules",
            "latest.rules",
            "main.journal",
            "new.csv"
        ]
    );
    assert!(inputs.sources().iter().all(|s| !s.revision.is_empty()));
}

// hledger follows a link a wildcard matches, and so does the parse, so a
// command behind one is found first. What only hledger would read (a link the
// guards refuse, a name no vault path can hold) is refused.
#[cfg(unix)]
#[test]
fn preflight_refuses_what_a_wildcard_would_show_only_hledger() {
    let o = Outside::new();
    o.write("books/ok.csv", "2026-01-01,x,1\n");
    o.write("books/ok.csv.rules", RULES);
    o.write("books/main.journal", "include *.csv\n");
    o.root().preflight(&[vp("main.journal")]).expect("reads");

    o.write("shared/linked.csv", "2026-01-01,x,1\n");
    o.link("books/linked.csv", "../shared/linked.csv");
    o.write("books/linked.csv.rules", RULES);
    let inputs = o.root().preflight(&[vp("main.journal")]).expect("reads");
    assert_eq!(inputs.parsed()[0].journal.transactions.len(), 2);

    let evil = format!("source | touch canary\n{RULES}");
    o.write("shared/evil.rules", &evil);
    std::fs::remove_file(o.path("books/linked.csv.rules")).expect("remove");
    o.link("books/linked.csv.rules", "../shared/evil.rules");
    let (_, text) = refusal(o.root().preflight(&[vp("main.journal")]));
    assert!(!text.contains("canary"), "{text}");
    std::fs::remove_file(o.path("books/linked.csv")).expect("unlink");

    o.write(".hidden/x.csv", "2026-01-01,x,1\n");
    o.link("books/hidden.csv", "../.hidden/x.csv");
    let (_, text) = refusal(o.root().preflight(&[vp("main.journal")]));
    assert!(text.contains("main.journal:1"), "{text}");
    assert!(text.contains("hidden location"), "{text}");
    std::fs::remove_file(o.path("books/hidden.csv")).expect("unlink");

    o.write("books/a\\b.csv", "2026-01-01,x,1\n");
    let (_, text) = refusal(o.root().preflight(&[vp("main.journal")]));
    assert!(text.contains("a\\b.csv"), "{text}");
}

// hledger is given the file the link leads to, and picks how to read it by
// its extension.
#[cfg(unix)]
#[test]
fn a_journal_that_links_to_a_rules_file_is_refused() {
    let o = Outside::new();
    let evil = "comment\nsource | touch canary\n";
    o.write("books/evil.rules", evil);
    o.write("shared/evil.rules", evil);
    o.link("books/in.journal", "evil.rules");
    o.link("books/out.journal", "../shared/evil.rules");
    let root = o.root();
    for name in ["in.journal", "out.journal"] {
        let journals = root
            .resolve_journals(&vp("r.md"), &frontmatter(&[name]))
            .expect("a link to a file");
        let (_, text) = refusal(root.preflight(&journals.paths));
        assert!(text.contains("not a journal"), "{name}: {text}");
    }
}

/// A temp folder with `books/` (the root) beside `shared/`, `home/` (the
/// `~` the vault expands, never the real one) and `.hidden/`.
struct Outside {
    dir: tempfile::TempDir,
}

impl Outside {
    fn new() -> Self {
        // Not tempfile's default `.tmp…` name: a hidden folder above both
        // the root and its neighbours is allowed, but needn't be in play.
        let dir = tempfile::Builder::new()
            .prefix("reporter-outside")
            .tempdir()
            .expect("tempdir");
        for sub in ["books", "shared", "home", ".hidden"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("mkdir");
        }
        Self { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.path(rel), text).expect("write");
    }

    #[cfg(unix)]
    fn link(&self, rel: &str, target: impl AsRef<Path>) {
        std::os::unix::fs::symlink(target, self.path(rel)).expect("symlink");
    }

    /// The root as [`ReportRoot::local`] builds it, with `~` pinned (to its
    /// canonical spelling, as a real home is: macOS' temp folder is `/var`,
    /// a link to `/private/var`).
    fn root(&self) -> ReportRoot {
        ReportRoot::new(Box::new(
            LocalVault::new(self.path("books"))
                .following_links_out()
                .with_home_dir(self.canonical("home")),
        ))
    }

    /// Canonical, without Windows' `\\?\` verbatim prefix (`dunce`): a
    /// real home folder never has it, and the include guards read it as a
    /// device path.
    fn canonical(&self, rel: &str) -> PathBuf {
        dunce::canonicalize(self.path(rel)).expect("canonical")
    }
}

const SECRET: &str = "SECRET-LINE-NOT-A-JOURNAL";

fn refusal(result: Result<Inputs, InputsError>) -> (Option<IncludeRefusal>, String) {
    match result {
        Err(error @ InputsError::Refused { .. }) => {
            let text = error.to_string();
            // Said only by a build that could have run hledger.
            assert_eq!(
                text.contains("did not run"),
                cfg!(feature = "hledger"),
                "{text}"
            );
            match error {
                InputsError::Refused { refusal, .. } => (refusal, text),
                _ => unreachable!(),
            }
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn includes_out_of_the_root_are_followed_as_ledgeline_follows_them() {
    let books = Outside::new();
    books.write("shared/rates.journal", TXN);
    books.write("home/notes.journal", TXN);
    books.write(
        "books/main.journal",
        &format!("include ../shared/rates.journal\ninclude ~/notes.journal\n{TXN}"),
    );
    let root = books.root();
    let inputs = root.preflight(&[vp("main.journal")]).expect("passes");
    assert_eq!(inputs.sources().len(), 3);
    assert_eq!(
        inputs.outside_files(),
        ["../shared/rates.journal", "../home/notes.journal"]
    );
    // hledger's stderr names them as the notice does.
    let shared = books.canonical("shared/rates.journal");
    assert_eq!(
        inputs
            .redactor()
            .apply(&format!("{}:1: x", shared.display())),
        "../shared/rates.journal:1: x"
    );
}

#[test]
fn includes_into_hidden_system_or_network_places_are_refused_and_say_why() {
    let books = Outside::new();
    books.write(".hidden/x.journal", &format!("{SECRET}\n"));
    for (name, include, expected, words) in [
        (
            "hidden.journal",
            "include ../.hidden/x.journal",
            IncludeRefusal::Hidden,
            "hidden location",
        ),
        (
            "etc.journal",
            &*format!("include {}etc/hosts", "../".repeat(40)),
            IncludeRefusal::System,
            "system location",
        ),
        (
            "absolute.journal",
            "include /etc/hosts",
            IncludeRefusal::System,
            "system location",
        ),
        (
            "network.journal",
            "include //server/share/x.journal",
            IncludeRefusal::Network,
            "network or device path",
        ),
    ]
    .into_iter()
    // `/etc` is a system folder only where there is one: on Windows it is an
    // ordinary (missing) path, and C:\Windows has its own core tests.
    .filter(|(name, ..)| cfg!(unix) || !matches!(*name, "etc.journal" | "absolute.journal"))
    {
        books.write(&format!("books/{name}"), &format!("{include}\n{TXN}"));
        let (refusal, text) = refusal(books.root().preflight(&[vp(name)]));
        assert_eq!(refusal, Some(expected), "{name}: {text}");
        assert!(text.contains(words), "{name}: {text}");
        assert!(!text.contains("on this device"), "desktop wording: {text}");
        assert!(!text.contains(SECRET), "{text}");
        let root = books.canonical("books");
        assert!(!text.contains(&*root.to_string_lossy()), "{text}");
    }
}

#[test]
fn a_journal_entry_may_name_a_journal_outside_the_root() {
    let books = Outside::new();
    std::fs::create_dir_all(books.path("books/reports")).expect("mkdir");
    books.write("shared/x.journal", &format!("include y.journal\n{TXN}"));
    books.write("shared/y.journal", TXN);
    books.write("home/z.journal", TXN);
    let root = books.root();
    let report = vp("reports/r.md");
    let resolved = root
        .resolve_journals(
            &report,
            &frontmatter(&["../../shared/x.journal", "~/z.journal"]),
        )
        .expect("resolved");
    let inputs = root.preflight(&resolved.paths).expect("passes");
    assert_eq!(
        inputs.outside_files(),
        [
            "../shared/x.journal",
            "../shared/y.journal",
            "../home/z.journal"
        ]
    );
    // hledger gets them by absolute path (verbatim `\\?\` on Windows, which
    // hledger reads; compared in the plain spelling here).
    let local: Option<Vec<PathBuf>> = inputs.local_files().map(|files| {
        files
            .iter()
            .map(|f| dunce::simplified(f).to_path_buf())
            .collect()
    });
    assert_eq!(
        local,
        Some(vec![
            books.canonical("shared/x.journal"),
            books.canonical("home/z.journal")
        ])
    );
    // Root-relative (`/`) still means the root; `../` from there leaves it.
    assert!(
        root.resolve_journals(&report, &frontmatter(&["/../shared/x.journal"]))
            .is_ok()
    );

    let why = |entry: &str| match root.resolve_journals(&report, &frontmatter(&[entry])) {
        Err(InputsError::BadEntry { why, refusal, .. }) => (why, refusal),
        other => panic!("{entry}: {other:?}"),
    };
    assert_eq!(
        why("../../.hidden/x.journal").1,
        Some(IncludeRefusal::Hidden)
    );
    // `/etc` is a system folder only on Unix (on Windows it's C:\etc).
    if cfg!(unix) {
        let (text, refused) = why(&format!("{}etc/hosts.journal", "../".repeat(40)));
        assert_eq!(refused, Some(IncludeRefusal::System), "{text}");
        assert!(text.contains("system folder"), "{text}");
    }
    assert_eq!(
        why("//server/share/x.journal").1,
        Some(IncludeRefusal::Network)
    );
    assert!(
        why("../../shared/missing.journal")
            .0
            .contains("was not found")
    );
    assert!(why("../../shared").0.contains("must end in"));
}

#[test]
fn an_outside_journal_keeps_its_text_out_of_errors() {
    let books = Outside::new();
    books.write("shared/bad.journal", &format!("{SECRET}\n"));
    let root = books.root();
    let resolved = root
        .resolve_journals(&vp("r.md"), &frontmatter(&["../shared/bad.journal"]))
        .expect("resolved");
    let (_, text) = refusal(root.preflight(&resolved.paths));
    assert!(text.contains("its text is not shown"), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_journal_out_of_the_root_is_read_by_the_links_name() {
    let books = Outside::new();
    books.write("shared/x.journal", TXN);
    books.link("books/link.journal", books.path("shared/x.journal"));
    books.write(
        "books/main.journal",
        &format!("include link.journal\n{TXN}"),
    );
    let root = books.root();
    let inputs = root.preflight(&[vp("main.journal")]).expect("passes");
    assert_eq!(inputs.outside_files(), ["link.journal"]);
    let resolved = root
        .resolve_journals(&vp("r.md"), &frontmatter(&["link.journal"]))
        .expect("a link out as the journal itself");
    assert_eq!(resolved.paths, [vp("link.journal")]);
    let inputs = root.preflight(&resolved.paths).expect("passes");
    assert_eq!(inputs.outside_files(), ["link.journal"]);
}

#[cfg(unix)]
#[test]
fn an_inside_only_root_refuses_every_way_out() {
    let books = Outside::new();
    books.write("shared/x.journal", TXN);
    books.link("books/link.journal", books.path("shared/x.journal"));
    books.link("books/linked", books.path("shared"));
    let root = ReportRoot::local_inside_only(&books.path("books"));
    let absolute = books.path("shared/x.journal").display().to_string();
    for entry in [
        "../shared/x.journal",
        "~/x.journal",
        "link.journal",
        "linked/x.journal",
    ] {
        match root.resolve_journals(&vp("r.md"), &frontmatter(&[entry])) {
            Err(InputsError::BadEntry { refusal, .. }) => {
                assert_eq!(refusal, Some(IncludeRefusal::NotFollowed), "{entry}");
            }
            other => panic!("{entry}: {other:?}"),
        }
    }
    for include in [
        "../shared/x.journal",
        "../shared/*.journal",
        absolute.as_str(),
        "~/x.journal",
        "link.journal",
        "linked/x.journal",
    ] {
        books.write("books/main.journal", &format!("include {include}\n{TXN}"));
        let (refusal, text) = refusal(root.preflight(&[vp("main.journal")]));
        assert_eq!(
            refusal,
            Some(IncludeRefusal::NotFollowed),
            "{include}: {text}"
        );
    }
    books.write("books/main.journal", TXN);
    let inputs = root.preflight(&[vp("main.journal")]).expect("passes");
    assert!(inputs.outside_files().is_empty());
}

#[cfg(unix)]
#[test]
fn templates_and_args_files_are_not_read_through_a_folder_linked_out() {
    let books = Outside::new();
    books.write("shared/t.html", "<p>theirs</p>");
    books.write("shared/a.args", "bal\n");
    books.link("books/linked", books.path("shared"));
    std::fs::create_dir(books.path("books/own")).expect("mkdir");
    books.write("books/own/t.html", "<p>ours</p>");
    books.write("books/own/a.args", "bal\n");
    books.link("books/alias", "own");
    for root in [
        books.root(),
        ReportRoot::local_inside_only(&books.path("books")),
    ] {
        let template = |file: &str| root.template_source(&vp("r.md"), file);
        let args = |file: &str| {
            let path = ArgsPath::resolve(file, "").expect("a path in the root");
            root.args(&vp("r.md")).read_args(&path)
        };
        let error = template("/linked/t.html").expect_err("refused").to_string();
        assert!(error.contains("through a link"), "{error}");
        let error = args("/linked/a.args").expect_err("refused");
        assert!(error.contains("through a link"), "{error}");
        // A link that stays inside is fine.
        assert_eq!(template("/alias/t.html").as_deref(), Ok("<p>ours</p>"));
        assert_eq!(args("/alias/a.args").as_deref(), Ok("bal\n"));
    }
}

#[cfg(unix)]
#[test]
fn links_into_hidden_or_system_places_are_refused() {
    let books = Outside::new();
    books.write(".hidden/x.journal", TXN);
    books.link("books/hidden.journal", books.path(".hidden/x.journal"));
    books.link("books/hosts.journal", "/etc/hosts");
    // A chain whose middle hop is a system folder.
    books.link("shared/hop.journal", "/etc/hosts");
    books.link("books/hop.journal", books.path("shared/hop.journal"));
    let root = books.root();
    for (entry, expected) in [
        ("hidden.journal", IncludeRefusal::Hidden),
        ("hosts.journal", IncludeRefusal::System),
        ("hop.journal", IncludeRefusal::System),
    ] {
        match root.resolve_journals(&vp("r.md"), &frontmatter(&[entry])) {
            Err(InputsError::BadEntry { refusal, .. }) => {
                assert_eq!(refusal, Some(expected), "{entry}");
            }
            other => panic!("{entry}: {other:?}"),
        }
        books.write("books/main.journal", &format!("include {entry}\n"));
        let (refusal, text) = refusal(root.preflight(&[vp("main.journal")]));
        assert_eq!(refusal, Some(expected), "{entry}: {text}");
    }
}

#[cfg(unix)]
#[test]
fn an_include_inside_a_symlinked_file_that_lands_outside_stays_refused() {
    // hledger reads `include y.journal` in the linked file from beside its
    // target (shared/), which the folder has no name for: refused, and the
    // linked file's text is not shown.
    let books = Outside::new();
    books.write(
        "shared/x.journal",
        &format!("include y.journal\n{SECRET}\n"),
    );
    books.write("shared/y.journal", TXN);
    books.link("books/linked.journal", books.path("shared/x.journal"));
    books.write("books/main.journal", "include linked.journal\n");
    let root = books.root();
    for journal in ["main.journal", "linked.journal"] {
        if journal == "linked.journal" {
            root.resolve_journals(&vp("r.md"), &frontmatter(&[journal]))
                .expect("the link itself is fine");
        }
        let (refusal, text) = refusal(root.preflight(&[vp(journal)]));
        assert_eq!(
            refusal,
            Some(IncludeRefusal::BeyondLinkedFolder),
            "{journal}: {text}"
        );
        assert!(text.contains("beyond a linked folder"), "{text}");
        assert!(!text.contains(SECRET), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn writes_stay_inside_the_root_and_never_go_through_a_link_out() {
    let books = Outside::new();
    std::fs::create_dir_all(books.path("books/snapshots")).expect("mkdir");
    books.write("books/main.journal", TXN);
    books.write("shared/x.journal", TXN);
    books.link("books/link.journal", books.path("shared/x.journal"));
    books.link("books/out", books.path("shared"));
    books.link("books/in", books.path("books/snapshots"));
    let root = books.root();
    assert_eq!(root.may_write(&vp("main.journal")), Ok(()));
    assert_eq!(root.may_write(&vp("snapshots/new.png")), Ok(()));
    assert_eq!(root.may_write(&vp("new/deeper/x.png")), Ok(()));
    assert_eq!(root.may_write(&vp("in/x.png")), Ok(()), "a link inside");
    for path in ["link.journal", "out/x.png", "out/new/x.png"] {
        assert_eq!(
            root.may_write(&vp(path)),
            Err(WriteRefused::LinkedOut(path.to_string())),
            "{path}"
        );
    }
    // Even once a read has followed the link out.
    let resolved = root
        .resolve_journals(&vp("r.md"), &frontmatter(&["link.journal"]))
        .expect("resolved");
    root.preflight(&resolved.paths).expect("reads");
    assert!(root.may_write(&vp("link.journal")).is_err());
    let outside = VaultPath::from_spelling("../shared/x.journal").expect("outside");
    assert_eq!(
        root.may_write(&outside),
        Err(WriteRefused::Outside("../shared/x.journal".to_string()))
    );
}

#[test]
fn preflight_on_a_local_root_gives_hledger_its_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.journal"), TXN).expect("write");
    let root = ReportRoot::local(dir.path());
    let inputs = root.preflight(&[vp("main.journal")]).expect("passes");
    let canonical = std::fs::canonicalize(dir.path()).expect("canonical");
    assert_eq!(
        inputs.local_files(),
        Some(&[canonical.join("main.journal")][..])
    );
    assert_eq!(inputs.root(), canonical);
}

#[test]
fn args_files_resolve_from_the_report_folder() {
    let vault = books().with_file("reports/local.args", "-W\n");
    let root = ReportRoot::new(Box::new(vault));
    let args = root.args(&vp("reports/r.md"));
    assert_eq!(args.report_dir(), "reports");
    let words = crate::BlockBody::parse("bal @local.args @/shared/x.args")
        .words(&args)
        .expect("expanded");
    assert_eq!(words, ["bal", "-W", "-M"]);
}

#[test]
fn reports_are_markdown_files_of_type_report_outside_hidden_folders() {
    let vault = books()
        .with_file("notes.md", "---\ntitle: not a report\n---\n")
        .with_file(".hidden/r.md", "---\ntype: report\n---\n")
        .with_file("node_modules/r.md", "---\ntype: report\n---\n")
        .with_file("deep/er/x.MD", "---\ntype: report\n---\n");
    let root = ReportRoot::new(Box::new(vault));
    let (reports, truncated) = root.report_paths();
    assert_eq!(reports, [vp("deep/er/x.MD"), vp("reports/r.md")]);
    assert!(!truncated);
}

// What a new report's journal checklist ticks.
#[test]
fn the_main_journal_is_the_setting_then_all_or_main_then_the_only_one() {
    let many = || {
        MemVault::new()
            .with_file("all.journal", TXN)
            .with_file("deep/main.journal", TXN)
            .with_file("other.journal", TXN)
    };
    let root = ReportRoot::new(Box::new(many()));
    assert_eq!(root.main_journals(), [vp("all.journal")]);
    let root = ReportRoot::new(Box::new(
        MemVault::new()
            .with_file("main.journal", TXN)
            .with_file("x/all.journal", TXN),
    ));
    assert_eq!(
        root.main_journals(),
        [vp("main.journal")],
        "the shallower one"
    );
    let root = ReportRoot::new(Box::new(many().with_file(
        "ledgeline.toml",
        "[reporter]\njournal = \"other.journal\"\n",
    )));
    assert_eq!(root.main_journals(), [vp("other.journal")]);
    let root = ReportRoot::new(Box::new(MemVault::new().with_file("x.journal", TXN)));
    assert_eq!(root.main_journals(), [vp("x.journal")]);
    let root = ReportRoot::new(Box::new(
        MemVault::new()
            .with_file("a.journal", TXN)
            .with_file("b.journal", TXN),
    ));
    assert!(root.main_journals().is_empty());
}

// A hand-set `[reporter] journals` narrows Track's journals;
// each entry that isn't one of the folder's own journals is a warning.
#[test]
fn track_journals_narrow_to_the_folders_own_and_say_what_was_left_out() {
    let root = ReportRoot::new(Box::new(books()));
    assert_eq!(root.track_journals_setting(), None, "no ledgeline.toml");
    let root = ReportRoot::new(Box::new(
        books().with_file("ledgeline.toml", "[reporter]\njournal = \"all.journal\"\n"),
    ));
    assert_eq!(root.track_journals_setting(), None, "no `journals` key");

    let root = ReportRoot::new(Box::new(books().with_file(
        "ledgeline.toml",
        "[reporter]\njournals = [\"habits/days.timedot\", \"/money.journal\", \"money.journal\", \
         \"missing.journal\", \"../out.journal\", \"shared/x.args\"]\n",
    )));
    let read = root.track_journals_setting().expect("set");
    assert_eq!(
        read.journals,
        [vp("habits/days.timedot"), vp("money.journal")],
        "in order, without repeats"
    );
    assert_eq!(read.warnings.len(), 3, "{:?}", read.warnings);
    assert!(
        read.warnings[0].contains("missing.journal"),
        "{:?}",
        read.warnings
    );
    assert!(
        read.warnings
            .iter()
            .all(|w| w.contains("[reporter] journals"))
    );
    assert!(read.warnings.iter().any(|w| w.contains("../out.journal")));
    assert!(read.warnings.iter().any(|w| w.contains("x.args")));

    let root = ReportRoot::new(Box::new(books().with_file(
        "ledgeline.toml",
        "[reporter]\njournals = \"money.journal\"\n",
    )));
    assert_eq!(
        root.track_journals_setting().expect("set").journals,
        [vp("money.journal")]
    );
    let root = ReportRoot::new(Box::new(
        books().with_file("ledgeline.toml", "[reporter]\njournals = 3\n"),
    ));
    let read = root.track_journals_setting().expect("set");
    assert!(read.journals.is_empty());
    assert!(
        read.warnings[0].contains("should be a path or a list"),
        "{read:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_track_journal_through_a_link_out_is_left_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = dir.path().join("outside");
    let books = dir.path().join("books");
    std::fs::create_dir_all(&outside).expect("mkdir");
    std::fs::create_dir_all(&books).expect("mkdir");
    std::fs::write(outside.join("far.journal"), TXN).expect("write");
    std::fs::write(books.join("main.journal"), TXN).expect("write");
    std::os::unix::fs::symlink(outside.join("far.journal"), books.join("far.journal"))
        .expect("link");
    std::fs::write(
        books.join("ledgeline.toml"),
        "[reporter]\njournals = [\"main.journal\", \"far.journal\"]\n",
    )
    .expect("write");
    let root = ReportRoot::local(&books.canonicalize().expect("canonical"));
    let read = root.track_journals_setting().expect("set");
    assert_eq!(read.journals, [vp("main.journal")]);
    assert!(read.warnings[0].contains("outside the folder"), "{read:?}");
}
