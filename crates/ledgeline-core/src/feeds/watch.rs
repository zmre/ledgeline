//! The files a watched source names: a `watch` path (a file, a folder, or a
//! glob with `*` and `?` inside names) expanded under the journal's folder,
//! through the [`Vault`].
//!
//! `watch` comes from `ledgeline.toml`, which is untrusted, so the text has
//! already been through [`super::config::check_books_path`] (relative, no
//! `..`, no hidden part). This module adds what only the disk can answer:
//!
//! - a symlink is followed only when it resolves INSIDE the journal's folder
//!   and nowhere hidden; one that leads out is skipped and reported, and when
//!   the watch names it literally the whole watch is [`WatchError::Outside`];
//! - wildcards never match a hidden name, and only regular files are kept;
//! - listings and matches are capped, so a folder holding the user's whole
//!   Downloads history can't turn one sync into a disk walk.
//!
//! Nothing here opens a file. The caller reads each match through the vault.

use std::collections::BTreeSet;

use crate::vault::{Entry, EntryKind, Vault, VaultError, VaultPath};

/// The most files one watch yields. The rest are reported, not read.
pub const MAX_MATCHES: usize = 500;

/// The most entries read from one folder while matching.
const MAX_LISTING: usize = 10_000;

/// Why a watch names nothing usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchError {
    /// The file or folder it names literally isn't there.
    Missing,
    /// It names (through a symlink) something outside the journal's folder,
    /// or somewhere hidden.
    Outside,
}

/// What a watch matched.
#[derive(Debug, Clone, Default)]
pub struct Watched {
    /// Regular files, by their real path in the vault, sorted by path.
    pub files: Vec<Entry>,
    /// What was skipped and why, for the user. No absolute path.
    pub warnings: Vec<String>,
}

/// Expand `watch` below `root` (the journal's folder). A folder (named
/// literally, or as the last part) yields the files directly in it whose
/// extension is `extension` (case-insensitive, no dot). A glob's last part
/// yields whatever it matches. An empty match is `Ok`.
///
/// # Errors
/// [`WatchError::Missing`] when a watch without wildcards names nothing;
/// [`WatchError::Outside`] when it names something outside `root`.
pub fn expand(
    vault: &dyn Vault,
    root: &VaultPath,
    watch: &str,
    extension: &str,
) -> Result<Watched, WatchError> {
    let parts: Vec<&str> = watch
        .trim_end_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let literal = !parts.iter().any(|part| is_glob(part));
    let mut out = Watched::default();
    let mut outside = 0usize;
    let mut frontier: Vec<Entry> = vec![Entry {
        path: root.clone(),
        kind: EntryKind::Dir,
        size: 0,
        modified: std::time::SystemTime::UNIX_EPOCH,
        availability: crate::vault::Availability::Local,
        identity: None,
    }];
    for part in &parts {
        let mut next = Vec::new();
        for dir in frontier.iter().filter(|entry| entry.is_dir()) {
            let candidates: Vec<VaultPath> = if is_glob(part) {
                match vault.list_dir(&dir.path, Some(MAX_LISTING)) {
                    Ok(entries) => entries
                        .into_iter()
                        .filter(|entry| {
                            entry.path.file_name().is_some_and(|name| {
                                !name.starts_with('.') && glob_match(part, name)
                            })
                        })
                        .map(|entry| entry.path)
                        .collect(),
                    Err(_) => Vec::new(),
                }
            } else {
                dir.path.child(part).into_iter().collect()
            };
            for candidate in candidates {
                match resolve(vault, root, &candidate) {
                    Resolved::Found(entry) => next.push(entry),
                    Resolved::Absent => {}
                    Resolved::Outside => outside += 1,
                }
            }
        }
        frontier = next;
    }

    let mut seen = BTreeSet::new();
    let mut extra = 0usize;
    for entry in frontier {
        let files = if entry.is_dir() {
            folder_files(vault, root, &entry.path, extension, &mut outside)
        } else {
            vec![entry]
        };
        for file in files {
            if !seen.insert(file.path.as_str().to_string()) {
                continue;
            }
            if out.files.len() >= MAX_MATCHES {
                extra += 1;
            } else {
                out.files.push(file);
            }
        }
    }
    if literal && out.files.is_empty() && seen.is_empty() {
        // A literal folder that is merely empty is not missing.
        let named_dir = parts
            .iter()
            .try_fold(root.clone(), |dir, part| dir.child(part).ok())
            .is_some_and(
                |path| matches!(resolve(vault, root, &path), Resolved::Found(e) if e.is_dir()),
            );
        if !named_dir {
            return Err(if outside > 0 {
                WatchError::Outside
            } else {
                WatchError::Missing
            });
        }
    }
    if outside > 0 {
        out.warnings.push(format!(
            "{outside} match(es) lead outside the journal's folder or into a hidden one, so they \
             were skipped."
        ));
    }
    if extra > 0 {
        out.warnings.push(format!(
            "Only the first {MAX_MATCHES} files were read; {extra} more matched."
        ));
    }
    out.files
        .sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    Ok(out)
}

/// The regular files directly in `dir` with `extension`.
fn folder_files(
    vault: &dyn Vault,
    root: &VaultPath,
    dir: &VaultPath,
    extension: &str,
    outside: &mut usize,
) -> Vec<Entry> {
    let Ok(entries) = vault.list_dir(dir, Some(MAX_LISTING)) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter(|entry| {
            entry.path.file_name().is_some_and(|name| {
                !name.starts_with('.')
                    && entry
                        .path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
            })
        })
        .filter_map(|entry| match resolve(vault, root, &entry.path) {
            Resolved::Found(found) if found.is_file() => Some(found),
            Resolved::Outside => {
                *outside += 1;
                None
            }
            _ => None,
        })
        .collect()
}

enum Resolved {
    Found(Entry),
    Absent,
    Outside,
}

/// `path`'s entry, through a symlink when it stays inside `root` and out of
/// hidden folders. Only files and folders are found.
fn resolve(vault: &dyn Vault, root: &VaultPath, path: &VaultPath) -> Resolved {
    let entry = match vault.stat(path) {
        Ok(Some(entry)) => entry,
        Ok(None) | Err(_) => return Resolved::Absent,
    };
    let entry = if entry.kind == EntryKind::Symlink {
        match vault.canonicalize(path) {
            Ok(real) if inside_visible(root, &real) => match vault.stat(&real) {
                Ok(Some(target)) => target,
                _ => return Resolved::Absent,
            },
            Ok(_) | Err(VaultError::OutsideRoot { .. } | VaultError::HiddenTarget { .. }) => {
                return Resolved::Outside;
            }
            Err(_) => return Resolved::Absent,
        }
    } else {
        entry
    };
    match entry.kind {
        EntryKind::File | EntryKind::Dir => Resolved::Found(entry),
        _ => Resolved::Absent,
    }
}

/// Whether `path` is below `root` with no hidden part between them.
fn inside_visible(root: &VaultPath, path: &VaultPath) -> bool {
    path.starts_with(root)
        && !path.is_outside()
        && path
            .segments()
            .skip(root.segments().count())
            .all(|segment| !segment.starts_with('.'))
}

fn is_glob(part: &str) -> bool {
    part.contains(['*', '?'])
}

/// Whether `name` matches `pattern`: `*` is any run (including none), `?` is
/// one character, everything else is itself. Case-sensitive, like the disk
/// usually is.
#[must_use]
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and how much of `name` it has taken.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some('?') => {
                p += 1;
                n += 1;
            }
            Some(&c) if c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

// ---------------------------------------------------------------------------
// Candidates for a picker
// ---------------------------------------------------------------------------

/// The kinds of file a source's setup offers to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    /// Fetcher recipes, `*.largs`.
    Recipe,
    /// Statement CSVs, `*.csv`.
    Csv,
    /// Saved emails, `*.eml`.
    Email,
}

/// Folders the candidate scan never descends into (a speed courtesy; the
/// shared scan's entry budget is the real bound).
const PICK_SKIP_DIRS: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

/// How many candidates a picker is offered.
const MAX_PICKS: usize = 500;

fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case(extension))
}

fn is_largs(name: &str) -> bool {
    has_extension(name, "largs")
}

fn is_csv(name: &str) -> bool {
    has_extension(name, "csv")
}

fn is_eml(name: &str) -> bool {
    has_extension(name, "eml")
}

/// The ids (journal-relative, `/`-separated, sorted) of every `kind` file
/// below `main`'s folder: the same walk as rules discovery — hidden entries
/// skipped, depth and entry budgets — but never through a link that leads
/// out, since these are offered as files the books folder holds.
#[must_use]
pub fn candidates(vault: &dyn Vault, main: &VaultPath, kind: PickKind) -> Vec<String> {
    let name_ok: fn(&str) -> bool = match kind {
        PickKind::Recipe => is_largs,
        PickKind::Csv => is_csv,
        PickKind::Email => is_eml,
    };
    let spec = crate::dirscan::ScanSpec {
        name_ok,
        skip_dirs: PICK_SKIP_DIRS,
        max_depth: 8,
        max_files: MAX_PICKS,
        follow_links_out: false,
        symlink_note: "a source's files are read from real files inside the journal's folder",
    };
    let root = main.parent().unwrap_or_default();
    let mut ids = crate::dirscan::scan(vault, root, &spec, |id, _name, _entry| id).files;
    ids.sort();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::LocalVault;

    #[test]
    fn globs_match_like_a_shell() {
        assert!(glob_match("*.csv", "a.csv"));
        assert!(glob_match("chase-*.csv", "chase-2026-01.csv"));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("*", ""));
        assert!(glob_match("**x", "abx"));
        assert!(!glob_match("*.csv", "a.CSV"));
        assert!(!glob_match("a?c", "ac"));
        assert!(!glob_match("chase-*.csv", "chase.csv"));
    }

    fn tree() -> (tempfile::TempDir, LocalVault) {
        let dir = tempfile::tempdir().expect("tempdir");
        let books = dir.path().join("books");
        for folder in ["in/2026", "in/.private", "mail", "empty"] {
            std::fs::create_dir_all(books.join(folder)).expect("mkdir");
        }
        for file in [
            "in/a.csv",
            "in/b.CSV",
            "in/notes.txt",
            "in/.hidden.csv",
            "in/2026/c.csv",
            "in/.private/d.csv",
            "mail/r1.eml",
        ] {
            std::fs::write(books.join(file), "x").expect("write");
        }
        std::fs::write(dir.path().join("secret.csv"), "x").expect("write");
        let vault = LocalVault::new(dir.path());
        (dir, vault)
    }

    fn names(watched: &Watched) -> Vec<&str> {
        watched.files.iter().map(|e| e.path.as_str()).collect()
    }

    #[test]
    fn folders_and_globs_expand_inside_the_books_folder_only() {
        let (_dir, vault) = tree();
        let root = VaultPath::new("books").expect("root");
        let folder = expand(&vault, &root, "in/", "csv").expect("folder");
        assert_eq!(names(&folder), ["books/in/a.csv", "books/in/b.CSV"]);
        let glob = expand(&vault, &root, "in/*/*.csv", "csv").expect("glob");
        assert_eq!(
            names(&glob),
            ["books/in/2026/c.csv"],
            "hidden folders aren't matched"
        );
        let file = expand(&vault, &root, "mail/r1.eml", "eml").expect("file");
        assert_eq!(names(&file), ["books/mail/r1.eml"]);
        assert_eq!(
            expand(&vault, &root, "nope/", "csv").map(|w| w.files.len()),
            Err(WatchError::Missing)
        );
        assert!(
            expand(&vault, &root, "empty", "csv")
                .expect("empty")
                .files
                .is_empty()
        );
        assert!(
            expand(&vault, &root, "in/z*.csv", "csv")
                .expect("no match")
                .files
                .is_empty()
        );
    }

    #[test]
    fn pickers_list_one_kind_and_skip_hidden_files() {
        let (dir, vault) = tree();
        std::fs::create_dir_all(dir.path().join("books/fetch")).expect("mkdir");
        std::fs::write(dir.path().join("books/fetch/stripe.largs"), "x").expect("write");
        let main = VaultPath::new("books/main.journal").expect("main");
        assert_eq!(
            candidates(&vault, &main, PickKind::Csv),
            ["in/2026/c.csv", "in/a.csv", "in/b.CSV"]
        );
        assert_eq!(candidates(&vault, &main, PickKind::Email), ["mail/r1.eml"]);
        assert_eq!(
            candidates(&vault, &main, PickKind::Recipe),
            ["fetch/stripe.largs"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_books_folder_are_refused() {
        let (dir, vault) = tree();
        let books = dir.path().join("books");
        std::os::unix::fs::symlink(dir.path(), books.join("up")).expect("link");
        std::os::unix::fs::symlink(dir.path().join("secret.csv"), books.join("in/out.csv"))
            .expect("link");
        std::os::unix::fs::symlink(books.join("in/a.csv"), books.join("mail/inside.csv"))
            .expect("link");
        let root = VaultPath::new("books").expect("root");
        assert_eq!(
            expand(&vault, &root, "up", "csv").map(|w| w.files.len()),
            Err(WatchError::Outside)
        );
        let folder = expand(&vault, &root, "in", "csv").expect("folder");
        assert_eq!(names(&folder), ["books/in/a.csv", "books/in/b.CSV"]);
        assert_eq!(folder.warnings.len(), 1, "{:?}", folder.warnings);
        let inside = expand(&vault, &root, "mail/*.csv", "csv").expect("inside");
        assert_eq!(names(&inside), ["books/in/a.csv"], "a link inside resolves");
    }
}
