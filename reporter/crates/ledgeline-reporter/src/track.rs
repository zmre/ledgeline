//! `log TRACKER VALUE` and `trackers [ROOT]` (plan 57 §4.3, §6): quick entry
//! for scripts and importers, through the same writers the Track area uses,
//! and the tracker list.
//!
//! The journal is `--journal FILE`, else the one a report with no
//! `journal:` would read: `ledgeline.toml [reporter] journal` (read only),
//! else the only standalone journal under the folder.
//!
//! `log` says on stderr when the entry's unit has no `commodity` directive
//! (hledger takes it; `check commodities` flags it), and `--declare-commodity`
//! adds one. `trackers` warns when a tracker has goals of several periods
//! (hledger adds them).
//!
//! `log` is the user's own entry: it writes through a link to a file
//! outside the folder, as Ledgeline does. It never reads Ledgeline's
//! settings; `--sort` puts the file written back in date order (what the
//! `autoSortJournal` setting does in the apps).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use reporter_core::ReportRoot;
use reporter_core::report::Frontmatter;
use reporter_core::track::entry::Why;
use reporter_core::track::{
    LogOptions, LogRequest, Logged, Outside, Source, TrackError, Tracker, Trackers, quick,
};

use crate::session::find_root;
use crate::{PROBLEMS, out, usage};

#[derive(clap::Args)]
pub struct LogArgs {
    /// The tracker: its account, an alias, or the end of its name (`run`
    /// for `fitness:run`) when only one tracker ends so.
    tracker: String,
    /// The value: a number (`3.1`, `3.1 mi`), a duration (`45m`, `1h30m`,
    /// `9:00-10:30`), or `done` for a check.
    value: String,
    /// The date: YYYY-MM-DD, today, yesterday or a weekday (default today).
    #[arg(long)]
    date: Option<String>,
    /// A tag for the entry, `name:value` (repeatable).
    #[arg(long = "tag", value_name = "NAME:VALUE")]
    tags: Vec<String>,
    /// A note (the transaction's description).
    #[arg(long)]
    note: Option<String>,
    /// Put the file written back in date order afterwards.
    #[arg(long)]
    sort: bool,
    /// When the entry's unit has no `commodity` directive, add one
    /// (`commodity 1.0 mi`) instead of only saying so.
    #[arg(long)]
    declare_commodity: bool,
    /// Today's date (default: the local date).
    #[arg(long)]
    today: Option<String>,
    #[command(flatten)]
    books: Books,
}

#[derive(clap::Args)]
pub struct TrackersArgs {
    /// The folder (default: the current one).
    #[arg(default_value = ".")]
    root: PathBuf,
    /// The main journal (default: as for reports with no `journal:`).
    #[arg(long)]
    journal: Option<PathBuf>,
}

#[derive(clap::Args)]
struct Books {
    /// The main journal (default: as for reports with no `journal:`).
    #[arg(long)]
    journal: Option<PathBuf>,
    /// The folder (default: the nearest folder above the journal, or the
    /// current one, holding `ledgeline.toml`, `.mbr/` or `.git`).
    #[arg(long)]
    root: Option<PathBuf>,
}

/// A local folder and the main journal in it.
struct Opened {
    vault: Arc<dyn Vault>,
    main: VaultPath,
    /// The folder, canonical, and the same vault typed: to say when a write
    /// went to a file outside it.
    dir: PathBuf,
    local: Arc<LocalVault>,
}

impl Opened {
    /// The real file `file` names, when it is outside the folder (a `../`
    /// include, or a link out of the folder the write went through).
    fn outside(&self, file: &VaultPath) -> Option<PathBuf> {
        let native = self.local.native(file);
        let real = std::fs::canonicalize(&native).unwrap_or(native);
        (file.is_outside() || !real.starts_with(&self.dir)).then_some(real)
    }

    /// Tell stderr, when a write went to a file outside the folder: the
    /// write goes through (a user's own entry, as in the app), but never
    /// silently (decisions 2026-12-09).
    fn notice_outside(&self, file: &VaultPath) {
        if let Some(real) = self.outside(file) {
            eprintln!(
                "ledgeline-reporter: note: wrote to {}, outside {}",
                real.display(),
                self.dir.display()
            );
        }
    }
}

pub fn log(args: &LogArgs) -> ExitCode {
    let opened = match open(args.books.root.as_deref(), args.books.journal.as_deref()) {
        Ok(opened) => opened,
        Err(message) => return usage(&message),
    };
    let today = args
        .today
        .clone()
        .unwrap_or_else(|| chrono::Local::now().date_naive().to_string());
    let date = match &args.date {
        Some(word) => match quick::date(word, &today) {
            Some(date) => date,
            None => return usage(&format!("`{word}` is not a date")),
        },
        None => match quick::date("today", &today) {
            Some(date) => date,
            None => return usage(&format!("`{today}` is not a date")),
        },
    };
    let tags = match args
        .tags
        .iter()
        .map(|tag| {
            tag.split_once(':')
                .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
                .ok_or_else(|| format!("`--tag {tag}` is not NAME:VALUE"))
        })
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(tags) => tags,
        Err(message) => return usage(&message),
    };
    let result = parse_books(&opened).and_then(|trackers| {
        let tracker = trackers.find(&args.tracker)?;
        let value = quick::value(tracker, &args.value)?;
        let request = LogRequest {
            tracker: tracker.account.clone(),
            value,
            date,
            tags,
            note: args.note.clone().unwrap_or_default(),
        };
        let options = LogOptions {
            auto_sort: args.sort,
            outside: Outside::WriteThrough,
        };
        reporter_core::track::log(Arc::clone(&opened.vault), &opened.main, &request, &options)
    });
    match result {
        Ok(logged) => {
            out(&describe(&logged));
            opened.notice_outside(&logged.target.file);
            match &logged.undeclared_commodity {
                Some(unit) if args.declare_commodity => {
                    match reporter_core::track::declare_commodity(
                        Arc::clone(&opened.vault),
                        &opened.main,
                        unit,
                        Some(&logged.account),
                        Outside::WriteThrough,
                    ) {
                        Ok(declared) => {
                            out(&format!("{} → {}\n", declared.line, declared.file));
                            if declared.changed {
                                opened.notice_outside(&declared.file);
                            }
                        }
                        Err(error) => return problem(&error),
                    }
                }
                Some(unit) => eprintln!(
                    "ledgeline-reporter: hint: no `commodity` directive declares `{unit}`; \
                     hledger takes it, but `hledger check commodities` will flag it. \
                     Run again with --declare-commodity to add one."
                ),
                None => {}
            }
            ExitCode::SUCCESS
        }
        Err(error) => problem(&error),
    }
}

pub fn trackers(args: &TrackersArgs) -> ExitCode {
    let opened = match open(Some(&args.root), args.journal.as_deref()) {
        Ok(opened) => opened,
        Err(message) => return usage(&message),
    };
    let parsed =
        ledgeline_core::parse::parse_journal_in(&*opened.vault, &opened.main, &Default::default())
            .map_err(|e| TrackError::Journal(e.to_string()));
    match parsed.map(|parsed| (Trackers::read(&parsed.journal), parsed.journal)) {
        Ok((trackers, journal)) => {
            let stacked = trackers
                .list
                .iter()
                .filter_map(|t| reporter_core::track::goals::goals(&journal, t).warning);
            for warning in trackers
                .warnings
                .iter()
                .map(ToString::to_string)
                .chain(stacked)
            {
                eprintln!("ledgeline-reporter: warning: {warning}");
            }
            out(&table(&trackers.list));
            ExitCode::SUCCESS
        }
        Err(error) => problem(&error),
    }
}

fn problem(error: &TrackError) -> ExitCode {
    eprintln!("ledgeline-reporter: {error}");
    ExitCode::from(PROBLEMS)
}

/// The folder and main journal from `--root` and `--journal`.
fn open(root: Option<&Path>, journal: Option<&Path>) -> Result<Opened, String> {
    let canonical =
        |path: &Path| std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()));
    let journal = journal.map(canonical).transpose()?;
    let dir = match (root, &journal) {
        (Some(root), _) => canonical(root)?,
        (None, Some(journal)) => find_root(journal.parent().unwrap_or(Path::new("/"))),
        (None, None) => find_root(&canonical(Path::new("."))?),
    };
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let main = match journal {
        Some(journal) => VaultPath::from_absolute(&dir, &journal)
            .map_err(|_| format!("{} is not inside {}", journal.display(), dir.display()))?,
        None => {
            let root = ReportRoot::local(&dir);
            let journals = root
                .resolve_journals(&VaultPath::root(), &Frontmatter::default())
                .map_err(|e| format!("{e}; pass --journal"))?;
            match journals.paths.as_slice() {
                [only] => only.clone(),
                _ => return Err("several journals are configured; pass --journal".to_string()),
            }
        }
    };
    let local = Arc::new(LocalVault::new(&dir).following_links_out());
    Ok(Opened {
        vault: Arc::clone(&local) as Arc<dyn Vault>,
        main,
        dir,
        local,
    })
}

fn parse_books(opened: &Opened) -> Result<Trackers, TrackError> {
    ledgeline_core::parse::parse_journal_in(&*opened.vault, &opened.main, &Default::default())
        .map(|parsed| Trackers::read(&parsed.journal))
        .map_err(|e| TrackError::Journal(e.to_string()))
}

/// What `log` prints: where it went, then the entry.
fn describe(logged: &Logged) -> String {
    let why = match logged.target.why {
        Why::FileTag => "its file: tag",
        Why::LatestPosting => "its latest entry",
        Why::Declaration => "its account directive",
        Why::Main => "the main journal",
        Why::Template => "its template",
    };
    let sorted = if logged.moved > 0 {
        format!(", sorted ({} moved)", logged.moved)
    } else {
        String::new()
    };
    format!(
        "{} → {} ({why}{sorted})\n{}",
        logged.account, logged.target.file, logged.text
    )
}

/// `trackers`' table: account, kind, unit, source, entries, last.
fn table(list: &[Tracker]) -> String {
    let rows: Vec<[String; 6]> = list
        .iter()
        .map(|t| {
            let source = match &t.source {
                Source::Declared => "declared".to_string(),
                Source::Inherited { from } => format!("inherited from {from}"),
                Source::Inferred(evidence) => format!("inferred from {}", evidence.phrase()),
            };
            [
                t.account.clone(),
                t.kind.to_string(),
                t.unit.clone().unwrap_or_else(|| "-".to_string()),
                source,
                t.usage.postings.to_string(),
                t.usage.last.clone().unwrap_or_else(|| "-".to_string()),
            ]
        })
        .collect();
    let header = ["TRACKER", "KIND", "UNIT", "SOURCE", "ENTRIES", "LAST"].map(String::from);
    let widths: Vec<usize> = (0..6)
        .map(|col| {
            std::iter::once(&header)
                .chain(&rows)
                .map(|row| row[col].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    std::iter::once(&header)
        .chain(&rows)
        .map(|row| {
            let line = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect::<Vec<_>>()
                .join("  ");
            format!("{}\n", line.trim_end())
        })
        .collect()
}
