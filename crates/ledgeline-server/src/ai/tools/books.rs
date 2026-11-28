//! The read tier's tools (plan 49 §5.2): look at the books, change nothing.
//!
//! - Files are found by the same walk rules and projections discovery use
//!   (below the main journal's folder, no dot-directories, no symlinks,
//!   budgeted) and read through the vault. A path the walk didn't return is
//!   refused, so `../` and absolute paths never resolve.
//! - `grep` is the `regex` crate (linear time, size-limited), not a shell.
//! - `hledger` runs an allowlisted, read-only command through the
//!   `hledger.rs` choke point: argv built by us from a structured object,
//!   never a string, `--no-conf`, a timeout, and no flag the model can name.
//! - Everything else calls the server's own routes in-process, so every
//!   check the SPA gets applies here too (`ledgeline_report`'s curated
//!   catalog of read-only routes is in [`super::reports`]).
//!
//! Every tool's text goes through the path redactor before it reaches the
//! model, and tabular results become datasets (exact amounts).

use std::sync::Arc;

use async_trait::async_trait;
use ledgeline_core::Dec;
use ledgeline_core::vault::VaultPath;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use crate::AppState;
use crate::ai::config::Tier;
use crate::ai::datasets::{self, Cell, Column, Kind, Mixed, Origin, Styles, Table};
use crate::location::JournalLocation;
use crate::redact::Redactor;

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

fn books(state: &AppState) -> Result<Arc<JournalLocation>, ToolError> {
    state
        .snapshot()
        .storage()
        .ok_or_else(|| ToolError("no books are open".to_string()))
}

/// The readable files below the books folder: `(relative id, size)`.
fn files(location: &JournalLocation) -> (Vec<(String, u64)>, bool) {
    ledgeline_core::dirscan::list_books_files(
        location.vault().as_ref(),
        location.root_dir(),
        readable,
        MAX_DEPTH,
        MAX_FILES,
    )
}

/// `id` if the walk admits it, as a vault path.
fn admitted(location: &JournalLocation, id: &str) -> Result<VaultPath, ToolError> {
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

fn read_text(location: &JournalLocation, path: &VaultPath) -> Result<String, ToolError> {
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
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ToolError> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ToolError("the tool failed".to_string()))?
}

/// Keep `table` as a dataset and answer with its preview.
fn dataset_output(ctx: &ToolContext, table: Table) -> ToolOutput {
    let styles = Styles::of(&ctx.state.snapshot().raw);
    let summary = format!(
        "{} rows from {}",
        table.rows.len(),
        table.command.clone().unwrap_or_else(|| table.title.clone())
    );
    let dataset = ctx.session.datasets.add(table);
    ctx.session.log(crate::ai::session::EventBody::Dataset {
        id: dataset.id.0.clone(),
        title: dataset.title.clone(),
        rows: dataset.rows.len(),
    });
    ToolOutput {
        content: datasets::preview(&dataset, &styles, ctx.budget.max_rows, ctx.budget.max_bytes),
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
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "List the files in the books folder (journals, rules, CSVs, ledgeline.toml) with sizes, \
         and which journal files the books include."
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
                .source_files
                .iter()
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
        Tier::Read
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
        let content = Redactor::for_journal(&ctx.state).apply(&content);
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
        Tier::Read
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
        let content = Redactor::for_journal(&ctx.state).apply(&content);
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

/// Serialized (absent options skipped) as the canonical arguments a saved
/// report keeps: `period` stays as written, so `thisyear` stays relative.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HledgerArgs {
    command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    query: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    valuation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pivot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    historical: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort_by_amount: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    average: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree: Option<bool>,
}

fn plain_word(text: &str, what: &str, allowed: impl Fn(char) -> bool) -> Result<String, ToolError> {
    let text = text.trim();
    if text.is_empty() || text.len() > 200 || !text.chars().all(allowed) {
        return Err(ToolError(format!(
            "{what} \"{text}\" has characters hledger won't take here"
        )));
    }
    Ok(text.to_string())
}

/// hledger query terms, checked: none may start with `-` (so none can be a
/// flag), none may hold a control character. Blank terms are dropped.
pub(crate) fn query_terms(terms: &[String]) -> Result<Vec<String>, ToolError> {
    terms
        .iter()
        .map(|term| term.trim())
        .filter(|term| !term.is_empty())
        .map(|term| {
            if term.starts_with('-') || term.len() > 300 || term.chars().any(char::is_control) {
                Err(ToolError(format!(
                    "query term \"{term}\" isn't allowed (it may not start with '-')"
                )))
            } else {
                Ok(term.to_string())
            }
        })
        .collect()
}

/// The arguments after `hledger`, minus `-f` and `-O`, from the model's
/// structured request. Every value is checked: a query term can't start
/// with `-` (so it can't be a flag), and every option is one we name.
pub(crate) fn hledger_argv(
    request: &HledgerArgs,
) -> Result<(&'static str, bool, Vec<String>), ToolError> {
    let (command, json) = HLEDGER_COMMANDS
        .iter()
        .copied()
        .find(|(name, _)| *name == request.command.trim())
        .ok_or_else(|| {
            ToolError(format!(
                "\"{}\" isn't one of the read-only commands: {}",
                request.command,
                HLEDGER_COMMANDS
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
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
        "Run a read-only hledger report on the books. Tabular results are kept as a dataset \
         (exact amounts) you can transform and show. Query terms are hledger queries such as \
         expenses, desc:coffee, amt:>100, tag:project, not:transfer."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "enum": HLEDGER_COMMANDS.iter().map(|(name, _)| *name).collect::<Vec<_>>()},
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
        let state = ctx.state.clone();
        let output = blocking(move || {
            let location = books(&state)?;
            let main = location
                .local_path(location.main(), "running hledger")
                .map_err(|_| {
                    ToolError("hledger can't run on this device; use the other tools".to_string())
                })?;
            let hledger = crate::import_api::resolve_hledger(state.app_dirs()).map_err(|_| {
                ToolError("hledger isn't available here; use the other tools".to_string())
            })?;
            let mut full = argv.clone();
            full.push("-f".to_string());
            full.push(main.to_string_lossy().into_owned());
            if json {
                full.push("-O".to_string());
                full.push("json".to_string());
            }
            hledger
                .invoke(&full)
                .run()
                .map_err(|error| ToolError(error.to_string()))
        })
        .await?;
        let redactor = Redactor::for_journal(&ctx.state);
        if !output.success() {
            return Err(ToolError(format!(
                "hledger said: {}",
                clip(&redactor.apply(output.stderr_lossy().trim()), 2_000).0
            )));
        }
        let stdout = output.stdout_lossy();
        if json {
            let parsed: Json = serde_json::from_str(&stdout)
                .map_err(|_| ToolError("hledger's answer could not be read".to_string()))?;
            let (columns, rows) = datasets::from_hledger_json(command, &parsed)
                .ok_or_else(|| ToolError("hledger's answer had an unexpected shape".to_string()))?;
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
        let text = redactor.apply(&stdout);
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
// In-process routes: find_entries, accounts (ledgeline_report is in `reports`)
// ---------------------------------------------------------------------------

/// `GET uri` on the server's own router, as the SPA would.
pub(crate) async fn internal_get(state: &AppState, uri: &str) -> Result<Json, ToolError> {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = Request::get(uri)
        .body(Body::empty())
        .map_err(|_| ToolError("bad request".to_string()))?;
    let response = crate::router_with_state(state.clone())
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

/// A wire `{m, p}` decimal.
fn wire_dec(json: &Json) -> Option<Dec> {
    let mantissa: i128 = json.get("m")?.as_str()?.parse().ok()?;
    let places = u32::try_from(json.get("p")?.as_u64()?).ok()?;
    Some(Dec::new(mantissa, places))
}

fn wire_amounts(json: &Json) -> Option<Mixed> {
    json.as_array()?
        .iter()
        .try_fold(Mixed::default(), |sum, amount| {
            let commodity = amount.get("commodity")?.as_str()?;
            sum.add(&Mixed::single(commodity, wire_dec(amount.get("qty")?)?))
        })
}

pub(crate) struct FindEntries;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindArgs {
    #[serde(default)]
    pub(crate) query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<usize>,
}

#[async_trait]
impl Tool for FindEntries {
    fn name(&self) -> &'static str {
        "find_entries"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Find transactions with Ledgeline's journal search (the same query as the Journal \
         tab: words match descriptions and accounts; acct:, desc:, amt:, tag: work). One row \
         per posting, with the transaction's index for proposals. Kept as a dataset."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "from": {"type": "string", "description": "YYYY-MM-DD, inclusive"},
                "to": {"type": "string", "description": "YYYY-MM-DD, exclusive"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 1000}
            }
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let request: FindArgs = args(arguments)?;
        let origin = Origin::call(self.name(), &request);
        let FindArgs {
            query,
            from,
            to,
            limit,
        } = request;
        let limit = limit.unwrap_or(200).clamp(1, 1000);
        let mut uri = format!("/api/journal/rows?limit={limit}&q={}", query_escape(&query));
        for (key, value) in [("from", &from), ("to", &to)] {
            if let Some(value) = value {
                uri.push_str(&format!("&{key}={}", query_escape(value)));
            }
        }
        let body = internal_get(&ctx.state, &uri).await?;
        let total = body.get("total").and_then(Json::as_u64).unwrap_or(0);
        let rows: Vec<Vec<Cell>> = body
            .get("rows")
            .and_then(Json::as_array)
            .map(|rows| {
                rows.iter()
                    .flat_map(|row| {
                        let index = row.get("index").and_then(Json::as_i64).unwrap_or(0);
                        let date = row
                            .get("date")
                            .and_then(Json::as_str)
                            .unwrap_or("")
                            .to_string();
                        let description = row
                            .get("description")
                            .and_then(Json::as_str)
                            .unwrap_or("")
                            .to_string();
                        row.get("postings")
                            .and_then(Json::as_array)
                            .cloned()
                            .unwrap_or_default()
                            .into_iter()
                            .map(move |posting| {
                                vec![
                                    Cell::Int(index),
                                    Cell::Date(date.clone()),
                                    Cell::Text(description.clone()),
                                    Cell::Text(
                                        posting
                                            .get("account")
                                            .and_then(Json::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                    ),
                                    posting
                                        .get("amounts")
                                        .and_then(wire_amounts)
                                        .map_or(Cell::Empty, Cell::Amount),
                                ]
                            })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let title = if query.is_empty() {
            "journal entries".to_string()
        } else {
            format!("entries matching \"{query}\"")
        };
        let mut output = dataset_output(
            ctx,
            Table {
                title: title.clone(),
                columns: vec![
                    Column {
                        name: "tindex".into(),
                        kind: Kind::Int,
                    },
                    Column {
                        name: "date".into(),
                        kind: Kind::Date,
                    },
                    Column {
                        name: "description".into(),
                        kind: Kind::Text,
                    },
                    Column {
                        name: "account".into(),
                        kind: Kind::Account,
                    },
                    Column {
                        name: "amount".into(),
                        kind: Kind::Amount,
                    },
                ],
                rows,
                provenance: vec![format!("Journal search: {title}")],
                command: None,
                origin,
            },
        );
        if total > limit as u64 {
            output.content.push_str(&format!(
                "\n({total} transactions matched; the first {limit} were kept.)\n"
            ));
        }
        Ok(output)
    }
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
                account_decls, declared_types, resolve_account_type,
            };
            let declared = declared_types(&account_decls(&journal));
            let names: std::collections::BTreeSet<&str> = journal
                .accounts
                .iter()
                .map(|decl| decl.name.0.as_str())
                .chain(
                    journal
                        .transactions
                        .iter()
                        .flat_map(|t| t.postings.iter())
                        .map(|p| p.account.0.as_str()),
                )
                .filter(|name| name.starts_with(prefix.trim()))
                .collect();
            names
                .into_iter()
                .map(|name| {
                    let kind = resolve_account_type(name, &declared)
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
    fn wire_amounts_are_exact() {
        let amounts = json!([{"commodity": "$", "qty": {"m": "-12345", "p": 2}}, {"commodity": "$", "qty": {"m": "45", "p": 2}}]);
        assert_eq!(
            wire_amounts(&amounts),
            Some(Mixed::single("$", Dec::new(-12_300, 2)))
        );
    }

    #[test]
    fn query_values_are_escaped() {
        assert_eq!(query_escape("a b&c=d"), "a%20b%26c%3Dd");
    }
}
