//! The assistant's tools (plan 49 §5): small, fixed, typed, and each a Rust
//! function behind the server's own checks. There is no shell, no general
//! file system and no network tool, and nothing here writes: a change is
//! only ever a proposal (WP6).
//!
//! Every tool declares the [`Tier`] it needs. The list sent to the model is
//! filtered by the session's tier, and a call to anything outside it —
//! a tool the model invented, or one above its tier — is refused by
//! [`dispatch`], so a model can't talk its way up a tier.

use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value as Json;

use super::config::Tier;
use super::provider::ToolSpec;
use super::session::ChatSession;
use crate::AppState;

/// How much one tool result may send to the model, from the model's context
/// window (§5: "a 16k-context local model gets 50 rows, not 5,000").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Budget {
    pub(crate) max_bytes: usize,
    pub(crate) max_rows: usize,
}

impl Budget {
    /// A quarter of the window per result, in bytes (≈ 3.5 bytes a token).
    pub(crate) fn for_window(tokens: u32) -> Self {
        let tokens = usize::try_from(tokens).unwrap_or(usize::MAX);
        Self {
            max_bytes: (tokens.saturating_mul(7) / 8).clamp(4 * 1024, 64 * 1024),
            max_rows: (tokens / 300).clamp(20, 500),
        }
    }
}

/// What a tool gets to work with.
pub(crate) struct ToolContext {
    pub(crate) state: AppState,
    pub(crate) session: Arc<ChatSession>,
    pub(crate) budget: Budget,
}

/// A tool's answer: `content` goes to the model; `summary` is the one line
/// the chat shows ("214 rows from hledger register …").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolOutput {
    pub(crate) content: String,
    pub(crate) summary: String,
}

/// A tool refused or failed. The message goes back to the model so it can
/// correct itself, and is shown in the chat. Never a path or a secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct ToolError(pub(crate) String);

/// One tool.
#[async_trait]
pub(crate) trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn tier(&self) -> Tier;
    fn description(&self) -> &'static str;
    /// JSON Schema for the arguments.
    fn schema(&self) -> Json;
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError>;

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name().to_string(),
            description: self.description().to_string(),
            schema: self.schema(),
        }
    }
}

pub(crate) mod books;
pub(crate) mod data;
pub(crate) mod help;
pub(crate) mod invoice;
pub(crate) mod propose;
pub(crate) mod reports;
pub(crate) mod results;
pub(crate) mod shortcuts;

/// Every tool this build has. A build that can't run hledger (the iOS app,
/// no `external-tools`) doesn't offer the two tools that only spawn it: a
/// small model would spend rounds on a tool that always refuses.
pub(crate) fn catalog() -> Vec<Arc<dyn Tool>> {
    let all: Vec<Arc<dyn Tool>> = vec![
        Arc::new(help::SearchDocs),
        Arc::new(help::ReadDoc),
        Arc::new(help::HledgerUsage),
        Arc::new(invoice::CheckInvoice),
        Arc::new(data::Transactions),
        Arc::new(data::Totals),
        Arc::new(reports::LedgelineReport),
        Arc::new(books::Accounts),
        Arc::new(books::HledgerTool),
        Arc::new(results::Transform),
        Arc::new(results::ShowTable),
        Arc::new(results::ShowChart),
        Arc::new(books::ListFiles),
        Arc::new(books::ReadFile),
        Arc::new(books::Grep),
        Arc::new(propose::ShowTransaction),
        Arc::new(shortcuts::ProposeAddTransaction),
        Arc::new(shortcuts::ProposeRecategorize),
        Arc::new(shortcuts::ProposeRenameAccount),
        Arc::new(propose::ProposeChanges),
        Arc::new(propose::ReviseProposal),
    ];
    all.into_iter()
        .filter(|tool| cfg!(feature = "external-tools") || !SPAWNS_HLEDGER.contains(&tool.name()))
        .collect()
}

/// The tools that do nothing but run the `hledger` binary.
const SPAWNS_HLEDGER: &[&str] = &["hledger", "hledger_usage"];

/// The tools a session at `tier` may use.
pub(crate) fn for_tier(tools: &[Arc<dyn Tool>], tier: Tier) -> Vec<Arc<dyn Tool>> {
    tools
        .iter()
        .filter(|tool| tool.tier() <= tier)
        .cloned()
        .collect()
}

/// Parse a tool's arguments into `T`, with a message the model can act on.
/// Local models sometimes send the arguments as a JSON string; that is
/// accepted.
pub(crate) fn args<T: DeserializeOwned>(arguments: Json) -> Result<T, ToolError> {
    let arguments = match arguments {
        Json::String(text) => serde_json::from_str(&text)
            .map_err(|_| ToolError("the arguments were not a JSON object".to_string()))?,
        Json::Null => Json::Object(serde_json::Map::new()),
        other => other,
    };
    serde_json::from_value(arguments).map_err(|error| ToolError(format!("bad arguments: {error}")))
}

/// Run the call `name(arguments)` if `tools` (already filtered by tier) has
/// it.
pub(crate) async fn dispatch(
    tools: &[Arc<dyn Tool>],
    ctx: &ToolContext,
    name: &str,
    arguments: Json,
) -> Result<ToolOutput, ToolError> {
    let tool = tools
        .iter()
        .find(|tool| tool.name() == name && tool.tier() <= ctx.session.tier())
        .ok_or_else(|| ToolError(format!("no tool named \"{name}\" is available")))?;
    tool.call(ctx, arguments).await
}

/// Cut `text` to `max` bytes on a line boundary, saying so.
pub(crate) fn clip(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_string(), false);
    }
    let cut = text[..text.floor_char_boundary(max)]
        .rfind('\n')
        .unwrap_or_else(|| text.floor_char_boundary(max));
    (format!("{}\n[truncated]", &text[..cut]), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hledger_tools_are_offered_only_where_hledger_can_run() {
        let names: Vec<&str> = catalog().iter().map(|tool| tool.name()).collect();
        for name in SPAWNS_HLEDGER {
            assert_eq!(
                names.contains(name),
                cfg!(feature = "external-tools"),
                "{name}"
            );
        }
        assert!(names.contains(&"search_docs") && names.contains(&"totals"));
    }

    #[test]
    fn budgets_follow_the_window() {
        assert_eq!(
            Budget::for_window(8_192),
            Budget {
                max_bytes: 7_168,
                max_rows: 27
            }
        );
        assert_eq!(Budget::for_window(2_000).max_bytes, 4 * 1024, "a floor");
        assert_eq!(
            Budget::for_window(1_000_000),
            Budget {
                max_bytes: 64 * 1024,
                max_rows: 500
            }
        );
    }

    #[test]
    fn string_arguments_are_accepted() {
        #[derive(serde::Deserialize)]
        struct A {
            q: String,
        }
        let a: A = args(Json::String("{\"q\":\"x\"}".into())).expect("parsed");
        assert_eq!(a.q, "x");
        assert!(args::<A>(serde_json::json!({"nope": 1})).is_err());
    }

    #[test]
    fn clipping_cuts_on_a_line() {
        let (text, cut) = clip("one\ntwo\nthree", 9);
        assert_eq!(text, "one\ntwo\n[truncated]");
        assert!(cut);
        assert_eq!(clip("short", 10), ("short".to_string(), false));
        let (text, _) = clip("ééééé", 3);
        assert!(text.starts_with('é'));
    }
}
