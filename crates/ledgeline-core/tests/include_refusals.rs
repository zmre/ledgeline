//! Which guard refused an `include` (#157), as a kind and not only as text:
//! [`ParseError::include_refusal`] survives locating and concealment, so a
//! host (Ledgeline Reporter, plan 57) words its own message from it, and a
//! refusal inside a file outside the folder still says which guard it was.
//! Also [`admit_named_journal`] — a journal a host names, judged as an
//! include — [`files_outside`] measured from any folder, and a main file
//! outside the folder keeping its text out of errors.
#![cfg(unix)]

use ledgeline_core::journals::files_outside;
use ledgeline_core::parse::{
    IncludeRefusal, ParseError, admit_named_journal, parse_journal, parse_journal_in,
};
use ledgeline_core::vault::{LocalVault, MemVault, VaultPath};
use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

const TXN: &str = "2026-01-01 x\n    expenses:a   $1.00\n    assets:b\n";

/// The marker an outside file holds; never in an error.
const SECRET: &str = "refusal-secret-line";

/// `base/books` (the folder), `base/shared` and `base/.hidden` beside it.
struct Layout {
    base: PathBuf,
}

impl Layout {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "ledgeline_include_refusals_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        for sub in ["books", "shared", ".hidden"] {
            std::fs::create_dir_all(base.join(sub)).expect("dir");
        }
        let base = base.canonicalize().expect("canonical base");
        Self { base }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.base.join(relative)
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.path(relative);
        std::fs::write(&path, contents).expect("write fixture");
        path
    }

    fn link(&self, link: &str, target: impl AsRef<Path>) {
        symlink(target, self.path(link)).expect("symlink");
    }

    fn vault(&self) -> LocalVault {
        LocalVault::new(self.path("books"))
            .following_links_out()
            .with_home_dir(self.path("shared"))
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("vault path")
}

fn parse_err(main: &Path) -> ParseError {
    let text = std::fs::read_to_string(main).expect("read main");
    parse_journal(&text, &main.to_string_lossy()).expect_err("refused")
}

#[test]
fn each_guard_is_named_by_its_kind_and_the_text_is_unchanged() {
    let layout = Layout::new("kinds");
    layout.write(".hidden/x.journal", TXN);
    for (include, expected, words) in [
        (
            "../.hidden/x.journal",
            IncludeRefusal::Hidden,
            "leads into a hidden location",
        ),
        (
            "/etc/hosts",
            IncludeRefusal::System,
            "into a system location",
        ),
        (
            "//server/share/x.journal",
            IncludeRefusal::Network,
            "is a network or device path",
        ),
    ] {
        let main = layout.write("books/main.journal", &format!("include {include}\n"));
        let err = parse_err(&main);
        assert_eq!(err.include_refusal(), Some(expected), "{err}");
        let text = err.to_string();
        assert!(text.contains("include error: "), "{text}");
        assert!(text.contains(words), "{text}");
    }
    // A hidden entry inside the folder, too.
    std::fs::create_dir_all(layout.path("books/.git")).expect("dir");
    layout.write("books/.git/config", "[core]\n");
    let main = layout.write("books/main.journal", "include .git/config\n");
    assert_eq!(
        parse_err(&main).include_refusal(),
        Some(IncludeRefusal::Hidden)
    );
    // Any other error has none.
    let main = layout.write("books/main.journal", "include missing.journal\n");
    assert_eq!(parse_err(&main).include_refusal(), None);
}

#[test]
fn a_vault_that_does_not_follow_says_not_followed() {
    let vault = MemVault::new().with_file("main.journal", "include ../x.journal\n");
    let err = parse_journal_in(&vault, &vp("main.journal"), &HashMap::new()).expect_err("refused");
    assert_eq!(err.include_refusal(), Some(IncludeRefusal::NotFollowed));
    assert!(err.to_string().contains("can't be read on this device"));
}

#[test]
fn a_refusal_inside_an_outside_file_names_its_guard_and_no_text() {
    let layout = Layout::new("nested");
    layout.write(
        "shared/x.journal",
        &format!("include ../.hidden/y.journal\n{SECRET}\n"),
    );
    layout.write(".hidden/y.journal", TXN);
    let main = layout.write("books/main.journal", "include ../shared/x.journal\n");
    let err = parse_err(&main);
    assert_eq!(err.include_refusal(), Some(IncludeRefusal::Hidden));
    let text = err.to_string();
    assert!(
        text.contains("an include on this line could not be followed: it leads into a hidden"),
        "{text}"
    );
    assert!(text.contains("its text is not shown"), "{text}");
    assert!(!text.contains(SECRET), "{text}");
    assert!(!text.contains(".hidden/y"), "{text}");
}

#[test]
fn a_named_journal_is_admitted_as_an_include_written_there_would_be() {
    let layout = Layout::new("named");
    layout.write("shared/x.journal", TXN);
    layout.write("books/in.journal", TXN);
    layout.link("books/link.journal", layout.path("shared/x.journal"));
    layout.link("books/hosts.journal", "/etc/hosts");
    let vault = layout.vault();
    let admit = |base: &str, written: &str| admit_named_journal(&vault, &vp(base), written);
    assert_eq!(admit("", "in.journal").expect("inside"), vp("in.journal"));
    let out = admit("", "../shared/x.journal").expect("by a path");
    assert!(out.is_outside(), "{out:?}");
    assert_eq!(out.as_str(), "../shared/x.journal");
    let home = admit("", "~/x.journal").expect("by ~");
    assert_eq!(home, out, "~ is placed where it really is");
    assert_eq!(
        admit("", "link.journal").expect("a link"),
        vp("link.journal")
    );
    let refused = |base: &str, written: &str| {
        admit(base, written)
            .expect_err(written)
            .include_refusal()
            .expect("a guard")
    };
    assert_eq!(refused("", "../.hidden/x.journal"), IncludeRefusal::Hidden);
    assert_eq!(refused("", "hosts.journal"), IncludeRefusal::System);
    assert_eq!(refused("", "//server/x.journal"), IncludeRefusal::Network);
    assert_eq!(refused("", ".git/x.journal"), IncludeRefusal::Hidden);
}

#[test]
fn files_outside_are_measured_from_the_folder_asked_about() {
    let layout = Layout::new("outside_of");
    layout.write("shared/x.journal", "include y.journal\n");
    layout.write("shared/y.journal", TXN);
    let vault = layout.vault();
    let main =
        admit_named_journal(&vault, &VaultPath::root(), "../shared/x.journal").expect("admitted");
    let parsed = parse_journal_in(&vault, &main, &HashMap::new()).expect("parses");
    assert_eq!(
        files_outside(&vault, &VaultPath::root(), &parsed.journal.source_files),
        ["../shared/x.journal", "../shared/y.journal"]
    );
}

#[test]
fn a_main_file_outside_the_folder_keeps_its_text_out_of_errors() {
    let layout = Layout::new("outside_main");
    layout.write("shared/bad.journal", &format!("{SECRET}\n"));
    let vault = layout.vault();
    let main =
        admit_named_journal(&vault, &VaultPath::root(), "../shared/bad.journal").expect("admitted");
    let text = parse_journal_in(&vault, &main, &HashMap::new())
        .expect_err("does not parse")
        .to_string();
    assert!(text.contains("its text is not shown"), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}
