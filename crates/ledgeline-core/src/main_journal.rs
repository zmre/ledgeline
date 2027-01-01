//! Which journal in a folder is the main one.
//!
//! Books are often several files, one of which includes the others. An app
//! handed a folder has to find that one: [`standalone_journals`] lists the
//! journals nothing else in the folder includes, and [`main_journal`] picks
//! from them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::accrual;
use crate::dirscan::list_books_files;
use crate::parse::parse_journal_in;
use crate::projections::is_projection_name;
use crate::time;
use crate::vault::{Vault, VaultPath};

/// The file extensions hledger reads as journals.
pub const JOURNAL_EXTENSIONS: [&str; 6] =
    ["journal", "j", "hledger", "ledger", "timedot", "timeclock"];

/// How deep, and over how many files, a folder is scanned for journals. The
/// scan skips dot-folders, `node_modules`, `target`, `build` and `dist`, and
/// never follows a symlink.
pub const SCAN_DEPTH: usize = 16;
/// See [`SCAN_DEPTH`].
pub const SCAN_FILES: usize = 20_000;

/// Whether `name` has a journal extension.
#[must_use]
pub fn is_journal_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| JOURNAL_EXTENSIONS.contains(&ext))
}

/// The journal files under the root that no other journal under the root
/// includes, sorted. The parse decides, so it is the include graph hledger
/// would follow.
#[must_use]
pub fn standalone_journals(vault: &dyn Vault) -> Vec<VaultPath> {
    let (files, _) = list_books_files(
        vault,
        VaultPath::root(),
        is_journal_name,
        SCAN_DEPTH,
        SCAN_FILES,
    );
    let journals: Vec<VaultPath> = files
        .into_iter()
        .filter_map(|(id, _)| VaultPath::new(&id).ok())
        .collect();
    // A file already seen as included needs no parse of its own: its
    // includes were read as part of its includer's.
    let included = journals.iter().fold(HashSet::new(), |mut included, path| {
        if !included.contains(path)
            && let Ok(parsed) = parse_journal_in(vault, path, &HashMap::new())
        {
            included.extend(parsed.sources.into_iter().skip(1).map(|s| s.path));
        }
        included
    });
    journals
        .into_iter()
        .filter(|path| !included.contains(path))
        .collect()
}

/// The main one of `standalone` ([`standalone_journals`]): the shallowest
/// named `all` or `main` (`all` first), else the only one. `None` when there is
/// no such choice, and the user has to say.
#[must_use]
pub fn main_journal(standalone: &[VaultPath]) -> Option<VaultPath> {
    let depth = |p: &VaultPath| p.as_str().matches('/').count();
    let named = |stem: &str| {
        standalone
            .iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.rsplit_once('.'))
                    .is_some_and(|(s, _)| s.eq_ignore_ascii_case(stem))
            })
            .min_by_key(|p| depth(p))
            .cloned()
    };
    match (named("all"), named("main")) {
        (Some(all), Some(main)) => Some(if depth(&main) < depth(&all) {
            main
        } else {
            all
        }),
        (Some(one), None) | (None, Some(one)) => Some(one),
        (None, None) => match standalone {
            [only] => Some(only.clone()),
            _ => None,
        },
    }
}

/// Whether `path` is one of the files Ledgeline keeps beside the books and
/// that nothing includes, on purpose: recognition schedules, time tracking and
/// projections. Never the main journal.
#[must_use]
pub fn is_kept_beside_books(path: &VaultPath) -> bool {
    path.file_name().is_some_and(|name| {
        [
            accrual::book::RECOGNITION_FILE,
            time::book::DEFAULT_FILE,
            time::book::DEFAULT_ACCOUNTS_FILE,
        ]
        .contains(&name)
            || is_projection_name(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemVault;

    const TXN: &str = "2026-01-01 Opening\n    assets:cash  1\n    equity\n";

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).expect("a vault path")
    }

    fn main_of(files: &[&str]) -> Option<VaultPath> {
        let vault = files
            .iter()
            .fold(MemVault::new(), |vault, name| vault.with_file(name, TXN));
        main_journal(&standalone_journals(&vault))
    }

    #[test]
    fn an_included_journal_is_not_standalone() {
        let vault = MemVault::new()
            .with_file("Books/books.journal", "include 2026/jan.journal\n")
            .with_file("Books/2026/jan.journal", TXN)
            .with_file("Books/notes.txt", "");
        let standalone = standalone_journals(&vault);
        assert_eq!(standalone, [vp("Books/books.journal")]);
        assert_eq!(main_journal(&standalone), Some(vp("Books/books.journal")));
    }

    #[test]
    fn all_then_main_then_the_only_one() {
        assert_eq!(
            main_of(&["all.journal", "x/main.journal", "other.journal"]),
            Some(vp("all.journal"))
        );
        assert_eq!(
            main_of(&["main.journal", "x/all.journal"]),
            Some(vp("main.journal")),
            "the shallower one"
        );
        assert_eq!(main_of(&["x.journal"]), Some(vp("x.journal")));
        assert_eq!(main_of(&["a.journal", "b.journal"]), None);
        assert_eq!(main_of(&[]), None);
    }

    #[test]
    fn what_ledgeline_keeps_beside_the_books() {
        for name in [
            "recognition.journal",
            "Books/time.journal",
            "time-accounts.journal",
            "plans/projection-series-a.journal",
        ] {
            assert!(is_kept_beside_books(&vp(name)), "{name}");
        }
        assert!(!is_kept_beside_books(&vp("books.journal")));
    }
}
