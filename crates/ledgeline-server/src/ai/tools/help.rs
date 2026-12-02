//! The help tier's tools (plan 49 §5.1): search and read the manuals, and
//! `hledger CMD --help`. Nothing here reads the books.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use crate::ai::config::Tier;
use crate::ai::docs::{DocIndex, Source};

/// The docs index for `ctx`'s session, built on first use. Blocking work
/// (running `hledger help`, indexing) goes to the blocking pool.
async fn index(ctx: &ToolContext) -> Result<Arc<DocIndex>, ToolError> {
    let state = ctx.state.clone();
    tokio::task::spawn_blocking(move || state.ai().docs(state.app_dirs()))
        .await
        .map_err(|_| ToolError("the docs index could not be built".to_string()))
}

pub(crate) struct SearchDocs;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    manual: Option<String>,
}

#[async_trait]
impl Tool for SearchDocs {
    fn name(&self) -> &'static str {
        "search_docs"
    }
    fn tier(&self) -> Tier {
        Tier::Help
    }
    fn description(&self) -> &'static str {
        "Search the hledger manual and Ledgeline's documentation. Returns matching \
         sections with ids; read one with read_doc."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Keywords, e.g. \"pivot payee\" or \"budget targets\"."},
                "manual": {"type": "string", "enum": ["hledger", "ledgeline", "both"], "description": "Which manual; default both."}
            },
            "required": ["query"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let SearchArgs { query, manual } = args(arguments)?;
        let source = match manual.as_deref() {
            None | Some("both" | "") => None,
            Some("hledger") => Some(Source::Hledger),
            Some("ledgeline") => Some(Source::Ledgeline),
            Some(other) => return Err(ToolError(format!("unknown manual \"{other}\""))),
        };
        let index = index(ctx).await?;
        let hits = index.search(&query, source, 8);
        if hits.is_empty() {
            return Ok(ToolOutput {
                content: "No matching sections. Try other keywords.".to_string(),
                summary: format!("no docs matched \"{query}\""),
            });
        }
        let content = hits
            .iter()
            .map(|hit| {
                format!(
                    "- id: {}\n  title: {}\n  {}",
                    hit.id, hit.title, hit.snippet
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(ToolOutput {
            content: clip(&content, ctx.budget.max_bytes).0,
            summary: format!("{} docs sections for \"{query}\"", hits.len()),
        })
    }
}

pub(crate) struct ReadDoc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    id: String,
    #[serde(default)]
    page: Option<usize>,
}

#[async_trait]
impl Tool for ReadDoc {
    fn name(&self) -> &'static str {
        "read_doc"
    }
    fn tier(&self) -> Tier {
        Tier::Help
    }
    fn description(&self) -> &'static str {
        "Read one docs section by the id search_docs returned. Long sections come in pages."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "page": {"type": "integer", "minimum": 1, "description": "Default 1."}
            },
            "required": ["id"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ReadArgs { id, page } = args(arguments)?;
        let index = index(ctx).await?;
        let section = index
            .get(id.trim())
            .ok_or_else(|| ToolError(format!("no section \"{id}\"; use an id from search_docs")))?;
        let pages = paginate(
            &section.text,
            ctx.budget.max_bytes.saturating_sub(200).max(1_000),
        );
        let page = page.unwrap_or(1).max(1);
        let body = pages
            .get(page - 1)
            .ok_or_else(|| ToolError(format!("section \"{id}\" has {} pages", pages.len())))?;
        let more = if page < pages.len() {
            format!(
                "\n[page {page} of {}; read page {} for more]",
                pages.len(),
                page + 1
            )
        } else {
            String::new()
        };
        Ok(ToolOutput {
            content: format!("# {}\n\n{body}{more}", section.title),
            summary: format!("docs: {}", section.title),
        })
    }
}

/// Split `text` into pages of at most `max` bytes, on line boundaries.
fn paginate(text: &str, max: usize) -> Vec<String> {
    text.lines().fold(vec![String::new()], |mut pages, line| {
        let current = pages.last_mut().expect("never empty");
        if !current.is_empty() && current.len() + line.len() + 1 > max {
            pages.push(String::new());
        }
        let current = pages.last_mut().expect("never empty");
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(&clip(line, max).0);
        pages
    })
}

pub(crate) struct HledgerUsage;

/// hledger's built-in commands, the only words `hledger_usage` runs: those
/// of 1.52 that hledger 2 still has (2.0 removed `demo`, and `test` became the
/// `--test` flag; neither was ever useful to the assistant).
const COMMANDS: &[&str] = &[
    "accounts",
    "activity",
    "add",
    "aregister",
    "balance",
    "balancesheet",
    "balancesheetequity",
    "cashflow",
    "check",
    "close",
    "codes",
    "commodities",
    "descriptions",
    "diff",
    "files",
    "help",
    "import",
    "incomestatement",
    "notes",
    "payees",
    "prices",
    "print",
    "register",
    "rewrite",
    "roi",
    "stats",
    "tags",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageArgs {
    command: String,
}

#[async_trait]
impl Tool for HledgerUsage {
    fn name(&self) -> &'static str {
        "hledger_usage"
    }
    fn tier(&self) -> Tier {
        Tier::Help
    }
    fn description(&self) -> &'static str {
        "Show `hledger COMMAND --help`: a command's flags and short description."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {"command": {"type": "string", "enum": COMMANDS}},
            "required": ["command"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let UsageArgs { command } = args(arguments)?;
        let command = COMMANDS
            .iter()
            .copied()
            .find(|known| *known == command.trim())
            .ok_or_else(|| ToolError(format!("\"{command}\" is not an hledger command")))?;
        let dirs = ctx.state.app_dirs().clone();
        let output = tokio::task::spawn_blocking(move || {
            let hledger = crate::import_api::resolve_hledger(&dirs).map_err(|_| {
                ToolError("hledger isn't available here; use search_docs instead".to_string())
            })?;
            hledger
                .invoke([command, "--help"])
                .run()
                .map_err(|error| ToolError(error.to_string()))
        })
        .await
        .map_err(|_| ToolError("hledger could not be run".to_string()))??;
        Ok(ToolOutput {
            content: clip(&output.stdout_lossy(), ctx.budget.max_bytes).0,
            summary: format!("hledger {command} --help"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_split_on_lines() {
        let pages = paginate("aaaa\nbbbb\ncccc", 9);
        assert_eq!(pages, vec!["aaaa\nbbbb".to_string(), "cccc".to_string()]);
        assert_eq!(paginate("", 10), vec![String::new()]);
    }
}
