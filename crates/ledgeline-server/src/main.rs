//! `ledgeline` — a single binary that is either a native desktop app or a
//! headless HTTP server for one hledger journal.
//!
//! * `ledgeline [JOURNAL]` (default) opens a native window showing the built SPA
//!   with the API server running IN-PROCESS on an ephemeral same-origin port —
//!   no separate server, no `hledger-web`. (Requires the default `gui` feature.)
//! * `ledgeline --server [JOURNAL]` runs headless: just the axum API + embedded
//!   SPA on a fixed port (the historical behavior).
//!
//! Both modes parse the journal into an [`AppState`] whose journal is
//! hot-swappable, and — with the default `watcher` feature — both watch the
//! journal's files so an external edit reparses and republishes without a
//! restart (the SPA polls and refetches). The reload itself goes through the
//! journal's vault ([`AppState::reload`]); a build without the watcher picks up
//! external edits only when something calls [`AppState::refresh`].

// Windows: a GUI program, so launching it (Start menu, Explorer, a file
// association) opens no console window. Its output still reaches a pipe or
// file it is redirected to (scripts, tests), but typed at a prompt it prints
// nothing and the prompt doesn't wait: Windows gets the app, not the CLI.
// Headless builds (no `gui`) stay console programs.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

// Not std's, which panics once nobody reads stderr.
#[macro_use(eprintln)]
extern crate ledgeline_core;

#[cfg(feature = "gui")]
mod gui;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[cfg(feature = "watcher")]
use std::sync::{Arc, Mutex, PoisonError, Weak, mpsc};
#[cfg(feature = "watcher")]
use std::time::Duration;

use clap::Parser;
use ledgeline::{
    APP, AppDirs, AppState, ProcessToken, SecurityError, TOKEN_ENV, router_with_security,
    token_from_env_or_random,
};
use ledgeline_shell::locked_books::{BooksEvent, Launch, OpenJournalError, ProtectedBooks};
use ledgeline_shell::security::SecurityPlan;
#[cfg(feature = "watcher")]
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

const DEFAULT_HOST: &str = "127.0.0.1";
/// Fixed default port for headless `--server` mode (GUI mode uses an ephemeral
/// port instead — see [`gui`]).
const DEFAULT_SERVER_PORT: u16 = 5000;
const DEFAULT_FIXTURE: &str = "fixtures/sample.journal";

/// A single binary: native GUI (default) or headless API server (`--server`)
/// for one hledger journal.
#[derive(Parser, Debug)]
#[command(
    name = "ledgeline",
    version,
    about = "Ledgeline — a single-binary hledger GUI (default) or headless API server (--server).",
    long_about = None
)]
pub(crate) struct Cli {
    /// A non-interactive job to run instead of opening a window or a socket.
    ///
    /// **Optional, and everything below is what runs when it is absent** —
    /// `ledgeline`, `ledgeline my.journal` and `ledgeline --server …` all behave
    /// exactly as they did before there were any subcommands.
    #[command(subcommand)]
    pub(crate) command: Option<Command>,

    /// Journal to open (default: $LEDGELINE_FIXTURE, else the journal you
    /// opened last). With neither, the desktop app opens the New ledger
    /// wizard and --server serves fixtures/sample.journal.
    pub(crate) journal: Option<PathBuf>,

    /// Run headless: HTTP API + embedded SPA only, no desktop window.
    #[arg(short = 's', long)]
    pub(crate) server: bool,

    /// Address to bind.
    #[arg(long, default_value = DEFAULT_HOST)]
    pub(crate) host: String,

    /// Port to bind (default: 5000 for --server; an ephemeral port for the GUI).
    #[arg(long)]
    pub(crate) port: Option<u16>,

    /// DEV ONLY: let a browser SPA on this EXACT origin call the API
    /// cross-origin, e.g. `--allow-origin http://localhost:5173`. Repeatable.
    /// Never a wildcard. Without it the server is same-origin only, which is the
    /// posture the packaged app uses.
    #[arg(long = "allow-origin", value_name = "ORIGIN")]
    pub(crate) allow_origin: Vec<String>,

    /// Log more to stderr: -v info, -vv debug, -vvv trace. Without it only
    /// errors and warnings are printed (every server error with its request,
    /// every crash). `$LEDGELINE_LOG` or `$RUST_LOG` take an EnvFilter
    /// directive instead, e.g. `LEDGELINE_LOG=debug`.
    #[arg(short = 'v', long = "verbose", action = clap::ArgAction::Count, global = true)]
    pub(crate) verbose: u8,

    /// Debug logging plus one line per HTTP request, and the full text of each
    /// server error. Debug lines can include account names, payees and amounts.
    #[arg(long, global = true)]
    pub(crate) debug: bool,
}

/// The non-interactive jobs this binary can be asked to do.
///
/// Import and export. Each is a subcommand rather than another set of flags on
/// [`Cli`] because an import needs four required paths that mean nothing to the
/// GUI, and because `ledgeline import --help` is then a real page describing
/// exactly that job.
#[derive(clap::Subcommand, Debug)]
pub(crate) enum Command {
    /// Import a statement without a window: convert, preview, and (unless
    /// `--dry-run`) write the CSV and append to the journal.
    ///
    /// It does what the New Transactions screen does, so a scripted import and
    /// a clicked one write the same journal. The easy way to get these
    /// arguments is to set the import up on that screen, which shows the
    /// command line for it.
    Import(ledgeline::CliImport),
    /// Export the journal for another app: QIF (one file per commodity, with
    /// a report of what QIF cannot carry) or one CSV row per posting in
    /// hledger's `print -O csv` columns. Nothing is overwritten without
    /// `--force`.
    Export(ledgeline::CliExport),
    /// Bank sync without a window: connect a SimpleFIN setup token,
    /// list and link accounts, sync now, and show the status. It syncs as the
    /// Imports → Accounts tab does.
    Sync(ledgeline::CliSync),
    /// Time the native engine on a journal, as hledger's benchmarks time
    /// `hledger balance|print|register|stats`. Read-only; for development.
    #[command(hide = true)]
    Bench(ledgeline::CliBench),
}

/// Fatal startup/runtime errors surfaced to the user via `main`.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AppError {
    #[error("opening {path} for editing: {source}")]
    OpenEditor {
        path: String,
        source: ledgeline_core::EditError,
    },
    /// The journal is in a protected file that couldn't be kept track of.
    #[error("{0}")]
    Protected(String),
    #[error("building an empty journal: {0}")]
    EmptyJournal(ledgeline_core::ParseError),
    #[error("building the async runtime: {0}")]
    Runtime(std::io::Error),
    #[error("binding {addr}: {source}")]
    Bind {
        addr: String,
        source: std::io::Error,
    },
    #[error("serving HTTP: {0}")]
    Serve(std::io::Error),
    #[cfg(feature = "watcher")]
    #[error("watching the journal: {0}")]
    Watch(notify::Error),
    #[error("{0}")]
    Security(#[from] SecurityError),
    #[error(
        "refusing to bind {host}: that is not a loopback address, and this server publishes your \
         whole journal for reading AND writing. Bind 127.0.0.1 instead, or — if you really mean to \
         expose it — set ${TOKEN_ENV} to a token you have chosen and pass it on every request."
    )]
    NonLoopbackBind { host: String },
    #[cfg(feature = "gui")]
    #[error("the in-process server did not report a bound port")]
    ServerStart,
    #[cfg(feature = "gui")]
    #[error("desktop GUI: {0}")]
    Gui(String),
    /// A `ledgeline import` run refused or failed. The engine has already
    /// composed the sentence — see `run_cli_import`'s docs on why it hands back
    /// a string rather than its own HTTP-shaped error type.
    #[error("{0}")]
    Import(String),
    /// A `ledgeline export` run failed; the sentence names the file.
    #[error("{0}")]
    Export(String),
    /// A `ledgeline sync` run refused or failed.
    #[error("{0}")]
    Sync(String),
    /// A `ledgeline bench` run failed.
    #[error("{0}")]
    Bench(String),
}

/// mimalloc under the workbook worker's memory budget: counts nothing in this
/// process, enforces the budget in a worker (`ledgeline::run_worker_if_requested`).
///
/// One allocator for the whole process, worker or not: the budget only counts
/// requested sizes, so it holds over mimalloc as it did over `System`, and a
/// process cannot switch allocators once it has learned it is a worker (its
/// earlier blocks would be freed by the wrong one).
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: ledgeline::WorkerAllocator<mimalloc::MiMalloc> =
    ledgeline::WorkerAllocator::wrapping(mimalloc::MiMalloc);

/// The budget over the system allocator, in a build without `mimalloc`.
#[cfg(not(feature = "mimalloc"))]
#[global_allocator]
static ALLOCATOR: ledgeline::WorkerAllocator = ledgeline::WorkerAllocator::system();

fn main() -> ExitCode {
    // A re-execution of this binary to parse one workbook in isolation. First,
    // before `clap` (the argument is hidden from it) and before any window or
    // event loop, so a worker launched from a macOS `.app` never becomes a
    // second app.
    if let Some(code) = ledgeline::run_worker_if_requested() {
        return code;
    }
    // And one to lock protected books after the app has gone, for the same
    // reasons.
    if let Some(code) = ledgeline_shell::locked_books::run_before_the_app() {
        return code;
    }
    let cli = Cli::parse();
    ledgeline_shell::logging::init(ledgeline_shell::logging::LogOptions {
        verbose: cli.verbose,
        debug: cli.debug,
    });
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ledgeline: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), AppError> {
    // A subcommand is a job, not a mode: it runs and the process exits, and
    // neither `--server` nor the GUI is consulted. Checked FIRST so the branches
    // below keep reading exactly as they did when they were the whole function.
    // The app's own directories, from the environment and the OS — built ONCE
    // here and threaded through, so the recents store, the preferences, the
    // staging area and hledger resolution all agree on one set.
    // `bench` is first of all: it must not even resolve the app's directories.
    if let Some(Command::Bench(args)) = &cli.command {
        return ledgeline::run_cli_bench(args).map_err(AppError::Bench);
    }
    let app_dirs = AppDirs::from_env();
    if let Some(Command::Import(args)) = &cli.command {
        return run_import(args, app_dirs);
    }
    if let Some(Command::Export(args)) = &cli.command {
        return ledgeline::run_cli_export(args).map_err(AppError::Export);
    }
    if let Some(Command::Sync(args)) = &cli.command {
        return run_sync(args, app_dirs);
    }
    #[cfg(feature = "gui")]
    if !cli.server {
        return gui::run(&cli, app_dirs);
    }
    #[cfg(not(feature = "gui"))]
    if !cli.server {
        eprintln!(
            "ledgeline: built without the `gui` feature — running headless. Pass --server to silence this."
        );
    }
    run_server_blocking(&cli, app_dirs)
}

/// `ledgeline import` — one import, then exit.
///
/// # What this owns, and what it deliberately does not
///
/// It builds the [`AppState`] and prints; everything else belongs to
/// [`ledgeline::run_cli_import`], which is inside the library beside the HTTP
/// handlers precisely so both callers reach the same code.
///
/// # No file watcher, on purpose
///
/// [`run_server_blocking`] calls [`spawn_watcher`] because a server outlives the
/// journal's next external edit and must republish. This process does not: it
/// runs one import and exits, and `run_commit` already re-reads the journal
/// through `AppState::reopen_editor` when it changes it. A watcher here would
/// buy a reload nobody could observe, at the cost of a thread, a set of
/// filesystem handles on every included directory, and a race between the
/// import's own write and a reload triggered by it.
///
/// The journal is otherwise opened **exactly** as headless mode opens it —
/// canonicalized, then [`AppState::from_journal_path`] — so the import writes
/// through the same editor with the same validation. The one difference is that
/// this does not record the journal in the recents store: a scripted import is
/// not the user choosing a journal to work in, and it would push whatever a cron
/// job touched to the top of the desktop app's list.
fn run_import(args: &ledgeline::CliImport, app_dirs: AppDirs) -> Result<(), AppError> {
    let journal_path = args.root_journal_path();
    let editor_path = journal_path
        .canonicalize()
        .unwrap_or_else(|_| journal_path.to_path_buf());
    let state = open_for_a_command(&editor_path, journal_path, app_dirs)?;

    let report = ledgeline::run_cli_import(&state, args).map_err(AppError::Import)?;
    match report {
        ledgeline::CliRunReport::Csv(report) => {
            print_csv_report(&report);
            if let Some(why) = report.incomplete {
                return Err(AppError::Import(why));
            }
        }
        ledgeline::CliRunReport::QbJournal(report) => {
            print_qb_report(&report);
            if let Some(why) = report.incomplete {
                return Err(AppError::Import(why));
            }
        }
    }
    Ok(())
}

impl AppError {
    /// Why the journal at `asked` wasn't opened.
    pub(crate) fn not_opened(
        asked: &Path,
        error: OpenJournalError<ledgeline_core::EditError>,
    ) -> Self {
        match error {
            OpenJournalError::Protected(message) => Self::Protected(message),
            OpenJournalError::Journal(source) => Self::OpenEditor {
                path: asked.display().to_string(),
                source,
            },
        }
    }
}

/// The books at `journal` for a command that writes them, `asked` for by that
/// name. When they are in a protected file somebody unlocked, what the command
/// keeps goes into it, and none of our apps locks it meanwhile.
fn open_for_a_command(
    journal: &Path,
    asked: &Path,
    app_dirs: AppDirs,
) -> Result<AppState, AppError> {
    let protected = ProtectedBooks::for_app(&APP, &app_dirs);
    let state = protected
        .open_journal(journal, |journal| AppState::from_journal_path(journal))
        .map_err(|error| AppError::not_opened(asked, error))?;
    Ok(state
        .with_app_dirs(app_dirs)
        .with_protected_books(protected))
}

/// `ledgeline sync …` — one bank sync command, then exit. The journal is
/// opened exactly as `run_import` opens it; the answer is printed as the JSON
/// the matching `/api/sync/*` route returns.
fn run_sync(args: &ledgeline::CliSync, app_dirs: AppDirs) -> Result<(), AppError> {
    let editor_path = args
        .journal
        .canonicalize()
        .unwrap_or_else(|_| args.journal.clone());
    let state =
        open_for_a_command(&editor_path, &args.journal, app_dirs)?.with_feed_fake_from_env();
    let text = ledgeline::run_cli_sync(&state, args).map_err(AppError::Sync)?;
    println!("{text}");
    Ok(())
}

/// What the file's own lines hold, and what became of it.
fn print_arrival(lines: &[String]) {
    if !lines.is_empty() {
        println!("in the file, counted from its own lines:");
    }
    for line in lines {
        println!("  {line}");
    }
}

/// Render a CSV/OFX/spreadsheet run's report — exactly what `run_import`
/// printed before the QuickBooks Journal branch split this in two.
fn print_csv_report(report: &ledgeline::CliImportReport) {
    // The command line goes to stderr, so a script's stdout stays the result and
    // a log of an unattended run still says what it did in a re-runnable form.
    eprintln!("ledgeline: {}", report.command);
    println!("{}", report.status.trim_end());
    for line in &report.filled {
        println!("{line}");
    }
    print_arrival(&report.arrival);
    match &report.written {
        None => println!(
            "{} transaction{} would be imported. Nothing was written (--dry-run).",
            report.count,
            plural(report.count)
        ),
        Some(written) => {
            println!(
                "wrote {} and appended {} transaction{} to {}",
                written.csv,
                written.imported,
                plural(written.imported),
                written.journal
            );
            match written.sorted {
                Some(0) => {}
                Some(moved) => println!(
                    "re-sorted {}, moving {moved} transaction{}",
                    written.journal,
                    plural(moved)
                ),
                None if !written.in_order => println!(
                    "note: {} is no longer in date order; re-run with --sort to fix it",
                    written.journal
                ),
                None => {}
            }
        }
    }
    for line in &report.corrected {
        println!("{line}");
    }
    if let Some(balance) = &report.balance {
        println!("statement balance: {balance}");
    }
}

/// The account half of a QuickBooks Journal run's report: the naming mode,
/// the Account List's fit, and the declarations written (or, on `--dry-run`,
/// to be written).
fn print_qb_accounts(report: &ledgeline::CliQbReport) {
    let verb = if report.written.is_some() {
        "declared"
    } else {
        "would declare"
    };
    println!("account names: {}", report.names);
    if let Some(list) = &report.account_list {
        println!(
            "Account List: {} account{}, {} unused by this export, {} export account{} not in it",
            list.accounts,
            plural(list.accounts),
            list.unused,
            list.missing.len(),
            plural(list.missing.len())
        );
        for name in &list.missing {
            println!("  not in the Account List: {name}");
        }
    }
    if !report.declared.is_empty() {
        println!(
            "{verb} {} account{}",
            report.declared.len(),
            plural(report.declared.len())
        );
        for name in &report.declared {
            println!("  {name}");
        }
    }
    if !report.tagged.is_empty() {
        println!(
            "{} tags to {} declared account{}",
            if report.written.is_some() {
                "added"
            } else {
                "would add"
            },
            report.tagged.len(),
            plural(report.tagged.len())
        );
        for name in &report.tagged {
            println!("  {name}");
        }
    }
    for (account, reason) in &report.left_alone {
        println!("  left alone: {account}: {reason}");
    }
}

/// Render a QuickBooks Journal run's report. The QuickBooks
/// analogue of [`print_csv_report`] — a separate function, not a shared one,
/// for the same reason [`ledgeline::CliRunReport`] is an enum rather than one
/// struct wide enough for both (see that type's own doc comment).
fn print_qb_report(report: &ledgeline::CliQbReport) {
    eprintln!("ledgeline: {}", report.command);
    println!(
        "{} transaction{}, {} posting{} parsed, dated {}{}",
        report.transaction_count,
        plural(report.transaction_count),
        report.posting_count,
        plural(report.posting_count),
        report.date_format,
        if report.date_format_ambiguous {
            " (ambiguous: another format in the catalogue reads the same dates — check the \
             written dates before relying on this)"
        } else {
            ""
        }
    );
    if !report.problems.is_empty() {
        println!(
            "left out {} record{} that can't be read:",
            report.problems.len(),
            plural(report.problems.len())
        );
        for problem in &report.problems {
            println!("  {}", problem.to_string().replace('\n', "\n  "));
        }
    }
    if report.update_changed {
        println!(
            "{} new, {} already imported, {} conflicting ({} {} updated from the export)",
            report.new,
            report.unchanged,
            report.conflicting,
            report.updatable,
            if report.written.is_some() {
                "to be"
            } else {
                "would be"
            }
        );
    } else {
        println!(
            "{} new, {} already imported, {} conflicting (left alone, never overwritten; \
             --update-changed replaces them)",
            report.new, report.unchanged, report.conflicting
        );
    }
    print_qb_accounts(report);
    for conflict in &report.conflicts {
        println!("  conflicting id {}:", conflict.id);
        for diff in &conflict.diffs {
            println!(
                "    {}: journal has {}, export has {}",
                diff.field, diff.existing, diff.incoming
            );
        }
    }
    for line in report.filled.iter().chain(&report.reconciled) {
        println!("{line}");
    }
    if report.similar > 0 {
        println!(
            "{} of the new transactions look{} like ones the journal has from somewhere else. \
             The import screen lists them, and can leave them out.",
            report.similar,
            if report.similar == 1 { "s" } else { "" },
        );
    }
    print_arrival(&report.arrival);
    match &report.written {
        None if report.update_changed => println!(
            "{} transaction{} would be imported and {} updated. Nothing was written (--dry-run).",
            report.new,
            plural(report.new),
            report.updatable
        ),
        None => println!(
            "{} transaction{} would be imported. Nothing was written (--dry-run).",
            report.new,
            plural(report.new)
        ),
        Some(written) if written.journals.is_empty() => {
            // Every id was already `unchanged`/`conflicting` — nothing new,
            // so nothing was touched and there is no file to name.
            println!(
                "appended {} transaction{}",
                written.imported,
                plural(written.imported)
            );
        }
        Some(written) => {
            if written.imported > 0 || written.updated == 0 {
                println!(
                    "appended {} transaction{} to {}",
                    written.imported,
                    plural(written.imported),
                    written.journals.join(", ")
                );
            }
            if written.updated > 0 {
                println!(
                    "updated {} changed transaction{}",
                    written.updated,
                    plural(written.updated)
                );
            }
            match written.sorted {
                Some(0) => {}
                Some(moved) => println!(
                    "re-sorted {}, moving {moved} transaction{} in total",
                    written.journals.join(", "),
                    plural(moved)
                ),
                None if !written.in_order => println!(
                    "note: {} is no longer in date order; re-run with --sort to fix it",
                    written.journals.join(", ")
                ),
                None => {}
            }
        }
    }
}

/// The `s` in "3 transactions".
fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// What to open: positional arg → `$LEDGELINE_FIXTURE` → the most recently
/// opened books that still exist. So `ledgeline` with no args re-opens the last
/// journal you used, or asks for the password of the protected file it is in.
///
/// [`Launch::Nothing`] is a first run. What happens then is the caller's
/// call: the desktop app opens the New ledger wizard, while `--server` falls
/// back to [`DEFAULT_FIXTURE`] — a headless server has no one to ask, and
/// `just dev` and the test harnesses rely on it.
pub(crate) fn resolve_launch(cli: &Cli, app_dirs: &AppDirs) -> Launch {
    let asked = cli
        .journal
        .clone()
        .or_else(|| std::env::var("LEDGELINE_FIXTURE").ok().map(PathBuf::from));
    Launch::new(asked, app_dirs)
}

/// The state while no books are open: an empty journal with no file behind it,
/// so nothing can be edited until a ledger is created, opened or unlocked.
pub(crate) fn no_journal_state() -> Result<AppState, AppError> {
    let empty = ledgeline_core::parse_journal("", "").map_err(AppError::EmptyJournal)?;
    Ok(AppState::from_journal(&empty))
}

/// Books in protected files, unless anybody but this computer can reach the
/// server: they could then open them too.
pub(crate) fn protected_books(plan: &SecurityPlan, app_dirs: &AppDirs) -> ProtectedBooks {
    if plan.is_loopback() {
        ProtectedBooks::for_app(&APP, app_dirs)
    } else {
        ProtectedBooks::unavailable()
    }
}

/// SEC-9: mint this process's access token and decide the bind posture.
///
/// A loopback bind gets the full treatment — token plus a `Host` guard pinned to
/// the bound port. A non-loopback bind is REFUSED unless the operator set
/// `$LEDGELINE_TOKEN` themselves, which is the only way to say "yes, I mean to
/// expose this, and I know the credential"; even then it earns a loud warning
/// and the `Host` guard comes off, because the legitimate `Host` values are then
/// unknowable.
pub(crate) fn plan_security(cli: &Cli) -> Result<(ProcessToken, SecurityPlan), AppError> {
    let process_token = token_from_env_or_random()?;
    // The decisions are the shell's (`SecurityPlan`); refusing, warning and
    // reporting them are this CLI's.
    let plan = SecurityPlan::new(
        process_token.token.clone(),
        &cli.host,
        cli.allow_origin.clone(),
    );
    let loopback = plan.is_loopback();
    if !loopback && !process_token.from_env {
        return Err(AppError::NonLoopbackBind {
            host: cli.host.clone(),
        });
    }
    if !loopback {
        eprintln!(
            "ledgeline: WARNING — binding {host}, which is not loopback. Anything that can reach \
             this port can read and rewrite your journal once it learns the token, and the \
             DNS-rebinding Host check is off because the expected Host is unknown.",
            host = cli.host
        );
    }
    // Surface a bad --allow-origin at startup rather than at the first request.
    plan.build(cli.port.unwrap_or(0))?;
    if !cli.allow_origin.is_empty() {
        eprintln!(
            "ledgeline: allowing cross-origin API access from: {}",
            cli.allow_origin.join(", ")
        );
    }
    Ok((process_token, plan))
}

/// React to an on-disk change of `path` (best-effort: an error is logged and the
/// previous data is kept, so a mid-edit save never crashes).
///
/// The reload goes through the journal's vault ([`AppState::reload`]): when an
/// editor is bound it is re-opened so its ropes, parsed journal and
/// external-change revisions track the new file contents; when none is bound
/// (read-only state) the journal is reparsed through the same vault and
/// hot-swapped. Either way the snapshot is republished.
///
/// This is the EXPENSIVE half of live reload — a full reparse plus a full
/// snapshot rebuild, ~1.7 s at 200k transactions — so [`watch_loop`] is careful
/// to call it once per settled change and never for a file that did not actually
/// change (PERF-4).
///
/// It goes through [`AppState::refresh`], not straight to `reload`: the watcher
/// also wakes for Ledgeline's OWN writes, which the bound editor already holds
/// (its source fingerprints are the bytes it wrote), and reloading those threw
/// away a consistent editor and snapshot for a second ~1.7 s reparse and a new
/// generation — racing whatever the client re-read right after the write (plan
/// 45: a settlements list re-read in that window lost every fingerprint). An
/// outside edit is still a changed source and still reloads; the recognition
/// file and `[books]`, which are watched but are not sources, republish.
#[cfg(feature = "watcher")]
pub(crate) fn reload_journal(path: &Path, state: &AppState) {
    match state.refresh() {
        Ok(ledgeline::Refreshed::Reloaded) => eprintln!("ledgeline: reloaded {}", path.display()),
        Ok(ledgeline::Refreshed::Unchanged | ledgeline::Refreshed::NoStorage) => {}
        Err(error) => eprintln!("ledgeline: reload skipped: {error}"),
    }
}

/// How long the watcher waits for the filesystem to go quiet before reloading.
///
/// One editor save is several filesystem events — write a temp file, rename it
/// into place, restore the mode — and a `notify` backend may report each of them
/// separately. 250 ms is long enough to swallow a whole save (and the burst that
/// our own `POST /api/transactions` produces) while staying well under the
/// threshold where a reload feels delayed.
#[cfg(feature = "watcher")]
const WATCH_DEBOUNCE: Duration = Duration::from_millis(250);

/// A file's identity for change detection: its length and a hash of its RAW
/// BYTES. Not its mtime, and above all not any rendered text.
///
/// Two rules meet here. Ledgeline formats amounts to two display decimals, so a
/// check built on displayed text silently ignores every edit below that — a
/// sub-cent fee, a share count's third decimal — which is why this reads the
/// file, not the rendering. And `JournalEditor`'s own fingerprint deliberately
/// dropped mtime (DL-3): an unchanged timestamp proves nothing, because
/// mtime-preserving copy tools exist, and a timestamp-only touch is not a change
/// at all. Keying off the bytes gets both directions right — no missed edit, and
/// no 1.1-second reparse for a save that changed nothing.
#[cfg(feature = "watcher")]
type FileStamp = (PathBuf, u64, u64);

/// FNV-1a 64-bit, the same non-cryptographic hash `JournalEditor` uses for its
/// external-change fingerprint. Hashing 26 MB costs a few tens of milliseconds
/// against the ~1.1 s reload it can avoid.
#[cfg(feature = "watcher")]
fn content_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Stamp every file the journal is currently built from, in a stable order.
///
/// A missing or unreadable file stamps as empty rather than aborting, so a save
/// caught mid-rename simply looks different from both its neighbours and
/// resolves on the next event.
#[cfg(feature = "watcher")]
fn stamp_sources(sources: &[PathBuf]) -> Vec<FileStamp> {
    let mut stamps: Vec<FileStamp> = sources
        .iter()
        .map(|path| {
            let bytes = std::fs::read(path).unwrap_or_default();
            (path.clone(), bytes.len() as u64, content_hash(&bytes))
        })
        .collect();
    stamps.sort();
    stamps
}

/// Coalesce watch events and reload at most once per settled change (PERF-4).
///
/// Each reload also starts watching the folder of any source it brought in.
/// `watcher` is weak: this thread must not be what keeps the watcher, whose
/// drop is what ends it.
///
/// Runs on its own thread for the life of the watcher. It blocks for the next
/// event, then keeps draining until [`WATCH_DEBOUNCE`] passes with nothing new —
/// so a burst of events from one save collapses into one wake-up. It then
/// compares the source files' stamps against the last reload's and returns
/// without doing anything when the bytes are unchanged and the app has written
/// nothing since, which is what makes a
/// no-op save, a `touch`, and a rewrite with identical content all free.
///
/// Before the fix this was one full reparse + snapshot rebuild PER EVENT.
#[cfg(feature = "watcher")]
fn watch_loop(
    events: &mpsc::Receiver<()>,
    target: &Path,
    state: &AppState,
    watcher: &Weak<Mutex<RecommendedWatcher>>,
    mut watched_dirs: Vec<PathBuf>,
) {
    // Nothing to compare the first event with: a stamp taken here could already
    // hold a save made since the journal was read, and so miss it.
    // `reload_journal` checks the files against what was read.
    let mut last: Option<(String, Vec<FileStamp>)> = None;
    while events.recv().is_ok() {
        // Drain the rest of the burst: keep extending the window until the
        // filesystem has been quiet for a full debounce interval.
        while events.recv_timeout(WATCH_DEBOUNCE).is_ok() {}

        let sources = current_sources(state, target);
        // The generation too: the app may have saved since, and the file been
        // put back, so that only the app has the save.
        let current = (state.generation(), stamp_sources(&sources));
        if last.as_ref() == Some(&current) {
            continue;
        }
        reload_journal(target, state);
        let Some(watcher) = watcher.upgrade() else {
            break;
        };
        watch_new_dirs(
            &mut watcher.lock().unwrap_or_else(PoisonError::into_inner),
            &mut watched_dirs,
            &current_sources(state, target),
        );
        drop(watcher);
        // As they were BEFORE the reload: a save that lands after the reload read
        // them must still be a change to the next round, and a stamp taken now
        // could hold it already. So the event after a reload always gets to
        // `reload_journal`, which reads the files and publishes nothing when they
        // are what the app has.
        last = Some(current);
    }
}

/// A running watcher; dropping it stops the watching.
#[cfg(feature = "watcher")]
pub(crate) type JournalWatcher = Arc<Mutex<RecommendedWatcher>>;

/// Watch every file the journal depends on — the main file plus each `include`d
/// file — and hot-swap on any edit to one of them.
///
/// We watch each containing directory (non-recursively) rather than the files
/// directly, which survives the atomic rename-into-place most editors use on save
/// (a direct single-file watch would lose the inode). Events are filtered against
/// the journal's *current* source-file set, re-read on each event so that adding
/// or removing an `include` is honored without recreating the watcher, and the
/// folder of a newly included file is watched from the reload that read it. The
/// returned watcher must be kept alive for as long as watching is desired.
///
/// The notify callback does no work beyond filtering: it hands matching events
/// to a debouncing thread ([`watch_loop`]) that coalesces a save's burst into one
/// reload. Reloading straight from the callback — as this did before PERF-4 —
/// meant a full reparse and snapshot rebuild per raw filesystem event, and also
/// blocked the notify thread for seconds at a time on a large journal.
#[cfg(feature = "watcher")]
pub(crate) fn spawn_watcher(path: &Path, state: AppState) -> Result<JournalWatcher, AppError> {
    // A file watcher watches real directories, so it is keyed by the vault's
    // local paths; a journal with none (a sandboxed or in-memory vault) has
    // nothing to watch, and its host polls `AppState::refresh` instead.
    if let Some(location) = state.location()
        && location.vault().local_path(location.main()).is_none()
    {
        return Err(AppError::Watch(notify::Error::generic(
            "the journal is not on a local filesystem; poll AppState::refresh instead",
        )));
    }
    let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let callback_state = state.clone();
    let callback_target = target.clone();
    let (sender, receiver) = mpsc::channel::<()>();

    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(event) => {
                // Re-read the source set every event so a newly-`include`d file is
                // honored (and a removed one dropped) without recreating the
                // watcher; the edit that changes the set lives in an already-watched
                // file, so its own save is what refreshes this.
                let sources = current_sources(&callback_state, &callback_target);
                if event
                    .paths
                    .iter()
                    .any(|p| event_matches_source(p, &sources))
                {
                    // A closed receiver means the debouncer is gone (shutdown);
                    // dropping the event is then the correct response.
                    let _ = sender.send(());
                }
            }
            Err(error) => eprintln!("ledgeline: watch error: {error}"),
        })
        .map_err(AppError::Watch)?;

    // Watch the main file's directory with `?` — its failure disables live reload,
    // preserving the prior single-file behavior. Each additional include directory
    // is best-effort so one unwatchable path doesn't sink reload for the rest.
    let main_dir = watch_dir(&target);
    watcher
        .watch(&main_dir, RecursiveMode::NonRecursive)
        .map_err(AppError::Watch)?;
    let mut watched_dirs: Vec<PathBuf> = vec![main_dir];
    watch_new_dirs(
        &mut watcher,
        &mut watched_dirs,
        &current_sources(&state, &target),
    );
    let watcher = Arc::new(Mutex::new(watcher));
    let handle = Arc::downgrade(&watcher);

    // Detached: it ends when the returned watcher is dropped, which drops the
    // callback holding the sender and closes the channel.
    std::thread::Builder::new()
        .name("ledgeline-watch".to_string())
        .spawn(move || watch_loop(&receiver, &target, &state, &handle, watched_dirs))
        .map_err(|error| AppError::Watch(notify::Error::io(error)))?;
    Ok(watcher)
}

/// Watch the folder of each of `sources` that `watched_dirs` doesn't have yet.
/// Best-effort: one that can't be watched is reported and tried again after
/// the next reload.
#[cfg(feature = "watcher")]
fn watch_new_dirs(
    watcher: &mut RecommendedWatcher,
    watched_dirs: &mut Vec<PathBuf>,
    sources: &[PathBuf],
) {
    for dir in sources.iter().map(|source| watch_dir(source)) {
        if watched_dirs.contains(&dir) {
            continue;
        }
        match watcher.watch(&dir, RecursiveMode::NonRecursive) {
            Ok(()) => watched_dirs.push(dir),
            Err(error) => eprintln!("ledgeline: not watching {}: {error}", dir.display()),
        }
    }
}

/// The directory to watch for a source file: its parent, or `.` when it has none.
#[cfg(feature = "watcher")]
fn watch_dir(source: &Path) -> PathBuf {
    source
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The journal's current source files (main + `include`s) as resolved paths,
/// always including `main` even if the published journal has not recorded it yet
/// (e.g. read-only state with an empty snapshot).
///
/// A file reached through a symlink out of the journal folder (the desktop
/// follows those) is keyed by the LINK's location, but an editor saving it
/// writes in the TARGET's directory, which nothing else here watches. So each
/// source whose resolved path differs is listed twice — as keyed, and as
/// resolved — which is what puts the target's directory in the watch set and
/// lets an event there match. Resolving is a `realpath` per source per event:
/// the same order of cost as [`event_matches_source`]'s own.
#[cfg(feature = "watcher")]
fn current_sources(state: &AppState, main: &Path) -> Vec<PathBuf> {
    // `watched_files`, not `source_files`: the `hledger.conf` in force (and the
    // one a first settings write would create) changes what reports read too.
    let mut sources = state.watched_files();
    if !sources.iter().any(|s| s == main) {
        sources.push(main.to_path_buf());
    }
    let resolved: Vec<PathBuf> = sources
        .iter()
        .filter_map(|source| source.canonicalize().ok())
        .collect();
    for real in resolved {
        if !sources.contains(&real) {
            sources.push(real);
        }
    }
    sources
}

/// Match a watch-event path against one of the journal's source files by file
/// name and parent directory. Matching the directory too (not just the name, as a
/// single-directory watch could) keeps a same-named file in another watched
/// include directory from triggering a spurious reload. The parent still exists
/// across an editor's atomic rename-into-place even when the file itself
/// momentarily does not, so this stays robust on save. Source paths are already
/// resolved, so only the candidate's directory needs canonicalizing.
#[cfg(feature = "watcher")]
fn event_matches_source(candidate: &Path, sources: &[PathBuf]) -> bool {
    let name = candidate.file_name();
    let candidate_dir = candidate.parent().and_then(|d| d.canonicalize().ok());
    sources.iter().any(|source| {
        source.file_name() == name
            && match (candidate_dir.as_deref(), source.parent()) {
                (Some(cand_dir), Some(src_dir)) => cand_dir == src_dir,
                // If the candidate's directory can't be resolved right now, fall
                // back to the file-name match rather than dropping a real event.
                _ => true,
            }
    })
}

/// Headless mode: serve the API + embedded SPA on a fixed port with graceful
/// shutdown, hot-reloading the journal on file change.
fn run_server_blocking(cli: &Cli, app_dirs: AppDirs) -> Result<(), AppError> {
    // Decide the security posture BEFORE touching the journal, so a refused
    // non-loopback bind (SEC-9) fails fast and never opens the file.
    let (process_token, security_plan) = plan_security(cli)?;
    let launch = match resolve_launch(cli, &app_dirs) {
        Launch::Nothing => Launch::Journal(PathBuf::from(DEFAULT_FIXTURE)),
        launch => launch,
    };
    let protected = protected_books(&security_plan, &app_dirs);
    // Bind an editor to the file so the write endpoints (`POST`/`DELETE
    // /api/transactions`) are live. Canonicalize first so the editor's save target
    // and recorded source name match the watcher's canonical path and the
    // historical snapshot source name.
    let state = match &launch {
        Launch::Journal(journal_path) => {
            let editor_path = journal_path
                .canonicalize()
                .unwrap_or_else(|_| journal_path.clone());
            AppState::from_journal_path(&editor_path).map_err(|source| AppError::OpenEditor {
                path: journal_path.display().to_string(),
                source,
            })?
        }
        // The unlock page opens them.
        _ => no_journal_state()?,
    };
    let state = state
        .with_app_dirs(app_dirs)
        .with_protected_books(protected);
    // The e2e and live-contract harnesses run this over committed fixtures:
    // a UI save must not land in `fixtures/`, and each browser context must
    // start from its own clean view state, so they leave it to the browser.
    let prefs_in_browser =
        std::env::var_os(ledgeline::UI_PREFS_IN_BROWSER_ENV).is_some_and(|v| !v.is_empty());
    let state = if prefs_in_browser {
        state.with_ui_prefs_in_browser()
    } else {
        // Not for those harnesses either: a test run must not delete anything
        // from the real temp folder.
        ledgeline_core::import::stage::sweep_abandoned(&state.app_dirs().temp_dir);
        state
    };
    let state = state
        .with_feed_fake_from_env()
        .with_ai_fake_from_env()
        .with_picks_fake_from_env()
        .with_update_checker(ledgeline::UpdateChecker::for_this_install(env!(
            "CARGO_PKG_VERSION"
        )));
    let host = cli.host.clone();
    let port = cli.port.unwrap_or(DEFAULT_SERVER_PORT);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(AppError::Runtime)?;

    runtime.block_on(async move {
        let addr = format!("{host}:{port}");
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|source| AppError::Bind {
                addr: addr.clone(),
                source,
            })?;
        let bound = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let what = match &launch {
            Launch::Journal(path) | Launch::Protected(path) | Launch::Away(path) => path.display(),
            Launch::Nothing => Path::new("none").display(),
        };
        println!("ledgeline listening on http://{host}:{bound}/ (journal: {what})");
        // Headless mode exists to be driven by something else — a browser, the
        // e2e harness, a script — so the token has to be discoverable. It is
        // NOT in the served page (any local process could read it there), so a
        // browser gets it from the launch URL's `#token=` fragment, which it
        // never sends over the wire; the SPA moves it into `sessionStorage` and
        // strips it from the address bar. The GUI never prints it: its WebView
        // gets it from wry's initialization script. Anyone who can see this
        // terminal can read the journal anyway.
        println!(
            "ledgeline: open http://{host}:{bound}/#token={token} in a browser\n\
             ledgeline: access token: {token}\nledgeline: send it as `Authorization: Bearer <token>` \
             on every /api and wire request{origin}",
            token = process_token.token.as_str(),
            origin = if process_token.from_env {
                format!(" (from ${TOKEN_ENV})")
            } else {
                format!(" (set ${TOKEN_ENV} to choose it yourself)")
            }
        );
        let security = security_plan.build(bound)?;
        // The background price updater. Idle unless the user turned
        // `autoPrices` on; the e2e harnesses keep prefs in the browser, where
        // it is always off.
        tokio::spawn(ledgeline::run_auto_prices(state.clone()));
        // Post due recognition entries, idle unless `autoRecognize`
        // is on (always off for the browser-prefs harnesses).
        tokio::spawn(ledgeline::run_auto_recognize(state.clone()));
        // Background bank sync, idle unless `autoSync` is on. Not
        // started at all for the browser-prefs harnesses (e2e, live
        // contract), so they never touch a bank feed unasked.
        if !prefs_in_browser {
            tokio::spawn(ledgeline::run_auto_sync(state.clone()));
        }
        // One check for a newer release, only when the user said
        // yes (`checkForUpdates = "on"`) and this isn't a nix install.
        // Unavailable for the browser-prefs harnesses.
        tokio::spawn(ledgeline::run_update_check(state.clone()));

        // Off the async workers: it may wait for a tool.
        let starting = state.clone();
        tokio::task::spawn_blocking(move || begin_headless(&starting, &launch))
            .await
            .unwrap_or_else(|error| eprintln!("ledgeline: the books were not opened: {error}"));

        let served = axum::serve(listener, router_with_security(state.clone(), security))
            .with_graceful_shutdown(shutdown_signal())
            .await;
        // After the drain: an import still being answered reads its file.
        state.close_staging();
        served.map_err(AppError::Serve)
    })
}

/// Follow the books [`run_server_blocking`]'s server has open: watch them for
/// changes and remember them as the last ones, now and after each unlock.
fn begin_headless(state: &AppState, launch: &Launch) {
    // Held by the listener, so for as long as the server runs.
    #[cfg(feature = "watcher")]
    let watcher = Mutex::new(None);
    let following = state.clone();
    let follow = move |event: BooksEvent| match event {
        BooksEvent::Opened(main) => {
            let recent = following.protected_books().recent(&main);
            ledgeline::recents::record(following.app_dirs(), recent);
            #[cfg(feature = "watcher")]
            {
                // A watcher failure only disables live reload.
                *watcher.lock().unwrap_or_else(PoisonError::into_inner) =
                    spawn_watcher(&main, following.clone())
                        .inspect_err(|error| {
                            eprintln!("ledgeline: live-reload disabled: {error}");
                        })
                        .ok();
            }
        }
        BooksEvent::Closed => {
            #[cfg(feature = "watcher")]
            watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
        BooksEvent::Changed | BooksEvent::OpenOther => {}
    };
    let protected = state.protected_books();
    if let Launch::Journal(journal) = launch {
        // Open already.
        match protected.begin(state, launch) {
            Ok(_) => follow(BooksEvent::Opened(
                journal.canonicalize().unwrap_or_else(|_| journal.clone()),
            )),
            Err(message) => eprintln!("ledgeline: {message}"),
        }
        protected.listen_headless(follow);
    } else {
        protected.listen_headless(follow);
        if let Err(message) = protected.begin(state, launch) {
            eprintln!("ledgeline: {message}");
        }
    }
    protected.lock_abandoned();
}

/// Resolve when the process receives Ctrl-C or (on Unix) SIGTERM, so
/// `axum::serve` can drain in-flight requests before exiting.
async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    println!("ledgeline: received shutdown signal, draining");
}

#[cfg(all(test, feature = "watcher"))]
mod tests {
    use super::*;
    use ledgeline_core::{Journal, parse_journal};

    /// Read + parse a journal file the way the binary's read-only fallback
    /// used to, recording its canonical path as the source name — so a test
    /// can build a state with no editor bound.
    fn parse_at(path: &Path) -> Journal {
        let text = std::fs::read_to_string(path).expect("journal readable");
        let source_name = path
            .canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned();
        parse_journal(&text, &source_name).expect("journal parses")
    }

    /// `--help` is read by people running the program, not reading its source:
    /// no Rust paths, rustdoc links or notes to maintainers in it.
    #[test]
    fn the_help_text_is_written_for_users() {
        fn visit(command: &mut clap::Command, path: &str, found: &mut Vec<String>) {
            let help = command.render_long_help().to_string();
            for (marker, line) in help.lines().flat_map(|line| {
                [
                    "[`",
                    "ledgeline::",
                    "ledgeline_core::",
                    "own docs",
                    "`clap`",
                    "dogfood",
                ]
                .into_iter()
                .filter(move |marker| line.contains(marker))
                .map(move |marker| (marker, line))
            }) {
                found.push(format!("{path}: {marker:?} in {:?}", line.trim()));
            }
            for sub in command.get_subcommands_mut() {
                let path = format!("{path} {}", sub.get_name());
                visit(sub, &path, found);
            }
        }
        let mut found = Vec::new();
        visit(
            &mut <Cli as clap::CommandFactory>::command(),
            "ledgeline",
            &mut found,
        );
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// A unique temp directory for one test, created fresh.
    /// A scratch directory that cleans itself up and cannot collide.
    ///
    /// The obvious spelling — a fixed `$TMPDIR/ledgeline_watch_{tag}` that is
    /// `remove_dir_all`ed on entry — is wrong in a way that only shows up under
    /// load: two test binaries running at once (a second `cargo test` in
    /// another shell, or a CI matrix sharing a runner) delete each other's
    /// fixture mid-test. The loser then reads a file that is suddenly absent,
    /// reports size 0 and the FNV hash of empty input, and looks like a bug in
    /// the watcher's change detection rather than two tests colliding over a
    /// directory name.
    ///
    /// `TempDir` gives a unique path per call AND removes it on drop, so the
    /// caller must bind it for the length of the test — which is why every
    /// caller says `let dir = ...` and then `dir.path()`.
    fn temp_dir(tag: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("ledgeline_watch_{tag}_"))
            .tempdir()
            .expect("a scratch directory")
    }

    /// PERF-4's whole mechanism: a save is detected from the file's RAW BYTES,
    /// and an event that changes none of them is dropped rather than paid for
    /// with a full reparse + snapshot rebuild.
    ///
    /// Two standing constraints are checked here. A change check must never key
    /// off display-rounded text — rendering rounds to two decimals, so a
    /// sub-cent edit would look identical and be silently discarded. And per
    /// DL-3 it must not key off mtime either, in EITHER direction: an
    /// mtime-preserving rewrite is still a change, and a timestamp-only touch is
    /// still not one.
    #[test]
    fn source_stamps_track_bytes_not_timestamps() {
        let dir = temp_dir("stamp");
        let main = dir.path().join("main.journal");
        std::fs::write(&main, "2024-01-01 x\n    a  $1.00\n    b\n").unwrap();
        let sources = vec![main.canonicalize().unwrap()];

        let first = stamp_sources(&sources);
        // Re-stamping an untouched file is stable — this is what makes a spurious
        // event free.
        assert_eq!(
            first,
            stamp_sources(&sources),
            "an untouched file must stamp the same"
        );

        // A length-preserving edit BELOW the two-decimal display rounding: the
        // exact case a text-derived fingerprint would miss.
        std::fs::write(&main, "2024-01-01 x\n    a  $1.001\n    b\n").unwrap();
        let edited = stamp_sources(&sources);
        assert_ne!(first, edited, "a sub-cent edit must be visible");

        // Rewriting the identical bytes is NOT a change, however the mtime moved.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&main, "2024-01-01 x\n    a  $1.001\n    b\n").unwrap();
        assert_eq!(
            edited,
            stamp_sources(&sources),
            "a no-op resave must not cost a reload"
        );

        // A file that vanishes mid-rename stamps as empty rather than panicking.
        std::fs::remove_file(&main).unwrap();
        let missing = stamp_sources(&sources);
        assert_ne!(edited, missing);
        assert_eq!(missing.len(), 1, "a missing source still occupies its slot");
    }

    /// Source order must not decide whether a change is seen: the journal's
    /// `source_files` order can shift when an `include` moves.
    #[test]
    fn source_stamps_are_order_independent() {
        let dir = temp_dir("stamp_order");
        let one = dir.path().join("one.journal");
        let two = dir.path().join("two.journal");
        std::fs::write(&one, "account a\n").unwrap();
        std::fs::write(&two, "account b\n").unwrap();
        let forward = vec![one.canonicalize().unwrap(), two.canonicalize().unwrap()];
        let backward = vec![two.canonicalize().unwrap(), one.canonicalize().unwrap()];
        assert_eq!(stamp_sources(&forward), stamp_sources(&backward));
    }

    #[test]
    fn event_matches_source_by_dir_and_name() {
        let dir = temp_dir("match");
        let main = dir.path().join("main.journal");
        std::fs::write(&main, "").unwrap();
        let sources = vec![main.canonicalize().unwrap()];

        // The watched file matches whether the event path is canonical or not.
        assert!(event_matches_source(&main, &sources));
        assert!(event_matches_source(
            &main.canonicalize().unwrap(),
            &sources
        ));

        // A different name in the same directory does NOT match.
        let sibling = dir.path().join("other.journal");
        std::fs::write(&sibling, "").unwrap();
        assert!(!event_matches_source(&sibling, &sources));

        // A same-named file in a DIFFERENT directory does NOT match (the reason we
        // compare the directory, not just the file name).
        let other_dir = temp_dir("match_other");
        let twin = other_dir.path().join("main.journal");
        std::fs::write(&twin, "").unwrap();
        assert!(!event_matches_source(&twin, &sources));
    }

    #[test]
    fn event_matches_source_falls_back_to_name_when_dir_unresolvable() {
        // If the candidate's directory can't be resolved (e.g. a transient path
        // under a nonexistent parent), we keep the event by name rather than drop a
        // real change.
        let dir = temp_dir("fallback");
        let main = dir.path().join("main.journal");
        std::fs::write(&main, "").unwrap();
        let sources = vec![main.canonicalize().unwrap()];

        let ghost = dir.path().join("does-not-exist").join("main.journal");
        assert!(event_matches_source(&ghost, &sources));
    }

    #[test]
    fn current_sources_lists_includes_and_appends_missing_main() {
        let dir = temp_dir("sources");
        let inc = dir.path().join("inc.journal");
        let main = dir.path().join("main.journal");
        std::fs::write(&inc, "account assets:bank\n").unwrap();
        std::fs::write(
            &main,
            "include inc.journal\n2024-01-01 x\n    expenses:a  $1\n    assets:bank\n",
        )
        .unwrap();
        let journal = parse_at(&main);
        let state = AppState::from_journal(&journal);
        let canonical_main = main.canonicalize().unwrap();

        // Both the main file and the directive-only include are watched.
        let sources = current_sources(&state, &canonical_main);
        assert!(sources.contains(&canonical_main));
        assert!(sources.contains(&inc.canonicalize().unwrap()));

        // Defensive fallback: a main path the published journal doesn't list is
        // still appended so its directory is always watched.
        let ghost = dir.path().join("ghost.journal");
        assert!(current_sources(&state, &ghost).contains(&ghost));
    }

    /// An include that leaves the folder by a path (`../shared/x.journal`,
    /// #157) is keyed by where it is, so its own directory is watched and a
    /// save there reloads — the same as a link out's target.
    #[test]
    fn an_include_outside_the_folder_is_watched_where_it_is() {
        let base = temp_dir("outside_base");
        let books = base.path().join("2026");
        let shared = base.path().join("shared");
        std::fs::create_dir_all(&books).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        let rules = shared.join("rules.journal");
        std::fs::write(&rules, "2024-01-01 x\n    expenses:a  $1\n    assets:b\n").unwrap();
        let main = books.join("main.journal");
        std::fs::write(&main, "include ../shared/rules.journal\n").unwrap();
        let state = AppState::from_journal(&parse_at(&main));
        let canonical_main = main.canonicalize().unwrap();

        let sources = current_sources(&state, &canonical_main);
        let real = rules.canonicalize().unwrap();
        assert!(sources.contains(&real), "{sources:?}");
        let dirs: Vec<PathBuf> = sources.iter().map(|s| watch_dir(s)).collect();
        assert!(dirs.contains(&shared.canonicalize().unwrap()), "{dirs:?}");
        assert!(event_matches_source(&rules, &sources));
        assert!(!event_matches_source(
            &shared.join("other.journal"),
            &sources
        ));
        let before = stamp_sources(&sources);
        std::fs::write(&rules, "2024-01-01 y\n    expenses:a  $1\n    assets:b\n").unwrap();
        assert_ne!(before, stamp_sources(&sources));
    }

    /// A file reached through a link out of the folder is saved in the
    /// target's own directory, so that directory has to be watched and an
    /// event there has to match — not only the link's.
    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_watched_at_its_target() {
        let books = temp_dir("link_books");
        let elsewhere = temp_dir("link_elsewhere");
        let target = elsewhere.path().join("shared.journal");
        std::fs::write(&target, "2024-01-01 x\n    expenses:a  $1\n    assets:b\n").unwrap();
        let link = books.path().join("shared.journal");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let main = books.path().join("main.journal");
        std::fs::write(&main, "include shared.journal\n").unwrap();
        let state = AppState::from_journal(&parse_at(&main));
        let canonical_main = main.canonicalize().unwrap();

        let sources = current_sources(&state, &canonical_main);
        let real = target.canonicalize().unwrap();
        assert!(sources.contains(&real), "{sources:?}");
        assert!(
            sources.contains(&books.path().canonicalize().unwrap().join("shared.journal")),
            "the link's own location stays: {sources:?}"
        );
        let dirs: Vec<PathBuf> = sources.iter().map(|s| watch_dir(s)).collect();
        assert!(dirs.contains(&elsewhere.path().canonicalize().unwrap()));
        // An editor's save lands beside the target (a temp file renamed over
        // it); the event names the target and must match.
        assert!(event_matches_source(&target, &sources));
        // ...but not a stranger in the target's directory.
        assert!(!event_matches_source(
            &elsewhere.path().join("other.journal"),
            &sources
        ));
        // The stamps follow the target's bytes.
        let before = stamp_sources(&sources);
        std::fs::write(&target, "2024-01-01 y\n    expenses:a  $1\n    assets:b\n").unwrap();
        assert_ne!(before, stamp_sources(&sources));
    }

    /// A save after the journal was read, but before the watching thread first
    /// ran, is still loaded.
    #[test]
    fn a_save_before_the_watch_loop_starts_is_loaded() {
        let dir = temp_dir("early_save");
        let main = dir.path().join("main.journal");
        let opening = "2024-01-01 x\n    expenses:a  $1\n    assets:b\n";
        std::fs::write(&main, opening).unwrap();
        std::fs::write(dir.path().join("extra.journal"), "").unwrap();
        let state = AppState::from_journal_path(&main).unwrap();
        assert_eq!(state.source_files().len(), 1);

        std::fs::write(&main, format!("include extra.journal\n{opening}")).unwrap();
        let (sender, receiver) = mpsc::channel();
        sender.send(()).unwrap();
        drop(sender);
        // Returns once the event is handled: nothing holds the watcher.
        watch_loop(&receiver, &main, &state, &Weak::new(), Vec::new());
        assert_eq!(state.source_files().len(), 2);
    }

    /// The app saved after the watcher last looked, and something else put the
    /// file back before it looked again: the files are as the watcher last saw
    /// them, and not as the app has them.
    #[test]
    fn a_file_put_back_right_after_a_save_is_loaded() {
        let dir = temp_dir("put_back");
        let main = dir.path().join("main.journal");
        let opening = "2024-01-01 x\n    expenses:a  $1\n    assets:b\n";
        std::fs::write(&main, opening).unwrap();
        let state = AppState::from_journal_path(&main).unwrap();
        let watcher = Arc::new(Mutex::new(
            notify::recommended_watcher(|_: notify::Result<notify::Event>| {}).unwrap(),
        ));
        let (sender, receiver) = mpsc::channel();
        let watching = {
            let (main, state, watcher) = (main.clone(), state.clone(), Arc::downgrade(&watcher));
            std::thread::spawn(move || watch_loop(&receiver, &main, &state, &watcher, Vec::new()))
        };
        sender.send(()).unwrap();
        // Past the debounce and the stamp taken after it.
        std::thread::sleep(WATCH_DEBOUNCE * 4);

        std::fs::write(&main, opening.replace("$1", "$2")).unwrap();
        assert_eq!(state.refresh().unwrap(), ledgeline::Refreshed::Reloaded);
        std::fs::write(&main, opening).unwrap();
        sender.send(()).unwrap();
        drop(sender);
        // Returns once the event is handled.
        watching.join().unwrap();
        assert_eq!(state.refresh().unwrap(), ledgeline::Refreshed::Unchanged);
    }

    /// Something else saved after the reload read the files, and before the watcher
    /// was done with it. Its event comes then.
    #[test]
    fn a_save_that_lands_during_a_reload_is_loaded() {
        let dir = temp_dir("during_reload");
        let main = dir.path().join("main.journal");
        let of = |amount: &str| format!("2024-01-01 x\n    expenses:a  {amount}\n    assets:b\n");
        std::fs::write(&main, of("$1")).unwrap();
        let state = AppState::from_journal_path(&main).unwrap();
        let watcher = Arc::new(Mutex::new(
            notify::recommended_watcher(|_: notify::Result<notify::Event>| {}).unwrap(),
        ));
        let (sender, receiver) = mpsc::channel();
        let watching = {
            let (main, state, watcher) = (main.clone(), state.clone(), Arc::downgrade(&watcher));
            std::thread::spawn(move || watch_loop(&receiver, &main, &state, &watcher, Vec::new()))
        };
        let loaded = |what: &str, was: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while state.generation() == was {
                assert!(std::time::Instant::now() < deadline, "{what} isn't loaded");
                std::thread::sleep(Duration::from_millis(5));
            }
            state.generation()
        };

        // A reload needs the watcher once it has read the files, and waits for it here.
        let busy = watcher.lock().unwrap();
        let first = state.generation();
        std::fs::write(&main, of("$2")).unwrap();
        sender.send(()).unwrap();
        let second = loaded("the first save", &first);
        std::fs::write(&main, of("$3")).unwrap();
        drop(busy);
        // Past the end of that reload, so this is an event of its own.
        std::thread::sleep(WATCH_DEBOUNCE);
        sender.send(()).unwrap();
        let third = loaded("the save during the reload", &second);

        // Events that change nothing publish nothing.
        for _ in 0..3 {
            std::thread::sleep(WATCH_DEBOUNCE * 2);
            sender.send(()).unwrap();
        }
        drop(sender);
        watching.join().unwrap();
        assert_eq!(state.generation(), third);
        assert_eq!(state.refresh().unwrap(), ledgeline::Refreshed::Unchanged);
    }

    /// A folder nothing was read from at startup is watched once a reload
    /// reads a file in it.
    #[test]
    fn a_file_included_later_from_another_folder_reloads_when_saved() {
        let dir = temp_dir("late_include");
        let main = dir.path().join("main.journal");
        let opening = "2024-01-01 x\n    expenses:a  $1\n    assets:b\n";
        std::fs::write(&main, opening).unwrap();
        let state = AppState::from_journal_path(&main).unwrap();
        let _watcher = spawn_watcher(&main, state.clone()).unwrap();
        let reads = |files: usize| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                if state.source_files().len() == files {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };

        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let extra = sub.join("extra.journal");
        std::fs::write(&extra, "").unwrap();
        std::fs::write(sub.join("more.journal"), "").unwrap();
        std::fs::write(&main, format!("include sub/extra.journal\n{opening}")).unwrap();
        assert!(reads(2), "the include is read");

        // Past the debounce and the re-stamp of the reload above.
        std::thread::sleep(WATCH_DEBOUNCE * 4);
        std::fs::write(&extra, "include more.journal\n").unwrap();
        assert!(reads(3), "a save there reloads");
    }
}
