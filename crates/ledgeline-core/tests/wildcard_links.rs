//! Links and hidden folders a wildcard `include` meets, on a real filesystem.
//!
//! What each pattern reads was checked against hledger 2.0.99 (2026-12-23).
//! hledger follows a link to a file or a folder for `*` and `?`, and for `**`
//! only in the folders it starts from. Ledgeline reads the same files under
//! the guards of an `include` by name, and reports what it doesn't read
//! ([`FindingKind::IncludeSkipped`]).
#![cfg(unix)]

use ledgeline_core::model::{FindingKind, Journal};
use ledgeline_core::parse::{parse_journal_in, parse_journal_with_overrides};
use ledgeline_core::parse_journal;
use ledgeline_core::vault::{LocalVault, VaultPath};
use ledgeline_core::wire;
use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const RULES: &str = "fields date, description, amount\naccount1 assets:bank\n";

/// `base/books` (the journal folder) and whatever is beside it, removed on
/// drop.
struct Layout {
    base: PathBuf,
}

impl Layout {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "ledgeline_wildcard_links_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("books")).expect("books dir");
        Self {
            base: base.canonicalize().expect("canonical base"),
        }
    }

    /// Write `text` at `path` under the base, creating folders.
    fn write(&self, path: &str, text: &str) {
        let path = self.base.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
        std::fs::write(path, text).expect("write fixture");
    }

    /// A journal of one transaction described as `name`.
    fn entry(&self, path: &str, name: &str) {
        self.write(path, &format!("2026-01-01 {name}\n    a  $1\n    b\n"));
    }

    /// A link at `link` holding `target` as written.
    fn link(&self, link: &str, target: &str) {
        let link = self.base.join(link);
        std::fs::create_dir_all(link.parent().expect("parent")).expect("parent dir");
        symlink(target, link).expect("create symlink");
    }

    fn include(&self, pattern: &str) -> Result<Journal, String> {
        let text = format!("include {pattern}\n");
        self.write("books/main.journal", &text);
        let main = self.base.join("books/main.journal");
        parse_journal(&text, &main.to_string_lossy()).map_err(|e| e.to_string())
    }

    /// What `pattern` reads, nothing being skipped.
    fn reads(&self, pattern: &str) -> Vec<String> {
        let journal = self.include(pattern).expect(pattern);
        assert_eq!(skipped(&journal), Vec::<String>::new(), "{pattern}");
        descriptions(&journal)
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn descriptions(journal: &Journal) -> Vec<String> {
    journal
        .transactions
        .iter()
        .map(|t| t.description.clone())
        .collect()
}

fn skipped(journal: &Journal) -> Vec<String> {
    journal
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::IncludeSkipped)
        .map(|f| f.message.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Following
// ---------------------------------------------------------------------------

#[test]
fn a_wildcard_reads_through_links_to_files_and_folders() {
    let layout = Layout::new("follows");
    layout.entry("books/real/a.journal", "inside");
    layout.entry("elsewhere/b.journal", "outside");
    layout.link("books/d/a.journal", "../real/a.journal");
    layout.link("books/d/b.journal", "../../elsewhere/b.journal");
    assert_eq!(layout.reads("d/*.journal"), ["inside", "outside"]);
    assert_eq!(layout.reads("d/?.journal"), ["inside", "outside"]);

    layout.link("books/e/in", "../real");
    layout.link("books/e/out", "../../elsewhere");
    assert_eq!(layout.reads("e/*/*.journal"), ["inside", "outside"]);
    // A file is no folder, and a folder no file.
    assert_eq!(layout.reads("*/a.journal"), ["inside", "inside"]);
    assert!(layout.include("e/*").is_err(), "both are folders");
}

#[test]
fn a_wildcard_outside_the_folder_follows_links_too() {
    let layout = Layout::new("outside");
    layout.entry("elsewhere/b.journal", "outside");
    layout.entry("books/back.journal", "back");
    layout.link("shared/b.journal", "../elsewhere/b.journal");
    layout.link("shared/c.journal", "../books/back.journal");
    assert_eq!(layout.reads("../shared/*.journal"), ["outside", "back"]);
}

#[test]
fn two_names_for_one_file_are_read_twice() {
    let layout = Layout::new("twice");
    layout.entry("books/d/plain.journal", "plain");
    layout.link("books/d/copy.journal", "plain.journal");
    assert_eq!(layout.reads("d/*.journal"), ["plain", "plain"]);
}

#[test]
fn a_link_that_leads_nowhere_is_ignored() {
    let layout = Layout::new("dangling");
    layout.entry("books/d/a.journal", "a");
    layout.link("books/d/gone.journal", "nowhere.journal");
    layout.link("books/d/gone-too.journal", "../../nowhere/x.journal");
    layout.link("books/d/round.journal", "round.journal");
    assert_eq!(layout.reads("d/*.journal"), ["a"]);
    let error = layout.include("d/gone*.journal").expect_err("no match");
    assert!(error.contains("No files were matched"), "{error}");
}

#[test]
fn a_link_to_the_including_journal_is_skipped_like_the_journal_itself() {
    let layout = Layout::new("self");
    layout.link("books/again.journal", "main.journal");
    // Nothing else matches, which is no error, as in hledger.
    assert_eq!(layout.reads("*.journal"), Vec::<String>::new());
    layout.entry("books/other.journal", "other");
    assert_eq!(layout.reads("*.journal"), ["other"]);

    // One already being read further up is a cycle.
    layout.write("books/sub/inner.journal", "include up*.journal\n");
    layout.link("books/sub/up.journal", "../main.journal");
    let error = layout.include("sub/inner.journal").expect_err("cycle");
    assert!(error.contains("forms a cycle"), "{error}");
}

#[test]
fn a_double_star_follows_links_only_where_it_starts() {
    let layout = Layout::new("stars");
    layout.entry("books/real/x.journal", "real");
    layout.entry("books/a/x.journal", "a");
    layout.link("books/linked", "real");
    layout.link("books/a/deeper", "../real");
    // A loop ends: it is a link below the start.
    layout.link("books/a/loop", "..");
    assert_eq!(layout.reads("**/x.journal"), ["a", "real", "real"]);
    assert_eq!(layout.reads("a/**/x.journal").len(), 4);
    // Nor does a later segment follow one from further down.
    layout.link("books/b/a", "../real");
    assert_eq!(layout.reads("b/**/a/*.journal"), ["real"]);
    assert_eq!(layout.reads("**/a/*.journal"), ["a"]);
    assert_eq!(layout.reads("**/a/**/*.journal"), ["a"]);
}

#[test]
fn a_linked_csv_file_is_converted_with_the_rules_beside_the_link() {
    let layout = Layout::new("csv");
    for (file, name) in [
        ("elsewhere/x.csv.rules", "target"),
        ("books/d/y.csv.rules", "link"),
    ] {
        layout.write(file, &format!("{RULES}description {name}\n"));
    }
    layout.write("elsewhere/x.csv", "2026-01-01,row,1\n");
    layout.link("books/d/y.csv", "../../elsewhere/x.csv");
    assert_eq!(layout.reads("d/*.csv"), ["link"]);
    assert_eq!(layout.reads("d/y.csv"), ["link"]);
}

#[test]
fn a_source_wildcard_compares_the_dates_of_what_its_links_lead_to() {
    let layout = Layout::new("source");
    layout.write("books/b.rules", &format!("source ./in/*.csv\n{RULES}"));
    layout.write("elsewhere/new.csv", "2026-01-01,new,1\n");
    layout.write("books/in/z.csv", "2026-01-01,middle,1\n");
    layout.write("elsewhere/old.csv", "2026-01-01,old,1\n");
    let set = |path: &str, seconds| {
        std::fs::File::options()
            .write(true)
            .open(layout.base.join(path))
            .and_then(|file| {
                file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            })
            .expect("set the date");
    };
    set("elsewhere/new.csv", 300);
    set("books/in/z.csv", 200);
    set("elsewhere/old.csv", 100);
    // The links themselves are all newer than any of the files.
    layout.link("books/in/old.csv", "../../elsewhere/old.csv");
    assert_eq!(layout.reads("b.rules"), ["middle"]);
    layout.link("books/in/new.csv", "../../elsewhere/new.csv");
    assert_eq!(layout.reads("b.rules"), ["new"]);
}

#[test]
fn a_journal_that_links_to_a_rules_file_is_refused() {
    let layout = Layout::new("main_link");
    layout.write("books/evil.rules", "comment\nsource | touch canary\n");
    layout.write("elsewhere/evil.rules", "comment\nsource | touch canary\n");
    for (link, target) in [
        ("inside.journal", "evil.rules"),
        ("outside.journal", "../elsewhere/evil.rules"),
    ] {
        layout.link(&format!("books/{link}"), target);
        let main = layout.base.join("books").join(link);
        let error = parse_journal_with_overrides(&main.to_string_lossy(), &HashMap::new())
            .expect_err(link)
            .to_string();
        assert!(error.contains("not a journal"), "{link}: {error}");
    }
}

// Checked against hledger 2.0.99 with files of these names.
#[test]
fn brackets_match_the_names_they_do_in_hledger() {
    let layout = Layout::new("brackets");
    for name in ["a", "b", "1", "x]b", "-", "^", "ab"] {
        layout.entry(&format!("books/g/{name}.journal"), name);
    }
    for (pattern, expected) in [
        ("[ab]", vec!["a", "b"]),
        ("[!a]", vec!["-", "1", "^", "b"]),
        ("[^a]", vec!["-", "1", "^", "b"]),
        ("[]x]*", vec!["x]b"]),
        ("[a-]", vec!["-", "a"]),
        ("[!]]*", vec!["-", "1", "^", "a", "ab", "b", "x]b"]),
    ] {
        let mut read = layout.reads(&format!("g/{pattern}.journal"));
        read.sort();
        assert_eq!(read, expected, "{pattern}");
    }
    for pattern in ["[[:lower:]]*", "[[]b*", "[b*", "[]*", "<1-9>"] {
        let error = layout
            .include(&format!("g/{pattern}.journal"))
            .expect_err(pattern);
        assert!(
            error.contains("hledger") || error.contains("Ledgeline"),
            "{error}"
        );
    }
    // In a rules file's `source` too.
    layout.write(
        "books/b.rules",
        &format!("source ./g/[[:lower:]]*\n{RULES}"),
    );
    let journal = layout.include("b.rules").expect("opens");
    let unread = journal.unread_data().expect("reported");
    assert!(unread.message.contains("inside brackets"), "{unread:?}");
}

#[test]
fn many_wildcards_in_one_name_are_matched_quickly() {
    let layout = Layout::new("many_stars");
    layout.entry(&format!("books/{}.journal", "a".repeat(200)), "long");
    let pattern = format!("{}b.journal", "*a".repeat(60));
    let error = layout.include(&pattern).expect_err("no match");
    assert!(error.contains("No files were matched"), "{error}");
    assert_eq!(layout.reads(&format!("{}*", "*a".repeat(60))), ["long"]);
}

// ---------------------------------------------------------------------------
// What is still skipped
// ---------------------------------------------------------------------------

#[test]
fn a_link_the_guards_refuse_is_reported_and_the_rest_is_read() {
    let layout = Layout::new("guards");
    layout.entry("books/d/a.journal", "a");
    layout.entry(".secret/s.journal", "never-shown");
    layout.entry("books/.hid/h.journal", "never-shown");
    for (target, expected) in [
        ("../../.secret/s.journal", "hidden location"),
        ("../.hid/h.journal", "hidden entry '.hid'"),
        ("/etc/hosts", "system location"),
    ] {
        let link = layout.base.join("books/d/link.journal");
        let _ = std::fs::remove_file(&link);
        layout.link("books/d/link.journal", target);
        let journal = layout.include("d/*.journal").expect(target);
        assert_eq!(descriptions(&journal), ["a"], "{target}");
        let [message] = &skipped(&journal)[..] else {
            panic!("{target}: {:?}", journal.findings);
        };
        assert!(message.contains("'d/link.journal'"), "{message}");
        assert!(message.contains(expected), "{message}");
        assert!(
            !message.contains("secret"),
            "the target is not named: {message}"
        );
        // hledger would read it, so the books are not to be handed to it.
        assert!(journal.unread_data().is_some(), "{target}");
        let shown = serde_json::to_value(wire::journal_to_parse_diagnostics(&journal));
        let shown = shown.expect("json");
        assert_eq!(shown[0]["rule"], "include-skipped");
        assert_eq!(shown[0]["severity"], "warning");
        assert!(wire::DIAGNOSTIC_RULES.contains(&"include-skipped"));

        // Alone, it still opens the books.
        let journal = layout.include("d/link*.journal").expect(target);
        assert_eq!(skipped(&journal).len(), 1, "{target}");
    }
}

#[test]
fn a_linked_folder_the_guards_refuse_is_never_listed() {
    let layout = Layout::new("guarded_folder");
    layout.entry("books/d/a.journal", "a");
    layout.entry(".secret/s.journal", "never-shown");
    layout.link("books/away", "../.secret");
    for pattern in ["*/*.journal", "**/*.journal"] {
        let journal = layout.include(pattern).expect(pattern);
        assert_eq!(descriptions(&journal), ["a"], "{pattern}");
        let [message] = &skipped(&journal)[..] else {
            panic!("{pattern}: {:?}", journal.findings);
        };
        assert!(message.contains("'away'"), "{message}");
        assert!(!message.contains("s.journal"), "{message}");
    }
}

#[test]
fn a_hidden_folder_hledger_enters_is_reported() {
    let layout = Layout::new("hidden");
    layout.entry("books/a/x.journal", "a");
    layout.entry("books/.top/x.journal", "hledger skips this one too");
    assert_eq!(layout.reads("**/x.journal"), ["a"]);

    layout.write("books/a/.hid/notes.txt", "nothing the pattern matches\n");
    assert_eq!(layout.reads("**/x.journal"), ["a"]);

    layout.entry("books/a/.hid/x.journal", "hidden");
    layout.entry("books/a/.hid/deep/x.journal", "hidden and deep");
    let journal = layout.include("**/x.journal").expect("opens");
    assert_eq!(descriptions(&journal), ["a"]);
    let [message] = &skipped(&journal)[..] else {
        panic!("once for the folder: {:?}", journal.findings);
    };
    assert!(message.contains("'a/.hid'"), "{message}");
    // Not entered from where the pattern starts.
    assert_eq!(layout.reads("a/**/x.journal"), ["a"]);

    // Named by the pattern.
    layout.entry("books/a/.y.journal", "a hidden file");
    for (pattern, name) in [
        ("*/.hid/x.journal", "'a/.hid' is a hidden folder"),
        ("*/.*.journal", "'a/.y.journal' is a hidden file"),
    ] {
        let journal = layout.include(pattern).expect(pattern);
        assert!(descriptions(&journal).is_empty(), "{pattern}");
        assert!(skipped(&journal).concat().contains(name), "{journal:?}");
    }
}

#[test]
fn a_hidden_folder_outside_is_reported_without_a_look_inside() {
    let layout = Layout::new("hidden_outside");
    layout.entry("shared/a/.hid/x.journal", "never-shown");
    layout.entry("shared/a/x.journal", "a");
    let journal = layout.include("../shared/**/x.journal").expect("opens");
    assert_eq!(descriptions(&journal), ["a"]);
    let [message] = &skipped(&journal)[..] else {
        panic!("{:?}", journal.findings);
    };
    assert!(message.contains("'../shared/a/.hid'"), "{message}");
    assert!(!message.contains(".hid/x"), "{message}");
}

#[test]
fn a_source_wildcard_that_may_miss_the_newest_file_reads_none() {
    let layout = Layout::new("source_refused");
    layout.write("books/b.rules", &format!("source ./in/*.csv\n{RULES}"));
    layout.write("books/in/a.csv", "2026-01-01,a,1\n");
    layout.link("books/in/b.csv", "/etc/hosts");
    let journal = layout.include("b.rules").expect("opens");
    assert_eq!(descriptions(&journal), Vec::<String>::new());
    let unread = journal.unread_data().expect("reported");
    assert!(unread.message.contains("system location"), "{unread:?}");
}

#[test]
fn a_vault_that_does_not_follow_reports_the_link_and_opens() {
    let layout = Layout::new("phone");
    layout.entry("books/d/a.journal", "a");
    layout.entry("elsewhere/b.journal", "never-shown");
    layout.link("books/d/b.journal", "../../elsewhere/b.journal");
    layout.write("books/main.journal", "include d/*.journal\n");
    let vault = LocalVault::new(layout.base.join("books"));
    let main = VaultPath::new("main.journal").expect("path");
    let journal = parse_journal_in(&vault, &main, &HashMap::new())
        .expect("opens")
        .journal;
    assert_eq!(descriptions(&journal), ["a"]);
    let message = skipped(&journal).concat();
    assert!(message.contains("'d/b.journal'"), "{message}");
    assert!(
        message.contains("can't be read on this device"),
        "{message}"
    );
}
