//! `ledgeline-reporter`: Ledgeline Reporter (plan 57). The GUI and server
//! come in phase 4; this is the CLI (§4.3):
//!
//! - `query FILE.md [--block ID] [-O md|csv|json]` prints a report's block
//!   tables (all of them, or one);
//! - `check [ROOT] [--run]` validates every report under a folder without
//!   writing anything, and with `--run` also runs each block.
//!
//! Exit codes: 0 when all is well, 1 when problems were found (a block that
//! doesn't validate or run, a journal that can't be resolved or fails
//! pre-flight), 2 for usage and I/O errors (a bad argument, an unreadable
//! file, no hledger).

mod check;
mod query;
mod render;
mod session;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "ledgeline-reporter",
    version,
    about = "Ledgeline Reporter: reports over hledger journals"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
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
    /// Today's date for streaks, pace and calendars (default: the local date).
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

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Query(args) => query::run(&args),
        Command::Check(args) => check::run(&args),
        Command::Render(args) => render::run(&args),
    }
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
