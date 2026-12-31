//! `ledgeline-reporter`: Ledgeline Reporter, as a library: `main.rs` only
//! calls [`run_cli`], and the iOS crate serves the app in-process through
//! `mobile` (the `mobile` feature). Everything else is private.
//!
//! With no command it is the app: the desktop window, or with
//! `--server` the headless local server (port 5180), over a folder of reports
//! or a journal's folder ([`app`]). The commands are the CLI:
//!
//! - `query FILE.md [--block ID] [-O md|csv|json]` prints a report's block
//!   tables (all of them, or one);
//! - `check [ROOT] [--run]` validates every report under a folder without
//!   writing anything, and with `--run` also runs each block;
//! - `render FILE.md` writes each block's chart as SVG;
//! - `embed FILE.md… [--check] [--prune]` writes snapshots into reports
//!   (`--check`: exit 1 if any would change);
//! - `log TRACKER VALUE` writes one tracker entry and `trackers [ROOT]`
//!   lists the trackers;
//! - `export FILE.md --pdf OUT.pdf` prints a report to PDF (desktop builds:
//!   it needs a webview), and `--xlsx OUT.xlsx` writes it as an Excel
//!   workbook.
//!
//! Exit codes: 0 when all is well, 1 when problems were found (a block that
//! doesn't validate or run, a journal that can't be resolved or fails
//! pre-flight), 2 for usage and I/O errors (a bad argument, an unreadable
//! file, no hledger). `embed` also answers 3 when every report was embedded
//! but a block failed, and 4 when a report changed on disk while it ran.

// Not std's, which panics once nobody reads stderr.
#[macro_use(eprintln)]
extern crate ledgeline_core;

// The assistant's host.
#[cfg(feature = "ai")]
mod ai;
#[cfg(feature = "server-core")]
mod app;
mod check;
mod embed;
#[cfg(feature = "mobile")]
pub mod mobile;
mod query;
mod render;
mod session;
#[cfg(feature = "hledger")]
mod shadow;
mod track;
mod workbook;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "ledgeline-reporter",
    version,
    about = "Ledgeline Reporter: reports over hledger journals",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    app: AppCli,
}

/// The app's own arguments (no command).
#[derive(clap::Args, Debug, Clone)]
struct AppCli {
    /// A folder of reports, or a journal (its folder opens). Without one the
    /// window opens the most recent books' folder, or none.
    path: Option<PathBuf>,
    /// A report in that folder to open there (Ledgeline's "Open in Reporter").
    #[arg(conflicts_with = "server")]
    report: Option<PathBuf>,
    /// Serve headless on 127.0.0.1 (port 5180) instead of opening a window.
    #[arg(short = 's', long)]
    server: bool,
    /// The address to bind.
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// The port to bind (`--server`: 5180; the window: any free one).
    #[arg(long)]
    port: Option<u16>,
    /// Let a page on this origin call the API (development: the SPA's vite
    /// server, `http://127.0.0.1:4373`). Repeatable.
    #[arg(long = "allow-origin", value_name = "ORIGIN")]
    allow_origin: Vec<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Print a report's block tables.
    Query(QueryArgs),
    /// Validate every report under a folder (frontmatter, blocks, journals,
    /// pre-flight) without writing anything.
    Check(CheckArgs),
    /// Write each block's chart as SVG (tables have none).
    Render(RenderArgs),
    /// Run reports' blocks and write their snapshots (charts, tables,
    /// errors) into the reports.
    Embed(EmbedArgs),
    /// Log one tracker entry (as the Metrics tab writes it).
    Log(track::LogArgs),
    /// List the trackers: declared with `track:` tags, or inferred.
    Trackers(track::TrackersArgs),
    /// Write a report as a PDF, as the app's document view shows it (desktop
    /// builds only: it needs a webview), or as an Excel workbook.
    Export(ExportArgs),
}

#[derive(clap::Args, Debug, Clone)]
struct ExportArgs {
    /// The report (`type: report` markdown).
    file: PathBuf,
    #[command(flatten)]
    to: ExportTo,
    /// Only the block with this id (`lr-…`), with `--xlsx`.
    #[arg(long, conflicts_with = "pdf")]
    block: Option<String>,
    /// The day to take as today, as YYYY-MM-DD, with `--xlsx` (default: the
    /// local date).
    #[arg(long, conflicts_with = "pdf")]
    today: Option<String>,
    /// The folder the report belongs to (as for `query`).
    #[arg(long)]
    root: Option<PathBuf>,
}

/// What `export` writes: one of these.
#[derive(clap::Args, Debug, Clone)]
#[group(required = true, multiple = false)]
struct ExportTo {
    /// Where to write the PDF.
    #[arg(long, value_name = "OUT.pdf")]
    pdf: Option<PathBuf>,
    /// Where to write the Excel workbook: a sheet per block, with its charts.
    #[arg(long, value_name = "OUT.xlsx")]
    xlsx: Option<PathBuf>,
}

#[derive(clap::Args)]
struct QueryArgs {
    /// The report (`type: report` markdown).
    file: PathBuf,
    /// Only the block with this id (`lr-…`).
    #[arg(long)]
    block: Option<String>,
    /// Output format.
    #[arg(short = 'O', long = "output-format", value_enum, default_value_t = Format::Md)]
    format: Format,
    /// The folder the report belongs to (default: the nearest folder above
    /// the report holding `ledgeline.toml`, `.mbr/` or `.git`, else the
    /// report's own folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

#[derive(clap::Args)]
struct CheckArgs {
    /// The folder to check.
    #[arg(default_value = ".")]
    root: PathBuf,
    /// Also run every block (needs hledger).
    #[arg(long)]
    run: bool,
}

#[derive(clap::Args)]
struct RenderArgs {
    /// The report (`type: report` markdown).
    file: PathBuf,
    /// Only the block with this id (`lr-…`).
    #[arg(long)]
    block: Option<String>,
    /// Write the one chart here.
    #[arg(short = 'o', long, conflicts_with = "dir")]
    output: Option<PathBuf>,
    /// Write every chart here as `<block id>.svg`.
    #[arg(long)]
    dir: Option<PathBuf>,
    /// The width to lay out for, in pixels.
    #[arg(long, default_value_t = 640)]
    width: u32,
    /// The day to take as today, as YYYY-MM-DD (default: the local date): for
    /// relative periods such as `thismonth`, ages, streaks, pace and
    /// calendars. A block's own `--today` still wins for its numbers.
    #[arg(long)]
    today: Option<String>,
    /// Colour with the theme's CSS variables (for inlining in a page)
    /// instead of built-in light and dark colours.
    #[arg(long)]
    live: bool,
    /// The folder the report belongs to (as for `query`).
    #[arg(long)]
    root: Option<PathBuf>,
}

#[derive(clap::Args)]
struct EmbedArgs {
    /// The reports (`type: report` markdown).
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Write nothing; exit 1 if any report (or, with --prune, any orphan
    /// folder) would change.
    #[arg(long)]
    check: bool,
    /// Also remove orphan `<name>.snapshots/` folders (no report beside
    /// them) under each report's folder; only `lr-*.svg` files are deleted.
    #[arg(long)]
    prune: bool,
    /// Where images go (default: frontmatter `snapshot-images:`, then
    /// `ledgeline.toml [reporter] snapshot-images`, then inline).
    #[arg(long, value_enum)]
    images: Option<ImageMode>,
    /// The day to take as today, as YYYY-MM-DD (default: the local date): for
    /// relative periods such as `thismonth`, ages, streaks, pace and
    /// calendars. A block's own `--today` still wins for its numbers.
    #[arg(long)]
    today: Option<String>,
    /// The folder the reports belong to (as for `query`).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Refuse a report whose journals, or anything they include, are outside
    /// that folder (or reached through a link out of it).
    #[arg(long)]
    inside_only: bool,
    /// Print the outcome as JSON on stdout instead of a line per report.
    #[arg(long)]
    json: bool,
}

/// `embed --images`.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ImageMode {
    /// `data:` URIs in the report.
    Inline,
    /// SVG files in `<report name>.snapshots/` beside it.
    Files,
}

/// `query`'s output formats.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    /// Markdown tables.
    Md,
    /// CSV (one block).
    Csv,
    /// JSON with exact amounts.
    Json,
}

/// Problems were found.
const PROBLEMS: u8 = 1;
/// A usage or I/O error.
const USAGE: u8 = 2;
/// `embed`: every report was embedded, but at least one block failed.
const BLOCKS_FAILED: u8 = 3;
/// `embed`: a report changed on disk while its blocks ran, so it was not
/// written; running again is the fix.
const CHANGED_ON_DISK: u8 = 4;

/// The command line: parse, run, and answer the exit code.
pub fn run_cli() -> ExitCode {
    // This program started again to lock protected books after the app has gone:
    // before the arguments are read (it is hidden from them) and before any
    // window.
    if let Some(code) = ledgeline_shell::locked_books::run_helper_if_requested() {
        return code;
    }
    // The stderr log and panic hook every app's server shares: errors and
    // panics by default, more with `$LEDGELINE_LOG` / `$RUST_LOG`.
    #[cfg(feature = "server-core")]
    ledgeline_shell::logging::init(ledgeline_shell::logging::LogOptions::default());
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Query(args)) => query::run(&args),
        Some(Command::Check(args)) => check::run(&args),
        Some(Command::Render(args)) => render::run(&args),
        Some(Command::Embed(args)) => embed::run(&args),
        Some(Command::Log(args)) => track::log(&args),
        Some(Command::Trackers(args)) => track::trackers(&args),
        Some(Command::Export(args)) => export(&args),
        None => run_app(&cli.app),
    }
}

/// No command: the app.
#[cfg(feature = "server-core")]
fn run_app(args: &AppCli) -> ExitCode {
    match app::run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => usage(&message),
    }
}

/// No command, in a CLI-only build.
#[cfg(not(feature = "server-core"))]
fn run_app(_args: &AppCli) -> ExitCode {
    usage("this build has no app (built without the `server` feature); run a command, see --help")
}

/// `export`: `--xlsx` in any build, `--pdf` where there is a webview.
fn export(args: &ExportArgs) -> ExitCode {
    match &args.to {
        ExportTo {
            xlsx: Some(output), ..
        } => workbook::run(args, output),
        ExportTo {
            pdf: Some(output), ..
        } => export_pdf(args, output),
        // clap asks for one of them.
        ExportTo { .. } => usage("export needs --pdf or --xlsx"),
    }
}

/// `export --pdf`: the desktop build prints through a webview.
#[cfg(feature = "gui")]
fn export_pdf(args: &ExportArgs, output: &std::path::Path) -> ExitCode {
    app::pdf::run_cli(args, output)
}

/// `export --pdf` in a build without a webview.
#[cfg(not(feature = "gui"))]
fn export_pdf(_args: &ExportArgs, _output: &std::path::Path) -> ExitCode {
    usage("export --pdf needs the desktop build (the `gui` feature): it prints through a webview")
}

/// Write to stdout, quietly giving up on a closed pipe (`| head`).
fn out(text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// A usage or I/O error: said on stderr, exit 2.
fn usage(message: &str) -> ExitCode {
    eprintln!("ledgeline-reporter: {message}");
    ExitCode::from(USAGE)
}
