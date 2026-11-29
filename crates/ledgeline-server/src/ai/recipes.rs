//! Saved reports (plan 49 §6.3, A5): a result view kept as its *recipe* —
//! the read tool call that made its source table, the transforms applied
//! since and the view — never its numbers, so it runs again against today's
//! books without the model.
//!
//! # Where
//!
//! One TOML file, `ai-recipes.toml`, in the app's config folder beside
//! `ui-prefs.toml` (never the books folder). In browser mode (the e2e
//! harness) nothing is written: the file's text is kept in memory for the
//! life of the process, as the `[ai]` profiles are. Each recipe names the
//! books it was made on; every recipe is listed, and one made on other books
//! can still be run here.
//!
//! ```toml
//! [[report]]
//! id = "r20261127T101500-ab12cd34"
//! name = "Food by month"
//! ledger = "/Users/me/books/main.journal"
//! created = "2026-11-27T10:15:00-05:00"
//! title = "Food by month"
//! tool = "hledger"
//! arguments = { command = "balance", query = ["expenses:food"], period = "thisyear", interval = "monthly" }
//! transforms = [[{ op = "sort", column = "total", descending = true }]]
//! view = { kind = "bar", x = "account", y = ["total"] }
//! ```
//!
//! # Trust
//!
//! The file can be edited by hand, so it is read as untrusted input. A
//! recipe runs only through the tools the model's own calls go through,
//! with the same argument checks, and only these: one of
//! [`SOURCE_TOOLS`] (read tier, each makes a dataset), then `transform`,
//! then `show_table` or `show_chart`. Anything else — another tool, an
//! unknown key, a step that doesn't parse — is refused before anything runs.
//! Nothing is sent to a model: running a recipe has no model at all.
//!
//! # Dates
//!
//! Arguments are kept as the tool parsed them, so a relative period
//! (`thisyear`, `last month`) stays relative and a rerun covers today's
//! "this year". A fixed date stays fixed.
//!
//! # Missing accounts
//!
//! Before running, the accounts a recipe asks for (`transactions`' and
//! `totals`' account words, resolved as those tools resolve them; account
//! query terms; the `accounts` prefix; filters on an `account` column) are
//! matched against the open books; if any matches nothing, the run stops and
//! says which, instead of showing an empty table.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::config::{self, Profile, Tier};
use super::datasets::{Dataset, Origin};
use super::provider::{Capabilities, ChatProvider, ChatRequest, EventStream, ProviderError};
use super::session::{ChatSession, SessionId};
use super::tools::{self, Budget, ToolContext, results};
use super::transform::Step;
use crate::AppState;
use crate::error::AppError;

/// The file, in the config folder.
pub(crate) const FILE: &str = "ai-recipes.toml";
/// The TOML array of tables recipes are kept in.
const TABLE: &str = "report";
/// The most recipes kept.
pub(crate) const MAX_RECIPES: usize = 200;

/// Tools a recipe may start from: read tier, and each makes a dataset.
pub(crate) const SOURCE_TOOLS: &[&str] = &["transactions", "totals", "hledger", "accounts"];
/// Every tool a run may call.
const REPLAY_TOOLS: &[&str] = &[
    "transactions",
    "totals",
    "hledger",
    "accounts",
    "transform",
    "show_table",
    "show_chart",
];

/// How a recipe shows its result: `table`, or a chart kind with columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct View {
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) x: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) y: Vec<String>,
}

impl View {
    fn is_table(&self) -> bool {
        self.kind == "table"
    }

    /// The spec a `view` event carries.
    fn spec(&self) -> Json {
        if self.is_table() {
            json!({"kind": "table"})
        } else {
            json!({"kind": self.kind, "x": self.x, "y": self.y})
        }
    }
}

/// One saved report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The books it was made on (the main journal's key).
    pub(crate) ledger: String,
    /// RFC 3339.
    pub(crate) created: String,
    /// The view's title.
    pub(crate) title: String,
    pub(crate) tool: String,
    pub(crate) arguments: Json,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) transforms: Vec<Vec<Json>>,
    pub(crate) view: View,
}

/// Ids are `r<YYYYMMDDTHHMMSS>-<8 hex>`: sortable, never a path.
fn valid_id(id: &str) -> bool {
    id.len() == 25
        && id.starts_with('r')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn new_id() -> String {
    let mut bytes = [0u8; 4];
    let _ = getrandom::fill(&mut bytes);
    format!(
        "r{}-{}",
        chrono::Local::now().format("%Y%m%dT%H%M%S"),
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

/// A name or title: one line, trimmed, at most 120 characters; `None` when
/// nothing is left.
pub(crate) fn clean_name(text: &str) -> Option<String> {
    let name: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}

impl Recipe {
    /// Why this recipe can't be run, if it can't: the checks made before
    /// anything runs. The tools check their own arguments again when called.
    pub(crate) fn problem(&self) -> Option<String> {
        if !valid_id(&self.id) {
            return Some("its id is not one Ledgeline makes".to_string());
        }
        if clean_name(&self.name).is_none() {
            return Some("it has no name".to_string());
        }
        if !SOURCE_TOOLS.contains(&self.tool.as_str()) {
            return Some(format!(
                "\"{}\" isn't a tool a saved report may use (only {})",
                self.tool,
                SOURCE_TOOLS.join(", ")
            ));
        }
        if !self.arguments.is_object() {
            return Some("its arguments are not a table".to_string());
        }
        if let Err(error) = self.check_arguments() {
            return Some(error);
        }
        if self.transforms.len() > 20 {
            return Some("it has more than 20 transforms".to_string());
        }
        for (n, steps) in self.transforms.iter().enumerate() {
            if steps.is_empty() || steps.len() > 12 {
                return Some(format!("transform {} needs 1 to 12 steps", n + 1));
            }
            if let Err(error) = serde_json::from_value::<Vec<Step>>(Json::Array(steps.clone())) {
                return Some(format!("transform {}: {error}", n + 1));
            }
        }
        let charted = results::CHART_KINDS.contains(&self.view.kind.as_str());
        if !self.view.is_table() && !charted {
            return Some(format!(
                "\"{}\" isn't a table or chart kind",
                self.view.kind
            ));
        }
        if charted && (self.view.x.is_none() || self.view.y.is_empty()) {
            return Some("its chart needs x and y columns".to_string());
        }
        None
    }

    /// The source tool's own argument checks, made up front (the tool makes
    /// them again when it runs), so a bad argument is refused before the
    /// books are looked at.
    fn check_arguments(&self) -> Result<(), String> {
        let arguments = self.arguments.clone();
        match self.tool.as_str() {
            "hledger" => tools::args::<tools::books::HledgerArgs>(arguments)
                .and_then(|request| tools::books::hledger_argv(&request).map(|_| ())),
            "transactions" => tools::args::<tools::data::TransactionsArgs>(arguments)
                .and_then(|request| request.check(tools::data::today()).map(|_| ())),
            "totals" => tools::args::<tools::data::TotalsArgs>(arguments)
                .and_then(|request| request.check(tools::data::today()).map(|_| ())),
            "accounts" => tools::args::<tools::books::AccountsArgs>(arguments).map(|_| ()),
            _ => Ok(()),
        }
        .map_err(|error| error.0)
    }

    /// How it is made, one step per line, for the list.
    pub(crate) fn steps(&self) -> Vec<String> {
        let source = match self.tool.as_str() {
            "hledger" => serde_json::from_value(self.arguments.clone())
                .ok()
                .and_then(|request| tools::books::hledger_argv(&request).ok())
                .map(|(_, _, argv)| format!("hledger {}", argv.join(" "))),
            "transactions" => tools::args::<tools::data::TransactionsArgs>(self.arguments.clone())
                .ok()
                .map(|request| format!("Transactions: {}", request.describe())),
            "totals" => tools::args::<tools::data::TotalsArgs>(self.arguments.clone())
                .ok()
                .map(|request| format!("Totals: {}", request.describe())),
            "accounts" => Some("Chart of accounts".to_string()),
            _ => None,
        }
        .unwrap_or_else(|| self.tool.clone());
        std::iter::once(source)
            .chain(self.transforms.iter().flat_map(|steps| {
                serde_json::from_value::<Vec<Step>>(Json::Array(steps.clone()))
                    .map(|steps| steps.iter().map(Step::describe).collect::<Vec<_>>())
                    .unwrap_or_default()
            }))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// The file: TOML, read and rewritten through toml_edit so a hand edit's
// comments and order survive. JSON in memory, converted at the edge.
// ---------------------------------------------------------------------------

/// A JSON value as TOML; `None` for `null` (TOML has none).
fn toml_value(json: &Json) -> Option<toml_edit::Value> {
    Some(match json {
        Json::Null => return None,
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64()?.into(),
        },
        Json::String(s) => s.as_str().into(),
        Json::Array(items) => {
            toml_edit::Value::Array(items.iter().filter_map(toml_value).collect())
        }
        Json::Object(map) => toml_edit::Value::InlineTable(
            map.iter()
                .filter_map(|(k, v)| Some((k.as_str(), toml_value(v)?)))
                .collect(),
        ),
    })
}

fn json_of_value(value: &toml_edit::Value) -> Json {
    use toml_edit::Value;
    match value {
        Value::String(s) => Json::String(s.value().clone()),
        Value::Integer(i) => json!(*i.value()),
        Value::Float(f) => json!(*f.value()),
        Value::Boolean(b) => Json::Bool(*b.value()),
        Value::Datetime(d) => Json::String(d.value().to_string()),
        Value::Array(items) => Json::Array(items.iter().map(json_of_value).collect()),
        Value::InlineTable(table) => Json::Object(
            table
                .iter()
                .map(|(k, v)| (k.to_string(), json_of_value(v)))
                .collect(),
        ),
    }
}

fn json_of_item(item: &toml_edit::Item) -> Json {
    use toml_edit::Item;
    match item {
        Item::None => Json::Null,
        Item::Value(value) => json_of_value(value),
        Item::Table(table) => json_of_table(table),
        Item::ArrayOfTables(tables) => Json::Array(tables.iter().map(json_of_table).collect()),
    }
}

fn json_of_table(table: &toml_edit::Table) -> Json {
    Json::Object(
        table
            .iter()
            .map(|(k, v)| (k.to_string(), json_of_item(v)))
            .collect(),
    )
}

fn parse(text: &str) -> Result<toml_edit::DocumentMut, AppError> {
    text.parse().map_err(|_| {
        AppError::Conflict(format!(
            "{FILE} isn't valid TOML, so saved reports can't be read; fix or remove it"
        ))
    })
}

/// One entry of the file: a recipe, or why it couldn't be read.
pub(crate) enum Entry {
    Recipe(Box<Recipe>),
    Unreadable { id: Option<String>, problem: String },
}

/// Every entry in the file's text, in file order.
pub(crate) fn entries(text: &str) -> Result<Vec<Entry>, AppError> {
    let document = parse(text)?;
    let Some(item) = document.get(TABLE) else {
        return Ok(Vec::new());
    };
    let tables = item.as_array_of_tables().ok_or_else(|| {
        AppError::Conflict(format!(
            "{FILE}: `{TABLE}` must be an array of tables ([[{TABLE}]])"
        ))
    })?;
    Ok(tables
        .iter()
        .map(|table| {
            let json = json_of_table(table);
            let id = json.get("id").and_then(Json::as_str).map(str::to_string);
            match serde_json::from_value::<Recipe>(json) {
                Ok(recipe) => Entry::Recipe(Box::new(recipe)),
                Err(error) => Entry::Unreadable {
                    id,
                    problem: format!("it can't be read: {error}"),
                },
            }
        })
        .collect())
}

/// The file's text with `recipe` appended.
fn appended(text: &str, recipe: &Recipe) -> Result<String, AppError> {
    let mut document = parse(text)?;
    if document.as_table().is_empty() && text.trim().is_empty() {
        document.decor_mut().set_prefix(
            "# Saved assistant reports (Ledgeline, plan 49 §6.3): what to run, never the numbers.\n\
             # Each runs read-only tools again on today's books. Edit names freely.\n\n",
        );
    }
    let tables = document
        .entry(TABLE)
        .or_insert(toml_edit::Item::ArrayOfTables(
            toml_edit::ArrayOfTables::new(),
        ))
        .as_array_of_tables_mut()
        .ok_or_else(|| {
            AppError::Conflict(format!(
                "{FILE}: `{TABLE}` must be an array of tables ([[{TABLE}]])"
            ))
        })?;
    if tables.len() >= MAX_RECIPES {
        return Err(AppError::Conflict(format!(
            "at most {MAX_RECIPES} reports can be saved; delete one first"
        )));
    }
    let json = serde_json::to_value(recipe)
        .map_err(|_| AppError::Internal("the report could not be saved".to_string()))?;
    let mut table = toml_edit::Table::new();
    if let Json::Object(map) = json {
        for (key, value) in &map {
            if let Some(value) = toml_value(value) {
                table.insert(key, toml_edit::Item::Value(value));
            }
        }
    }
    tables.push(table);
    Ok(document.to_string())
}

/// The file's text with recipe `id` changed by `change` (`None`: removed).
/// `NotFound` when there is no such recipe.
fn edited(
    text: &str,
    id: &str,
    change: impl FnOnce(&mut toml_edit::Table) -> bool,
) -> Result<String, AppError> {
    let mut document = parse(text)?;
    let gone = || AppError::NotFound("no such saved report".to_string());
    let tables = document
        .get_mut(TABLE)
        .and_then(toml_edit::Item::as_array_of_tables_mut)
        .ok_or_else(gone)?;
    let at = tables
        .iter()
        .position(|table| table.get("id").and_then(toml_edit::Item::as_str) == Some(id))
        .ok_or_else(gone)?;
    let keep = tables.get_mut(at).is_some_and(change);
    if !keep {
        tables.remove(at);
    }
    Ok(document.to_string())
}

fn path(state: &AppState) -> Result<PathBuf, AppError> {
    state.app_dirs().config_file(FILE).ok_or_else(|| {
        AppError::Unavailable("there is no config folder to keep saved reports in".to_string())
    })
}

/// The file's text, empty when there is none. Blocking.
pub(crate) fn read_text(state: &AppState) -> Result<String, AppError> {
    if state.ui_prefs().is_browser() {
        return Ok(state.ai().recipes_memory().clone());
    }
    match std::fs::read_to_string(path(state)?) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(_) => Err(AppError::Internal(format!("{FILE} could not be read"))),
    }
}

/// Rewrite the file with `edit`, under the assistant's lock. Owner-only:
/// account names and queries say something about the books. Blocking.
fn edit_text(
    state: &AppState,
    edit: impl FnOnce(&str) -> Result<String, AppError>,
) -> Result<(), AppError> {
    if state.ui_prefs().is_browser() {
        let mut memory = state.ai().recipes_memory();
        *memory = edit(&memory)?;
        return Ok(());
    }
    let _guard = state.ai().recipes_lock();
    let path = path(state)?;
    let text = read_text(state)?;
    let next = edit(&text)?;
    let failed = || AppError::Internal("the saved reports could not be written".to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|_| failed())?;
    }
    ledgeline_core::edit::atomic_write(&path, next.as_bytes()).map_err(|_| failed())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// What the routes do
// ---------------------------------------------------------------------------

/// The profile the open books use: recipes are there only when the
/// assistant is (A1). No key is read; no model is reached. Blocking.
pub(crate) fn require_assistant(state: &AppState) -> Result<Profile, AppError> {
    let config = super::load_config(state)?;
    let ledger = super::load_ledger(state);
    config::active(&config, &ledger).cloned().ok_or_else(|| {
        AppError::Conflict(if ledger.disabled {
            "the assistant is turned off for these books".to_string()
        } else {
            "no assistant profile is set up".to_string()
        })
    })
}

/// A saved report on the wire.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRecipe {
    id: Option<String>,
    name: String,
    title: String,
    ledger: String,
    /// Made on the books that are open.
    this_ledger: bool,
    created: String,
    view: Option<View>,
    /// How it is made, one step per line.
    steps: Vec<String>,
    /// Why it can't be run (a hand edit it refuses), if it can't.
    problem: Option<String>,
}

fn wire(recipe: &Recipe, ledger: Option<&str>) -> WireRecipe {
    WireRecipe {
        id: Some(recipe.id.clone()),
        name: recipe.name.clone(),
        title: recipe.title.clone(),
        ledger: recipe.ledger.clone(),
        this_ledger: ledger == Some(recipe.ledger.as_str()),
        created: recipe.created.clone(),
        view: Some(recipe.view.clone()),
        steps: recipe.steps(),
        problem: recipe.problem(),
    }
}

/// Every saved report: the open books' first, then others, newest first
/// within each. Blocking.
pub(crate) fn list(state: &AppState) -> Result<Vec<WireRecipe>, AppError> {
    let ledger = super::changeset::ledger_key(state).ok();
    let mut listed: Vec<WireRecipe> = entries(&read_text(state)?)?
        .iter()
        .map(|entry| match entry {
            Entry::Recipe(recipe) => wire(recipe, ledger.as_deref()),
            Entry::Unreadable { id, problem } => WireRecipe {
                id: id.clone().filter(|id| valid_id(id)),
                name: "(unreadable)".to_string(),
                title: String::new(),
                ledger: String::new(),
                this_ledger: false,
                created: String::new(),
                view: None,
                steps: Vec::new(),
                problem: Some(problem.clone()),
            },
        })
        .collect();
    listed.sort_by(|a, b| {
        b.this_ledger
            .cmp(&a.this_ledger)
            .then_with(|| b.created.cmp(&a.created))
    });
    Ok(listed)
}

/// Recipe `id`, or why it can't be run. Blocking.
pub(crate) fn find(state: &AppState, id: &str) -> Result<Recipe, AppError> {
    entries(&read_text(state)?)?
        .into_iter()
        .find_map(|entry| match entry {
            Entry::Recipe(recipe) if recipe.id == id => Some(Ok(*recipe)),
            Entry::Unreadable {
                id: Some(found),
                problem,
            } if found == id => Some(Err(AppError::BadRequest(format!(
                "this saved report can't be run: {problem}"
            )))),
            _ => None,
        })
        .unwrap_or_else(|| Err(AppError::NotFound("no such saved report".to_string())))
}

/// Keep `dataset` shown as `view` under `name`. Blocking.
pub(crate) fn save(
    state: &AppState,
    dataset: &Dataset,
    name: &str,
    title: Option<&str>,
    view: View,
) -> Result<WireRecipe, AppError> {
    let origin: &Origin = dataset.origin.as_ref().ok_or_else(|| {
        AppError::Conflict("this result can't be saved as a report: it can't be remade".to_string())
    })?;
    let name = clean_name(name)
        .ok_or_else(|| AppError::BadRequest("give the report a name".to_string()))?;
    let title = title.and_then(clean_name).unwrap_or_else(|| name.clone());
    if !view.is_table() {
        let x = view.x.clone().unwrap_or_default();
        results::check_chart(dataset, &view.kind, &x, &view.y)
            .map_err(|error| AppError::BadRequest(error.0))?;
    }
    let recipe = Recipe {
        id: new_id(),
        name,
        ledger: super::changeset::ledger_key(state)?,
        created: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        title,
        tool: origin.tool.clone(),
        arguments: origin.arguments.clone(),
        transforms: origin.transforms.clone(),
        view,
    };
    if let Some(problem) = recipe.problem() {
        return Err(AppError::BadRequest(format!(
            "this result can't be saved as a report: {problem}"
        )));
    }
    edit_text(state, |text| appended(text, &recipe))?;
    Ok(wire(&recipe, Some(recipe.ledger.as_str())))
}

/// Rename recipe `id`. Blocking.
pub(crate) fn rename(state: &AppState, id: &str, name: &str) -> Result<(), AppError> {
    let name = clean_name(name)
        .ok_or_else(|| AppError::BadRequest("give the report a name".to_string()))?;
    edit_text(state, |text| {
        edited(text, id, |table| {
            table.insert("name", toml_edit::value(name.as_str()));
            true
        })
    })
}

/// Delete recipe `id`. Blocking.
pub(crate) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    edit_text(state, |text| edited(text, id, |_| false))
}

// ---------------------------------------------------------------------------
// Missing accounts
// ---------------------------------------------------------------------------

/// hledger query prefixes that are not about accounts.
const OTHER_PREFIXES: &[&str] = &[
    "desc", "payee", "note", "tag", "amt", "date", "date2", "status", "real", "depth", "cur",
    "code", "expr", "any", "all", "type", "inacct", "not",
];

/// One account a recipe asks for, and how to match it.
enum Wanted {
    /// An hledger account regex (case-insensitive).
    Pattern(String),
    Exact(String),
    Prefix(String),
    Contains(String),
}

impl Wanted {
    fn label(&self) -> &str {
        match self {
            Self::Pattern(s) | Self::Exact(s) | Self::Prefix(s) | Self::Contains(s) => s,
        }
    }

    fn found(&self, names: &BTreeSet<String>) -> bool {
        match self {
            Self::Pattern(pattern) => match regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build()
            {
                Ok(regex) => names.iter().any(|name| regex.is_match(name)),
                Err(_) => {
                    let lower = pattern.to_lowercase();
                    names
                        .iter()
                        .any(|name| name.to_lowercase().contains(&lower))
                }
            },
            Self::Exact(name) => names.contains(name),
            Self::Prefix(prefix) => names.iter().any(|name| name.starts_with(prefix.as_str())),
            Self::Contains(part) => names.iter().any(|name| name.contains(part.as_str())),
        }
    }
}

/// An hledger query term as an account it asks for, if it is one: `acct:X`,
/// or a bare term (no other prefix, not negated).
fn account_term(term: &str) -> Option<Wanted> {
    let term = term.trim().trim_matches(|c| c == '\'' || c == '"');
    if term.is_empty() {
        return None;
    }
    if let Some(pattern) = term.strip_prefix("acct:") {
        return (!pattern.is_empty()).then(|| Wanted::Pattern(pattern.to_string()));
    }
    let prefix = term.split(':').next().unwrap_or("");
    (!OTHER_PREFIXES.contains(&prefix)).then(|| Wanted::Pattern(term.to_string()))
}

fn wanted(recipe: &Recipe) -> Vec<Wanted> {
    let text = |key: &str| recipe.arguments.get(key).and_then(Json::as_str);
    let mut wanted: Vec<Wanted> = match recipe.tool.as_str() {
        "hledger" => recipe
            .arguments
            .get("query")
            .and_then(Json::as_array)
            .map(|terms| {
                terms
                    .iter()
                    .filter_map(Json::as_str)
                    .filter_map(account_term)
                    .collect()
            })
            .unwrap_or_default(),
        "accounts" => text("prefix")
            .map(str::trim)
            .filter(|prefix| !prefix.is_empty())
            .map(|prefix| Wanted::Prefix(prefix.to_string()))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    };
    for step in recipe.transforms.iter().flatten() {
        let field = |key: &str| step.get(key).and_then(Json::as_str);
        if field("op") != Some("filter") || field("column") != Some("account") {
            continue;
        }
        let Some(value) = field("value").map(str::to_string) else {
            continue;
        };
        match field("test") {
            Some("eq") => wanted.push(Wanted::Exact(value)),
            Some("starts_with") => wanted.push(Wanted::Prefix(value)),
            Some("contains") => wanted.push(Wanted::Contains(value)),
            _ => {}
        }
    }
    wanted
}

/// The account words a `transactions` or `totals` recipe names.
fn account_words(recipe: &Recipe) -> Vec<String> {
    let key = match recipe.tool.as_str() {
        "transactions" => "account",
        "totals" => "accounts",
        _ => return Vec::new(),
    };
    match recipe.arguments.get(key) {
        Some(Json::String(word)) => vec![word.clone()],
        Some(Json::Array(words)) => words
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The accounts `recipe` asks for that `journal` has nothing matching, as
/// written in the recipe. Every account in the books counts with each of
/// its parents (a report at a depth shows `expenses` for `expenses:food`).
pub(crate) fn missing_accounts(
    recipe: &Recipe,
    journal: &ledgeline_core::model::Journal,
) -> Vec<String> {
    let names = tools::data::account_names(journal);
    let mut missing = tools::data::unmatched(journal, &account_words(recipe));
    missing.extend(
        wanted(recipe)
            .iter()
            .filter(|want| !want.found(&names))
            .map(|want| want.label().to_string()),
    );
    missing.dedup();
    missing
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

/// The "model" of a report run: there is none, and it says so if asked.
struct NoModel;

#[async_trait]
impl ChatProvider for NoModel {
    async fn chat_stream(&self, _request: ChatRequest) -> Result<EventStream, ProviderError> {
        Err(ProviderError::Other(
            "a saved report runs without a model".to_string(),
        ))
    }
}

/// What a run made: the session holding its datasets (fetched like a
/// chat's), every dataset in order, and the view.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ran {
    pub(crate) session: SessionId,
    pub(crate) datasets: Vec<String>,
    pub(crate) view: RanView,
}

#[derive(Debug, Serialize)]
pub(crate) struct RanView {
    pub(crate) dataset: String,
    pub(crate) title: String,
    pub(crate) spec: Json,
}

fn ran_failed(error: tools::ToolError) -> AppError {
    AppError::Conflict(format!("the report couldn't be run: {error}"))
}

/// Run `recipe` against the open books, without a model. Its tables live in
/// a report session (kept apart from chats, so runs never push a
/// conversation out), read by the same dataset route.
pub(crate) async fn run(state: &AppState, recipe: &Recipe) -> Result<Ran, AppError> {
    if let Some(problem) = recipe.problem() {
        return Err(AppError::BadRequest(format!(
            "this saved report can't be run: {problem}"
        )));
    }
    let reader = state.clone();
    let checked = recipe.clone();
    let axum::Json(profile) = crate::reports_api::compute(move || {
        let profile = require_assistant(&reader)?;
        let missing = missing_accounts(&checked, &reader.snapshot().raw);
        if !missing.is_empty() {
            return Err(AppError::Conflict(format!(
                "These books have no account matching {}, so this report would be empty. It was made on {}.",
                missing
                    .iter()
                    .map(|name| format!("\"{name}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
                if super::changeset::ledger_key(&reader).ok().as_deref()
                    == Some(checked.ledger.as_str())
                {
                    "these books"
                } else {
                    "other books"
                }
            )));
        }
        Ok(profile)
    })
    .await?;

    // Read tier, no tool rounds and no model: nothing here can leave the
    // machine, whatever the profile's own tier.
    let mut profile = profile;
    profile.access = Tier::Read;
    profile.max_tool_rounds = 0;
    let session = Arc::new(ChatSession::new(
        profile,
        Capabilities::default(),
        Arc::new(NoModel),
    ));
    let catalog: Vec<_> = tools::for_tier(&tools::catalog(), Tier::Read)
        .into_iter()
        .filter(|tool| REPLAY_TOOLS.contains(&tool.name()))
        .collect();
    let ctx = ToolContext {
        state: state.clone(),
        session: session.clone(),
        budget: Budget::for_window(32_768),
    };
    let latest = || session.datasets.all().last().map(|d| d.id.0.clone());

    tools::dispatch(&catalog, &ctx, &recipe.tool, recipe.arguments.clone())
        .await
        .map_err(ran_failed)?;
    let mut current = latest().ok_or_else(|| {
        AppError::Conflict("the report couldn't be run: its source made no table".to_string())
    })?;
    let mut made = vec![current.clone()];
    for steps in &recipe.transforms {
        tools::dispatch(
            &catalog,
            &ctx,
            "transform",
            json!({"dataset": current, "steps": steps}),
        )
        .await
        .map_err(ran_failed)?;
        current = latest().unwrap_or_default();
        made.push(current.clone());
    }
    let (tool, arguments) = if recipe.view.is_table() {
        (
            "show_table",
            json!({"dataset": current, "title": recipe.title}),
        )
    } else {
        (
            "show_chart",
            json!({"dataset": current, "title": recipe.title, "kind": recipe.view.kind,
                   "x": recipe.view.x, "y": recipe.view.y}),
        )
    };
    tools::dispatch(&catalog, &ctx, tool, arguments)
        .await
        .map_err(ran_failed)?;
    state.ai().reports().insert(session.clone());
    Ok(Ran {
        session: session.id.clone(),
        datasets: made,
        view: RanView {
            dataset: current,
            title: recipe.title.clone(),
            spec: recipe.view.spec(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(tool: &str, arguments: Json, transforms: Vec<Vec<Json>>, view: View) -> Recipe {
        Recipe {
            id: "r20261127T101500-ab12cd34".into(),
            name: "Food".into(),
            ledger: "/books/main.journal".into(),
            created: "2026-11-27T10:15:00-05:00".into(),
            title: "Food".into(),
            tool: tool.into(),
            arguments,
            transforms,
            view,
        }
    }

    fn table() -> View {
        View {
            kind: "table".into(),
            x: None,
            y: Vec::new(),
        }
    }

    #[test]
    fn a_recipe_round_trips_through_toml_with_relative_dates_as_written() {
        let saved = recipe(
            "hledger",
            json!({"command": "balance", "query": ["expenses"], "period": "thisyear", "depth": 2, "tree": true}),
            vec![vec![
                json!({"op": "top_n", "column": "amount", "n": 5, "other": true}),
                json!({"op": "group_by", "by": ["account"], "aggregates": [{"func": "count"}]}),
            ]],
            View {
                kind: "bar".into(),
                x: Some("account".into()),
                y: vec!["count".into()],
            },
        );
        let text = appended("", &saved).expect("appended");
        assert!(text.starts_with("# Saved assistant reports"), "{text}");
        assert!(text.contains("[[report]]"), "{text}");
        assert!(text.contains("period = \"thisyear\""), "{text}");
        let text = appended(&text, &recipe("accounts", json!({}), vec![], table())).expect("two");
        let read: Vec<Recipe> = entries(&text)
            .expect("parsed")
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Recipe(recipe) => Some(*recipe),
                Entry::Unreadable { .. } => None,
            })
            .collect();
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], saved);
        assert_eq!(read[0].problem(), None);
        assert_eq!(
            read[0].steps(),
            vec![
                "hledger balance expenses -p thisyear --depth=2 --tree".to_string(),
                "top 5 by amount + other".to_string(),
                "group by account → count(*)".to_string(),
            ]
        );
    }

    #[test]
    fn rename_and_delete_keep_hand_written_comments() {
        let text = format!(
            "# mine\n{}",
            appended("", &recipe("accounts", json!({}), vec![], table())).expect("saved")
        );
        let renamed = edited(&text, "r20261127T101500-ab12cd34", |table| {
            table.insert("name", toml_edit::value("Renamed"));
            true
        })
        .expect("renamed");
        assert!(renamed.starts_with("# mine\n"), "{renamed}");
        assert!(renamed.contains("name = \"Renamed\""), "{renamed}");
        let removed = edited(&renamed, "r20261127T101500-ab12cd34", |_| false).expect("removed");
        assert!(!removed.contains("[[report]]"), "{removed}");
        assert!(matches!(
            edited(&removed, "r20261127T101500-ab12cd34", |_| true),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn hand_edits_outside_the_allowlist_are_refused() {
        let bad_tool = recipe(
            "read_file",
            json!({"path": "main.journal"}),
            vec![],
            table(),
        );
        assert!(bad_tool.problem().expect("refused").contains("read_file"));
        let propose = recipe("propose_changes", json!({}), vec![], table());
        assert!(propose.problem().is_some());
        let bad_step = recipe(
            "accounts",
            json!({}),
            vec![vec![json!({"op": "shell", "cmd": "rm"})]],
            table(),
        );
        assert!(bad_step.problem().expect("refused").contains("transform 1"));
        let bad_view = recipe(
            "accounts",
            json!({}),
            vec![],
            View {
                kind: "html".into(),
                x: None,
                y: vec![],
            },
        );
        assert!(bad_view.problem().is_some());
        let mut bad_id = recipe("accounts", json!({}), vec![], table());
        bad_id.id = "../../etc".into();
        assert!(bad_id.problem().is_some());
        let old_search = recipe("find_entries", json!({"query": "x"}), vec![], table());
        assert!(old_search.problem().is_some(), "find_entries is gone");
        for bad in [
            json!({"account": "food", "period": "whenever"}),
            json!({"account": "food", "query": "acct:food"}),
        ] {
            let transactions = recipe("transactions", bad.clone(), vec![], table());
            assert!(transactions.problem().is_some(), "{bad}");
        }
        let totals = recipe(
            "totals",
            json!({"accounts": ["groceries"], "period": "thisyear", "interval": "monthly"}),
            vec![],
            table(),
        );
        assert_eq!(totals.problem(), None);
        assert_eq!(
            totals.steps(),
            vec!["Totals: groceries, thisyear, monthly".to_string()]
        );
        let bad_totals = recipe("totals", json!({"interval": "hourly"}), vec![], table());
        assert!(bad_totals.problem().expect("refused").contains("hourly"));

        let unknown_key = "[[report]]\nid = \"r20261127T101500-ab12cd34\"\nname = \"x\"\nledger = \"l\"\ncreated = \"c\"\ntitle = \"t\"\ntool = \"accounts\"\narguments = {}\nview = { kind = \"table\" }\nexec = \"sh\"\n";
        assert!(matches!(
            entries(unknown_key).expect("parsed").as_slice(),
            [Entry::Unreadable { problem, .. }] if problem.contains("exec")
        ));
    }

    #[test]
    fn missing_accounts_are_named() {
        let journal = ledgeline_core::parse_journal(
            "2026-01-05 Grocer\n    expenses:food  $10\n    assets:bank\n",
            "test",
        )
        .expect("parsed");
        let asks = recipe(
            "hledger",
            json!({"command": "balance", "query": ["expenses:food", "acct:travel", "desc:grocer", "not:assets", "Expenses"]}),
            vec![vec![
                json!({"op": "filter", "column": "account", "test": "eq", "value": "expenses"}),
                json!({"op": "filter", "column": "account", "test": "starts_with", "value": "income"}),
            ]],
            table(),
        );
        assert_eq!(
            missing_accounts(&asks, &journal),
            vec!["travel".to_string(), "income".to_string()]
        );
        let search = recipe(
            "transactions",
            json!({"account": "dining", "description": "coffee"}),
            vec![],
            table(),
        );
        assert_eq!(missing_accounts(&search, &journal), vec!["dining"]);
        let totals = recipe(
            "totals",
            json!({"accounts": ["food", "expenses", "income"], "period": "thisyear"}),
            vec![],
            table(),
        );
        assert_eq!(
            missing_accounts(&totals, &journal),
            vec!["income"],
            "a type no account has is missing too"
        );
        let prefix = recipe("accounts", json!({"prefix": "assets"}), vec![], table());
        assert!(missing_accounts(&prefix, &journal).is_empty());
    }
}
