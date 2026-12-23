//! `user`: one GitHub user's activity for one year in its own journal, under
//! the same `github:OWNER:REPO:` accounts as repo journals, leaving out what
//! other journals in a root include tree already record:
//!
//! - a repo with its own journal in the tree (its header owns it), or one
//!   matched by `--skip`, is left out entirely, with no API calls for it;
//! - every other file's commits (`hash:`) and issue/PR steps count as
//!   recorded, so a fact is written once however the files overlap.
//!
//! Flows only: a user journal sees part of each repo, so it writes no stocks
//! and no `=` assertions (two users' assertions on one account would fail
//! `hledger check`). The diff is pure and tested below; the calls are in
//! [`crate::github_user`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use ledgeline_core::parse::parse_journal;

use crate::UserArgs;
use crate::error::{Error, Result};
use crate::git::{Commit, NumStat};
use crate::github::Item;
use crate::github_user::{self, CommitRepo, HistoryCommit, RepoItem, User};
use crate::model::{Entry, ItemKind, Post, Rank, Unit, sort_entries};
use crate::render;
use crate::root::{self, Index, Role, Skip, StepKey, Tree};
use crate::sync;

/// A user journal's header: its first line names the user and year (that's
/// how a later run, and other runs' trees, recognise it).
pub fn header(login: &str, year: i32) -> String {
    let commodities: String = Unit::ALL
        .iter()
        .map(|u| format!("commodity 1. {}\n", u.symbol()))
        .collect();
    format!(
        "{}\n\
         ; Repos with their own journal in the root's include tree are left out.\n\
         ; Re-run `ledgeline-repo-journal user {login} --root ROOT --year {year}` to append what's new.\n\
         ; Counters, not money: every posting is an unbalanced virtual posting,\n\
         ; and the accounts carry no type.\n\
         \n{commodities}",
        root::user_title(login, year)
    )
}

/// `github-user-LOGIN-YEAR.journal` beside the root.
pub fn default_file(root: &Path, login: &str, year: i32) -> PathBuf {
    root.with_file_name(format!("github-user-{login}-{year}.journal"))
}

/// The local year's first instant and the next year's, in UTC. GitHub's
/// contribution spans may be at most a year.
pub fn year_bounds<Tz: TimeZone>(year: i32, tz: &Tz) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
    let start = |y: i32| {
        NaiveDate::from_ymd_opt(y, 1, 1)
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .and_then(|t| tz.from_local_datetime(&t).earliest())
            .map(|t| t.with_timezone(&Utc))
            .ok_or_else(|| Error::new(format!("no start of {y} in this time zone")))
    };
    Ok((start(year)?, start(year + 1)?))
}

/// Last year, when a run on `today` for this year with the default file
/// naming should top that file up too: during January 1–14, last year's
/// items are still closing and merging.
pub fn top_up_year(today: NaiveDate, year: i32, default_file: bool) -> Option<i32> {
    (default_file && year == today.year() && today.month() == 1 && today.day() <= 14)
        .then_some(year - 1)
}

/// An entry as a user journal writes it: no stocks (so no `=` assertions)
/// and no `loc:total`, accounts under `prefix` in full. `None` when nothing
/// is left.
pub fn flows_only(entry: Entry, prefix: &str) -> Option<Entry> {
    let posts: Vec<Post> = entry
        .posts
        .iter()
        .filter(|p| !p.assert && !p.account.starts_with("loc:total:"))
        .map(|p| Post::flow(render::full_account(prefix, &p.account), p.qty, p.unit))
        .collect();
    (!posts.is_empty()).then_some(Entry { posts, ..entry })
}

/// Why a repo is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeftOut {
    /// A repo journal in the tree owns it.
    Owned,
    Skipped,
    Private,
}

/// Which repos a run leaves out.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Lowercased `owner/name` of the repos with their own journal.
    pub owned: BTreeMap<String, PathBuf>,
    pub skip: Skip,
    pub public_only: bool,
}

impl Filter {
    pub fn left_out(&self, owner_repo: &str, private: bool) -> Option<LeftOut> {
        let (owner, name) = owner_repo.split_once('/').unwrap_or((owner_repo, ""));
        if self.owned.contains_key(&owner_repo.to_lowercase()) {
            Some(LeftOut::Owned)
        } else if self.skip.matches(owner, name) {
            Some(LeftOut::Skipped)
        } else if self.public_only && private {
            Some(LeftOut::Private)
        } else {
            None
        }
    }
}

fn prefix_of_repo(owner_repo: &str) -> String {
    let (owner, name) = owner_repo.split_once('/').unwrap_or((owner_repo, ""));
    root::repo_prefix(owner, name)
}

/// The entries to append: `commits` (`(owner/name, commit)`) and `items`
/// not in a left-out repo, without what `index` records. `login` is the
/// user's `user:` tag and payee for the commits.
///
/// An item's steps are matched by identity, not counted: each step is
/// looked up in the recorded steps (repo, number, event, date, actor) and
/// uses up one match, so steps spread over several years' files are found
/// whichever file holds which (a later year's close never stands in for an
/// earlier opening). See [`new_steps`] for the day either side.
pub fn diff<Tz: TimeZone>(
    commits: &[(String, Commit)],
    items: &[RepoItem],
    index: &Index,
    filter: &Filter,
    login: &str,
    tz: &Tz,
) -> Vec<Entry> {
    // The same commit can come under two repos (a fork, a rename): once.
    let mut seen = HashSet::new();
    let commit_entries: Vec<Entry> = commits
        .iter()
        .filter(|(repo, _)| filter.left_out(repo, false).is_none())
        .filter(|(_, c)| !index.hashes.contains(&c.hash))
        .filter(|(_, c)| seen.insert(c.hash.clone()))
        .filter_map(|(repo, c)| flows_only(sync::commit_entry(c, login, tz), &prefix_of_repo(repo)))
        .collect();
    // Items by repo (any case: GitHub's names aren't case-sensitive, and
    // the contributions list and a re-read may spell one differently) and
    // kind, first copy of each, written under the first spelling seen.
    let groups: BTreeMap<(String, ItemKind), (String, Vec<Item>)> = items
        .iter()
        .filter(|i| filter.left_out(&i.owner_repo, i.private).is_none())
        .fold(BTreeMap::new(), |mut acc, i| {
            let prefix = prefix_of_repo(&i.owner_repo);
            let (_, group) = acc
                .entry((prefix.to_lowercase(), i.kind))
                .or_insert_with(|| (prefix, Vec::new()));
            if !group.iter().any(|g| g.number == i.item.number) {
                group.push(i.item.clone());
            }
            acc
        });
    let mut unmatched = index.steps.clone();
    let item_entries: Vec<Entry> = groups
        .into_iter()
        .flat_map(|((_, kind), (prefix, items))| {
            items
                .iter()
                .flat_map(|item| {
                    let steps =
                        sync::item_entries(kind, std::slice::from_ref(item), &HashMap::new(), tz);
                    new_steps(&mut unmatched, &prefix, kind, steps)
                })
                .filter_map(|e| flows_only(e, &prefix))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut entries: Vec<Entry> = commit_entries.into_iter().chain(item_entries).collect();
    sort_entries(&mut entries);
    entries
}

/// The steps of one item (from `sync::item_entries`) that `recorded`
/// doesn't hold, using up the records that match. A step's date is local,
/// so a laptop that has crossed time zones dates the same instant a day off.
/// Two passes: every step on its exact key first, then the ones left a day
/// either side, so a near match never takes the record another step
/// matches exactly.
fn new_steps(
    recorded: &mut HashMap<StepKey, usize>,
    prefix: &str,
    kind: ItemKind,
    steps: Vec<Entry>,
) -> Vec<Entry> {
    let keys: Vec<Option<StepKey>> = steps.iter().map(|e| step_key(prefix, kind, e)).collect();
    let exact: Vec<bool> = keys
        .iter()
        .map(|k| k.as_ref().is_some_and(|k| use_up(recorded, k)))
        .collect();
    let matched: Vec<bool> = keys
        .iter()
        .zip(exact)
        .map(|(k, exact)| {
            exact
                || k.as_ref().is_some_and(|k| {
                    [-1, 1].into_iter().any(|days| {
                        k.date
                            .checked_add_signed(chrono::Duration::days(days))
                            .is_some_and(|date| use_up(recorded, &StepKey { date, ..k.clone() }))
                    })
                })
        })
        .collect();
    steps
        .into_iter()
        .zip(matched)
        .filter(|(_, matched)| !matched)
        .map(|(e, _)| e)
        .collect()
}

/// A step entry's identity, from the tags `sync::item_entries` writes.
fn step_key(prefix: &str, kind: ItemKind, entry: &Entry) -> Option<StepKey> {
    let tag = |name: &str| {
        entry
            .tags
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let number = tag(kind.tag())?.parse().ok()?;
    Some(StepKey::new(
        prefix,
        kind,
        number,
        tag("event")?,
        entry.date,
        tag("user").unwrap_or_default(),
    ))
}

/// Use up one of `recorded`'s `key`, if it has one.
fn use_up(recorded: &mut HashMap<StepKey, usize>, key: &StepKey) -> bool {
    match recorded.get_mut(key) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    }
}

/// What a run for `file` counts as already written: every file of the tree,
/// `file` included unless it's being rebuilt; and the accounts they declare.
pub fn recorded(tree: &Tree, file: &Path, rebuild: bool) -> (Index, HashSet<String>) {
    let others = (tree.others_index(file), tree.others_declared(file));
    match tree.file(file) {
        Some(own) if !rebuild => (
            others.0.merged(&own.index),
            others.1.union(&own.declared).cloned().collect(),
        ),
        _ => others,
    }
}

/// One file to write: this year's, or last year's being topped up.
struct Run {
    year: i32,
    /// Resolved, so the tree can find it.
    file: PathBuf,
    rebuild: bool,
}

/// What a run read and will write.
struct Plan {
    entries: Vec<Entry>,
    body: String,
    scanned: usize,
    left_out: BTreeMap<String, LeftOut>,
}

pub fn run(args: &UserArgs) -> Result<()> {
    let started = Instant::now();
    let tz = Local;
    let today = Local::now().date_naive();
    let skip = Skip::parse(&args.skip)?;
    let root = dunce::canonicalize(&args.root)
        .map_err(|e| Error::new(format!("couldn't read {}: {e}", args.root.display())))?;
    let root_text = std::fs::read_to_string(&root)
        .map_err(|e| Error::new(format!("couldn't read {}: {e}", root.display())))?;
    let login = match &args.login {
        Some(l) => l.clone(),
        None => github_user::viewer_login()?,
    };
    let user = github_user::resolve_user(&login)?;
    let year = args.year.unwrap_or_else(|| today.year());
    let main_file = resolve(
        &args
            .file
            .clone()
            .unwrap_or_else(|| default_file(&root, &user.login, year)),
    )?;
    let top_up = top_up_year(today, year, args.file.is_none())
        .map(|y| (y, default_file(&root, &user.login, y)))
        .filter(|(_, f)| f.is_file())
        .map(|(y, f)| {
            resolve(&f).map(|file| Run {
                year: y,
                file,
                rebuild: false,
            })
        })
        .transpose()?;
    let runs: Vec<Run> = top_up
        .into_iter()
        .chain([Run {
            year,
            file: main_file,
            rebuild: args.rebuild,
        }])
        .collect();
    for run in &runs {
        prepare(run, &root, &user, args.dry_run)?;
    }

    let journal = parse_journal(&root_text, &root.to_string_lossy()).map_err(|e| {
        let hint = runs
            .iter()
            .find(|r| args.dry_run && !r.file.exists())
            .map(|r| {
                format!(
                    " (a dry run doesn't create {}; run once without --dry-run)",
                    r.file.display()
                )
            })
            .unwrap_or_default();
        Error::new(format!("couldn't read {}: {e}{hint}", root.display()))
    })?;
    let mut tree = Tree::from_journal(&journal, &first_lines(&journal.source_files));
    for run in &runs {
        if tree.file(&run.file).is_none() {
            add_outside_file(&mut tree, run, &root)?;
        }
    }
    let rebuilt = runs.last().filter(|r| r.rebuild).map(|r| r.file.as_path());
    for d in tree.double_counted(rebuilt) {
        let repos = d
            .repos
            .iter()
            .map(|(r, n)| format!("{r}: {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let total: usize = d.repos.iter().map(|(_, n)| n).sum();
        eprintln!(
            "ledgeline-repo-journal: {} has {total} transactions for repos that now have their own journal ({repos}), \
             so they're counted twice. Rebuild it: ledgeline-repo-journal user {} --root {} --year {} --file {} --rebuild",
            d.path.display(),
            d.login,
            root.display(),
            d.year,
            d.path.display()
        );
    }

    let filter = Filter {
        owned: tree.owned(),
        skip,
        public_only: args.public_only,
    };
    for (i, run) in runs.iter().enumerate() {
        let plan = plan_year(&user, run, &tree, &filter, &tz)?;
        write_plan(run, &plan, &user, args.dry_run)?;
        report(run, &plan, &user, args.dry_run, started);
        // A later run in this process must see what this one wrote.
        if i + 1 < runs.len() {
            let batch = parse_journal(&plan.body, "batch.journal")
                .map_err(|e| Error::new(format!("couldn't read back the batch: {e}")))?;
            tree.absorb(&run.file, &batch);
        }
    }
    Ok(())
}

/// `path` made absolute and resolved, as the parser records files (a new
/// file: its folder resolved).
fn resolve(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return Ok(dunce::canonicalize(path)?);
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(format!("not a file name: {}", path.display())))?;
    dunce::canonicalize(dir)
        .map(|d| d.join(name))
        .map_err(|_| Error::new(format!("no such folder: {}", dir.display())))
}

/// Refuse a file this run mustn't write; create a missing (or blank) one
/// with its header, so the root's `include` (a glob, say) finds it.
fn prepare(run: &Run, root: &Path, user: &User, dry_run: bool) -> Result<()> {
    if root::same_path(&run.file, root) {
        return Err(Error::new(format!(
            "{} is the root; the user journal needs a file of its own (--file)",
            root.display()
        )));
    }
    let text = std::fs::read_to_string(&run.file).unwrap_or_default();
    if !text.trim().is_empty() {
        let first = text.lines().next().unwrap_or_default();
        return match root::role(first) {
            Role::User { login, year }
                if login.eq_ignore_ascii_case(&user.login) && year == run.year =>
            {
                Ok(())
            }
            _ => Err(Error::new(format!(
                "{} isn't the journal of github user {} in {} (its first line says otherwise); pass another --file",
                run.file.display(),
                user.login,
                run.year
            ))),
        };
    }
    if !dry_run {
        std::fs::write(&run.file, format!("{}\n", header(&user.login, run.year)))
            .map_err(|e| Error::new(format!("couldn't create {}: {e}", run.file.display())))?;
    }
    Ok(())
}

/// The first line of each file (a file that can't be read has none).
fn first_lines(paths: &[PathBuf]) -> HashMap<PathBuf, String> {
    paths
        .iter()
        .filter_map(|p| {
            let file = std::fs::File::open(p).ok()?;
            let line = std::io::BufReader::new(file).lines().next()?.ok()?;
            Some((p.clone(), line))
        })
        .collect()
}

/// The `include` line that would bring `file` into `root`'s tree.
fn include_line(root: &Path, file: &Path) -> String {
    let rel = root
        .parent()
        .and_then(|dir| file.strip_prefix(dir).ok())
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|| file.to_string_lossy().into_owned());
    format!("include {rel}")
}

/// A run's file that the root doesn't include: say so, and read it on its
/// own so its state still counts.
fn add_outside_file(tree: &mut Tree, run: &Run, root: &Path) -> Result<()> {
    let line = include_line(root, &run.file);
    let Ok(text) = std::fs::read_to_string(&run.file) else {
        eprintln!(
            "ledgeline-repo-journal: {} is new; make sure {} includes it ({line})",
            run.file.display(),
            root.display()
        );
        return Ok(());
    };
    eprintln!(
        "ledgeline-repo-journal: {} isn't in {}'s include tree, so hledger -f {} won't see it. Add this line to {}:\n  {line}",
        run.file.display(),
        root.display(),
        root.display(),
        root.display()
    );
    let journal = parse_journal(&text, &run.file.to_string_lossy())
        .map_err(|e| Error::new(format!("couldn't read {}: {e}", run.file.display())))?;
    tree.files
        .extend(Tree::from_journal(&journal, &first_lines(&journal.source_files)).files);
    Ok(())
}

fn plan_year(user: &User, run: &Run, tree: &Tree, filter: &Filter, tz: &Local) -> Result<Plan> {
    let (index, declared) = recorded(tree, &run.file, run.rebuild);
    let (from, to) = year_bounds(run.year, tz)?;
    let contributions = github_user::contributions(&user.login, from, to)?;
    if contributions.repos.len() >= github_user::MAX_REPOS {
        eprintln!(
            "ledgeline-repo-journal: GitHub lists only {} repos with {}'s commits in {}; commits in any others are missing",
            github_user::MAX_REPOS,
            user.login,
            run.year
        );
    }
    let repos: Vec<&CommitRepo> = contributions
        .repos
        .iter()
        .filter(|r| filter.left_out(&r.owner_repo, r.private).is_none())
        .collect();

    // Commits: each kept repo's history by the user, then the files of each
    // new non-merge commit.
    let histories = github_user::par_map(&repos, None, |r| {
        github_user::history(&r.owner_repo, &user.id, from, to)
    })?;
    let fresh: Vec<(String, HistoryCommit)> = repos
        .iter()
        .zip(histories)
        .flat_map(|(r, h)| {
            h.into_iter()
                .filter(|c| !index.hashes.contains(&c.oid))
                .map(move |c| (r.owner_repo.clone(), c))
        })
        .collect();
    let jobs: Vec<&(String, HistoryCommit)> = fresh.iter().filter(|(_, c)| !c.is_merge()).collect();
    let details = github_user::par_map(&jobs, Some("commit details"), |(repo, c)| {
        github_user::commit_files(repo, &c.oid)
    })?;
    let mut files: HashMap<String, Vec<NumStat>> = jobs
        .iter()
        .zip(details)
        .map(|((repo, c), (rows, capped))| {
            if capped {
                eprintln!(
                    "ledgeline-repo-journal: {repo}@{} changes more than 3,000 files; only GitHub's first 3,000 are counted",
                    c.oid
                );
            }
            (c.oid.clone(), rows)
        })
        .collect();
    let commits: Vec<(String, Commit)> = fresh
        .into_iter()
        .map(|(repo, c)| {
            let rows = files.remove(&c.oid).unwrap_or_default();
            (repo, c.into_commit(rows))
        })
        .collect();

    // Items: those opened this year, and earlier years' still open.
    let still = tree.still_open(&user.login, run.year, &index);
    let wanted: Vec<(String, Vec<u64>)> = still
        .iter()
        .filter_map(|k| {
            let (o, n) = root::repo_of_prefix(&k.prefix)?;
            let repo = format!("{o}/{n}");
            filter
                .left_out(&repo, false)
                .is_none()
                .then_some((repo, k.number))
        })
        .fold(BTreeMap::<String, Vec<u64>>::new(), |mut acc, (repo, n)| {
            acc.entry(repo).or_default().push(n);
            acc
        })
        .into_iter()
        .collect();
    let reread: Vec<RepoItem> = github_user::items_by_number(&wanted)?
        .into_iter()
        .filter(|i| {
            still.iter().any(|k| {
                k.kind == i.kind
                    && k.number == i.item.number
                    && k.prefix == prefix_of_repo(&i.owner_repo).to_lowercase()
            })
        })
        .collect();
    let items: Vec<RepoItem> = contributions.items.iter().cloned().chain(reread).collect();
    for i in items.iter().filter(|i| i.item.truncated) {
        eprintln!(
            "ledgeline-repo-journal: {}#{} has more than 100 timeline events; only the first 100 are read",
            i.owner_repo, i.item.number
        );
    }

    let left_out: BTreeMap<String, LeftOut> = contributions
        .repos
        .iter()
        .map(|r| (r.owner_repo.as_str(), r.private))
        .chain(items.iter().map(|i| (i.owner_repo.as_str(), i.private)))
        .filter_map(|(r, private)| Some((r.to_lowercase(), filter.left_out(r, private)?)))
        .collect();
    let login = render::login_slug(&user.login);
    let entries = diff(&commits, &items, &index, filter, &login, tz);
    let body = render::batch("", &entries, &declared, &HashMap::new());
    Ok(Plan {
        entries,
        body,
        scanned: repos.len(),
        left_out,
    })
}

fn write_plan(run: &Run, plan: &Plan, user: &User, dry_run: bool) -> Result<()> {
    let head = header(&user.login, run.year);
    if run.rebuild {
        let text = format!("{head}\n{}", plan.body);
        if dry_run {
            print!("{text}");
            return Ok(());
        }
        // Whole or not at all: a temp file beside it, then a rename.
        let name = run
            .file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp = run
            .file
            .with_file_name(format!(".{name}.rebuild-{}.tmp", std::process::id()));
        std::fs::write(&tmp, text)
            .map_err(|e| Error::new(format!("couldn't write {}: {e}", tmp.display())))?;
        return std::fs::rename(&tmp, &run.file).map_err(|e| {
            Error::new(format!(
                "couldn't replace {} (the rebuilt journal is in {}): {e}",
                run.file.display(),
                tmp.display()
            ))
        });
    }
    if plan.entries.is_empty() {
        return Ok(());
    }
    if dry_run {
        let new = !std::fs::read_to_string(&run.file).is_ok_and(|t| !t.trim().is_empty());
        print!(
            "{}{}",
            if new {
                format!("{head}\n")
            } else {
                String::new()
            },
            plan.body
        );
        return Ok(());
    }
    crate::write_batch(&run.file, None, &plan.body)
}

/// The run's closing line.
fn report(run: &Run, plan: &Plan, user: &User, dry_run: bool, started: Instant) {
    let count = |rank: Rank| plan.entries.iter().filter(|e| e.rank == rank).count();
    let left = [
        (LeftOut::Owned, "with their own journal"),
        (LeftOut::Skipped, "by --skip"),
        (LeftOut::Private, "private"),
    ]
    .iter()
    .map(|(why, what)| (plan.left_out.values().filter(|w| *w == why).count(), what))
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} left out {what}"))
    .collect::<Vec<_>>();
    let repos = std::iter::once(format!("{} repos scanned", plan.scanned))
        .chain(left)
        .collect::<Vec<_>>()
        .join(", ");
    let name = run
        .file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let what = match (run.rebuild, dry_run, plan.entries.is_empty()) {
        (false, _, true) => {
            eprintln!(
                "ledgeline-repo-journal: nothing new for {} in {} ({repos})",
                user.login, run.year
            );
            return;
        }
        (true, true, _) => "would rebuild",
        (true, false, _) => "rebuilt",
        (false, true, _) => "would append",
        (false, false, _) => "appended",
    };
    eprintln!(
        "ledgeline-repo-journal: {what} {} transactions in {name} for {} in {} ({} commits, {} issue/PR events; {repos}) in {:.1}s",
        plan.entries.len(),
        user.login,
        run.year,
        count(Rank::Commit),
        count(Rank::Item),
        started.elapsed().as_secs_f64()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{Event, EventKind, parse_time};
    use chrono::FixedOffset;

    fn t(s: &str) -> DateTime<Utc> {
        parse_time(s).unwrap()
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn commit(hash: &str, parents: usize, files: &[(i64, i64, &str)]) -> Commit {
        Commit {
            hash: hash.into(),
            parents,
            ct: t("2026-03-02T12:00:00Z").timestamp(),
            author_name: "Patrick".into(),
            author_email: "p@x".into(),
            subject: "Do a thing".into(),
            coauthors: vec!["Claude".into()],
            files: files
                .iter()
                .map(|(a, r, p)| NumStat {
                    added: *a,
                    removed: *r,
                    path: p.to_string(),
                })
                .collect(),
        }
    }

    fn pr(repo: &str, number: u64, events: Vec<Event>) -> RepoItem {
        RepoItem {
            owner_repo: repo.into(),
            private: false,
            kind: ItemKind::Pr,
            item: Item {
                number,
                title: "Add a thing".into(),
                created: t("2026-03-01T10:00:00Z"),
                updated: t("2026-03-03T10:00:00Z"),
                author: "zmre".into(),
                labels: vec![],
                events,
                truncated: false,
            },
        }
    }

    fn merged(at: &str, by: &str) -> Vec<Event> {
        vec![
            Event {
                kind: EventKind::Merged,
                at: t(at),
                actor: by.into(),
            },
            Event {
                kind: EventKind::Closed(None),
                at: t(at),
                actor: by.into(),
            },
        ]
    }

    fn accounts(e: &Entry) -> Vec<(&str, i64)> {
        e.posts
            .iter()
            .map(|p| (p.account.as_str(), p.qty))
            .collect()
    }

    #[test]
    fn user_header() {
        let h = header("zmre", 2026);
        assert_eq!(
            root::role(h.lines().next().unwrap()),
            Role::User {
                login: "zmre".into(),
                year: 2026
            }
        );
        assert_eq!(h.matches("commodity 1. ").count(), Unit::ALL.len());
        assert!(!h.contains("\naccount "), "no fixed accounts: {h}");
        assert!(h.contains("Counters, not money"));
    }

    #[test]
    fn stocks_and_loc_totals_go_and_accounts_are_full() {
        let c = sync::commit_entry(&commit("a", 1, &[(5, 2, "x.rs")]), "zmre", &Utc);
        let e = flows_only(c, "github:o:r").unwrap();
        assert_eq!(
            accounts(&e),
            vec![
                ("github:o:r:commits", 1),
                ("github:o:r:loc:added:rs", 5),
                ("github:o:r:loc:removed:rs", 2),
            ]
        );
        let opened = sync::item_entries(
            ItemKind::Pr,
            std::slice::from_ref(&pr("o/r", 3, vec![]).item),
            &HashMap::new(),
            &Utc,
        );
        let e = flows_only(opened[0].clone(), "github:o:r").unwrap();
        assert_eq!(accounts(&e), vec![("github:o:r:prs:opened", 1)]);
        assert!(e.posts.iter().all(|p| !p.assert));
        // Nothing but stocks: nothing left.
        let only_stock = Entry {
            posts: vec![Post::stock("prs:open", 1, Unit::Pr)],
            ..e
        };
        assert_eq!(flows_only(only_stock, "github:o:r"), None);
    }

    #[test]
    fn rendered_flows_have_no_assertions() {
        let entries = diff(
            &[("o/r".into(), commit("a", 1, &[(5, 2, "x.rs")]))],
            &[pr("o/r", 3, merged("2026-03-02T10:00:00Z", "bob"))],
            &Index::default(),
            &Filter::default(),
            "zmre",
            &Utc,
        );
        let text = render::batch("", &entries, &HashSet::new(), &HashMap::new());
        assert!(!text.contains(" = "), "{text}");
        assert!(!text.contains(":open)"), "{text}");
        assert!(!text.contains("loc:total"), "{text}");
        assert!(text.contains("account github:o:r:prs:merged\n"), "{text}");
        assert!(text.contains("(github:o:r:commits)"), "{text}");
        assert!(
            text.contains(" bob | Merged PR #3: Add a thing  ; pr:3, event:merged, user:bob"),
            "{text}"
        );
    }

    #[test]
    fn years_and_the_january_top_up() {
        let mst = FixedOffset::west_opt(7 * 3600).unwrap();
        assert_eq!(
            year_bounds(2026, &mst).unwrap(),
            (t("2026-01-01T07:00:00Z"), t("2027-01-01T07:00:00Z"))
        );
        assert_eq!(top_up_year(d("2027-01-01"), 2027, true), Some(2026));
        assert_eq!(top_up_year(d("2027-01-14"), 2027, true), Some(2026));
        assert_eq!(top_up_year(d("2027-01-15"), 2027, true), None);
        assert_eq!(top_up_year(d("2026-12-31"), 2026, true), None);
        // An explicit --file, or another --year: no top-up.
        assert_eq!(top_up_year(d("2027-01-02"), 2027, false), None);
        assert_eq!(top_up_year(d("2027-01-02"), 2025, true), None);
        assert_eq!(
            default_file(Path::new("/b/github.journal"), "zmre", 2026),
            PathBuf::from("/b/github-user-zmre-2026.journal")
        );
    }

    #[test]
    fn what_is_left_out() {
        let filter = Filter {
            owned: BTreeMap::from([("zmre/ledgeline".to_string(), PathBuf::from("g.journal"))]),
            skip: Skip::parse(&["acme/*".into()]).unwrap(),
            public_only: true,
        };
        assert_eq!(
            filter.left_out("zmre/Ledgeline", false),
            Some(LeftOut::Owned)
        );
        assert_eq!(filter.left_out("ACME/x", false), Some(LeftOut::Skipped));
        assert_eq!(filter.left_out("zmre/secret", true), Some(LeftOut::Private));
        assert_eq!(filter.left_out("zmre/other", false), None);
        let open = Filter::default();
        assert_eq!(open.left_out("zmre/secret", true), None);
    }

    /// `index` with these steps of PR `number` in `prefix` recorded:
    /// `(event, date, user)`.
    fn with_steps(prefix: &str, number: u64, steps: &[(&str, &str, &str)]) -> Index {
        let mut index = Index::default();
        for (event, date, user) in steps {
            *index
                .steps
                .entry(StepKey::new(
                    prefix,
                    ItemKind::Pr,
                    number,
                    event,
                    d(date),
                    user,
                ))
                .or_default() += 1;
        }
        index
    }

    fn events(entries: &[Entry]) -> Vec<(String, String)> {
        entries
            .iter()
            .filter_map(|e| {
                let tag = |name: &str| e.tags.iter().find(|(k, _)| k == name).map(|(_, v)| v);
                Some((tag("event")?.clone(), tag("user")?.clone()))
            })
            .collect()
    }

    #[test]
    fn steps_already_recorded_elsewhere_are_skipped() {
        // Another file recorded the PR's opening: only the merge is new.
        let mut index = with_steps("github:x:y", 3, &[("opened", "2026-03-01", "zmre")]);
        index.hashes.insert("a".into());
        let entries = diff(
            &[
                ("X/Y".into(), commit("a", 1, &[(1, 0, "x.rs")])),
                ("X/Y".into(), commit("m", 2, &[])),
            ],
            &[
                pr("X/Y", 3, merged("2026-03-02T10:00:00Z", "bob")),
                // The same PR twice (contributions and a re-read): once.
                pr("X/Y", 3, merged("2026-03-02T10:00:00Z", "bob")),
            ],
            &index,
            &Filter::default(),
            "zmre",
            &Utc,
        );
        let summary: Vec<(Rank, Vec<(&str, i64)>)> =
            entries.iter().map(|e| (e.rank, accounts(e))).collect();
        assert_eq!(
            summary,
            vec![
                (Rank::Item, vec![("github:X:Y:prs:merged", 1)]),
                (Rank::Commit, vec![("github:X:Y:merges", 1)]),
            ]
        );
    }

    /// PR #7 opened in 2025 (the 2025 file) and closed in 2026 (the 2026
    /// file). Rebuilding 2025 writes the opening again and not the close:
    /// counting steps (one recorded elsewhere) would have skipped the opening
    /// and written the close a second time.
    #[test]
    fn rebuilding_an_earlier_year_writes_each_step_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let root_path = dir.join("github.journal");
        std::fs::write(&root_path, "include github-user-*.journal\n").unwrap();
        let file = |year| default_file(&root_path, "zmre", year);
        std::fs::write(
            file(2025),
            format!(
                "{}\n2025-12-30 zmre | Opened PR #7: Add a thing  ; pr:7, event:opened, user:zmre\n    \
                 (github:x:y:prs:opened)  1 pr\n",
                header("zmre", 2025)
            ),
        )
        .unwrap();
        std::fs::write(
            file(2026),
            format!(
                "{}\n2026-01-06 zmre | Closed PR #7: Add a thing  ; pr:7, event:closed, user:zmre\n    \
                 (github:x:y:prs:closed)  1 pr\n",
                header("zmre", 2026)
            ),
        )
        .unwrap();
        let text = std::fs::read_to_string(&root_path).unwrap();
        let journal = parse_journal(&text, &root_path.to_string_lossy()).unwrap();
        let tree = Tree::from_journal(&journal, &first_lines(&journal.source_files));
        let mut item = pr(
            "x/y",
            7,
            vec![Event {
                kind: EventKind::Closed(None),
                at: t("2026-01-06T10:00:00Z"),
                actor: "zmre".into(),
            }],
        );
        item.item.created = t("2025-12-30T10:00:00Z");
        let run = |year, rebuild| {
            let (index, _) = recorded(&tree, &file(year), rebuild);
            diff(
                &[],
                std::slice::from_ref(&item),
                &index,
                &Filter::default(),
                "zmre",
                &Utc,
            )
        };

        let rebuilt = run(2025, true);
        assert_eq!(events(&rebuilt), vec![("opened".into(), "zmre".into())]);
        assert_eq!(rebuilt[0].date, d("2025-12-30"));
        // Appending to either year: both steps are already written.
        assert!(run(2025, false).is_empty());
        assert!(run(2026, false).is_empty());
    }

    /// A root including one zmre user file per `(year, entries)`, and its
    /// tree (the folder lives as long as the returned guard).
    fn user_files(years: &[(i32, Vec<Entry>)]) -> (tempfile::TempDir, PathBuf, Tree) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let root_path = dir.join("github.journal");
        std::fs::write(&root_path, "include github-user-*.journal\n").unwrap();
        for (year, entries) in years {
            let body = render::batch("", entries, &HashSet::new(), &HashMap::new());
            std::fs::write(
                default_file(&root_path, "zmre", *year),
                format!("{}\n{body}", header("zmre", *year)),
            )
            .unwrap();
        }
        let text = std::fs::read_to_string(&root_path).unwrap();
        let journal = parse_journal(&text, &root_path.to_string_lossy()).unwrap();
        let tree = Tree::from_journal(&journal, &first_lines(&journal.source_files));
        (tmp, root_path, tree)
    }

    /// Closed by zmre on 2025-12-31 (the 2025 file), reopened and closed by
    /// zmre again on 2026-01-01 (the 2026 file): a day apart, same key but
    /// the date. Rebuilding 2025 writes the 2025 close: the 2026 close matches
    /// its own record exactly first, so the day-off pass can't hand that
    /// record to the 2025 one.
    #[test]
    fn a_close_a_day_from_another_stays_exact() {
        let ev = |kind, at: &str, who: &str| Event {
            kind,
            at: t(at),
            actor: who.into(),
        };
        let mut item = pr(
            "x/y",
            5,
            vec![
                ev(EventKind::Closed(None), "2025-12-31T10:00:00Z", "zmre"),
                ev(EventKind::Reopened, "2026-01-01T09:00:00Z", "bob"),
                ev(EventKind::Closed(None), "2026-01-01T10:00:00Z", "zmre"),
            ],
        );
        item.item.created = t("2025-12-20T10:00:00Z");
        let items = std::slice::from_ref(&item);
        let all = diff(
            &[],
            items,
            &Index::default(),
            &Filter::default(),
            "zmre",
            &Utc,
        );
        let in_year =
            |y| -> Vec<Entry> { all.iter().filter(|e| e.date.year() == y).cloned().collect() };
        let (_tmp, root_path, tree) = user_files(&[(2025, in_year(2025)), (2026, in_year(2026))]);

        let (index, _) = recorded(&tree, &default_file(&root_path, "zmre", 2025), true);
        let rebuilt = diff(&[], items, &index, &Filter::default(), "zmre", &Utc);
        let got: Vec<(String, NaiveDate)> = rebuilt
            .iter()
            .map(|e| (events(std::slice::from_ref(e))[0].0.clone(), e.date))
            .collect();
        assert_eq!(
            got,
            vec![
                ("opened".into(), d("2025-12-20")),
                ("closed".into(), d("2025-12-31"))
            ]
        );
        // Appending: everything is written already.
        let (index, _) = recorded(&tree, &default_file(&root_path, "zmre", 2026), false);
        assert!(diff(&[], items, &index, &Filter::default(), "zmre", &Utc).is_empty());
    }

    /// Steps written on a laptop at UTC−7, read back at UTC+9: near midnight
    /// every local date moved a day, and still nothing is new.
    #[test]
    fn a_trip_across_time_zones_writes_nothing_new() {
        let west = FixedOffset::west_opt(7 * 3600).unwrap();
        let east = FixedOffset::east_opt(9 * 3600).unwrap();
        let mut item = pr("x/y", 6, merged("2026-03-02T06:45:00Z", "bob"));
        item.item.created = t("2026-03-01T06:30:00Z");
        let items = std::slice::from_ref(&item);
        let none = Index::default();
        let at_home = diff(&[], items, &none, &Filter::default(), "zmre", &west);
        let away = diff(&[], items, &none, &Filter::default(), "zmre", &east);
        // The dates really moved (else this shows nothing).
        let dates = |e: &[Entry]| e.iter().map(|e| e.date).collect::<Vec<_>>();
        assert_eq!(dates(&at_home), vec![d("2026-02-28"), d("2026-03-01")]);
        assert_eq!(dates(&away), vec![d("2026-03-01"), d("2026-03-02")]);

        let text = render::batch("", &at_home, &HashSet::new(), &HashMap::new());
        let journal = parse_journal(&text, "home.journal").unwrap();
        let mut index = Index::default();
        journal.transactions.iter().for_each(|tx| index.add(tx));
        assert!(diff(&[], items, &index, &Filter::default(), "zmre", &east).is_empty());
        assert!(diff(&[], items, &index, &Filter::default(), "zmre", &west).is_empty());
    }

    /// A close, reopen and close on one day by one person: two closes with
    /// the same identity, each matched once.
    #[test]
    fn same_day_close_reopen_close() {
        let ev = |kind, at: &str, who: &str| Event {
            kind,
            at: t(at),
            actor: who.into(),
        };
        let item = pr(
            "x/y",
            4,
            vec![
                ev(EventKind::Closed(None), "2026-03-02T09:00:00Z", "bob"),
                ev(EventKind::Reopened, "2026-03-02T10:00:00Z", "zmre"),
                ev(EventKind::Closed(None), "2026-03-02T11:00:00Z", "bob"),
            ],
        );
        let run = |index: &Index| {
            diff(
                &[],
                std::slice::from_ref(&item),
                index,
                &Filter::default(),
                "zmre",
                &Utc,
            )
        };
        // Recorded before the reopen: the opening and the first close.
        let before = with_steps(
            "github:x:y",
            4,
            &[
                ("opened", "2026-03-01", "zmre"),
                ("closed", "2026-03-02", "bob"),
            ],
        );
        assert_eq!(
            events(&run(&before)),
            vec![
                ("reopened".into(), "zmre".into()),
                ("closed".into(), "bob".into())
            ]
        );
        let all = with_steps(
            "github:x:y",
            4,
            &[
                ("opened", "2026-03-01", "zmre"),
                ("closed", "2026-03-02", "bob"),
                ("reopened", "2026-03-02", "zmre"),
                ("closed", "2026-03-02", "BOB"),
            ],
        );
        assert!(run(&all).is_empty());
        // Nothing recorded: all four.
        assert_eq!(run(&Index::default()).len(), 4);
    }

    #[test]
    fn the_same_commit_under_two_repos_is_written_once() {
        let entries = diff(
            &[
                ("a/b".into(), commit("x", 1, &[(1, 0, "x.rs")])),
                ("c/d".into(), commit("x", 1, &[(1, 0, "x.rs")])),
                ("c/d".into(), commit("y", 1, &[])),
            ],
            &[],
            &Index::default(),
            &Filter::default(),
            "zmre",
            &Utc,
        );
        let firsts: Vec<&str> = entries
            .iter()
            .map(|e| e.posts[0].account.as_str())
            .collect();
        assert_eq!(firsts, vec!["github:a:b:commits", "github:c:d:commits"]);
    }

    /// The contributions list and a re-read can spell a repo differently.
    #[test]
    fn an_item_spelled_two_ways_is_one_item() {
        let items = [
            pr("Zmre/Foo", 3, merged("2026-03-02T10:00:00Z", "bob")),
            pr("zmre/foo", 3, merged("2026-03-02T10:00:00Z", "bob")),
        ];
        let entries = diff(
            &[],
            &items,
            &Index::default(),
            &Filter::default(),
            "zmre",
            &Utc,
        );
        let firsts: Vec<&str> = entries
            .iter()
            .map(|e| e.posts[0].account.as_str())
            .collect();
        assert_eq!(
            firsts,
            vec!["github:Zmre:Foo:prs:opened", "github:Zmre:Foo:prs:merged"]
        );
        // Recorded under another spelling still counts.
        let index = with_steps("github:zmre:foo", 3, &[("opened", "2026-03-01", "zmre")]);
        let entries = diff(&[], &items, &index, &Filter::default(), "zmre", &Utc);
        assert_eq!(events(&entries), vec![("merged".into(), "bob".into())]);
    }

    /// A root including a repo journal (owning o/r) and this user's file;
    /// commits in o/r (owned) and x/y (kept), written, read back: nothing new.
    #[test]
    fn round_trip_through_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = dunce::canonicalize(tmp.path()).unwrap();
        let root_path = dir.join("github.journal");
        std::fs::write(
            &root_path,
            "include repo.journal\ninclude github-user-*.journal\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("repo.journal"),
            render::header("o/r", "github:o:r"),
        )
        .unwrap();
        let file = default_file(&root_path, "zmre", 2026);
        std::fs::write(&file, format!("{}\n", header("zmre", 2026))).unwrap();

        let commits = vec![
            ("o/r".to_string(), commit("own1", 1, &[(3, 0, "a.rs")])),
            (
                "x/y".to_string(),
                commit("kept1", 1, &[(4, 1, "b.ts"), (0, 0, "logo.png")]),
            ),
            ("x/y".to_string(), commit("merge1", 2, &[])),
        ];
        let items = vec![
            pr("o/r", 1, merged("2026-03-02T10:00:00Z", "zmre")),
            pr("x/y", 2, merged("2026-03-02T11:00:00Z", "bob")),
        ];
        let read = || {
            let text = std::fs::read_to_string(&root_path).unwrap();
            let journal = parse_journal(&text, &root_path.to_string_lossy()).unwrap();
            Tree::from_journal(&journal, &first_lines(&journal.source_files))
        };
        let plan = |tree: &Tree| {
            let (index, declared) = recorded(tree, &file, false);
            let filter = Filter {
                owned: tree.owned(),
                ..Filter::default()
            };
            let entries = diff(&commits, &items, &index, &filter, "zmre", &Utc);
            let body = render::batch("", &entries, &declared, &HashMap::new());
            (entries, body)
        };

        let tree = read();
        assert!(tree.file(&file).is_some());
        let (entries, body) = plan(&tree);
        // kept1, merge1, and PR #2's opening and merge; nothing of o/r.
        assert_eq!(entries.len(), 4, "{body}");
        assert!(!body.contains("github:o:r"), "{body}");
        assert!(body.contains("hash:kept1"), "{body}");
        crate::write_batch(&file, None, &body).unwrap();

        let tree = read();
        let (entries, body) = plan(&tree);
        assert!(entries.is_empty(), "{body}");
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.starts_with(&root::user_title("zmre", 2026)));

        // hledger agrees, when there is one (the nix sandbox has none).
        if let Ok(hledger) = std::env::var("LEDGELINE_HLEDGER") {
            let out = std::process::Command::new(hledger)
                .args(["check", "--strict", "-f"])
                .arg(&root_path)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{written}",
                String::from_utf8_lossy(&out.stderr)
            );
        } else {
            eprintln!("skipping hledger check: LEDGELINE_HLEDGER is not set");
        }
    }

    #[test]
    fn include_lines() {
        assert_eq!(
            include_line(
                Path::new("/b/github.journal"),
                Path::new("/b/2026/u.journal")
            ),
            "include 2026/u.journal"
        );
        assert_eq!(
            include_line(
                Path::new("/b/github.journal"),
                Path::new("/elsewhere/u.journal")
            ),
            "include /elsewhere/u.journal"
        );
    }
}
