//! `ledgeline-apple-email-import`: Apple receipt emails → a line-item CSV.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::{Duration, Local, NaiveDate};
use clap::{Args, Parser, Subcommand};

use ledgeline_apple_email_import::config::{self, Config};
use ledgeline_apple_email_import::error::{Error, Result};
use ledgeline_apple_email_import::receipt::{Currency, Symbols};
use ledgeline_apple_email_import::secrets::{KeyringStore, Password, SecretStore};
use ledgeline_apple_email_import::source::{RawMessage, dir, imap};
use ledgeline_apple_email_import::{Outcome, csv, eml_name, process_in};

const NAME: &str = "ledgeline-apple-email-import";

/// The exit code when any receipt was rejected (without `--allow-partial`).
const EXIT_REJECTED: u8 = 2;

#[derive(Parser)]
#[command(
    name = "ledgeline-apple-email-import",
    version,
    about = "Turn \"Your receipt from Apple.\" emails into a CSV of line items for hledger"
)]
struct Cli {
    /// The accounts file (default: apple-email-import.toml in Ledgeline's config
    /// directory: ~/Library/Application Support/ledgeline on macOS,
    /// ~/.config/ledgeline on Linux, %APPDATA%\ledgeline on Windows, or
    /// $LEDGELINE_CONFIG_DIR).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch receipts from an IMAP account (read-only) and write the CSV.
    Fetch(FetchArgs),
    /// Read receipts from .eml files, folders of them, or mbox files.
    Parse(ParseArgs),
    /// Manage the IMAP password in the OS keychain.
    #[command(subcommand)]
    Auth(AuthCommand),
}

#[derive(Args)]
struct OutputArgs {
    /// Write the CSV here instead of stdout.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Save each rejected receipt's .eml here.
    #[arg(long, value_name = "DIR")]
    rejects: Option<PathBuf>,
    /// Write the receipts that passed even if some were rejected, and exit 0.
    #[arg(long)]
    allow_partial: bool,
    /// Keep $0.00 items (dropped by default).
    #[arg(long)]
    keep_free: bool,
    /// The storefront's currency code, e.g. CAD: what `$` and `¥` on the
    /// receipts mean (default USD and JPY). Overrides the account's
    /// `currency`. `€` and `£` are never changed.
    #[arg(long, value_name = "CODE", value_parser = Currency::from_code)]
    currency: Option<Currency>,
}

#[derive(Args)]
struct FetchArgs {
    /// The `[accounts.NAME]` to fetch from.
    #[arg(long)]
    account: String,
    /// Receipts on or after this date, YYYY-MM-DD (default: 90 days ago).
    #[arg(long, value_parser = parse_date)]
    since: Option<NaiveDate>,
    /// Keep every fetched receipt as <date>-<order id>.eml here.
    #[arg(long, value_name = "DIR")]
    save_eml: Option<PathBuf>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args)]
struct ParseArgs {
    /// .eml files, folders (searched recursively), or mbox files.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Subcommand)]
enum AuthCommand {
    /// Store the IMAP password for an account (prompted, hidden).
    Set {
        /// The `[accounts.NAME]` it is for.
        name: String,
    },
}

fn parse_date(text: &str) -> std::result::Result<NaiveDate, String> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|e| format!("{text:?}: {e} (use YYYY-MM-DD)"))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Fetch(args) => {
            load_config(cli.config.as_deref()).and_then(|c| run_fetch(&c, &args))
        }
        Command::Parse(args) => run_parse(&args),
        Command::Auth(AuthCommand::Set { name }) => {
            load_config(cli.config.as_deref()).and_then(|c| run_auth_set(&c, &name))
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{NAME}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn load_config(path: Option<&Path>) -> Result<Config> {
    let path = path
        .map(Path::to_path_buf)
        .or_else(config::default_path)
        .ok_or_else(|| Error::Usage("no home directory; pass --config".to_string()))?;
    config::load(&path)
}

fn run_parse(args: &ParseArgs) -> Result<ExitCode> {
    let messages = dir::read_inputs(&args.inputs)?;
    let symbols = Symbols::storefront(args.output.currency.clone());
    finish(process_in(messages, &symbols), &args.output)
}

fn run_fetch(config: &Config, args: &FetchArgs) -> Result<ExitCode> {
    let account = config.account(&args.account)?;
    let password = KeyringStore::open()?
        .get(&account.name)?
        .ok_or_else(|| Error::NoPassword(account.name.clone()))?;
    let since = args
        .since
        .unwrap_or_else(|| Local::now().date_naive() - Duration::days(90));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Error::io("tokio runtime"))?;
    let messages = runtime.block_on(imap::fetch(account, &password, since))?;
    eprintln!(
        "{NAME}: {} message(s) from {} since {since}",
        messages.len(),
        account.name
    );
    let symbols = Symbols::storefront(
        args.output
            .currency
            .clone()
            .or_else(|| account.currency.clone()),
    );
    let outcome = process_in(messages, &symbols);
    if let Some(dir) = &args.save_eml {
        save_all(dir, &outcome)?;
    }
    finish(outcome, &args.output)
}

/// `--save-eml`: every receipt, named `<date>-<order id>.eml` when known.
fn save_all(dir: &Path, outcome: &Outcome) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(Error::io(dir))?;
    let accepted = outcome
        .accepted
        .iter()
        .map(|a| (eml_name(&a.receipt), &a.message));
    let rejected = outcome.rejected.iter().map(|r| {
        let name = r
            .receipt
            .as_ref()
            .map_or_else(|| fallback_name(&r.message), eml_name);
        (name, &r.message)
    });
    accepted
        .chain(rejected)
        .try_for_each(|(name, message)| save(dir, &name, message))
}

/// A file name from a message's origin, for a receipt that didn't parse far
/// enough to have an order id: `proton-UID-42.eml`, `Receipts-mbox-3.eml`,
/// `x.eml` for `/path/to/x.eml`.
fn fallback_name(message: &RawMessage) -> String {
    let last = message
        .origin
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&message.origin);
    let last = last.strip_suffix(".eml").unwrap_or(last);
    let stem: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{}.eml", stem.trim_matches('-'))
}

fn save(dir: &Path, name: &str, message: &RawMessage) -> Result<()> {
    let path = dir.join(name);
    std::fs::write(&path, &message.bytes).map_err(Error::io(path))
}

/// Report, save rejects, write the CSV (unless something was rejected and
/// `--allow-partial` wasn't given), and pick the exit code.
fn finish(outcome: Outcome, output: &OutputArgs) -> Result<ExitCode> {
    outcome.rejected.iter().for_each(|r| {
        eprintln!("{NAME}: rejected {}: {}", r.label(), r.error);
    });
    if let Some(dir) = &output.rejects {
        if !outcome.rejected.is_empty() {
            std::fs::create_dir_all(dir).map_err(Error::io(dir))?;
        }
        outcome.rejected.iter().try_for_each(|r| {
            let name = r
                .receipt
                .as_ref()
                .map_or_else(|| fallback_name(&r.message), eml_name);
            save(dir, &name, &r.message)
        })?;
    }
    let rows = csv::rows(
        outcome.accepted.iter().map(|a| &a.receipt),
        output.keep_free,
    );
    eprintln!(
        "{NAME}: {} receipt(s), {} row(s); {} rejected, {} duplicate(s), {} other email(s) ignored",
        outcome.accepted.len(),
        rows.len(),
        outcome.rejected.len(),
        outcome.duplicates,
        outcome.ignored
    );
    if outcome.assumed_currency > 0 {
        eprintln!(
            "{NAME}: {} receipt(s) named no storefront, so $ was read as USD and ¥ as JPY; \
             if that's wrong, pass --currency or set currency for the account in the config",
            outcome.assumed_currency
        );
    }
    if !outcome.rejected.is_empty() && !output.allow_partial {
        eprintln!(
            "{NAME}: nothing written because of the rejects; fix or skip them, or pass --allow-partial"
        );
        return Ok(ExitCode::from(EXIT_REJECTED));
    }
    let mut buffer = Vec::new();
    csv::write(&rows, &mut buffer)?;
    match &output.output {
        Some(path) => std::fs::write(path, &buffer).map_err(Error::io(path))?,
        None => std::io::stdout()
            .lock()
            .write_all(&buffer)
            .map_err(Error::io("stdout"))?,
    }
    Ok(ExitCode::SUCCESS)
}

fn run_auth_set(config: &Config, name: &str) -> Result<ExitCode> {
    let account = config.account(name)?;
    let store = KeyringStore::open()?;
    let prompt = format!(
        "IMAP password for {} ({} at {}): ",
        account.name, account.username, account.host
    );
    let secret = rpassword::prompt_password(prompt).map_err(Error::io("terminal"))?;
    if secret.is_empty() {
        return Err(Error::Usage("empty password; nothing stored".to_string()));
    }
    store.set(&account.name, &Password::new(secret))?;
    eprintln!(
        "{NAME}: stored in the keychain (service {}, account {})",
        ledgeline_apple_email_import::secrets::SERVICE,
        account.name
    );
    Ok(ExitCode::SUCCESS)
}
