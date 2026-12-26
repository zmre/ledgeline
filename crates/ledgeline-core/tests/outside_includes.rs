//! Includes that leave the journal folder by a PATH (#157): `..`, an absolute
//! path, `~/`. hledger reads them, and books are kept that way — per-year
//! folders including `../shared/rules.journal`. The desktop's vault
//! ([`LocalVault::for_journal`]) follows them under the guards of a symlink out
//! (`tests/links_out.rs`), which this file pins on a real filesystem:
//!
//! 1. placed where hledger 2.0 places them (verified 2026-12-05 against
//!    `/tmp` fixtures): relative to the including file, an outside file's own
//!    includes relative to IT, `~` the home directory, `~user` an error;
//! 2. named by their spelling relative to the folder (`../shared/x.journal`);
//! 3. never into a hidden or system location (at any hop), never a network or
//!    device path (judged on the text, before any filesystem call), never a
//!    FIFO, socket or device;
//! 4. no text of an outside file in any error;
//! 5. the user's own edits write through; nothing is ever created outside.
//!
//! A vault that does not follow (the phone's, a plain [`LocalVault::new`])
//! refuses them, saying the file can't be read on this device.
#![cfg(unix)]

use ledgeline_core::model::Tindex;
use ledgeline_core::parse::{IncludeRefusal, parse_journal_in};
use ledgeline_core::vault::{LocalVault, Vault, VaultError, VaultPath};
use ledgeline_core::{JournalEditor, parse_journal};
use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const TXN: &str = "2026-01-01 shared txn\n    expenses:a   $1.00\n    assets:b\n";
const SECRET: &str = "this-line-must-never-be-echoed";

/// `base/books/2026` (the journal folder), `base/shared` and `base/home`
/// beside it; removed on drop. Per test and per process.
struct Layout {
    base: PathBuf,
}

impl Layout {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "ledgeline_outside_includes_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("books/2026")).expect("books dir");
        let base = base.canonicalize().expect("canonical base");
        Self { base }
    }

    fn folder(&self) -> PathBuf {
        self.base.join("books/2026")
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.base.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
        std::fs::write(&path, contents).expect("write fixture");
        path
    }

    fn main(&self, contents: &str) -> PathBuf {
        self.write("books/2026/main.journal", contents)
    }

    /// The desktop vault for the main journal, its home pinned to `base/home`.
    fn vault(&self) -> (LocalVault, VaultPath) {
        let (vault, main) =
            LocalVault::for_journal(&self.folder().join("main.journal")).expect("vault");
        (vault.with_home_dir(self.base.join("home")), main)
    }

    fn parse(&self) -> Result<ledgeline_core::Journal, String> {
        let (vault, main) = self.vault();
        parse_journal_in(&vault, &main, &HashMap::new())
            .map(|parsed| parsed.journal)
            .map_err(|e| e.to_string())
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

// ---------------------------------------------------------------------------
// Placement, as hledger places it
// ---------------------------------------------------------------------------

#[test]
fn a_dotdot_include_is_read_and_named_relative_to_the_folder() {
    let layout = Layout::new("dotdot");
    let shared = layout.write("books/shared/rules.journal", TXN);
    layout.main("include ../shared/rules.journal\n");
    let journal = layout
        .parse()
        .expect("hledger reads it, and so does the desktop");
    assert_eq!(journal.transactions.len(), 1);
    // The key is where the file is; the vault names it by its spelling.
    assert_eq!(journal.transactions[0].source_file, shared);
    let (vault, _) = layout.vault();
    let named = vault.vault_path(&shared).expect("named");
    assert!(named.is_outside());
    assert_eq!(named.as_str(), "../shared/rules.journal");
}

#[test]
fn absolute_and_home_includes_are_read() {
    let layout = Layout::new("abs_home");
    let absolute = layout.write("elsewhere/abs.journal", TXN);
    layout.write("home/fin/tilde.journal", TXN);
    layout.main(&format!(
        "include {}\ninclude ~/fin/tilde.journal\n",
        absolute.display()
    ));
    let journal = layout.parse().expect("parses");
    assert_eq!(journal.transactions.len(), 2);
    assert!(
        journal
            .source_files
            .contains(&layout.base.join("home/fin/tilde.journal"))
    );
}

#[test]
fn a_home_include_of_another_user_is_refused_as_hledger_refuses_it() {
    // hledger 2.0: "failed to expand ~: ~USERNAME in paths is not supported".
    let layout = Layout::new("tilde_user");
    layout.main("include ~someone/x.journal\n");
    let err = layout.parse().expect_err("refused");
    assert!(err.contains("~USERNAME in paths is not supported"), "{err}");
}

#[test]
fn an_outside_file_s_own_includes_are_read_beside_it() {
    // hledger 2.0: `../../shared/rules.journal`'s `include sub/inner.journal`
    // reads `shared/sub/inner.journal`, never `books/2026/sub/...`.
    let layout = Layout::new("nested");
    layout.write(
        "books/shared/rules.journal",
        "include sub/inner.journal\ninclude ../2026/accounts.journal\n",
    );
    layout.write("books/shared/sub/inner.journal", TXN);
    layout.write(
        "books/2026/sub/inner.journal",
        "2026-02-02 wrong file\n    a  $9\n    b\n",
    );
    let accounts = layout.write("books/2026/accounts.journal", "account assets:b\n");
    layout.main("include ../shared/rules.journal\n");
    let journal = layout.parse().expect("parses");
    assert_eq!(journal.transactions.len(), 1);
    assert_eq!(journal.transactions[0].description, "shared txn");
    // An outside file including back into the folder: that inside file.
    assert!(journal.source_files.contains(&accounts));
}

#[test]
fn an_outside_spelling_that_comes_back_in_is_the_inside_file() {
    let layout = Layout::new("back_in");
    let inside = layout.write("books/2026/q1.journal", TXN);
    layout.main("include ../2026/q1.journal\n");
    let journal = layout.parse().expect("parses");
    assert_eq!(journal.transactions[0].source_file, inside);
}

#[test]
fn a_glob_reads_outside_the_folder() {
    let layout = Layout::new("glob");
    layout.write("books/shared/a.journal", TXN);
    layout.write("books/shared/b.journal", TXN);
    layout.write("books/shared/deeper/c.journal", TXN);
    layout.write("books/shared/.hidden/d.journal", TXN);
    layout.main("include ../shared/*.journal\n");
    assert_eq!(layout.parse().expect("parses").transactions.len(), 2);
    layout.main("include ../shared/**/*.journal\n");
    assert_eq!(
        layout.parse().expect("parses").transactions.len(),
        3,
        "hidden folders are never walked"
    );
}

#[test]
fn a_glob_outside_the_folder_stays_within_the_walk_budget() {
    let layout = Layout::new("glob_budget");
    let many = layout.base.join("books/many");
    for at in 0..10_001 {
        std::fs::create_dir_all(many.join(format!("d{at}"))).expect("dir");
    }
    layout.main("include ../many/**/*.journal\n");
    let err = layout.parse().expect_err("bounded");
    assert!(err.contains("walked more than 10000 directories"), "{err}");
}

// ---------------------------------------------------------------------------
// Guards
// ---------------------------------------------------------------------------

#[test]
fn a_hidden_location_is_never_read() {
    let layout = Layout::new("hidden");
    layout.write("books/.secret/x.journal", &format!("{SECRET}\n"));
    layout.write("home/.ssh/id_rsa", &format!("{SECRET}\n"));
    for include in [
        "../.secret/x.journal",
        "~/.ssh/id_rsa",
        "../.secret/*.journal",
    ] {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("hidden");
        assert!(
            err.contains("hidden location") || err.contains("No files were matched"),
            "{include}: {err}"
        );
        assert!(!err.contains(SECRET), "{err}");
    }
}

#[test]
fn books_in_a_hidden_folder_may_include_a_sibling_in_it() {
    // As for links: what the folder already sits under does not count.
    let layout = Layout::new("hidden_shared");
    layout.write(".finance/shared/x.journal", TXN);
    layout.write(".finance/.git/config", &format!("{SECRET}\n"));
    let main = layout.write(
        ".finance/books/main.journal",
        "include ../shared/x.journal\n",
    );
    let text = std::fs::read_to_string(&main).expect("main");
    let journal = parse_journal(&text, &main.to_string_lossy()).expect("a shared hidden ancestor");
    assert_eq!(journal.transactions.len(), 1);
    let main = layout.write(".finance/books/main.journal", "include ../.git/config\n");
    let text = std::fs::read_to_string(&main).expect("main");
    let err = parse_journal(&text, &main.to_string_lossy())
        .expect_err(".git is hidden")
        .to_string();
    assert!(err.contains("hidden location"), "{err}");
    assert!(!err.contains(SECRET), "{err}");
}

#[test]
fn a_system_location_is_refused_at_every_hop() {
    // /etc exists even in the Linux Nix build sandbox.
    let layout = Layout::new("system");
    std::fs::create_dir_all(layout.base.join("books/shared")).expect("dir");
    symlink("/etc/hosts", layout.base.join("books/shared/hosts.journal")).expect("link");
    let climb = "../".repeat(layout.folder().components().count());
    for include in [
        "/etc/hosts".to_string(),
        format!("{climb}etc/hosts"),
        "../shared/hosts.journal".to_string(),
    ] {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("system");
        assert!(err.contains("system location"), "{include}: {err}");
        assert!(!err.contains("localhost"), "{err}");
    }
}

#[test]
fn network_and_device_paths_are_refused_before_any_lookup() {
    let layout = Layout::new("network");
    for include in [
        "//server/share/x.journal",
        r"\\server\share\x.journal",
        r"\\?\C:\books\x.journal",
        r"\\.\pipe\x",
        r"\\?\UNC\server\share\x.journal",
        "//server/share/*.journal",
    ] {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("network");
        assert!(err.contains("network or device path"), "{include}: {err}");
    }
}

#[test]
fn a_link_to_a_network_path_is_refused_by_its_text() {
    // On Windows resolving the link alone would authenticate to the server,
    // so the link's target is judged as written, on every platform.
    let layout = Layout::new("network_link");
    symlink(
        "//server/share/x.journal",
        layout.folder().join("share.journal"),
    )
    .expect("link");
    std::fs::create_dir_all(layout.base.join("books/shared")).expect("dir");
    symlink(
        "//server/share/y.journal",
        layout.base.join("books/shared/y.journal"),
    )
    .expect("outside link");
    for include in ["share.journal", "../shared/y.journal"] {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("network");
        assert!(err.contains("network or device path"), "{include}: {err}");
    }
}

#[test]
fn only_regular_files_are_read() {
    let layout = Layout::new("special");
    let shared = layout.base.join("books/shared");
    std::fs::create_dir_all(&shared).expect("dir");
    // A socket: never opened. Bound at a short path (a socket's path has a
    // length limit the scratch folder exceeds), included by it and linked.
    let socket_path = PathBuf::from(format!("/tmp/ll-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket_path);
    let socket = std::os::unix::net::UnixListener::bind(&socket_path).ok();
    let mut includes: Vec<String> = Vec::new();
    if socket.is_some() {
        symlink(&socket_path, layout.folder().join("sock.journal")).expect("link");
        includes.extend([
            socket_path.display().to_string(),
            "sock.journal".to_string(),
        ]);
    }
    // A FIFO: opening one with no writer would hang the read.
    let fifo = std::process::Command::new("mkfifo")
        .arg(shared.join("pipe.journal"))
        .status()
        .is_ok_and(|status| status.success());
    if fifo {
        symlink(
            shared.join("pipe.journal"),
            layout.folder().join("pipe.journal"),
        )
        .expect("link");
        includes.extend(["../shared/pipe.journal".into(), "pipe.journal".into()]);
    }
    for include in includes {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("not a regular file");
        assert!(err.contains("not a regular file"), "{include}: {err}");
    }
    let _ = std::fs::remove_file(&socket_path);
}

#[test]
fn an_outside_file_s_text_never_reaches_an_error() {
    let layout = Layout::new("concealed");
    layout.write("books/shared/notes.txt", &format!("{SECRET}\n"));
    layout.write(
        "books/shared/inner.journal",
        "2026-01-01 x\n    a  ZZZ-amount-secret-ZZZ 1 2\n    b\n",
    );
    layout.write("books/shared/outer.journal", "include inner.journal\n");
    for (include, line) in [
        ("../shared/notes.txt", "notes.txt:1"),
        ("../shared/outer.journal", "inner.journal:2"),
    ] {
        layout.main(&format!("include {include}\n"));
        let err = layout.parse().expect_err("does not parse");
        assert!(err.contains(line), "file and line stay: {err}");
        assert!(err.contains("its text is not shown"), "{err}");
        assert!(!err.contains(SECRET) && !err.contains("ZZZ"), "{err}");
    }
}

#[test]
fn a_cycle_through_a_dotdot_spelling_and_a_link_is_caught() {
    // `../shared/x.journal` includes the folder's `link.journal`, which links
    // back to `shared/x.journal`: two spellings of one file.
    let layout = Layout::new("cycle");
    layout.write("books/shared/x.journal", "include ../2026/link.journal\n");
    symlink(
        layout.base.join("books/shared/x.journal"),
        layout.folder().join("link.journal"),
    )
    .expect("link");
    layout.main("include ../shared/x.journal\n");
    let err = layout.parse().expect_err("a cycle");
    assert!(err.contains("forms a cycle"), "{err}");
}

#[test]
fn a_vault_that_does_not_follow_refuses_with_a_message_about_the_device() {
    let layout = Layout::new("strict");
    layout.write("books/shared/x.journal", &format!("{SECRET}\n"));
    layout.main("include ../shared/x.journal\n");
    let vault = LocalVault::new(layout.folder());
    let err = parse_journal_in(
        &vault,
        &VaultPath::new("main.journal").expect("path"),
        &HashMap::new(),
    )
    .expect_err("refused")
    .to_string();
    assert!(
        err.contains("'../shared/x.journal' is outside the journal folder")
            && err.contains("can't be read on this device"),
        "{err}"
    );
    assert!(!err.contains(SECRET), "{err}");
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

#[test]
fn the_user_s_own_edit_writes_through_to_the_outside_file() {
    let layout = Layout::new("write_through");
    let shared = layout.write("books/shared/rules.journal", TXN);
    let main = layout.main("include ../shared/rules.journal\n");
    let mut editor = JournalEditor::open(&main).expect("opens");
    editor
        .set_description(Tindex(1), "edited outside the folder")
        .expect("edit applies");
    editor.save().expect("saves");
    let written = std::fs::read_to_string(&shared).expect("shared");
    assert!(
        written.starts_with("2026-01-01 edited outside the folder\n"),
        "{written}"
    );
    let names: Vec<String> = std::fs::read_dir(layout.base.join("books/shared"))
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["rules.journal"], "no temp file left behind");
    assert!(editor.changed_sources().is_empty(), "our own write");
}

#[test]
fn nothing_is_ever_created_or_removed_outside_the_folder() {
    let layout = Layout::new("no_create");
    layout.write("books/shared/rules.journal", TXN);
    layout.main("include ../shared/rules.journal\n");
    let (vault, main) = layout.vault();
    parse_journal_in(&vault, &main, &HashMap::new()).expect("parses, following it");
    let outside = vault
        .vault_path(&layout.base.join("books/shared/new.journal"))
        .expect("named");
    assert!(outside.is_outside());
    for refused in [
        vault.create_new(&outside, b"x").err(),
        vault.create_new_shared(&outside, b"x").err(),
        vault.write_atomic(&outside, b"x").err(),
    ] {
        assert!(
            matches!(refused, Some(VaultError::OutsideRoot { .. })),
            "{refused:?}"
        );
    }
    assert!(!layout.base.join("books/shared/new.journal").exists());
    let followed = vault
        .vault_path(&layout.base.join("books/shared/rules.journal"))
        .expect("named");
    assert!(matches!(
        vault.remove_file(&followed),
        Err(VaultError::OutsideRoot { .. })
    ));
    assert!(layout.base.join("books/shared/rules.journal").exists());
}

#[test]
fn an_unadmitted_outside_path_is_never_read() {
    // Asking is following: only what the parser admitted is read.
    let layout = Layout::new("unadmitted");
    let secret = layout.write("books/shared/x.journal", TXN);
    layout.main("");
    let (vault, _) = layout.vault();
    let named = vault.vault_path(&secret).expect("named");
    assert!(matches!(
        vault.read(&named),
        Err(VaultError::OutsideRoot { .. })
    ));
    assert!(matches!(
        vault.list_dir(&named.parent().expect("parent"), None),
        Err(VaultError::OutsideRoot { .. })
    ));
}

// ---------------------------------------------------------------------------
// `..` after a link: the OS goes to the parent of what the link leads to
// ---------------------------------------------------------------------------

/// Checked against hledger 2.0.99 (2026-12-25): it reads the file beside the
/// link's target. Reading the one beside the link would let a harmless file
/// stand in for the one hledger opens.
#[test]
fn a_path_that_climbs_out_of_a_link_is_refused() {
    let layout = Layout::new("climbs");
    layout.write("books/secret.journal", SECRET);
    layout.write("elsewhere/secret.journal", SECRET);
    layout.write("elsewhere/deep/x.journal", TXN);
    layout.write("books/2026/secret.journal", TXN);
    layout.write("books/2026/sub/x.journal", TXN);
    symlink(".", layout.folder().join("alias")).expect("link");
    symlink("../../elsewhere/deep", layout.folder().join("out")).expect("link");
    symlink("nowhere", layout.folder().join("dangling")).expect("link");
    let absolute = format!("{}/alias/../secret.journal", layout.folder().display());
    for include in [
        "alias/../secret.journal",
        "./sub/../alias/../secret.journal",
        "out/../secret.journal",
        "dangling/../secret.journal",
        "journal:alias/../secret.journal",
        "alias/../s?cret.journal",
        "alias/../*.journal",
        absolute.as_str(),
    ] {
        layout.main(&format!("include {include}\n"));
        let (vault, main) = layout.vault();
        let error = parse_journal_in(&vault, &main, &HashMap::new()).expect_err(include);
        assert_eq!(
            error.include_refusal(),
            Some(IncludeRefusal::BeyondLinkedFolder),
            "{include}: {error}"
        );
        assert!(!error.to_string().contains(SECRET), "{include}: {error}");
    }
}

#[test]
fn a_path_that_climbs_out_of_a_link_to_the_folder_beside_it_is_read() {
    let layout = Layout::new("climbs_beside");
    layout.write("books/2026/common.journal", TXN);
    layout.write("books/2026/q1/x.journal", TXN);
    symlink("q1", layout.folder().join("latest")).expect("link");
    for include in ["latest/../common.journal", "q1/../common.journal"] {
        layout.main(&format!("include {include}\n"));
        let journal = layout.parse().expect(include);
        assert_eq!(journal.transactions.len(), 1, "{include}");
    }
}

#[test]
fn an_outside_file_s_include_that_climbs_out_of_a_link_is_refused() {
    let layout = Layout::new("climbs_outside");
    layout.write("elsewhere/deep/y.journal", TXN);
    layout.write("elsewhere/x.journal", SECRET);
    layout.write("books/shared/x.journal", TXN);
    layout.write("books/shared/rules.journal", "include lnk/../x.journal\n");
    symlink("../../elsewhere/deep", layout.base.join("books/shared/lnk")).expect("link");
    layout.main("include ../shared/rules.journal\n");
    let (vault, main) = layout.vault();
    let error = parse_journal_in(&vault, &main, &HashMap::new()).expect_err("refused");
    assert_eq!(
        error.include_refusal(),
        Some(IncludeRefusal::BeyondLinkedFolder),
        "{error}"
    );
}

/// hledger places what a rules file names beside the name the rules file was
/// reached by, links and all.
#[test]
fn rules_that_climb_out_of_a_link_are_never_handed_to_hledger() {
    const RULES: &str = "fields date, description, amount\naccount1 assets:bank\n";
    const CSV: &str = "2026-01-02,bread,-4\n";
    let command = format!("{RULES}source ./bank.csv | touch canary\n");
    let data = format!("{RULES}source ./bank.csv\n");
    let layout = Layout::new("climbs_rules");
    // Beside each link, files that are fine to read.
    layout.write("books/2026/bank.csv", CSV);
    layout.write("books/2026/secret.csv", CSV);
    layout.write("books/2026/bank.rules", &data);
    // Where the links' `..` really goes.
    layout.write("books/secret.csv", SECRET);
    layout.write("books/2026/own/bank.csv", CSV);
    layout.write("books/2026/own/bank.rules", &command);
    layout.write("books/2026/own/deep/top.rules", "include ../bank.rules\n");
    layout.write(
        "books/2026/outside.rules",
        &format!("{RULES}source ../secret.csv\n"),
    );
    layout.write(
        "books/2026/newest.rules",
        &format!("{RULES}source ../s*.csv\n"),
    );
    symlink(".", layout.folder().join("alias")).expect("link");
    symlink("own/deep", layout.folder().join("in")).expect("link");
    for include in [
        "in/../bank.rules",
        "in/top.rules",
        "alias/outside.rules",
        "alias/newest.rules",
        "alias/../secret.csv",
    ] {
        layout.main(&format!("include {include}\n"));
        let journal = layout.parse().expect("the rest of the journal reads");
        assert!(journal.transactions.is_empty(), "{include}");
        let unread = journal.unsafe_for_hledger().expect(include);
        assert!(
            unread.message.contains("leave a linked folder"),
            "{include}: {}",
            unread.message
        );
    }
}
