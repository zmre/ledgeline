//! Symlinks that lead OUT of the journal folder, on the desktop.
//!
//! hledger follows a link anywhere, and books are kept that way:
//! `include shared.journal` where `shared.journal -> ~/Dropbox/shared.journal`,
//! or `include books/2026.journal` where `books -> /Volumes/archive/books`.
//! The desktop's vault ([`LocalVault::for_journal`], which every text entry
//! point and [`JournalEditor::open`] use) follows them, under four rules this
//! file pins on a real filesystem:
//!
//! 1. a link that is already in the folder leads out (a `..`, absolute or `~/`
//!    path a journal wrote does too, under the same guards:
//!    `tests/outside_includes.rs`);
//! 2. never into a hidden location, measured below the directory the target
//!    shares with the journal folder;
//! 3. no text of an outside file ever reaches an error;
//! 4. an edit writes through to the target, conditionally, and the link stays
//!    a link. Creating a new file through a link is still refused.
//!
//! A vault that does not follow (the phone's, an in-memory one) refuses a link
//! out with a message about the device, not about an attack.
#![cfg(unix)]

use ledgeline_core::model::Tindex;
use ledgeline_core::parse::{NewPathRefusal, parse_journal_in, resolve_new_in};
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use ledgeline_core::{EditError, JournalEditor, parse_journal};
use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const TXN: &str = "2026-01-01 shared txn\n    expenses:a   $1.00\n    assets:b\n";

/// The marker an outside file holds. If it is ever in an error, the read
/// oracle is back.
const SECRET: &str = "this-line-must-never-be-echoed";

/// `base/books` (the journal folder) and `base/elsewhere` (outside it), both
/// removed on drop. Per test and per process, so the suite stays parallel.
struct Layout {
    base: PathBuf,
}

impl Layout {
    fn new(tag: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("ledgeline_links_out_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("books")).expect("books dir");
        std::fs::create_dir_all(base.join("elsewhere")).expect("elsewhere dir");
        // Canonical, so a comparison with a parsed key is not defeated by
        // macOS's `/var` -> `/private/var`.
        let base = base.canonicalize().expect("canonical base");
        Self { base }
    }

    fn books(&self) -> PathBuf {
        self.base.join("books")
    }

    fn elsewhere(&self) -> PathBuf {
        self.base.join("elsewhere")
    }

    /// Write `contents` at `relative` under the base, creating directories.
    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.base.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
        std::fs::write(&path, contents).expect("write fixture");
        path
    }

    /// A symlink at `link` (under the base) pointing at `target` (under the base).
    fn link(&self, link: &str, target: &str) {
        symlink(self.base.join(target), self.base.join(link)).expect("create symlink");
    }

    fn main(&self, contents: &str) -> PathBuf {
        self.write("books/main.journal", contents)
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn parse(main: &Path) -> Result<ledgeline_core::Journal, String> {
    let text = std::fs::read_to_string(main).expect("read main");
    parse_journal(&text, &main.to_string_lossy()).map_err(|e| e.to_string())
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

// ---------------------------------------------------------------------------
// Following
// ---------------------------------------------------------------------------

#[test]
fn a_file_link_out_is_read_and_keyed_by_its_in_folder_name() {
    let layout = Layout::new("file_link");
    layout.write("elsewhere/shared.journal", TXN);
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    let main = layout.main("include shared.journal\n");
    let journal = parse(&main).expect("a link out is followed on the desktop");
    assert_eq!(journal.transactions.len(), 1);
    // The identity is the link's own location: nothing names the target.
    let key = layout.books().join("shared.journal");
    assert!(
        journal.source_files.contains(&key),
        "{:?}",
        journal.source_files
    );
    assert_eq!(journal.transactions[0].source_file, key);
    assert!(
        journal
            .source_files
            .iter()
            .all(|file| !file.starts_with(layout.elsewhere())),
        "no key names the target: {:?}",
        journal.source_files
    );
}

/// Listed by its in-folder name, but never a write TARGET (#157): imports,
/// sync and price updates stay in the folder. The user's own edits of what it
/// holds still write through (`editable_sources`).
#[test]
fn a_linked_out_file_is_listed_by_its_in_folder_name_but_is_no_import_target() {
    let layout = Layout::new("targets");
    layout.write("elsewhere/shared.journal", TXN);
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    let main = layout.main("include shared.journal\n");
    let (vault, main_path) = LocalVault::for_journal(&main).expect("vault");
    let journal = parse_journal_in(&vault, &main_path, &HashMap::new())
        .expect("parses")
        .journal;
    let targets = ledgeline_core::journals::targets_in(&vault, &journal);
    let shared = targets
        .iter()
        .find(|target| target.id == "shared.journal")
        .expect("listed by its in-folder name");
    assert!(
        !shared.writable,
        "automatic writes never go through a link out"
    );
    assert_eq!(shared.txn_count, 1);
    let key = layout.books().join("shared.journal");
    assert!(!ledgeline_core::journals::writable_sources(&vault, &journal).contains(&key));
    assert!(ledgeline_core::journals::editable_sources(&vault, &journal).contains(&key));
}

#[test]
fn a_directory_link_out_is_read_with_its_own_relative_includes() {
    let layout = Layout::new("dir_link");
    layout.write("elsewhere/archive/2026.journal", "include q1.journal\n");
    layout.write("elsewhere/archive/q1.journal", TXN);
    layout.link("books/archive", "elsewhere/archive");
    let main = layout.main("include archive/2026.journal\n");
    let journal = parse(&main).expect("a directory link out is followed");
    assert_eq!(journal.transactions.len(), 1);
    assert_eq!(
        journal.transactions[0].source_file,
        layout.books().join("archive/q1.journal"),
        "named below the link, where hledger reads it from"
    );
}

#[test]
fn a_glob_reads_through_a_directory_link_out() {
    let layout = Layout::new("glob_link");
    layout.write("elsewhere/archive/a.journal", TXN);
    layout.write("elsewhere/archive/b.journal", TXN);
    layout.link("books/archive", "elsewhere/archive");
    let main = layout.main("include archive/*.journal\n");
    assert_eq!(parse(&main).expect("parses").transactions.len(), 2);
}

#[test]
fn a_chain_of_links_is_followed_to_its_end() {
    let layout = Layout::new("chain");
    layout.write("elsewhere/x.journal", TXN);
    // In-folder link -> in-folder link -> outside file.
    layout.link("books/b.journal", "elsewhere/x.journal");
    layout.link("books/a.journal", "books/b.journal");
    // In-folder link -> outside link -> outside file.
    layout.link("elsewhere/hop.journal", "elsewhere/x.journal");
    layout.link("books/c.journal", "elsewhere/hop.journal");
    let main = layout.main("include a.journal\ninclude c.journal\n");
    assert_eq!(parse(&main).expect("parses").transactions.len(), 2);
}

/// hledger 2.0 resolves a relative `include` against the directory a linked
/// file REALLY sits in (verified 2026-12-04). Reading the same name beside the
/// link instead would be a different file — so that is refused, and a sibling
/// the user also links into the folder is read.
#[test]
fn an_include_inside_a_linked_file_is_placed_where_hledger_places_it() {
    let layout = Layout::new("placement");
    layout.write("elsewhere/x.journal", "include y.journal\n");
    layout.write("elsewhere/y.journal", TXN);
    // A DIFFERENT y.journal beside the link: hledger never reads this one.
    layout.write(
        "books/y.journal",
        "2026-02-02 wrong file\n    a  $9\n    b\n",
    );
    layout.link("books/linked.journal", "elsewhere/x.journal");
    let main = layout.main("include linked.journal\n");
    let err = parse(&main).expect_err("the in-folder y.journal is not hledger's");
    assert!(
        err.contains("an include on this line could not be followed"),
        "{err}"
    );
    assert!(err.contains("linked.journal:1"), "{err}");

    // Linked into the folder too, it is reachable — and it is hledger's file.
    std::fs::remove_file(layout.books().join("y.journal")).expect("remove");
    layout.link("books/y.journal", "elsewhere/y.journal");
    let journal = parse(&main).expect("a linked sibling is reachable");
    assert_eq!(journal.transactions.len(), 1);
    assert_eq!(journal.transactions[0].description, "shared txn");
}

#[test]
fn a_parent_include_below_a_directory_link_is_not_read_from_the_folder() {
    // `../other.journal` from `books/archive/2026.journal` is hledger's
    // `elsewhere/other.journal`, NOT `books/other.journal`.
    let layout = Layout::new("dotdot_below_link");
    layout.write(
        "elsewhere/archive/2026.journal",
        "include ../other.journal\n",
    );
    layout.write("elsewhere/other.journal", TXN);
    layout.write("books/other.journal", TXN);
    layout.link("books/archive", "elsewhere/archive");
    let main = layout.main("include archive/2026.journal\n");
    let err = parse(&main).expect_err("not the file hledger reads");
    assert!(err.contains("archive/2026.journal:1"), "{err}");
}

#[test]
fn a_linked_file_may_include_back_into_the_folder() {
    let layout = Layout::new("back_in");
    let accounts = layout.write("books/accounts.journal", "account assets:b\n");
    layout.write(
        "elsewhere/x.journal",
        &format!("include {}\n{TXN}", accounts.display()),
    );
    layout.link("books/linked.journal", "elsewhere/x.journal");
    let main = layout.main("include linked.journal\n");
    let journal = parse(&main).expect("parses");
    assert!(
        journal.source_files.contains(&accounts),
        "{:?}",
        journal.source_files
    );
}

// ---------------------------------------------------------------------------
// Cycles through links
// ---------------------------------------------------------------------------

#[test]
fn a_cycle_through_two_links_to_one_outside_file_is_caught() {
    // `a.journal` and `x.journal` are two in-folder names for one outside
    // file, which includes itself by the second name. Without comparing real
    // locations this recursed to the depth cap; with it, it is a cycle.
    let layout = Layout::new("cycle_two_names");
    layout.write("elsewhere/x.journal", "include x.journal\n");
    layout.link("books/a.journal", "elsewhere/x.journal");
    layout.link("books/x.journal", "elsewhere/x.journal");
    let main = layout.main("include a.journal\n");
    let err = parse(&main).expect_err("a cycle");
    assert!(err.contains("a.journal:1"), "{err}");
    assert!(!err.contains("nesting deeper"), "caught as a cycle: {err}");
}

#[test]
fn a_cycle_from_a_linked_file_back_to_the_main_journal_is_caught() {
    let layout = Layout::new("cycle_back");
    let main_path = layout.books().join("main.journal");
    layout.write(
        "elsewhere/x.journal",
        &format!("include {}\n", main_path.display()),
    );
    layout.link("books/linked.journal", "elsewhere/x.journal");
    let main = layout.main("include linked.journal\n");
    parse(&main).expect_err("main -> linked -> main is a cycle");
}

// ---------------------------------------------------------------------------
// Hidden locations
// ---------------------------------------------------------------------------

#[test]
fn a_link_into_a_hidden_location_is_refused_without_naming_it() {
    let layout = Layout::new("hidden_target");
    layout.write(".ssh/id_rsa", &format!("{SECRET}\n"));
    layout.write(".aws/credentials", &format!("{SECRET}\n"));
    layout.link("books/key.journal", ".ssh/id_rsa");
    layout.link("books/aws", ".aws");
    for include in ["key.journal", "aws/credentials"] {
        let main = layout.main(&format!("include {include}\n"));
        let err = parse(&main).expect_err("hidden targets are never followed");
        assert!(err.contains("is a link into a hidden location"), "{err}");
        assert!(err.contains(include), "names the include as written: {err}");
        assert!(!err.contains(SECRET), "{err}");
        assert!(!err.contains(".ssh") && !err.contains(".aws"), "{err}");
    }
}

#[test]
fn a_link_into_a_system_location_is_refused_without_naming_it() {
    // Real system paths, present even in the Linux Nix build sandbox (which
    // has no /usr): a file link into /etc and a directory link to /etc.
    let layout = Layout::new("system_target");
    symlink("/etc/hosts", layout.books().join("hosts.journal")).expect("link to /etc/hosts");
    symlink("/etc", layout.books().join("etc")).expect("link to /etc");
    for include in ["hosts.journal", "etc/hosts"] {
        let main = layout.main(&format!("include {include}\n"));
        let err = parse(&main).expect_err("system locations are never followed");
        assert!(err.contains("is a link into a system location"), "{err}");
        assert!(
            !err.contains("/etc/") && !err.contains("localhost"),
            "{err}"
        );
    }
}

#[test]
fn hidden_is_measured_below_the_directory_the_target_shares_with_the_folder() {
    // Books kept in a hidden folder may link to a sibling in it, but not into
    // a hidden entry beside them.
    let layout = Layout::new("hidden_shared");
    layout.write(".finance/books/main.journal", "");
    layout.write(".finance/shared/x.journal", TXN);
    layout.write(".finance/.git/config", &format!("{SECRET}\n"));
    layout.link(".finance/books/shared.journal", ".finance/shared/x.journal");
    layout.link(".finance/books/config.journal", ".finance/.git/config");
    let main = layout.write(".finance/books/main.journal", "include shared.journal\n");
    assert_eq!(
        parse(&main)
            .expect("a shared hidden ancestor")
            .transactions
            .len(),
        1
    );
    let main = layout.write(".finance/books/main.journal", "include config.journal\n");
    let err = parse(&main).expect_err(".git is hidden below the shared .finance");
    assert!(err.contains("hidden location"), "{err}");
    assert!(!err.contains(SECRET), "{err}");
}

// ---------------------------------------------------------------------------
// No outside text in any error
// ---------------------------------------------------------------------------

#[test]
fn an_outside_file_that_does_not_parse_shows_no_text() {
    let layout = Layout::new("concealed");
    layout.write("elsewhere/notes.txt", &format!("{SECRET}\n"));
    layout.write(
        "elsewhere/amount.journal",
        "2026-01-01 x\n    a  ZZZ-amount-secret-ZZZ 1 2\n    b\n",
    );
    layout.link("books/notes.journal", "elsewhere/notes.txt");
    layout.link("books/amount.journal", "elsewhere/amount.journal");

    let main = layout.main("include notes.journal\n");
    let err = parse(&main).expect_err("not a journal");
    assert!(err.contains("notes.journal:1"), "file and line stay: {err}");
    assert!(err.contains("its text is not shown"), "{err}");
    assert!(!err.contains(SECRET), "no snippet, no detail: {err}");
    assert!(!err.contains(" | "), "no snippet line at all: {err}");

    let main = layout.main("include amount.journal\n");
    let err = parse(&main).expect_err("a bad amount");
    assert!(err.contains("amount.journal:2"), "{err}");
    assert!(
        err.contains("an amount on this line does not parse"),
        "{err}"
    );
    assert!(
        !err.contains("ZZZ"),
        "the message carries no text either: {err}"
    );
}

#[test]
fn an_error_in_a_folder_file_still_quotes_its_line() {
    // Unchanged for files inside the folder, even below a linked-out file.
    let layout = Layout::new("inside_quotes");
    layout.write(
        "books/bad.journal",
        "2026-01-01 x\n    a  ZZZ-visible-ZZZ 1 2\n    b\n",
    );
    let bad = layout.books().join("bad.journal");
    layout.write(
        "elsewhere/x.journal",
        &format!("include {}\n", bad.display()),
    );
    layout.link("books/linked.journal", "elsewhere/x.journal");
    let main = layout.main("include linked.journal\n");
    let err = parse(&main).expect_err("a bad amount in a folder file");
    assert!(err.contains("ZZZ-visible-ZZZ"), "{err}");
}

// ---------------------------------------------------------------------------
// A vault that does not follow
// ---------------------------------------------------------------------------

#[test]
fn a_vault_that_does_not_follow_refuses_with_a_message_about_the_device() {
    let layout = Layout::new("strict");
    layout.write("elsewhere/shared.journal", &format!("{SECRET}\n"));
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    layout.main("include shared.journal\n");
    // The FFI builds its vault this way, over the granted folder.
    let vault = LocalVault::new(layout.books());
    let err = parse_journal_in(
        &vault,
        &VaultPath::new("main.journal").expect("path"),
        &HashMap::new(),
    )
    .expect_err("refused")
    .to_string();
    assert!(err.contains("can't be read on this device"), "{err}");
    assert!(!err.contains(SECRET), "{err}");
    assert!(!err.contains("elsewhere"), "the target is not named: {err}");
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

#[test]
fn an_edit_writes_through_to_the_target_and_the_link_survives() {
    let layout = Layout::new("write_through");
    let target = layout.write("elsewhere/shared.journal", TXN);
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    let main = layout.main("include shared.journal\n");
    let link = layout.books().join("shared.journal");

    let mut editor = JournalEditor::open(&main).expect("opens");
    editor
        .set_description(Tindex(1), "edited through the link")
        .expect("edit applies");
    editor.save().expect("saves through the link");

    let written = std::fs::read_to_string(&target).expect("target");
    assert!(
        written.starts_with("2026-01-01 edited through the link\n"),
        "{written}"
    );
    assert!(is_symlink(&link), "the link was not replaced by a file");
    // The temp file was made beside the target, and nothing was left beside
    // the link.
    let names = |dir: &Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("list")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect()
    };
    let mut in_books = names(&layout.books());
    in_books.sort();
    assert_eq!(in_books, vec!["main.journal", "shared.journal"]);
    assert_eq!(names(&layout.elsewhere()), vec!["shared.journal"]);
    assert!(
        editor.changed_sources().is_empty(),
        "our own write is no change"
    );
}

#[test]
fn a_target_changed_behind_the_editor_is_never_overwritten() {
    let layout = Layout::new("write_guard");
    let target = layout.write("elsewhere/shared.journal", TXN);
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    let main = layout.main("include shared.journal\n");
    let mut editor = JournalEditor::open(&main).expect("opens");

    let external = format!("{TXN}\n2026-01-05 someone else\n    a  $2\n    b\n");
    std::fs::write(&target, &external).expect("external edit");
    assert_eq!(editor.changed_sources().len(), 1, "seen through the link");
    editor.set_description(Tindex(1), "mine").expect("applies");
    assert!(matches!(editor.save(), Err(EditError::ExternalChange)));
    assert_eq!(std::fs::read_to_string(&target).expect("target"), external);
}

#[test]
fn a_link_retargeted_after_load_is_not_written_through() {
    // Same bytes at the new target: only the identity check can tell.
    let layout = Layout::new("retarget");
    layout.write("elsewhere/shared.journal", TXN);
    let other = layout.write("elsewhere/other.journal", TXN);
    layout.link("books/shared.journal", "elsewhere/shared.journal");
    let main = layout.main("include shared.journal\n");
    let mut editor = JournalEditor::open(&main).expect("opens");

    let link = layout.books().join("shared.journal");
    std::fs::remove_file(&link).expect("unlink");
    symlink(&other, &link).expect("retarget");
    editor.set_description(Tindex(1), "mine").expect("applies");
    assert!(matches!(editor.save(), Err(EditError::ExternalChange)));
    assert_eq!(std::fs::read_to_string(&other).expect("other"), TXN);
}

#[test]
fn a_new_file_is_never_created_through_a_link_out() {
    let layout = Layout::new("create");
    layout.link("books/linked", "elsewhere");
    let main = layout.main("");
    let (vault, _) = LocalVault::for_journal(&main).expect("vault");
    let refused = resolve_new_in(
        &vault,
        &VaultPath::root(),
        "linked/new.rules",
        3,
        &[],
        |_| true,
    );
    assert_eq!(refused, Err(NewPathRefusal::OutsideRoot));
    // At the name itself, a create and an app-owned write never follow.
    let link = VaultPath::new("linked").expect("path");
    assert!(
        vault.create_new(&link, b"x").is_err(),
        "the link itself is there"
    );
    assert!(
        vault.write_atomic(&link, b"x").is_err(),
        "never written through"
    );
    assert!(is_symlink(&layout.books().join("linked")));
}
