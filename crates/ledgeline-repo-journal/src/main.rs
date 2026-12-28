//! `ledgeline-repo-journal`: an hledger journal of a repository's git and GitHub
//! activity, appending only what's new on each run.

mod crates;
mod error;
mod git;
mod github;
mod github_user;
mod model;
mod releases;
mod render;
mod root;
mod state;
mod sync;
mod user;

use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use chrono::{Local, Utc};
use clap::{Args, Parser, Subcommand};

use crate::error::{Error, Result};
use crate::git::Git;
use crate::github::{Gh, Traffic};
use crate::model::{Entry, ItemKind, Rank, Social, TrafficKind, sort_entries};
use crate::state::State;

#[derive(Parser)]
#[command(
    name = "ledgeline-repo-journal",
    version,
    about = "Write a git + GitHub activity journal for hledger"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Append everything not yet in the journal (the whole history on a new
    /// file).
    Sync(SyncArgs),
    /// One GitHub user's activity for one year, in its own journal, leaving
    /// out what the root's other journals already record.
    User(UserArgs),
}

#[derive(Args)]
struct UserArgs {
    /// The GitHub login (default: the one `gh` is logged in as).
    login: Option<String>,
    /// The root journal: its include tree says which repos have their own
    /// journal and what is already recorded. Never written.
    #[arg(long)]
    root: PathBuf,
    /// The year (default: this one, local time).
    #[arg(long)]
    year: Option<i32>,
    /// The journal to write (default: github-user-LOGIN-YEAR.journal beside
    /// the root). Created, with its header, if missing.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Leave out OWNER/REPO, or every repo of OWNER/* (repeatable; any case).
    #[arg(long, value_name = "OWNER/REPO")]
    skip: Vec<String>,
    /// Leave out private repos.
    #[arg(long)]
    public_only: bool,
    /// Write the file again from scratch instead of appending.
    #[arg(long)]
    rebuild: bool,
    /// Print what would be written instead of writing it.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct SyncArgs {
    /// The journal to write. Created, with its header, if missing.
    #[arg(long)]
    file: PathBuf,
    /// OWNER/REPO on GitHub (default: the `origin` remote's).
    #[arg(long)]
    repo: Option<String>,
    /// The repository to read commits from.
    #[arg(long, default_value = ".")]
    git_dir: PathBuf,
    /// The ref whose history is recorded (default: origin/<default branch>).
    #[arg(long = "ref")]
    git_ref: Option<String>,
    /// `git fetch origin <branch>` first.
    #[arg(long)]
    fetch: bool,
    /// Skip commits and lines of code.
    #[arg(long)]
    no_git: bool,
    /// Skip everything that needs GitHub (issues, PRs, stars, forks,
    /// watchers, traffic, releases and their downloads, commit logins).
    #[arg(long)]
    no_github: bool,
    /// Record this crate's crates.io downloads instead of the crates found
    /// in the tree's Cargo.toml files (repeatable; its repository isn't
    /// checked).
    #[arg(long = "crate", value_name = "NAME", conflicts_with = "no_crates")]
    crates: Vec<String>,
    /// Skip crates.io downloads.
    #[arg(long)]
    no_crates: bool,
    /// Print what would be appended instead of writing it.
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Sync(args) => run_sync(&args),
        Command::User(args) => user::run(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ledgeline-repo-journal: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `OWNER/REPO` from `--repo` or the origin remote.
fn owner_repo(args: &SyncArgs, git: &Git) -> Result<(String, String)> {
    let parsed = match &args.repo {
        Some(r) => r
            .split_once('/')
            .filter(|(o, n)| !o.is_empty() && !n.is_empty() && !n.contains('/'))
            .map(|(o, n)| (o.to_string(), n.to_string())),
        None => {
            let url = git
                .remote_url("origin")
                .map_err(|e| Error::new(format!("no --repo and no origin remote: {e}")))?;
            git::parse_github_remote(&url)
        }
    };
    parsed.ok_or_else(|| Error::new("pass --repo OWNER/REPO (origin isn't a GitHub remote)"))
}

/// What a run reads and decides, before anything is written.
struct Plan {
    owner_repo: String,
    prefix: String,
    is_new: bool,
    state: State,
    entries: Vec<Entry>,
}

fn run_sync(args: &SyncArgs) -> Result<()> {
    let started = Instant::now();
    let plan = build_plan(args)?;
    if plan.entries.is_empty() {
        eprintln!(
            "ledgeline-repo-journal: nothing new for {}",
            plan.owner_repo
        );
        return Ok(());
    }
    let batch = render::batch(
        &plan.prefix,
        &plan.entries,
        &plan.state.declared,
        &plan.state.accounts,
    );
    // A journal begun before a unit existed declares it here, ahead of use.
    let body = match render::commodity_declarations(&plan.entries, &plan.state.declared_commodities)
    {
        commodities if commodities.is_empty() => batch,
        commodities => format!("{commodities}\n{batch}"),
    };
    let header = plan
        .is_new
        .then(|| render::header(&plan.owner_repo, &plan.prefix));
    if args.dry_run {
        print!("{}", header.map(|h| h + "\n").unwrap_or_default());
        print!("{body}");
    } else {
        write_batch(&args.file, header.as_deref(), &body)?;
    }
    eprintln!(
        "ledgeline-repo-journal: {} {} transactions for {} ({}) in {:.1}s",
        if args.dry_run {
            "would append"
        } else {
            "appended"
        },
        plan.entries.len(),
        plan.owner_repo,
        summary(&plan.entries),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// `3 commits, 2 issue/PR events, …` for the run's closing line.
fn summary(entries: &[Entry]) -> String {
    [
        (Rank::Commit, "commits"),
        (Rank::Loc, "LOC true-ups"),
        (Rank::Item, "issue/PR events"),
        (Rank::Social, "star/fork/watcher changes"),
        (Rank::Traffic, "traffic days"),
        (Rank::Release, "releases"),
        (Rank::Downloads, "download updates"),
        (Rank::Crates, "crate download days"),
    ]
    .iter()
    .map(|(rank, what)| (entries.iter().filter(|e| e.rank == *rank).count(), what))
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect::<Vec<_>>()
    .join(", ")
}

fn write_batch(path: &Path, header: Option<&str>, body: &str) -> Result<()> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| Error::new(format!("couldn't open {}: {e}", path.display())))?;
    // New file: header then batch. Existing: one blank line before the batch,
    // finishing an unterminated last line first.
    let lead = match header {
        Some(h) => format!("{h}\n"),
        None if existing.is_empty() || existing.ends_with("\n\n") => String::new(),
        None if existing.ends_with('\n') => "\n".to_string(),
        None => "\n\n".to_string(),
    };
    file.write_all(format!("{lead}{body}").as_bytes())?;
    Ok(())
}

fn build_plan(args: &SyncArgs) -> Result<Plan> {
    let git = Git::new(&args.git_dir);
    let (owner, name) = owner_repo(args, &git)?;
    let owner_repo = format!("{owner}/{name}");
    let prefix = format!(
        "github:{}:{}",
        render::account_segment(&owner),
        render::account_segment(&name)
    );

    let existing = match std::fs::read_to_string(&args.file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(Error::new(format!(
                "couldn't read {}: {e}",
                args.file.display()
            )));
        }
    };
    // Fail before any git or network work if the file can't be created.
    if existing.is_none()
        && let Some(dir) = args.file.parent().filter(|d| !d.as_os_str().is_empty())
        && !dir.is_dir()
    {
        return Err(Error::new(format!("no such folder: {}", dir.display())));
    }
    let is_new = existing.as_deref().is_none_or(|t| t.trim().is_empty());
    // A new file's state is its header's: the fixed accounts are declared.
    let text = match &existing {
        Some(t) if !is_new => t.clone(),
        _ => render::header(&owner_repo, &prefix),
    };
    let source = std::path::absolute(&args.file).unwrap_or_else(|_| args.file.clone());
    let state = State::parse(&text, &source.to_string_lossy(), &prefix)?;

    let gh = (!args.no_github).then(|| Gh::new(&owner, &name));
    let overview = gh.as_ref().map(Gh::overview).transpose()?;
    let now = Utc::now();
    let tz = Local;
    let mut entries = Vec::new();

    let default_branch = overview.as_ref().and_then(|o| o.default_branch.clone());
    let git_ref = match (args.no_git, &args.git_ref, default_branch) {
        (true, _, _) => None,
        (false, Some(r), _) => Some(r.clone()),
        (false, None, Some(b)) => Some(format!("origin/{b}")),
        (false, None, None) => Some(git.origin_head().ok_or_else(|| {
            Error::new("no default branch known: pass --ref (or set origin/HEAD)")
        })?),
    };

    if let Some(git_ref) = git_ref.as_deref() {
        if args.fetch
            && let Some(branch) = git_ref.strip_prefix("origin/")
        {
            git.fetch(branch)?;
        }
        let new_hashes: Vec<String> = git
            .rev_list(git_ref)?
            .into_iter()
            .filter(|h| !state.hashes.contains(h))
            .collect();
        // A journal kept inside the repo it records is not code: its own
        // lines stay out of `loc:` (else every sync would count the last one).
        let own_path = own_repo_path(&git, &args.file);
        let commits: Vec<git::Commit> = git
            .log_commits(&new_hashes)?
            .into_iter()
            .map(|c| git::Commit {
                files: c
                    .files
                    .into_iter()
                    .filter(|f| Some(f.path.as_str()) != own_path.as_deref())
                    .collect(),
                ..c
            })
            .collect();
        let tip = git.tip(git_ref)?;
        let authors = match &gh {
            Some(gh) if !commits.is_empty() => {
                let wanted: HashSet<String> = new_hashes.iter().cloned().collect();
                gh.commit_authors(&tip.hash, &wanted)?
            }
            _ => Default::default(),
        };
        let book = sync::LoginBook::new(&authors);
        let commit_entries = sync::commit_entries(&commits, &state.hashes, &book, &tz);
        let lines = sync::lines_after(&state.lines_by_ext(&prefix), &commit_entries);
        let tree: BTreeMap<String, i64> = git.tree_lines(git_ref, own_path.as_deref())?;
        entries.extend(commit_entries);
        entries.extend(sync::loc_entry(&tip, &sync::loc_trueup(&lines, &tree), &tz));
    }

    if let (Some(gh), Some(overview)) = (&gh, &overview) {
        let cutoff = sync::item_cutoff(state.last_item_date);
        let issues = gh.issues(cutoff)?;
        let prs = gh.pull_requests(cutoff)?;
        for item in issues.iter().chain(&prs).filter(|i| i.truncated) {
            eprintln!(
                "ledgeline-repo-journal: #{} has more than 100 timeline events; only the first 100 are read",
                item.number
            );
        }
        entries.extend(sync::item_entries(
            ItemKind::Issue,
            &issues,
            &state.item_events,
            &tz,
        ));
        entries.extend(sync::item_entries(
            ItemKind::Pr,
            &prs,
            &state.item_events,
            &tz,
        ));

        for social in Social::ALL {
            let count = match social {
                Social::Star => overview.stars,
                Social::Fork => overview.forks,
                Social::Watcher => overview.watchers,
            };
            if count == state.balance(&format!("{prefix}:{}", social.account())) {
                continue;
            }
            let current = match social {
                Social::Star => gh.stargazers()?,
                Social::Fork => gh.forks()?,
                Social::Watcher => gh.watchers()?,
            };
            let recorded = state.members.get(&social).cloned().unwrap_or_default();
            entries.extend(sync::member_entries(social, &current, &recorded, now, &tz));
        }

        for kind in TrafficKind::ALL {
            match gh.traffic(kind.endpoint())? {
                Traffic::Days(days) => entries.extend(sync::traffic_entries(
                    kind,
                    &days,
                    &state.traffic_days,
                    now.date_naive(),
                )),
                Traffic::RateLimited => {
                    eprintln!(
                        "ledgeline-repo-journal: GitHub's rate limit is used up; skipping traffic ({}). \
                         GitHub keeps 14 days of it, so run again before then",
                        kind.endpoint()
                    );
                }
                Traffic::NoAccess => {
                    eprintln!(
                        "ledgeline-repo-journal: no push access to {owner_repo}; skipping traffic ({})",
                        kind.endpoint()
                    );
                }
            }
        }

        let published = gh.releases()?;
        entries.extend(releases::release_entries(&published, &state.releases, &tz));
        entries.extend(releases::download_entries(
            &published,
            &state.asset_downloads,
            &state.release_downloads,
            now,
            &tz,
        ));
    }

    if !args.no_crates {
        let names = crate_names(args, &git, git_ref.as_deref())?;
        entries.extend(crates::sync_entries(
            &names,
            args.crates.is_empty(),
            &owner_repo,
            &state.crate_days,
            &state.crate_downloads,
            now.date_naive(),
        ));
    }

    sort_entries(&mut entries);
    Ok(Plan {
        owner_repo,
        prefix,
        is_new,
        state,
        entries,
    })
}

/// The crates to record: `--crate` names as given, else the ones the tree at
/// `git_ref` publishes (none with `--no-git`).
fn crate_names(args: &SyncArgs, git: &Git, git_ref: Option<&str>) -> Result<Vec<String>> {
    match git_ref {
        _ if !args.crates.is_empty() => Ok(args.crates.clone()),
        None => Ok(Vec::new()),
        Some(rev) => {
            let manifests = git
                .files_at(rev)?
                .into_iter()
                .filter(|p| crates::is_manifest(p))
                .map(|p| Ok((p.clone(), git.show_file(rev, &p)?)))
                .collect::<Result<Vec<_>>>()?;
            Ok(crates::publishable(&manifests))
        }
    }
}

/// The journal's path relative to the repository's top folder, when the
/// journal lives inside the repository it records (`/`-separated, as git
/// writes paths). `None` when it lives elsewhere or either path can't be
/// resolved.
fn own_repo_path(git: &Git, file: &std::path::Path) -> Option<String> {
    let top = dunce::canonicalize(git.toplevel().ok()?).ok()?;
    let parent = file
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let dir = dunce::canonicalize(parent).ok()?;
    let rel = dir.strip_prefix(&top).ok()?.join(file.file_name()?);
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}
