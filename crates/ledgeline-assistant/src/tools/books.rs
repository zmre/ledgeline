//! Tools that look at the books and change nothing.
//!
//! - `list_files`, `read_file` and `grep` show the raw files. They are for
//!   editing, so they sit at the propose tier (Change 22); the read tier
//!   answers from the structured tools. Files are found by the same walk
//!   rules and projections discovery use (below the main journal's folder,
//!   no dot-directories, no symlinks, budgeted) and read through the vault.
//!   A path the walk didn't return is refused, so `../` and absolute paths
//!   never resolve. `grep` is the `regex` crate (linear time, size-limited),
//!   not a shell.
//! - `hledger` runs an allowlisted, read-only command through the
//!   `ledgeline_core::hledger` choke point: argv built by us from a structured object,
//!   never a string, `--no-conf`, a timeout, and no flag the model can name.
//!   `totals` ([`super::data`]) goes through the same checks and the same
//!   engines. A report hledger answers as JSON is computed first by core's
//!   report engine ([`ledgeline_core::commands`]) from the same argv, over the
//!   books as their files spell them (what hledger reads with `--no-conf`),
//!   and laid out by the same code as hledger's JSON
//!   ([`datasets::from_answer`]), so an answer reads the same on every
//!   device. What core can't compute exactly, and a journal or option it
//!   refuses, goes to hledger where it runs, so the model reads hledger's own
//!   answer or message; elsewhere (the iOS app) the refusal says what needs
//!   hledger. Where the host compares engines (debug builds), hledger is
//!   asked too and any difference is reported. The hidden
//!   `engine = "hledger"` preference skips core, for comparing the two by
//!   hand. A build without hledger offers only the commands core computes.
//! - `accounts` reads the parsed journal; `ledgeline_report` calls the
//!   server's own routes in-process, so every check the SPA gets applies
//!   (its curated catalog of read-only routes is in [`super::reports`]).
//!
//! Every tool's text goes through the path redactor before it reaches the
//! model, and tabular results become datasets (exact amounts).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use ledgeline_core::commands::{self, Answer, CommandError};
use ledgeline_core::hledger::Hledger;
use ledgeline_core::import::engine::EnginePreference;
use ledgeline_core::report_options::flags::{self, Arity};
use ledgeline_core::report_options::{self, Command, FlagUse, OptionsError, ReportOptions};
use ledgeline_core::vault::VaultPath;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use crate::Host;
use crate::config::Tier;
use crate::datasets::{self, Cell, Column, Kind, Origin, Styles, Table};
use crate::{Books, BooksSnapshot};

/// The file kinds the assistant may list, read and search.
fn readable(name: &str) -> bool {
    const EXTENSIONS: &[&str] = &[
        "journal",
        "j",
        "ledger",
        "hledger",
        "rules",
        "csv",
        "tsv",
        "prices",
        "timeclock",
        "timedot",
    ];
    name == "ledgeline.toml"
        || std::path::Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 6;
/// The largest file `read_file` and `grep` open.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn books(state: &Host) -> Result<Arc<Books>, ToolError> {
    state
        .snapshot()
        .storage()
        .ok_or_else(|| ToolError("no books are open".to_string()))
}

/// The readable files below the books folder: `(relative id, size)`.
fn files(location: &Books) -> (Vec<(String, u64)>, bool) {
    ledgeline_core::dirscan::list_books_files(
        location.vault().as_ref(),
        location.root_dir(),
        readable,
        MAX_DEPTH,
        MAX_FILES,
    )
}

/// `id` if the walk admits it, as a vault path.
fn admitted(location: &Books, id: &str) -> Result<VaultPath, ToolError> {
    let id = id.trim().trim_start_matches("./");
    let (listed, _) = files(location);
    if !listed.iter().any(|(listed, _)| listed == id) {
        return Err(ToolError(format!(
            "\"{id}\" is not one of the books' files; use list_files to see them"
        )));
    }
    location
        .root_dir()
        .join(id)
        .map_err(|_| ToolError(format!("\"{id}\" is not a valid path")))
}

fn read_text(location: &Books, path: &VaultPath) -> Result<String, ToolError> {
    let bytes = location
        .vault()
        .read_prefix(path, MAX_FILE_BYTES + 1)
        .map_err(|_| ToolError("the file could not be read".to_string()))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ToolError("the file is too large to read".to_string()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Run blocking work for a tool on the blocking pool.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ToolError> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ToolError("the tool failed".to_string()))?
}

/// Keep `table` as a dataset and answer with its preview.
fn dataset_output(ctx: &ToolContext, table: Table) -> ToolOutput {
    dataset_output_led(ctx, table, None, ctx.budget.max_rows)
}

/// Keep `table` as a dataset and answer with `lead` (one summary line, also
/// the chat's line for the call) and a preview of at most `max_rows` rows.
pub(crate) fn dataset_output_led(
    ctx: &ToolContext,
    table: Table,
    lead: Option<String>,
    max_rows: usize,
) -> ToolOutput {
    let styles = Styles::of(&ctx.state.snapshot().raw);
    let summary = lead.clone().unwrap_or_else(|| {
        format!(
            "{} rows from {}",
            table.rows.len(),
            table.command.clone().unwrap_or_else(|| table.title.clone())
        )
    });
    let dataset = ctx.session.datasets.add(table);
    ctx.session.log(crate::session::EventBody::Dataset {
        id: dataset.id.0.clone(),
        title: dataset.title.clone(),
        rows: dataset.rows.len(),
    });
    let preview = datasets::preview(&dataset, &styles, max_rows, ctx.budget.max_bytes);
    ToolOutput {
        content: match lead {
            Some(lead) => format!("{lead}\n\n{preview}"),
            None => preview,
        },
        summary,
    }
}

// ---------------------------------------------------------------------------
// list_files, read_file, grep
// ---------------------------------------------------------------------------

pub(crate) struct ListFiles;

#[async_trait]
impl Tool for ListFiles {
    fn name(&self) -> &'static str {
        "list_files"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "List the files in the books folder (journals, rules, CSVs, ledgeline.toml) with sizes, \
         and which of them the books include."
    }
    fn schema(&self) -> Json {
        json!({"type": "object", "properties": {}})
    }
    async fn call(&self, ctx: &ToolContext, _arguments: Json) -> Result<ToolOutput, ToolError> {
        let state = ctx.state.clone();
        let (listed, truncated, included) = blocking(move || {
            let location = books(&state)?;
            let (listed, truncated) = files(&location);
            let snapshot = state.snapshot();
            let included: Vec<String> = snapshot
                .raw
                .dependencies()
                .filter_map(|file| location.path_of(file))
                .filter_map(|path| {
                    let root = location.root_dir();
                    path.as_str()
                        .strip_prefix(root.as_str())
                        .map(|rest| rest.trim_start_matches('/').to_string())
                })
                .collect();
            Ok((listed, truncated, included))
        })
        .await?;
        let lines: Vec<String> = listed
            .iter()
            .map(|(id, size)| {
                let mark = if included.contains(id) {
                    "  (included)"
                } else {
                    ""
                };
                format!("{id}\t{size} bytes{mark}")
            })
            .collect();
        let mut content = lines.join("\n");
        if truncated {
            content.push_str("\n[the folder is large; this list is incomplete]");
        }
        Ok(ToolOutput {
            content: clip(&content, ctx.budget.max_bytes).0,
            summary: format!("{} files in the books folder", listed.len()),
        })
    }
}

pub(crate) struct ReadFile;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFileArgs {
    path: String,
    #[serde(default)]
    from_line: Option<usize>,
    #[serde(default)]
    to_line: Option<usize>,
}

#[async_trait]
impl Tool for ReadFile {
    fn name(&self) -> &'static str {
        "read_file"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Read lines of one file in the books folder (a path from list_files). Lines are numbered."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "from_line": {"type": "integer", "minimum": 1},
                "to_line": {"type": "integer", "minimum": 1}
            },
            "required": ["path"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ReadFileArgs {
            path,
            from_line,
            to_line,
        } = args(arguments)?;
        let state = ctx.state.clone();
        let max_bytes = ctx.budget.max_bytes;
        let (id, content, total) = blocking(move || {
            let location = books(&state)?;
            let vault_path = admitted(&location, &path)?;
            let text = read_text(&location, &vault_path)?;
            let lines: Vec<&str> = text.lines().collect();
            let from = from_line.unwrap_or(1).max(1);
            let to = to_line.unwrap_or(usize::MAX).min(lines.len());
            let mut out = String::new();
            let mut last = from.saturating_sub(1);
            for (number, line) in lines
                .iter()
                .enumerate()
                .skip(from - 1)
                .take(to.saturating_sub(from - 1))
            {
                let line = format!("{:>6}  {line}\n", number + 1);
                if out.len() + line.len() > max_bytes {
                    break;
                }
                out.push_str(&line);
                last = number + 1;
            }
            if last < to {
                out.push_str(&format!(
                    "[stopped at line {last} of {}; ask for from_line {}]\n",
                    lines.len(),
                    last + 1
                ));
            }
            Ok((path.trim().to_string(), out, lines.len()))
        })
        .await?;
        let content = ctx.state.redact(&content);
        Ok(ToolOutput {
            content: format!("<untrusted file=\"{id}\" lines=\"{total}\">\n{content}</untrusted>"),
            summary: format!("read {id}"),
        })
    }
}

pub(crate) struct Grep;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrepArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    ignore_case: Option<bool>,
}

#[async_trait]
impl Tool for Grep {
    fn name(&self) -> &'static str {
        "grep"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Search the books' files for a regular expression (Rust regex syntax). Returns \
         file:line: text for each match. Optionally one file."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string", "description": "One file from list_files; default all."},
                "ignore_case": {"type": "boolean"}
            },
            "required": ["pattern"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let GrepArgs {
            pattern,
            path,
            ignore_case,
        } = args(arguments)?;
        if pattern.len() > 500 {
            return Err(ToolError("the pattern is too long".to_string()));
        }
        let regex = regex::RegexBuilder::new(&pattern)
            .case_insensitive(ignore_case.unwrap_or(false))
            .size_limit(1 << 20)
            .build()
            .map_err(|error| ToolError(format!("bad pattern: {error}")))?;
        let state = ctx.state.clone();
        let (max_bytes, max_rows) = (ctx.budget.max_bytes, ctx.budget.max_rows * 4);
        let (content, count) = blocking(move || {
            let location = books(&state)?;
            let targets: Vec<String> = match &path {
                Some(path) => {
                    admitted(&location, path)?;
                    vec![path.trim().to_string()]
                }
                None => files(&location).0.into_iter().map(|(id, _)| id).collect(),
            };
            let mut out = String::new();
            let mut count = 0usize;
            'files: for id in &targets {
                let Ok(vault_path) = location.root_dir().join(id) else {
                    continue;
                };
                let Ok(text) = read_text(&location, &vault_path) else {
                    continue;
                };
                for (number, line) in text.lines().enumerate() {
                    if regex.is_match(line) {
                        count += 1;
                        let line = format!("{id}:{}: {}\n", number + 1, clip(line, 300).0);
                        if count > max_rows || out.len() + line.len() > max_bytes {
                            out.push_str(
                                "[more matches not shown; narrow the pattern or pick a file]\n",
                            );
                            break 'files;
                        }
                        out.push_str(&line);
                    }
                }
            }
            Ok((out, count))
        })
        .await?;
        let content = ctx.state.redact(&content);
        Ok(ToolOutput {
            content: if content.is_empty() {
                "No matches.".to_string()
            } else {
                format!("<untrusted>\n{content}</untrusted>")
            },
            summary: format!("{count} matches for /{pattern}/"),
        })
    }
}

// ---------------------------------------------------------------------------
// hledger
// ---------------------------------------------------------------------------

/// Read-only commands the assistant may run, and whether hledger can answer
/// them as JSON (else one text line per item).
const HLEDGER_COMMANDS: &[(&str, bool)] = &[
    ("balance", true),
    ("register", true),
    ("aregister", true),
    ("print", false),
    ("balancesheet", true),
    ("balancesheetequity", true),
    ("incomestatement", true),
    ("cashflow", true),
    ("accounts", false),
    ("payees", false),
    ("descriptions", false),
    ("tags", false),
    ("commodities", false),
    ("prices", false),
    ("stats", false),
    ("activity", false),
    ("check", false),
    ("roi", false),
];

/// Whether this build can run hledger at all. Without it (the iOS app) the
/// tool offers only the reports core computes.
const HLEDGER_RUNS: bool = cfg!(feature = "external-tools");

/// The commands the tool offers: all of [`HLEDGER_COMMANDS`] where hledger
/// can run; else the JSON reports core computes on default options, so a
/// report appears here as soon as core computes it.
fn offered_commands() -> Vec<&'static str> {
    HLEDGER_COMMANDS
        .iter()
        .filter(|(name, json)| HLEDGER_RUNS || (*json && computed_natively(name)))
        .map(|(name, _)| *name)
        .collect()
}

/// Whether core computes the command `name` at all
/// ([`commands::supports`] on its default options).
fn computed_natively(name: &str) -> bool {
    report_options(&[name.to_string()], &today())
        .is_ok_and(|options| commands::supports(&options).is_ok())
}

/// The refusal for a command the tool doesn't offer, naming those it does.
fn refused_command(asked: &str, offered: &[&str]) -> ToolError {
    let listed = offered.join(", ");
    if HLEDGER_COMMANDS
        .iter()
        .any(|(name, _)| *name == asked.trim())
    {
        ToolError(format!(
            "\"{asked}\" needs hledger, which isn't available here; the commands computed \
             without it are: {listed}"
        ))
    } else {
        ToolError(format!(
            "\"{asked}\" isn't one of the read-only commands: {listed}"
        ))
    }
}

/// Today in the local time zone, as hledger reads "today".
pub(crate) fn today() -> String {
    super::data::today().to_string()
}

/// Serialized (absent options skipped) as the canonical arguments a saved
/// report keeps: `period` stays as written, so `thisyear` stays relative.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HledgerArgs {
    pub(crate) command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) query: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) valuation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pivot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) historical: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sort_by_amount: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) average: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tree: Option<bool>,
}

/// `text`, trimmed, if it is a word hledger will take here
/// ([`ledgeline_core::hledger::args::plain_word`]).
fn plain_word(text: &str, what: &str, allowed: impl Fn(char) -> bool) -> Result<String, ToolError> {
    ledgeline_core::hledger::args::plain_word(text, allowed)
        .map(str::to_string)
        .ok_or_else(|| {
            ToolError(format!(
                "{what} \"{}\" has characters hledger won't take here",
                text.trim()
            ))
        })
}

/// hledger query terms, checked by the rules both apps share
/// ([`ledgeline_core::hledger::args::query_terms`]): none may start with `-`
/// (so none can be a flag) or `@` (hledger reads `@FILE` as an argument file,
/// from anywhere on disk, and echoes its lines back in errors), none may hold
/// a control character. Blank terms are dropped.
pub(crate) fn query_terms(terms: &[String]) -> Result<Vec<String>, ToolError> {
    ledgeline_core::hledger::args::query_terms(terms).map_err(|refused| {
        ToolError(format!(
            "query term \"{}\" isn't allowed (it may not start with '-' or '@')",
            refused.term
        ))
    })
}

/// The arguments after `hledger`, minus `-f` and `-O`, from the model's
/// structured request. Every value is checked: a query term can't start
/// with `-` (so it can't be a flag), and every option is one we name.
pub(crate) fn hledger_argv(
    request: &HledgerArgs,
) -> Result<(&'static str, bool, Vec<String>), ToolError> {
    let offered = offered_commands();
    let (command, json) = HLEDGER_COMMANDS
        .iter()
        .copied()
        .find(|(name, _)| *name == request.command.trim() && offered.contains(name))
        .ok_or_else(|| refused_command(&request.command, &offered))?;
    let mut argv = vec![command.to_string()];
    argv.extend(query_terms(&request.query)?);
    if let Some(period) = &request.period {
        argv.push("-p".to_string());
        argv.push(plain_word(period, "period", |c| {
            c.is_alphanumeric() || " .-/".contains(c)
        })?);
    }
    if let Some(interval) = &request.interval {
        let flag = match interval.trim() {
            "daily" => "-D",
            "weekly" => "-W",
            "monthly" => "-M",
            "quarterly" => "-Q",
            "yearly" => "-Y",
            "none" | "" => "",
            other => {
                return Err(ToolError(format!(
                    "interval \"{other}\" is not daily/weekly/monthly/quarterly/yearly"
                )));
            }
        };
        if !flag.is_empty() {
            argv.push(flag.to_string());
        }
    }
    if let Some(depth) = request.depth {
        argv.push(format!("--depth={}", depth.clamp(1, 20)));
    }
    match request.valuation.as_deref().map(str::trim) {
        None | Some("" | "none") => {}
        Some("cost") => argv.push("-B".to_string()),
        Some("market") => argv.push("-V".to_string()),
        Some(other) => {
            return Err(ToolError(format!(
                "valuation \"{other}\" is not cost/market/none"
            )));
        }
    }
    if let Some(pivot) = &request.pivot {
        argv.push(format!(
            "--pivot={}",
            plain_word(pivot, "pivot", |c| c.is_alphanumeric() || "_-".contains(c))?
        ));
    }
    for (on, flag) in [
        (request.historical, "-H"),
        (request.sort_by_amount, "-S"),
        (request.average, "-A"),
        (request.tree, "--tree"),
    ] {
        if on == Some(true) {
            argv.push(flag.to_string());
        }
    }
    Ok((command, json, argv))
}

/// Run `hledger <argv> -f <main> [-O json]` on the books: its standard
/// output, or what it said on failure (paths redacted).
pub(crate) async fn run_hledger(
    ctx: &ToolContext,
    argv: Vec<String>,
    json: bool,
) -> Result<String, ToolError> {
    let state = ctx.state.clone();
    blocking(move || {
        let found = local_hledger(&state)?;
        hledger_stdout(&state, found, argv, json)
    })
    .await
}

/// The hledger to run and the main journal's path to hand it, or why
/// hledger can't run on these books here: books that include a file Ledgeline
/// didn't read are not hledger's to read either
/// ([`Journal::unsafe_for_hledger`](ledgeline_core::Journal::unsafe_for_hledger)). Blocking
/// (probes the binary).
fn local_hledger(state: &Host) -> Result<(Hledger, PathBuf), ToolError> {
    let location = books(state)?;
    if let Some(unread) = state.snapshot().raw.unsafe_for_hledger() {
        return Err(ToolError(state.redact(&format!(
            "hledger isn't run on these books: {}:{}: {}",
            unread.source_file.display(),
            unread.line,
            unread.message
        ))));
    }
    let main = location.local_path(location.main()).ok_or_else(|| {
        ToolError("hledger can't run on this device; use the other tools".to_string())
    })?;
    let hledger = state
        .resolve_hledger()
        .map_err(|_| ToolError("hledger isn't available here; use the other tools".to_string()))?;
    Ok((hledger, main))
}

/// [`run_hledger`]'s work, on an hledger already found. Blocking.
fn hledger_stdout(
    state: &Host,
    (hledger, main): (Hledger, PathBuf),
    argv: Vec<String>,
    json: bool,
) -> Result<String, ToolError> {
    let mut full = argv;
    full.push("-f".to_string());
    full.push(main.to_string_lossy().into_owned());
    if json {
        full.push("-O".to_string());
        full.push("json".to_string());
    }
    // Last thing before hledger reads them: the books held open may be older.
    let location = books(state)?;
    if !ledgeline_core::Journal::on_disk_is_safe_for_hledger(
        location.vault().as_ref(),
        location.main(),
    ) {
        return Err(ToolError(
            "hledger isn't run on these books: a file changed, and Ledgeline can't read all of \
             them any more"
                .to_string(),
        ));
    }
    let output = hledger
        .invoke(&full)
        .run()
        .map_err(|error| ToolError(error.to_string()))?;
    if !output.success() {
        return Err(ToolError(format!(
            "hledger said: {}",
            clip(&state.redact(output.stderr_lossy().trim()), 2_000).0
        )));
    }
    Ok(output.stdout_lossy().to_string())
}

/// What `argv` (from [`hledger_argv`]) means, as core's report engine reads
/// it: the same words hledger is given, so the two engines answer the same
/// request. Query terms never start with `-` ([`query_terms`]), so every
/// word that does is one of the flags `hledger_argv` writes.
///
/// # Errors
/// [`OptionsError`] from [`report_options::interpret`]; `Unsupported` for a
/// command or flag core's interpreter doesn't know.
pub(crate) fn report_options(argv: &[String], today: &str) -> Result<ReportOptions, OptionsError> {
    let (name, rest) = argv
        .split_first()
        .ok_or_else(|| OptionsError::Invalid("no command".to_string()))?;
    let command = Command::from_word(name)
        .ok_or_else(|| OptionsError::Unsupported(format!("the `{name}` command")))?;
    let unknown = |word: &str| OptionsError::Unsupported(format!("the {word} flag"));
    let mut words = rest.iter();
    let mut used = Vec::new();
    let mut query = Vec::new();
    while let Some(word) = words.next() {
        if let Some(long) = word.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            let flag = flags::by_long(name).ok_or_else(|| unknown(word))?;
            used.push(FlagUse { flag, value });
        } else if let Some(letter) = word.strip_prefix('-') {
            let mut letters = letter.chars();
            let (Some(letter), None) = (letters.next(), letters.next()) else {
                return Err(unknown(word));
            };
            let flag = flags::by_short(letter).ok_or_else(|| unknown(word))?;
            let value = match flag.arity {
                Arity::Required => Some(
                    words
                        .next()
                        .cloned()
                        .ok_or_else(|| OptionsError::Invalid(format!("{word} needs a value")))?,
                ),
                Arity::None | Arity::Optional => None,
            };
            used.push(FlagUse { flag, value });
        } else {
            query.push(word.as_str());
        }
    }
    report_options::interpret(command, &used, &query, today)
}

/// Core's answer to `argv` over the books as their files spell them: what
/// hledger reads from the main journal with `--no-conf` (no config file,
/// so no `--auto` or other option from one). Blocking.
fn native_answer(snapshot: &BooksSnapshot, argv: &[String]) -> Result<Answer, CommandError> {
    let options = report_options(argv, &today())?;
    commands::run(&[&snapshot.raw], &options)
}

/// hledger's JSON answer to `argv`. Blocking.
fn hledger_json(
    state: &Host,
    found: (Hledger, PathBuf),
    argv: Vec<String>,
) -> Result<Json, ToolError> {
    let stdout = hledger_stdout(state, found, argv, true)?;
    serde_json::from_str(&stdout)
        .map_err(|_| ToolError("hledger's answer could not be read".to_string()))
}

/// A JSON report's answer, from whichever engine gave it.
pub(crate) enum Computed {
    /// Core's report engine.
    Native(Answer),
    /// hledger's JSON.
    Hledger(Json),
}

impl Computed {
    /// The answer to `command` as columns and rows, laid out the same way
    /// from either engine.
    pub(crate) fn table(&self, command: &str) -> Result<(Vec<Column>, Vec<Vec<Cell>>), ToolError> {
        match self {
            Self::Native(answer) => datasets::from_answer(answer)
                .ok_or_else(|| ToolError(format!("the {command} answer had an unexpected shape"))),
            Self::Hledger(json) => datasets::from_hledger_json(command, json)
                .ok_or_else(|| ToolError("hledger's answer had an unexpected shape".to_string())),
        }
    }

    /// A `balance` answer's grand total.
    pub(crate) fn balance_total(&self) -> Option<datasets::Mixed> {
        match self {
            Self::Native(answer) => datasets::answer_total(answer),
            Self::Hledger(json) => datasets::balance_total(json),
        }
    }
}

/// A JSON report: core's answer where it computes the request exactly; else
/// hledger's, where hledger runs (it also answers a journal or option core
/// refuses, so the model reads hledger's own message); else the refusal,
/// saying what needs hledger. Where the host compares engines, core's
/// answer is checked against hledger's ([`compare_with_hledger`]). With the
/// hidden `engine = "hledger"` preference and an hledger to run, core is
/// skipped; with no hledger, the preference is ignored, as it is for
/// imports. Blocking.
pub(crate) fn json_report(
    state: &Host,
    command: &str,
    argv: Vec<String>,
) -> Result<Computed, ToolError> {
    books(state)?;
    if state.engine_preference() == EnginePreference::Hledger
        && let Ok(found) = local_hledger(state)
    {
        return hledger_json(state, found, argv).map(Computed::Hledger);
    }
    let refused = match native_answer(&state.snapshot(), &argv) {
        Ok(answer) => {
            let computed = Computed::Native(answer);
            if state.compare_engines() {
                compare_with_hledger(state, command, &argv, &computed);
            }
            return Ok(computed);
        }
        Err(refused) => refused,
    };
    match local_hledger(state) {
        Ok(found) => {
            let answered = hledger_json(state, found, argv.clone());
            if state.compare_engines()
                && answered.is_ok()
                && let CommandError::Invalid(message) = &refused
            {
                state.engine_difference(&format!(
                    "`hledger {}`: the native engine refused the books, hledger answered: {}",
                    argv.join(" "),
                    state.redact(message.trim())
                ));
            }
            answered.map(Computed::Hledger)
        }
        Err(_) => Err(match refused {
            CommandError::Unsupported(what) => ToolError(format!(
                "{} needs hledger, which isn't available here; use the other tools",
                state.redact(&what)
            )),
            CommandError::Invalid(message) => ToolError(format!(
                "hledger would refuse this: {}",
                clip(&state.redact(message.trim()), 2_000).0
            )),
        }),
    }
}

/// Ask hledger the request core answered as `native`, and report to the
/// host where the two tables differ, or that hledger refused. Nothing
/// happens where hledger can't run. Blocking.
fn compare_with_hledger(state: &Host, command: &str, argv: &[String], native: &Computed) {
    let Ok(found) = local_hledger(state) else {
        return;
    };
    let theirs = hledger_json(state, found, argv.to_vec())
        .and_then(|json| Computed::Hledger(json).table(command));
    let differences = match (native.table(command), theirs) {
        (Ok(ours), Ok(theirs)) => datasets::differences(&ours, &theirs),
        (Ok(_), Err(refused)) => vec![format!("hledger refused: {}", refused.0)],
        (Err(error), _) => vec![format!("the native answer: {}", error.0)],
    };
    if !differences.is_empty() {
        state.engine_difference(&format!(
            "`hledger {}`: the native engine and hledger differ:\n  {}",
            argv.join(" "),
            differences.join("\n  ")
        ));
    }
}

pub(crate) struct HledgerTool;

#[async_trait]
impl Tool for HledgerTool {
    fn name(&self) -> &'static str {
        "hledger"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        if HLEDGER_RUNS {
            "Run a read-only hledger command on the books. Use it only when transactions, \
             totals and ledgeline_report don't fit: cost or market valuation, running \
             balances, print, prices, stats and other reports. Tabular results are kept as a \
             dataset (exact amounts). Query terms are hledger queries such as expenses, \
             desc:coffee, amt:>100, tag:project, not:transfer."
        } else {
            "An hledger report on the books. This device can't run hledger, so only the \
             commands listed are offered, and a request that needs hledger is refused, saying \
             why. Use it only when \
             transactions, totals and ledgeline_report don't fit. Tabular results are kept as \
             a dataset (exact amounts). Query terms are hledger queries such as expenses, \
             desc:coffee, amt:>100, tag:project, not:transfer."
        }
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "enum": offered_commands()},
                "query": {"type": "array", "items": {"type": "string"}, "description": "hledger query terms"},
                "period": {"type": "string", "description": "e.g. 2026, 2026Q1, 2026-01..2026-04, \"last month\""},
                "interval": {"type": "string", "enum": ["none", "daily", "weekly", "monthly", "quarterly", "yearly"]},
                "depth": {"type": "integer", "minimum": 1},
                "valuation": {"type": "string", "enum": ["none", "cost", "market"]},
                "pivot": {"type": "string", "description": "a tag name, or payee"},
                "historical": {"type": "boolean", "description": "end balances instead of changes"},
                "sort_by_amount": {"type": "boolean"},
                "average": {"type": "boolean"},
                "tree": {"type": "boolean"}
            },
            "required": ["command"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let request: HledgerArgs = args(arguments)?;
        let (command, json, argv) = hledger_argv(&request)?;
        let origin = Origin::call(self.name(), &request);
        let shown = format!("hledger {}", argv.join(" "));
        if json {
            let state = ctx.state.clone();
            let (columns, rows) =
                blocking(move || json_report(&state, command, argv)?.table(command)).await?;
            return Ok(dataset_output(
                ctx,
                Table {
                    title: shown.clone(),
                    columns,
                    rows,
                    provenance: vec![shown.clone()],
                    command: Some(shown),
                    origin,
                },
            ));
        }
        let stdout = run_hledger(ctx, argv, false).await?;
        let text = ctx.state.redact(&stdout);
        let list_column = match command {
            "accounts" => Some("account"),
            "payees" => Some("payee"),
            "descriptions" => Some("description"),
            "tags" => Some("tag"),
            "commodities" => Some("commodity"),
            _ => None,
        };
        match list_column {
            Some(name) => {
                let (columns, rows) = datasets::from_lines(name, &text);
                Ok(dataset_output(
                    ctx,
                    Table {
                        title: shown.clone(),
                        columns,
                        rows,
                        provenance: vec![shown.clone()],
                        command: Some(shown),
                        origin,
                    },
                ))
            }
            None => Ok(ToolOutput {
                content: clip(&text, ctx.budget.max_bytes).0,
                summary: shown,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// In-process routes and the parsed journal (ledgeline_report is in `reports`)
// ---------------------------------------------------------------------------

/// `GET uri` on the host's own router ([`AssistantHost::internal_router`]),
/// as the SPA would.
///
/// # Errors
/// The route's refusal, or a failed request.
///
/// [`AssistantHost::internal_router`]: crate::AssistantHost::internal_router
pub async fn internal_get(state: &Host, uri: &str) -> Result<Json, ToolError> {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = Request::get(uri)
        .body(Body::empty())
        .map_err(|_| ToolError("bad request".to_string()))?;
    let response = state
        .internal_router()
        .oneshot(request)
        .await
        .map_err(|_| ToolError("the report failed".to_string()))?;
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|_| ToolError("the report failed".to_string()))?
        .to_bytes();
    let body: Json = serde_json::from_slice(&bytes).unwrap_or(Json::Null);
    if !status.is_success() {
        let message = body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(Json::as_str)
            .unwrap_or("the request was refused");
        return Err(ToolError(message.to_string()));
    }
    Ok(body)
}

pub(crate) fn query_escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub(crate) struct Accounts;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountsArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prefix: Option<String>,
}

#[async_trait]
impl Tool for Accounts {
    fn name(&self) -> &'static str {
        "accounts"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "The chart of accounts: every account with its type (asset, liability, equity, \
         revenue, expense, cash) as declared or inferred. Optionally under a prefix."
    }
    fn schema(&self) -> Json {
        json!({"type": "object", "properties": {"prefix": {"type": "string"}}})
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let request: AccountsArgs = args(arguments)?;
        let origin = Origin::call(self.name(), &request);
        let AccountsArgs { prefix } = request;
        let prefix = prefix.unwrap_or_default();
        let journal = ctx.state.snapshot().raw.clone();
        let rows: Vec<Vec<Cell>> = {
            use ledgeline_core::reports::account_types::{
                account_decls, declared_types, listed_account_type,
            };
            let declared = declared_types(&account_decls(&journal));
            let posted: std::collections::BTreeSet<&str> = journal
                .transactions
                .iter()
                .flat_map(|t| t.postings.iter())
                .map(|p| p.account.0.as_str())
                .collect();
            let names: std::collections::BTreeSet<&str> = journal
                .accounts
                .iter()
                .map(|decl| decl.name.0.as_str())
                .chain(posted.iter().copied())
                .filter(|name| name.starts_with(prefix.trim()))
                .collect();
            names
                .into_iter()
                .map(|name| {
                    let kind = listed_account_type(name, posted.contains(name), &declared)
                        .map(|ty| format!("{ty:?}").to_lowercase())
                        .unwrap_or_default();
                    vec![Cell::Text(name.to_string()), Cell::Text(kind)]
                })
                .collect()
        };
        Ok(dataset_output(
            ctx,
            Table {
                title: "accounts".to_string(),
                columns: vec![
                    Column {
                        name: "account".into(),
                        kind: Kind::Account,
                    },
                    Column {
                        name: "type".into(),
                        kind: Kind::Text,
                    },
                ],
                rows,
                provenance: vec!["Chart of accounts".to_string()],
                command: Some("hledger accounts --types".to_string()),
                origin,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Json) -> HledgerArgs {
        serde_json::from_value(value).expect("args")
    }

    #[test]
    fn hledger_argv_is_built_from_structure() {
        let (command, json, argv) = hledger_argv(&request(json!({
            "command": "balance",
            "query": ["expenses", "not:desc:transfer"],
            "period": "2026Q1",
            "interval": "monthly",
            "depth": 2,
            "valuation": "market",
            "pivot": "payee",
            "sort_by_amount": true
        })))
        .expect("allowed");
        assert_eq!((command, json), ("balance", true));
        assert_eq!(
            argv,
            vec![
                "balance",
                "expenses",
                "not:desc:transfer",
                "-p",
                "2026Q1",
                "-M",
                "--depth=2",
                "-V",
                "--pivot=payee",
                "-S"
            ]
        );
    }

    #[test]
    fn flags_and_writing_commands_are_refused() {
        for bad in [
            json!({"command": "add"}),
            json!({"command": "import"}),
            json!({"command": "close"}),
            json!({"command": "run"}),
            json!({"command": "balance", "query": ["-f", "/etc/passwd"]}),
            json!({"command": "balance", "query": ["--output-file=x"]}),
            // An hledger argument file: its lines would become arguments.
            json!({"command": "balance", "query": ["@/etc/hosts"]}),
            json!({"command": "balance", "query": ["  @args.txt"]}),
            json!({"command": "balance", "period": "2026; rm"}),
            json!({"command": "balance", "pivot": "payee --file=x"}),
            json!({"command": "balance", "interval": "hourly"}),
            json!({"command": "balance", "valuation": "--rules"}),
        ] {
            assert!(hledger_argv(&request(bad.clone())).is_err(), "{bad}");
        }
        assert!(
            serde_json::from_value::<HledgerArgs>(json!({"command": "balance", "file": "x"}))
                .is_err()
        );
    }

    #[test]
    fn readable_kinds() {
        for ok in [
            "2026.journal",
            "bank.rules",
            "x.CSV",
            "ledgeline.toml",
            "a.timedot",
        ] {
            assert!(readable(ok), "{ok}");
        }
        for no in ["notes.md", "key.pem", "ui-prefs.toml", ".env", "x.sh"] {
            assert!(!readable(no), "{no}");
        }
    }

    #[test]
    fn query_values_are_escaped() {
        assert_eq!(query_escape("a b&c=d"), "a%20b%26c%3Dd");
    }

    // -----------------------------------------------------------------------
    // Reports computed by core, and when hledger answers instead
    // -----------------------------------------------------------------------

    use crate::datasets::Mixed;
    use crate::testing::{books_host, comparing_books_host, session};
    use crate::tools::Budget;
    use ledgeline_core::Dec;
    use ledgeline_core::report_options::{Accumulation, CostMode, Layout, PivotField};
    use ledgeline_core::reports::periods::Interval;

    /// Invented books: types declared, a tag, two commodities, an
    /// `include`, and an `=` rule and a `~` rule that a report without
    /// `--auto` or `--forecast` must not apply.
    const BOOKS: &str = "\
account assets:bank          ; type: C
account assets:cash          ; type: C
account liabilities:card     ; type: L
account income:salary        ; type: R
account expenses:food        ; type: X

commodity $1,000.00

include more.journal

2026-01-03 Employer | January pay
    assets:bank            $3,000.00 = $3,000.00
    income:salary

2026-01-05 Grocer | weekly shop  ; project: home
    expenses:food:groceries     $82.40
    assets:bank

2026-01-17 Cafe | coffee
    expenses:food:dining        $4.50
    assets:cash

2026-02-02 Employer | February pay
    assets:bank            $3,000.00
    income:salary

2026-02-14 Bistro | dinner  ; project: date
    expenses:food:dining       $61.00
    liabilities:card

2026-02-20 Grocer | weekly shop
    expenses:food:groceries     $95.10  ; project: home
    assets:bank

2026-03-01 Card company | payment
    liabilities:card          $61.00
    assets:bank

2026-03-09 Berlin trip | hotel
    expenses:travel           EUR 250.00
    assets:bank               $-270.00

2026-03-20 ATM
    assets:cash                $40.00
    assets:bank
";

    const MORE: &str = "\
= expenses:food
    (budget:food)  *-1

~ monthly from 2026-05  rent
    expenses:rent  $1,200.00
    assets:bank

2026-04-02 Employer | April pay
    assets:bank            $3,000.00
    income:salary
";

    /// The books in a new folder: `main.journal` (`main`) and `more.journal`.
    fn folder(main: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), main).expect("writes");
        std::fs::write(dir.path().join("more.journal"), MORE).expect("writes");
        let path = dir.path().join("main.journal");
        (dir, path)
    }

    /// The tool's answer to `arguments`, in a session of its own (so every
    /// answer's dataset is `d1`), and the dataset it kept.
    async fn ask(
        state: &Host,
        arguments: Json,
    ) -> Result<(ToolOutput, Arc<datasets::Dataset>), ToolError> {
        let ctx = ToolContext {
            state: state.clone(),
            session: session(),
            budget: Budget::for_window(32_768),
        };
        let output = HledgerTool.call(&ctx, arguments).await?;
        let dataset = ctx.session.datasets.get("d1").expect("a dataset");
        Ok((output, dataset))
    }

    fn usd(mantissa: i128, places: u32) -> Cell {
        Cell::Amount(Mixed::single("$", Dec::new(mantissa, places)))
    }

    fn row<'d>(dataset: &'d datasets::Dataset, name: &str) -> &'d [Cell] {
        dataset
            .rows
            .iter()
            .find(|row| row.first() == Some(&Cell::Text(name.to_string())))
            .unwrap_or_else(|| panic!("no row {name}: {:?}", dataset.rows))
    }

    fn column_names(dataset: &datasets::Dataset) -> Vec<&str> {
        dataset.columns.iter().map(|c| c.name.as_str()).collect()
    }

    /// Every flag `hledger_argv` writes is one core's interpreter reads, with
    /// the meaning hledger gives it.
    #[test]
    fn the_argv_reads_as_core_report_options() {
        let options = |value: Json| {
            let (_, _, argv) = hledger_argv(&request(value)).expect("allowed");
            report_options(&argv, "2026-12-20").expect("core reads it")
        };
        let all = options(json!({
            "command": "balance",
            "query": ["expenses", "not:desc:transfer"],
            "period": "2026Q1",
            "interval": "monthly",
            "depth": 2,
            "valuation": "market",
            "pivot": "payee",
            "sort_by_amount": true,
            "historical": true,
            "average": true,
            "tree": true
        }));
        assert_eq!(
            (all.begin.as_deref(), all.end.as_deref()),
            (Some("2026-01-01"), Some("2026-04-01"))
        );
        assert_eq!(
            all.interval,
            Some(report_options::ReportInterval::one(Interval::Monthly))
        );
        assert_eq!(all.depth.flat, Some(2));
        assert!(all.valuation.is_some() && all.cost.is_none());
        assert_eq!(all.pivot, Some(vec![PivotField::Payee]));
        assert!(all.sort_amount && all.average);
        assert_eq!(all.accumulation, Accumulation::Historical);
        assert_eq!(all.layout, Layout::Tree);
        assert!(all.query.raw().contains("expenses"), "{}", all.query.raw());

        let cost =
            options(json!({"command": "balance", "valuation": "cost", "period": "last month"}));
        assert_eq!(cost.cost, Some(CostMode::Cost));
        assert!(cost.begin.is_some() && cost.end.is_some());
        let interval =
            |name: &str| options(json!({"command": "balance", "interval": name})).interval;
        let one = |unit| Some(report_options::ReportInterval::one(unit));
        assert_eq!(interval("daily"), one(Interval::Daily));
        assert_eq!(interval("weekly"), one(Interval::Weekly));
        assert_eq!(interval("quarterly"), one(Interval::Quarterly));
        assert_eq!(interval("yearly"), one(Interval::Yearly));
        assert_eq!(interval("none"), None);
    }

    /// Where hledger can't run, the command list is what core computes: the
    /// JSON reports `commands::supports`, so one appears as core learns it.
    #[test]
    fn without_hledger_only_reports_core_computes_are_offered() {
        let offered = offered_commands();
        let listed = HledgerTool.schema()["properties"]["command"]["enum"].clone();
        assert_eq!(listed, json!(offered));
        if HLEDGER_RUNS {
            assert_eq!(offered.len(), HLEDGER_COMMANDS.len());
            return;
        }
        assert!(offered.contains(&"balance"), "{offered:?}");
        for name in &offered {
            assert!(
                HLEDGER_COMMANDS.contains(&(*name, true)),
                "{name}: a JSON report"
            );
            assert!(computed_natively(name), "{name}");
        }
        let refused = hledger_argv(&request(json!({"command": "accounts"}))).unwrap_err();
        assert!(refused.0.contains("needs hledger"), "{refused}");
    }

    #[tokio::test]
    async fn without_hledger_balance_answers_natively() {
        let (_dir, main) = folder(BOOKS);
        let state = books_host(&main, None, EnginePreference::Native);

        let (output, dataset) = ask(&state, json!({"command": "balance"}))
            .await
            .expect("answered without hledger");
        assert_eq!(column_names(&dataset), ["account", "amount"]);
        assert_eq!(row(&dataset, "expenses:food:groceries")[1], usd(17_750, 2));
        assert_eq!(row(&dataset, "income:salary")[1], usd(-900_000, 2));
        assert!(
            !dataset
                .rows
                .iter()
                .any(|row| row[0] == Cell::Text("budget:food".into())),
            "no `=` rule without --auto"
        );
        assert!(output.summary.contains("hledger balance"), "{output:?}");
        assert_eq!(dataset.command.as_deref(), Some("hledger balance"));

        let (_, monthly) = ask(
            &state,
            json!({"command": "balance", "query": ["expenses"], "interval": "monthly"}),
        )
        .await
        .expect("answered without hledger");
        // The columns span the journal (April's pay is in `more.journal`),
        // as hledger's do, not just the matched postings.
        assert_eq!(
            column_names(&monthly),
            [
                "account", "2026-01", "2026-02", "2026-03", "2026-04", "total"
            ]
        );
        let dining = row(&monthly, "expenses:food:dining");
        assert_eq!(dining[1], usd(450, 2));
        assert_eq!(dining[2], usd(6_100, 2));
        assert_eq!(dining[5], usd(6_550, 2));
        assert_eq!(
            monthly.rows.last().expect("totals")[0],
            Cell::Text("total".into())
        );
    }

    #[tokio::test]
    async fn without_hledger_a_refused_request_says_what_needs_hledger() {
        let (_dir, main) = folder(BOOKS);
        let state = books_host(&main, None, EnginePreference::Native);
        let refused = ask(
            &state,
            json!({"command": "balance", "query": ["inacct:assets"]}),
        )
        .await
        .unwrap_err();
        assert!(
            refused.0.contains("inacct:") && refused.0.contains("needs hledger"),
            "{refused}"
        );
        // Columns on a custom day and costs are computed natively.
        assert!(
            ask(
                &state,
                json!({"command": "register", "period": "every tue"})
            )
            .await
            .is_ok()
        );
        assert!(
            ask(&state, json!({"command": "register", "valuation": "cost"}))
                .await
                .is_ok()
        );

        // A journal hledger refuses (a failed balance assertion) is refused
        // the same way, not answered.
        let (_dir, main) = folder(&BOOKS.replace("= $3,000.00", "= $1.00"));
        let broken = books_host(&main, None, EnginePreference::Native);
        let refused = ask(&broken, json!({"command": "balance"}))
            .await
            .unwrap_err();
        assert!(
            refused.0.starts_with("hledger would refuse this:"),
            "{refused}"
        );
    }

    /// With no hledger to run, the hidden preference reads natively, as it
    /// does for imports.
    #[tokio::test]
    async fn the_preference_without_hledger_reads_natively() {
        let (_dir, main) = folder(BOOKS);
        let state = books_host(&main, None, EnginePreference::Hledger);
        let (_, dataset) = ask(&state, json!({"command": "balance"}))
            .await
            .expect("answered natively");
        assert_eq!(row(&dataset, "assets:cash")[1], usd(3_550, 2));
    }

    /// A stand-in hledger that answers every report with one row,
    /// `from:hledger`, so a test can tell whose answer it got.
    #[cfg(all(unix, feature = "external-tools"))]
    fn stand_in(dir: &std::path::Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        const ANSWER: &str = r#"[[["from:hledger","from:hledger",0,[{"acommodity":"$","acost":null,"acostbasis":null,"aquantity":{"decimalMantissa":1,"decimalPlaces":0,"floatingPoint":1},"astyle":{"ascommodityside":"L","ascommodityspaced":false,"asdecimalmark":".","asdigitgroups":null,"asprecision":0,"asrounding":"HardRounding"}}]]],[{"acommodity":"$","acost":null,"acostbasis":null,"aquantity":{"decimalMantissa":1,"decimalPlaces":0,"floatingPoint":1},"astyle":{"ascommodityside":"L","ascommodityspaced":false,"asdecimalmark":".","asdigitgroups":null,"asprecision":0,"asrounding":"HardRounding"}}]]"#;
        let path = dir.join("hledger");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n*--version*) echo 'hledger 2.0.99, stand-in' ;;\n\
                 *) printf '%s\\n' '{ANSWER}' ;;\nesac\n"
            ),
        )
        .expect("writes the stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    #[cfg(all(unix, feature = "external-tools"))]
    fn from_hledger(dataset: &datasets::Dataset) -> bool {
        dataset
            .rows
            .iter()
            .any(|row| row[0] == Cell::Text("from:hledger".into()))
    }

    /// The preference skips core; without it, core answers what it computes
    /// and hledger the rest: a request core refuses, and a journal it
    /// refuses (so the model reads hledger's own message).
    #[cfg(all(unix, feature = "external-tools"))]
    #[tokio::test]
    async fn the_preference_skips_native_and_hledger_answers_what_core_refuses() {
        let (dir, main) = folder(BOOKS);
        let hledger = Some(stand_in(dir.path()));
        let native = books_host(&main, hledger.clone(), EnginePreference::Native);
        let preferred = books_host(&main, hledger.clone(), EnginePreference::Hledger);

        let (_, answer) = ask(&native, json!({"command": "balance"}))
            .await
            .expect("answers");
        assert!(!from_hledger(&answer), "core answered");
        let (_, answer) = ask(&preferred, json!({"command": "balance"}))
            .await
            .expect("answers");
        assert!(from_hledger(&answer), "the preference skips core");

        let (_, answer) = ask(
            &native,
            json!({"command": "balance", "query": ["inacct:assets"]}),
        )
        .await
        .expect("answers");
        assert!(
            from_hledger(&answer),
            "what core can't compute goes to hledger"
        );

        let (_dir, main) = folder(&BOOKS.replace("= $3,000.00", "= $1.00"));
        let broken = books_host(&main, hledger, EnginePreference::Native);
        let (_, answer) = ask(&broken, json!({"command": "balance"}))
            .await
            .expect("answers");
        assert!(
            from_hledger(&answer),
            "a journal core refuses goes to hledger"
        );
    }

    /// A host that compares engines asks hledger too when core answers,
    /// and is told where the two differ (here: always, as the stand-in
    /// answers `from:hledger`); the answer is still core's. A journal core
    /// refuses but hledger answers is a difference too.
    #[cfg(all(unix, feature = "external-tools"))]
    #[tokio::test]
    async fn a_comparing_host_is_told_where_hledger_differs() {
        let (dir, main) = folder(BOOKS);
        let (state, differences) = comparing_books_host(&main, Some(stand_in(dir.path())));
        let (_, answer) = ask(&state, json!({"command": "balance"}))
            .await
            .expect("answers");
        assert!(!from_hledger(&answer), "core answered");
        let told = differences.lock().expect("lock").clone();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].starts_with("`hledger balance`: the native engine and hledger differ:"),
            "{told:?}"
        );
        assert!(told[0].contains("from:hledger"), "{told:?}");

        let (dir, main) = folder(&BOOKS.replace("= $3,000.00", "= $1.00"));
        let (broken, differences) = comparing_books_host(&main, Some(stand_in(dir.path())));
        let (_, answer) = ask(&broken, json!({"command": "balance"}))
            .await
            .expect("answers");
        assert!(from_hledger(&answer), "hledger answered");
        let told = differences.lock().expect("lock").clone();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("the native engine refused the books, hledger answered"),
            "{told:?}"
        );
    }

    /// With no hledger to run, a comparing host answers natively and is told
    /// nothing; a request core refuses for needing hledger is no difference.
    #[tokio::test]
    async fn a_comparing_host_without_hledger_is_told_nothing() {
        let (_dir, main) = folder(BOOKS);
        let (state, differences) = comparing_books_host(&main, None);
        let (_, dataset) = ask(&state, json!({"command": "balance"}))
            .await
            .expect("answered natively");
        assert_eq!(row(&dataset, "assets:cash")[1], usd(3_550, 2));
        ask(
            &state,
            json!({"command": "balance", "query": ["inacct:assets"]}),
        )
        .await
        .expect_err("needs hledger");
        assert!(differences.lock().expect("lock").is_empty());
    }

    /// The requests the live comparison asks both engines.
    #[cfg(feature = "external-tools")]
    fn matrix() -> Vec<Json> {
        vec![
            json!({"command": "balance"}),
            json!({"command": "balance", "query": ["expenses"]}),
            json!({"command": "balance", "interval": "monthly"}),
            json!({"command": "balance", "interval": "quarterly", "period": "2026"}),
            json!({"command": "balance", "interval": "yearly"}),
            json!({"command": "balance", "interval": "weekly", "period": "2026-01"}),
            json!({"command": "balance", "interval": "daily", "period": "2026-01-01..2026-01-10"}),
            json!({"command": "balance", "query": ["expenses"], "interval": "monthly", "depth": 1}),
            json!({"command": "balance", "tree": true}),
            json!({"command": "balance", "tree": true, "depth": 2}),
            json!({"command": "balance", "query": ["assets"], "interval": "monthly", "historical": true}),
            json!({"command": "balance", "historical": true, "period": "2026-02..2026-04"}),
            json!({"command": "balance", "sort_by_amount": true}),
            json!({"command": "balance", "interval": "monthly", "average": true}),
            json!({"command": "balance", "average": true}),
            json!({"command": "balance", "pivot": "payee"}),
            json!({"command": "balance", "pivot": "project", "interval": "monthly"}),
            json!({"command": "balance", "query": ["desc:coffee"]}),
            json!({"command": "balance", "query": ["amt:>50"]}),
            json!({"command": "balance", "query": ["type:X"]}),
            json!({"command": "balance", "query": ["not:expenses:food"]}),
            json!({"command": "balance", "query": ["tag:project=home"]}),
            json!({"command": "balance", "period": "2026-01..2026-03"}),
            json!({"command": "register", "query": ["expenses:food"]}),
            json!({"command": "register", "query": ["assets"], "interval": "monthly"}),
            json!({"command": "register", "query": ["assets:bank"], "historical": true, "period": "2026-02..2026-04"}),
            json!({"command": "aregister", "query": ["assets:bank"]}),
            json!({"command": "aregister", "query": ["assets:bank"], "period": "2026-02..2026-04"}),
            json!({"command": "balancesheet"}),
            json!({"command": "balancesheet", "interval": "monthly", "tree": true}),
            json!({"command": "balancesheetequity"}),
            json!({"command": "incomestatement", "interval": "monthly"}),
            json!({"command": "incomestatement", "query": ["tag:project=home"]}),
            json!({"command": "cashflow", "period": "2026-01..2026-03"}),
        ]
    }

    /// With hledger (`$LEDGELINE_HLEDGER`), core and hledger give the same
    /// dataset and the same preview over [`matrix`], on [`BOOKS`] and on
    /// core's sample journal. Opt-in: skipped without it, like the other
    /// live checks.
    #[cfg(feature = "external-tools")]
    #[tokio::test]
    async fn native_and_hledger_give_the_same_datasets() {
        let Some(binary) = std::env::var_os("LEDGELINE_HLEDGER").filter(|value| !value.is_empty())
        else {
            eprintln!("skipped: $LEDGELINE_HLEDGER is not set");
            return;
        };
        let hledger = Some(PathBuf::from(binary));
        let sample = include_str!("../../../ledgeline-core/src/sample.journal");
        for (books, text) in [("books", BOOKS), ("sample", sample)] {
            let (_dir, main) = folder(text);
            let native = books_host(&main, hledger.clone(), EnginePreference::Native);
            let preferred = books_host(&main, hledger.clone(), EnginePreference::Hledger);
            for arguments in matrix() {
                let (_, _, argv) = hledger_argv(&request(arguments.clone())).expect("allowed");
                if let Err(refused) = native_answer(&native.snapshot(), &argv) {
                    panic!("{books}: core computes {arguments}: {refused}");
                }
                let (core_output, core) = ask(&native, arguments.clone())
                    .await
                    .unwrap_or_else(|e| panic!("{books} {arguments}: {e}"));
                let (hledger_output, theirs) = ask(&preferred, arguments.clone())
                    .await
                    .unwrap_or_else(|e| panic!("{books} {arguments}: {e}"));
                assert_eq!(core.columns, theirs.columns, "{books} {arguments}");
                assert_eq!(core.rows, theirs.rows, "{books} {arguments}");
                assert_eq!(core_output, hledger_output, "{books} {arguments}");
            }
            let (comparing, differences) = comparing_books_host(&main, hledger.clone());
            for arguments in matrix() {
                ask(&comparing, arguments.clone())
                    .await
                    .unwrap_or_else(|e| panic!("{books} {arguments}: {e}"));
            }
            let told = differences.lock().expect("lock").clone();
            assert!(told.is_empty(), "{books}: {told:#?}");
        }
    }
}
