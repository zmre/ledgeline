//! The root include tree a user journal is written against: which file is
//! which (from its first line), which repos have a journal of their own, and
//! what every file already records. Built from one parse of the root through
//! `ledgeline_core`; everything here is pure and tested below.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use ledgeline_core::model::{Journal, Transaction};

use crate::error::{Error, Result};
use crate::model::ItemKind;
use crate::render::account_segment;
use crate::state::{parse_date, tag};

const WRITTEN_BY: &str = ", written by ledgeline-repo-journal.";
const REPO_TITLE: &str = "; Activity of github.com/";
const USER_TITLE: &str = "; Activity of github user ";

/// What a file in the tree is, from its first line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    /// A repo journal (`render::header`), which owns `owner/name`.
    Repo {
        owner: String,
        name: String,
    },
    /// A user journal ([`user_title`]).
    User {
        login: String,
        year: i32,
    },
    Other,
}

/// The first line of a user journal.
pub fn user_title(login: &str, year: i32) -> String {
    format!("{USER_TITLE}{login} in {year}{WRITTEN_BY}")
}

/// A file's role from its first line (a BOM and a `\r` are ignored).
pub fn role(first_line: &str) -> Role {
    let line = first_line.trim_start_matches('\u{feff}').trim_end();
    let Some(body) = line.strip_suffix(WRITTEN_BY) else {
        return Role::Other;
    };
    if let Some(owner_repo) = body.strip_prefix(REPO_TITLE)
        && let Some((owner, name)) = owner_repo.split_once('/')
        && !owner.is_empty()
        && !name.is_empty()
    {
        return Role::Repo {
            owner: owner.to_string(),
            name: name.to_string(),
        };
    }
    body.strip_prefix(USER_TITLE)
        .and_then(|rest| rest.rsplit_once(" in "))
        .and_then(|(login, year)| Some((login, year.parse().ok()?)))
        .filter(|(login, _)| !login.is_empty())
        .map_or(Role::Other, |(login, year)| Role::User {
            login: login.to_string(),
            year,
        })
}

/// `github:OWNER:NAME`, as `sync` builds it.
pub fn repo_prefix(owner: &str, name: &str) -> String {
    format!(
        "github:{}:{}",
        account_segment(owner),
        account_segment(name)
    )
}

/// A transaction's repo prefix: the first three segments of its first
/// account under `github:`. Lowercased, so names that differ only in case
/// (GitHub's aren't case-sensitive) are one repo.
pub fn prefix_of<'a>(accounts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    accounts
        .into_iter()
        .find(|a| a.starts_with("github:"))
        .map(|a| a.split(':').take(3).collect::<Vec<_>>().join(":"))
        .filter(|p| p.matches(':').count() == 2)
        .map(|p| p.to_lowercase())
}

/// `OWNER` and `NAME` back out of a prefix built by [`repo_prefix`] (GitHub
/// names are already account-safe, so nothing was dropped).
pub fn repo_of_prefix(prefix: &str) -> Option<(String, String)> {
    let mut parts = prefix.strip_prefix("github:")?.split(':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(o), Some(n), None) if !o.is_empty() && !n.is_empty() => {
            Some((o.to_string(), n.to_string()))
        }
        _ => None,
    }
}

/// `--skip OWNER/REPO` patterns; `OWNER/*` skips a whole owner. Matched
/// without regard to case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skip(Vec<(String, Option<String>)>);

impl Skip {
    pub fn parse(patterns: &[String]) -> Result<Skip> {
        let part = |s: &str| !s.is_empty() && !s.contains(['/', '*']);
        patterns
            .iter()
            .map(|p| match p.trim().split_once('/') {
                Some((o, "*")) if part(o) => Ok((o.to_lowercase(), None)),
                Some((o, n)) if part(o) && part(n) => {
                    Ok((o.to_lowercase(), Some(n.to_lowercase())))
                }
                _ => Err(Error::new(format!(
                    "--skip {p}: expected OWNER/REPO or OWNER/*"
                ))),
            })
            .collect::<Result<_>>()
            .map(Skip)
    }

    pub fn matches(&self, owner: &str, name: &str) -> bool {
        let (owner, name) = (owner.to_lowercase(), name.to_lowercase());
        self.0
            .iter()
            .any(|(o, n)| *o == owner && n.as_ref().is_none_or(|n| *n == name))
    }
}

/// One issue or PR of one repo.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemKey {
    /// Lowercased, as [`prefix_of`] gives it.
    pub prefix: String,
    pub kind: ItemKind,
    pub number: u64,
}

/// One timeline step of an item, as two files would both write it: what
/// makes it the same fact wherever it's recorded.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StepKey {
    pub item: ItemKey,
    /// `opened`, `reopened`, `closed` or `merged`.
    pub event: String,
    /// The step's (local) date.
    pub date: NaiveDate,
    /// The actor's `user:` value, lowercased (GitHub logins aren't
    /// case-sensitive).
    pub user: String,
}

impl StepKey {
    pub fn new(
        prefix: &str,
        kind: ItemKind,
        number: u64,
        event: &str,
        date: NaiveDate,
        user: &str,
    ) -> StepKey {
        StepKey {
            item: ItemKey {
                prefix: prefix.to_lowercase(),
                kind,
                number,
            },
            event: event.to_string(),
            date,
            user: user.to_lowercase(),
        }
    }
}

/// What a set of transactions already records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// Commits (`hash:` tags).
    pub hashes: HashSet<String>,
    /// Timeline steps recorded, with how many times each (a same-day
    /// close, reopen and close is two of one key).
    pub steps: HashMap<StepKey, usize>,
    /// Opened and reopened steps less closed and merged ones, per item: above
    /// zero, it was still open when last recorded.
    pub open: HashMap<ItemKey, i64>,
    /// Items whose `opened` step is recorded here.
    pub opened: HashSet<ItemKey>,
    /// Transactions per (lowercased) repo prefix.
    pub per_prefix: HashMap<String, usize>,
}

impl Index {
    /// Record one transaction, the way `State::from_journal` reads it, but
    /// with items keyed by repo as well.
    pub fn add(&mut self, tx: &Transaction) {
        let prefix = prefix_of(tx.postings.iter().map(|p| p.account.0.as_str()));
        if let Some(hash) = tag(tx, "hash") {
            self.hashes.insert(hash.to_string());
        }
        if let Some(p) = &prefix {
            *self.per_prefix.entry(p.clone()).or_default() += 1;
        }
        let event = tag(tx, "event");
        let date = parse_date(&tx.date);
        let user = tag(tx, "user").unwrap_or_default();
        let items = [ItemKind::Issue, ItemKind::Pr]
            .into_iter()
            .filter_map(|kind| Some((kind, tag(tx, kind.tag())?.parse::<u64>().ok()?)));
        for (kind, number) in items {
            let (Some(prefix), Some(event)) = (&prefix, event) else {
                continue;
            };
            if let Some(date) = date {
                let step = StepKey::new(prefix, kind, number, event, date, user);
                *self.steps.entry(step).or_default() += 1;
            }
            let key = ItemKey {
                prefix: prefix.clone(),
                kind,
                number,
            };
            *self.open.entry(key.clone()).or_default() += match event {
                "opened" | "reopened" => 1,
                "closed" | "merged" => -1,
                _ => 0,
            };
            if event == "opened" {
                self.opened.insert(key);
            }
        }
    }

    /// Everything in `self` and `other`, counts summed.
    pub fn merged(mut self, other: &Index) -> Index {
        self.hashes.extend(other.hashes.iter().cloned());
        add_counts(&mut self.steps, &other.steps);
        add_counts(&mut self.open, &other.open);
        add_counts(&mut self.per_prefix, &other.per_prefix);
        self.opened.extend(other.opened.iter().cloned());
        self
    }
}

fn add_counts<K, V>(into: &mut HashMap<K, V>, from: &HashMap<K, V>)
where
    K: Clone + Eq + std::hash::Hash,
    V: Copy + Default + std::ops::AddAssign,
{
    from.iter()
        .for_each(|(k, n)| *into.entry(k.clone()).or_default() += *n);
}

/// One file of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    /// As the parser recorded it.
    pub path: PathBuf,
    /// [`path_key`] of `path`: what the tree compares.
    pub key: PathBuf,
    pub role: Role,
    pub index: Index,
    /// Accounts this file declares.
    pub declared: HashSet<String>,
}

impl TreeFile {
    fn new(path: &Path, role: Role) -> TreeFile {
        TreeFile {
            path: path.to_path_buf(),
            key: path_key(path),
            role,
            index: Index::default(),
            declared: HashSet::new(),
        }
    }
}

/// Every file of a root's include tree, in the order they were read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub files: Vec<TreeFile>,
}

/// A path as the tree compares them: canonicalized (symbolic links
/// resolved, no Windows `\\?\`), or as given when it can't be. The parser
/// records an included file by its place under the root's folder, so one
/// reached through a linked folder (iCloud Drive's `~/iCloud`, say) keeps the
/// link in its path.
pub fn path_key(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| dunce::simplified(path).to_path_buf())
}

/// Whether `a` and `b` are one file ([`path_key`]).
pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || path_key(a) == path_key(b)
}

impl Tree {
    /// The files of `journal` with what each records. `first_lines` holds each
    /// source file's first line (missing: [`Role::Other`]).
    pub fn from_journal(journal: &Journal, first_lines: &HashMap<PathBuf, String>) -> Tree {
        let mut tree = Tree {
            files: journal
                .source_files
                .iter()
                .map(|path| {
                    TreeFile::new(path, first_lines.get(path).map_or(Role::Other, |l| role(l)))
                })
                .collect(),
        };
        for tx in &journal.transactions {
            tree.file_mut(&tx.source_file).index.add(tx);
        }
        for decl in &journal.accounts {
            for d in decl.directives() {
                tree.file_mut(&d.source_file)
                    .declared
                    .insert(decl.name.0.clone());
            }
        }
        tree
    }

    /// Where `path` is in `files`: as recorded (every transaction's own file
    /// is, so this is cheap), else by [`path_key`].
    fn position(&self, path: &Path) -> Option<usize> {
        self.files.iter().position(|f| f.path == path).or_else(|| {
            let key = path_key(path);
            self.files.iter().position(|f| f.key == key)
        })
    }

    fn file_mut(&mut self, path: &Path) -> &mut TreeFile {
        let at = self.position(path).unwrap_or_else(|| {
            self.files.push(TreeFile::new(path, Role::Other));
            self.files.len() - 1
        });
        &mut self.files[at]
    }

    pub fn file(&self, path: &Path) -> Option<&TreeFile> {
        self.position(path).map(|i| &self.files[i])
    }

    /// Every file but `own` (all its copies, if the tree reads it twice).
    fn others<'a>(&'a self, own: &Path) -> impl Iterator<Item = &'a TreeFile> {
        let key = path_key(own);
        self.files.iter().filter(move |f| f.key != key)
    }

    /// Add what a just-written (or would-be-written) batch records to the
    /// file at `path`, so a later run in the same process sees it.
    pub fn absorb(&mut self, path: &Path, batch: &Journal) {
        let file = self.file_mut(path);
        batch.transactions.iter().for_each(|tx| file.index.add(tx));
        file.declared
            .extend(batch.accounts.iter().map(|a| a.name.0.clone()));
    }

    /// Lowercased `owner/name` → the repo journal that owns it.
    pub fn owned(&self) -> BTreeMap<String, PathBuf> {
        self.files
            .iter()
            .filter_map(|f| match &f.role {
                Role::Repo { owner, name } => {
                    Some((format!("{owner}/{name}").to_lowercase(), f.path.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Every file but `own`, folded into one index.
    pub fn others_index(&self, own: &Path) -> Index {
        self.others(own)
            .fold(Index::default(), |acc, f| acc.merged(&f.index))
    }

    /// Accounts declared anywhere but `own`.
    pub fn others_declared(&self, own: &Path) -> HashSet<String> {
        self.others(own)
            .flat_map(|f| f.declared.iter().cloned())
            .collect()
    }

    /// For each user journal (other than `skip_own`, when given) with
    /// transactions under a repo that now has its own journal: the file, its
    /// login and year, and the count per owned repo. Those are counted
    /// twice.
    pub fn double_counted(&self, skip_own: Option<&Path>) -> Vec<DoubleCount> {
        let owned: Vec<(String, String)> = self
            .owned()
            .into_keys()
            .filter_map(|owner_repo| {
                let (o, n) = owner_repo.split_once('/')?;
                Some((repo_prefix(o, n).to_lowercase(), owner_repo.clone()))
            })
            .collect();
        let skip = skip_own.map(path_key);
        self.files
            .iter()
            .filter(|f| skip.as_ref() != Some(&f.key))
            .filter_map(|f| {
                let Role::User { login, year } = &f.role else {
                    return None;
                };
                let repos: Vec<(String, usize)> = owned
                    .iter()
                    .filter_map(|(prefix, owner_repo)| {
                        let n = f.index.per_prefix.get(prefix).copied().unwrap_or(0);
                        (n > 0).then(|| (owner_repo.clone(), n))
                    })
                    .collect();
                (!repos.is_empty()).then(|| DoubleCount {
                    // Shown in the warning's rebuild command: no `\\?\`.
                    path: dunce::simplified(&f.path).to_path_buf(),
                    login: login.clone(),
                    year: *year,
                    repos,
                })
            })
            .collect()
    }

    /// Items `login` opened before `year` (in their earlier user journals)
    /// that `index` still has open.
    pub fn still_open(&self, login: &str, year: i32, index: &Index) -> Vec<ItemKey> {
        let mut keys: Vec<ItemKey> = self
            .files
            .iter()
            .filter(|f| {
                matches!(&f.role, Role::User { login: l, year: y }
                    if l.eq_ignore_ascii_case(login) && *y < year)
            })
            .flat_map(|f| f.index.opened.iter())
            .filter(|k| index.open.get(*k).copied().unwrap_or(0) > 0)
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        keys.sort();
        keys
    }
}

/// A user journal with transactions a repo journal also records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoubleCount {
    pub path: PathBuf,
    pub login: String,
    pub year: i32,
    /// `(owner/name, transactions)` per owned repo.
    pub repos: Vec<(String, usize)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::parse::parse_journal;

    const REPO_HEAD: &str =
        "; Activity of github.com/zmre/Ledgeline, written by ledgeline-repo-journal.";

    #[test]
    fn roles_from_first_lines() {
        assert_eq!(
            role(REPO_HEAD),
            Role::Repo {
                owner: "zmre".into(),
                name: "Ledgeline".into()
            }
        );
        // The real header's first line, BOM and CRLF tolerated.
        let first = crate::render::header("o/r", "github:o:r");
        let line = first.lines().next().unwrap();
        assert_eq!(
            role(&format!("\u{feff}{line}\r")),
            Role::Repo {
                owner: "o".into(),
                name: "r".into()
            }
        );
        assert_eq!(
            role(&user_title("zmre", 2026)),
            Role::User {
                login: "zmre".into(),
                year: 2026
            }
        );
        assert_eq!(
            role("; Activity of github user zmre in 20x6, written by ledgeline-repo-journal."),
            Role::Other
        );
        assert_eq!(
            role("; Activity of github.com/noslash, written by ledgeline-repo-journal."),
            Role::Other
        );
        assert_eq!(role("; Activity of github.com/o/r"), Role::Other);
        assert_eq!(role("include x.journal"), Role::Other);
        assert_eq!(role(""), Role::Other);
    }

    #[test]
    fn skip_patterns() {
        let skip = Skip::parse(&["Acme/*".into(), "zmre/Dotfiles".into()]).unwrap();
        assert!(skip.matches("acme", "anything"));
        assert!(skip.matches("ZMRE", "dotfiles"));
        assert!(!skip.matches("zmre", "ledgeline"));
        assert!(!skip.matches("acme-corp", "x"));
        for bad in ["zmre", "/r", "o/", "o/r/x", "*/r"] {
            assert!(Skip::parse(&[bad.to_string()]).is_err(), "{bad}");
        }
        assert!(!Skip::default().matches("o", "r"));
    }

    #[test]
    fn prefixes() {
        assert_eq!(repo_prefix("zmre", "ledge;line"), "github:zmre:ledgeline");
        assert_eq!(
            prefix_of(["other:x", "github:Zmre:Ledgeline:issues:open"]),
            Some("github:zmre:ledgeline".into())
        );
        assert_eq!(prefix_of(["github:only"]), None);
        assert_eq!(prefix_of(["assets:bank"]), None);
        assert_eq!(repo_of_prefix("github:o:r"), Some(("o".into(), "r".into())));
        assert_eq!(repo_of_prefix("github:o"), None);
        assert_eq!(repo_of_prefix("github:o:r:x"), None);
    }

    /// A temp folder with a root including a repo journal (o/r), two user
    /// journals (zmre 2025 and 2026) and a plain file.
    fn books(dir: &Path) -> (Journal, HashMap<PathBuf, String>) {
        let files = [
            (
                "root.journal",
                "include repo.journal\ninclude github-user-*.journal\ninclude plain.journal\n",
            ),
            (
                "repo.journal",
                "; Activity of github.com/o/r, written by ledgeline-repo-journal.\n\
                 account github:o:r:commits\n\n\
                 2026-01-02 ann | One  ; hash:aaa, user:ann\n    (github:o:r:commits)  1 commit\n\n\
                 2026-01-03 ann | Opened issue #4: x  ; issue:4, event:opened, user:ann\n    \
                 (github:o:r:issues:opened)  1 issue\n    (github:o:r:issues:open)  1 issue\n",
            ),
            (
                "github-user-zmre-2025.journal",
                "; Activity of github user zmre in 2025, written by ledgeline-repo-journal.\n\
                 account github:x:y:prs:opened\n\n\
                 2025-12-30 zmre | Opened PR #7: a  ; pr:7, event:opened, user:zmre\n    (github:x:y:prs:opened)  1 pr\n\n\
                 2025-12-30 zmre | Opened PR #8: b  ; pr:8, event:opened, user:zmre\n    (github:X:Y:prs:opened)  1 pr\n\n\
                 2025-12-31 bob | Merged PR #8: b  ; pr:8, event:merged, user:bob\n    (github:x:y:prs:merged)  1 pr\n\n\
                 2025-12-31 zmre | Old  ; hash:bbb, user:zmre\n    (github:o:r:commits)  1 commit\n",
            ),
            (
                "github-user-zmre-2026.journal",
                "; Activity of github user zmre in 2026, written by ledgeline-repo-journal.\n\n\
                 2026-01-05 zmre | Opened issue #9: c  ; issue:9, event:opened, user:zmre\n    (github:x:y:issues:opened)  1 issue\n\n\
                 2026-01-06 zmre | Closed PR #7: a  ; pr:7, event:closed, user:zmre\n    (github:x:y:prs:closed)  1 pr\n",
            ),
            (
                "plain.journal",
                "2026-01-01 shop\n    expenses:food  1 USD\n    assets:cash\n",
            ),
        ];
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let root = dunce::canonicalize(dir.join("root.journal")).unwrap();
        let journal = parse_journal(
            &std::fs::read_to_string(&root).unwrap(),
            &root.to_string_lossy(),
        )
        .unwrap();
        let first_lines = journal
            .source_files
            .iter()
            .map(|p| {
                let text = std::fs::read_to_string(p).unwrap();
                (p.clone(), text.lines().next().unwrap_or("").to_string())
            })
            .collect();
        (journal, first_lines)
    }

    fn path(dir: &Path, name: &str) -> PathBuf {
        dunce::canonicalize(dir.join(name)).unwrap()
    }

    #[test]
    fn partition_ownership_and_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (journal, first_lines) = books(dir);
        let tree = Tree::from_journal(&journal, &first_lines);
        assert_eq!(tree.files.len(), 5);

        let own = path(dir, "github-user-zmre-2026.journal");
        assert!(tree.file(&own).is_some());
        assert_eq!(
            tree.file(&own).unwrap().role,
            Role::User {
                login: "zmre".into(),
                year: 2026
            }
        );
        assert_eq!(
            tree.owned().into_keys().collect::<Vec<_>>(),
            vec!["o/r".to_string()]
        );

        // Others: everything but the 2026 file.
        let others = tree.others_index(&own);
        assert_eq!(
            others.hashes,
            HashSet::from(["aaa".to_string(), "bbb".to_string()])
        );
        let step = |prefix, kind, number, event, date, user| {
            StepKey::new(
                prefix,
                kind,
                number,
                event,
                NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
                user,
            )
        };
        let pr7_opened = step(
            "github:x:y",
            ItemKind::Pr,
            7,
            "opened",
            "2025-12-30",
            "zmre",
        );
        let pr7_closed = step(
            "github:x:y",
            ItemKind::Pr,
            7,
            "closed",
            "2026-01-06",
            "zmre",
        );
        // PR 8's opening was written under `github:X:Y`: one repo all the same.
        assert_eq!(
            others.steps.get(&step(
                "github:X:Y",
                ItemKind::Pr,
                8,
                "opened",
                "2025-12-30",
                "ZMRE"
            )),
            Some(&1)
        );
        assert_eq!(
            others.steps.get(&step(
                "github:x:y",
                ItemKind::Pr,
                8,
                "merged",
                "2025-12-31",
                "bob"
            )),
            Some(&1)
        );
        assert_eq!(others.steps.get(&pr7_opened), Some(&1));
        assert_eq!(
            others.steps.get(&step(
                "github:o:r",
                ItemKind::Issue,
                4,
                "opened",
                "2026-01-03",
                "ann"
            )),
            Some(&1)
        );
        assert!(!others.steps.contains_key(&pr7_closed));
        assert_eq!(others.steps.len(), 4);

        // Own + others: PR 7's opening (2025) and close (2026) both.
        let all = others.clone().merged(&tree.file(&own).unwrap().index);
        assert_eq!(all.steps.get(&pr7_opened), Some(&1));
        assert_eq!(all.steps.get(&pr7_closed), Some(&1));
        assert_eq!(all.steps.len(), 6);

        // Declarations by file.
        assert!(tree.others_declared(&own).contains("github:x:y:prs:opened"));
        assert!(tree.others_declared(&own).contains("github:o:r:commits"));
        let old = path(dir, "github-user-zmre-2025.journal");
        assert!(!tree.others_declared(&old).contains("github:x:y:prs:opened"));
    }

    #[test]
    fn still_open_items_from_earlier_years() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (journal, first_lines) = books(dir);
        let tree = Tree::from_journal(&journal, &first_lines);
        let own = path(dir, "github-user-zmre-2026.journal");
        let all = tree
            .others_index(&own)
            .merged(&tree.file(&own).unwrap().index);
        // PR 7 was closed in the 2026 file, PR 8 merged: nothing open.
        assert!(tree.still_open("zmre", 2026, &all).is_empty());
        // Without the 2026 file (a rebuild), PR 7 is open again.
        let others = tree.others_index(&own);
        assert_eq!(
            tree.still_open("ZMRE", 2026, &others),
            vec![ItemKey {
                prefix: "github:x:y".into(),
                kind: ItemKind::Pr,
                number: 7
            }]
        );
        // Only earlier years and only this login.
        assert!(tree.still_open("zmre", 2025, &others).is_empty());
        assert!(tree.still_open("bob", 2026, &others).is_empty());
    }

    #[test]
    fn double_count_warning() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (journal, first_lines) = books(dir);
        let tree = Tree::from_journal(&journal, &first_lines);
        let old = path(dir, "github-user-zmre-2025.journal");
        let want = vec![DoubleCount {
            path: old.clone(),
            login: "zmre".into(),
            year: 2025,
            repos: vec![("o/r".into(), 1)],
        }];
        assert_eq!(tree.double_counted(None), want);
        let own = path(dir, "github-user-zmre-2026.journal");
        assert_eq!(tree.double_counted(Some(&own)), want);
        // Rebuilding the 2025 file itself: nothing left to warn about.
        assert!(tree.double_counted(Some(&old)).is_empty());
    }

    #[test]
    fn absorbing_a_batch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (journal, first_lines) = books(dir);
        let mut tree = Tree::from_journal(&journal, &first_lines);
        let own = path(dir, "github-user-zmre-2026.journal");
        let batch = parse_journal(
            "account github:x:y:commits\n\n\
             2026-02-01 zmre | New  ; hash:ccc, user:zmre\n    (github:x:y:commits)  1 commit\n",
            "batch.journal",
        )
        .unwrap();
        tree.absorb(&own, &batch);
        let f = tree.file(&own).unwrap();
        assert!(f.index.hashes.contains("ccc"));
        assert!(f.declared.contains("github:x:y:commits"));
        assert_eq!(tree.files.len(), 5);
    }

    /// The root includes the user file through a linked folder that leads
    /// out of the root's folder (as `~/iCloud` leads into iCloud Drive): the
    /// parser records the link's path, the run holds the canonical one, and
    /// they're one file.
    #[cfg(unix)]
    #[test]
    fn a_file_through_a_linked_folder_is_one_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(dir.join("books")).unwrap();
        std::fs::create_dir(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("books/link")).unwrap();
        let user = dir.join("real/github-user-zmre-2026.journal");
        std::fs::write(
            &user,
            "; Activity of github user zmre in 2026, written by ledgeline-repo-journal.\n\n\
             2026-01-05 zmre | Opened issue #9: c  ; issue:9, event:opened, user:zmre\n    \
             (github:x:y:issues:opened)  1 issue\n",
        )
        .unwrap();
        let root = dir.join("books/root.journal");
        std::fs::write(&root, "include link/github-user-zmre-2026.journal\n").unwrap();
        let journal = parse_journal(
            &std::fs::read_to_string(&root).unwrap(),
            &root.to_string_lossy(),
        )
        .unwrap();
        let mut tree = Tree::from_journal(&journal, &HashMap::new());
        let own = dunce::canonicalize(&user).unwrap();
        // The parser kept the link (else this test shows nothing).
        assert_eq!(tree.files.len(), 2);
        assert!(tree.files.iter().all(|f| f.path != own), "{tree:?}");

        assert_eq!(tree.file(&own).map(|f| f.index.opened.len()), Some(1));
        assert!(same_path(
            &own,
            &dir.join("books/link/github-user-zmre-2026.journal")
        ));
        // Not counted among the others, so a rebuild really drops it.
        assert_eq!(tree.others_index(&own), Index::default());
        tree.absorb(&own, &parse_journal("", "batch.journal").unwrap());
        assert_eq!(tree.files.len(), 2);
    }
}
