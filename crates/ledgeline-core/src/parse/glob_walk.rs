//! The files a glob matches, as hledger 2 finds them (settled on hledger
//! 2.0.99 with invented files, 2026-12-23), under the guards of an `include`
//! by name.
//!
//! - `*`, `?` and `[...]` match a link to a file or a folder like the file or
//!   folder itself, never a name starting with `.`. A link that leads nowhere
//!   is no match.
//! - `**` is the folders it starts from, those directly in them (links too,
//!   hidden ones not), and every real folder below those, hidden ones too. In
//!   all but the first, no later segment enters a linked folder either. So a
//!   loop of links ends. After a second `**`, `*` matches a hidden file too.
//! - One file under two names is two matches.
//!
//! What hledger reads and Ledgeline won't is never passed over in silence: a
//! link the guards refuse, a hidden file or folder, a file that isn't a regular
//! one, and a name no [`VaultPath`] can hold.

use std::collections::BTreeMap;

use super::{
    IncludeRefusal, MAX_GLOB_DIRS, ParseError, glob_match, hidden_component, hidden_refused,
    resolve_placed,
};
use crate::vault::{Entry, EntryKind, Vault, VaultPath};

/// What a glob matched.
#[derive(Debug, Default)]
pub(super) struct GlobMatches {
    /// The files, by the names they were reached by, sorted.
    pub files: Vec<VaultPath>,
    /// Why something it matches, or a folder it would look in, isn't read.
    pub skipped: Vec<ParseError>,
}

/// The files below `base` that match the glob `segments`. A name is hidden
/// below `root`, as for any include.
///
/// # Errors
/// [`ParseError::Include`] when the walk is over its budget
/// ([`MAX_GLOB_DIRS`]).
pub(super) fn walk_glob(
    vault: &dyn Vault,
    root: &VaultPath,
    base: VaultPath,
    segments: &[&str],
) -> Result<GlobMatches, ParseError> {
    let mut walk = GlobWalk {
        vault,
        root,
        stars: 0,
        walked: 0,
        walked_hidden: 0,
        hidden: BTreeMap::new(),
        skipped: BTreeMap::new(),
    };
    let mut dirs = vec![Found {
        path: base,
        below_stars: false,
        hidden_in: None,
    }];
    let mut files = Vec::new();
    let last = segments.len().saturating_sub(1);
    for (at, segment) in segments.iter().enumerate() {
        let is_last = at == last;
        if *segment == "**" {
            walk.stars += 1;
            dirs = walk.descendants(dirs)?;
            if is_last {
                files = walk.matching(&dirs, "*", EntryKind::File)?;
            }
        } else if is_last {
            files = walk.matching(&dirs, segment, EntryKind::File)?;
        } else {
            dirs = walk.matching(&dirs, segment, EntryKind::Dir)?;
        }
    }
    let mut read = Vec::new();
    for Found {
        path, hidden_in, ..
    } in files
    {
        match hidden_in {
            None => read.push(path),
            Some(folder) => {
                walk.hidden
                    .entry(folder)
                    .or_insert(None)
                    .get_or_insert(path);
            }
        }
    }
    read.sort();
    read.dedup();
    let hidden = walk.hidden.into_iter().map(|(hidden, file)| {
        let message = match file {
            Some(file) if file == hidden => {
                format!("'{hidden}' is a hidden file, which includes may not read")
            }
            Some(file) => format!(
                "'{hidden}' is a hidden folder, which includes may not read, and holds files \
                 that match, such as '{file}'"
            ),
            None => format!(
                "'{hidden}' is a hidden folder, which includes may not read, and may hold files \
                 that match"
            ),
        };
        refused(IncludeRefusal::Hidden, message)
    });
    Ok(GlobMatches {
        files: read,
        skipped: walk.skipped.into_values().chain(hidden).collect(),
    })
}

/// What `path`, a place by the name it was reached by, really is: described
/// by what a link leads to, under the guards every include has. `None` when
/// nothing is there.
///
/// # Errors
/// A guard's refusal, naming `as_written`.
pub(super) fn describe(
    vault: &dyn Vault,
    root: &VaultPath,
    path: &VaultPath,
    as_written: &str,
) -> Result<Option<Entry>, ParseError> {
    let (path, target) = resolve_placed(vault, path.clone(), as_written)?;
    let entry = if target.is_some() {
        vault
            .follow_link_out(&path)
            .ok()
            .flatten()
            .and_then(|linked| linked.entry)
    } else if let Some(hidden) = hidden_component(&path, root) {
        return Err(hidden_refused(as_written, hidden));
    } else {
        vault.stat(&path).ok().flatten()
    };
    Ok(entry)
}

fn refused(refusal: IncludeRefusal, message: String) -> ParseError {
    ParseError::IncludeRefused { refusal, message }
}

/// A file or folder the walk has reached.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Found {
    path: VaultPath,
    /// Whether it is below a folder the first `**` starts from. In those,
    /// linked folders aren't entered, and a `**` enters hidden ones.
    below_stars: bool,
    /// The topmost hidden folder it is in (or the hidden file it is), when
    /// hledger reads on in there. Nothing in one is read here.
    hidden_in: Option<VaultPath>,
}

/// One glob's walk, with its budget ([`MAX_GLOB_DIRS`]).
struct GlobWalk<'v> {
    vault: &'v dyn Vault,
    root: &'v VaultPath,
    /// The `**` segments so far.
    stars: usize,
    walked: usize,
    walked_hidden: usize,
    /// The first match in each hidden folder, or `None` for one that can't be
    /// looked through.
    hidden: BTreeMap<VaultPath, Option<VaultPath>>,
    /// By message, so each is said once.
    skipped: BTreeMap<String, ParseError>,
}

impl GlobWalk<'_> {
    fn skip(&mut self, why: ParseError) {
        self.skipped.insert(why.to_string(), why);
    }

    /// `dirs` and the folders below them that a `**` segment matches, breadth
    /// first.
    fn descendants(&mut self, dirs: Vec<Found>) -> Result<Vec<Found>, ParseError> {
        let mut frontier = dirs.clone();
        let mut all = dirs;
        while !frontier.is_empty() {
            frontier = self.matching(&frontier, "**", EntryKind::Dir)?;
            all.extend(frontier.iter().cloned());
        }
        // A second `**` reaches some of them twice.
        all.sort();
        all.dedup();
        Ok(all)
    }

    /// The entries of kind `kind` in `dirs` whose names match the glob segment
    /// `segment`, one level down for a `**`, sorted.
    fn matching(
        &mut self,
        dirs: &[Found],
        segment: &str,
        kind: EntryKind,
    ) -> Result<Vec<Found>, ParseError> {
        let is_stars = segment == "**";
        let mut found = Vec::new();
        for dir in dirs {
            let Some(entries) = self.list(dir)? else {
                continue;
            };
            let unlisted = self.vault.unlisted_names(&dir.path);
            if entries.len() + unlisted.len() >= MAX_GLOB_DIRS {
                self.skip(ParseError::Include(format!(
                    "'{}' holds more than {MAX_GLOB_DIRS} files, so some may not have been seen",
                    dir.path
                )));
            }
            let stars = self.stars;
            let matches = |name: &str| {
                if name.starts_with('.') {
                    (is_stars && dir.below_stars)
                        || ((segment.starts_with('.') || (stars > 1 && !is_stars))
                            && glob_match(segment, name))
                } else {
                    glob_match(segment, name)
                }
            };
            for (name, its_kind) in &unlisted {
                if (*its_kind == kind || *its_kind == EntryKind::Symlink) && matches(name) {
                    self.skip(ParseError::Include(format!(
                        "'{name}' in '{}' has a name Ledgeline can't write on every system",
                        dir.path
                    )));
                }
            }
            for entry in entries.iter().filter(|entry| matches(entry.name())) {
                let Ok(path) = dir.path.child(entry.name()) else {
                    continue;
                };
                let is_hidden = entry.name().starts_with('.');
                let to = Found {
                    below_stars: self.stars > 0,
                    hidden_in: dir
                        .hidden_in
                        .clone()
                        .or_else(|| is_hidden.then(|| path.clone())),
                    path,
                };
                if self.goes_on(entry, &to, dir, kind) {
                    found.push(to);
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// Whether `entry`, which is `to` in `dir`, is a file or folder (`kind`)
    /// the walk goes on with. Says so when it may be one and isn't read.
    fn goes_on(&mut self, entry: &Entry, to: &Found, dir: &Found, kind: EntryKind) -> bool {
        match (entry.kind, &to.hidden_in) {
            (its, _) if its == kind => true,
            (EntryKind::Symlink, _) if kind == EntryKind::Dir && dir.below_stars => false,
            // No link in there is followed, only reported.
            (EntryKind::Symlink, Some(folder)) => {
                self.hidden
                    .entry(folder.clone())
                    .or_insert(None)
                    .get_or_insert(to.path.clone());
                false
            }
            (EntryKind::Symlink, None) => {
                match describe(self.vault, self.root, &to.path, to.path.as_str()) {
                    Ok(entry) => entry.is_some_and(|entry| entry.kind == kind),
                    Err(why) => {
                        self.skip(why);
                        false
                    }
                }
            }
            (EntryKind::Other, _) if kind == EntryKind::File => {
                self.skip(refused(
                    IncludeRefusal::NotRegularFile,
                    format!(
                        "'{}' is not a regular file (a pipe, socket or device), which includes \
                         may not read",
                        to.path
                    ),
                ));
                false
            }
            _ => false,
        }
    }

    /// What `dir` holds, or `None` when it can't be listed. Over the budget is
    /// an error, except in a hidden folder, which is only looked through to
    /// say what isn't read.
    fn list(&mut self, dir: &Found) -> Result<Option<Vec<Entry>>, ParseError> {
        let list = |vault: &dyn Vault| vault.list_dir(&dir.path, Some(MAX_GLOB_DIRS)).ok();
        let Some(folder) = &dir.hidden_in else {
            self.walked += 1;
            return if self.walked > MAX_GLOB_DIRS {
                Err(ParseError::Include(format!(
                    "a glob include walked more than {MAX_GLOB_DIRS} directories"
                )))
            } else {
                Ok(list(self.vault))
            };
        };
        self.walked_hidden += 1;
        let entries = (self.walked_hidden <= MAX_GLOB_DIRS)
            .then(|| list(self.vault))
            .flatten();
        if entries.is_none() {
            self.hidden.entry(folder.clone()).or_insert(None);
        }
        Ok(entries)
    }
}
