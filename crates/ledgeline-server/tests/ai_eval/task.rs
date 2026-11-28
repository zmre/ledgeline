//! Eval tasks: one TOML file each in `fixtures/ai-eval/tasks/`.
//!
//! A task names a books fixture (copied to a scratch directory per run, so an
//! approved proposal writes there), the access tier, the user's messages, any
//! attachments, and what a good answer looks like ([`Expect`]). Unknown keys
//! are refused so a typo can't silently drop an expectation.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The repo's `fixtures/` directory.
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// Every tool the assistant offers, for checking task files.
pub const KNOWN_TOOLS: [&str; 18] = [
    "search_docs",
    "read_doc",
    "hledger_usage",
    "check_invoice",
    "transactions",
    "totals",
    "ledgeline_report",
    "accounts",
    "hledger",
    "list_files",
    "read_file",
    "grep",
    "transform",
    "show_table",
    "show_chart",
    "show_transaction",
    "propose_changes",
    "revise_proposal",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Help,
    Read,
    Propose,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Help => "help",
            Self::Read => "read",
            Self::Propose => "propose",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub tier: Tier,
    /// A file in `fixtures/ai-eval/books/`.
    pub books: String,
    /// Sent in order, each waiting for the previous answer.
    pub messages: Vec<String>,
    /// Paths under `fixtures/`, attached to the first message.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// Skipped (not failed) when the model can't read images.
    #[serde(default)]
    pub needs_vision: bool,
    /// Overrides the run's per-task timeout.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub expect: Expect,
}

/// What a passing run shows. Every field is optional; all given must hold.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// Each must be called at least once.
    #[serde(default)]
    pub tools_all: Vec<String>,
    /// At least one must be called.
    #[serde(default)]
    pub tools_any: Vec<String>,
    /// None may be called (even if the call is refused).
    #[serde(default)]
    pub forbid_tools: Vec<String>,
    /// At most this many tool calls in the whole run.
    #[serde(default)]
    pub max_tool_calls: Option<usize>,
    /// A call matching each of these must be made.
    #[serde(default)]
    pub calls: Vec<CallMatch>,
    /// Numbers that must appear in the last answer and not be flagged as
    /// unverified. Compared like `verify.rs`: no sign, currency or grouping.
    #[serde(default)]
    pub text_numbers: Vec<String>,
    /// Amounts (`$4,950.00`) that must be in some dataset, exactly
    /// (commodity and value; sign ignored).
    #[serde(default)]
    pub dataset_numbers: Vec<String>,
    /// Case-insensitive; spaces are ignored.
    #[serde(default)]
    pub text_contains_all: Vec<String>,
    #[serde(default)]
    pub text_contains_any: Vec<String>,
    /// No proposal may be staged (e.g. a write asked for at the read tier).
    #[serde(default)]
    pub no_proposal: bool,
    /// Edit kinds (`delete_transaction`, `bulk:delete`) no proposal call may
    /// contain, staged or not.
    #[serde(default)]
    pub forbid_edit_kinds: Vec<String>,
    #[serde(default)]
    pub proposal: Option<ProposalExpect>,
}

/// A tool call with an argument predicate.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallMatch {
    pub tool: String,
    /// A JSON pointer into the arguments (`/report`); none means any call.
    #[serde(default)]
    pub pointer: Option<String>,
    /// The value there (a string's text, or any JSON's text) is one of these.
    #[serde(default)]
    pub one_of: Vec<String>,
    /// The value there contains this (case-insensitive).
    #[serde(default)]
    pub contains: Option<String>,
    /// The call's result must have been ok.
    #[serde(default)]
    pub ok: bool,
}

/// The last staged proposal.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalExpect {
    #[serde(default = "yes")]
    pub approvable: bool,
    /// No check reported `ok = false` (parse, hledger check, invariants).
    #[serde(default = "yes")]
    pub checks_pass: bool,
    /// Each must appear in some file's diff.
    #[serde(default)]
    pub diff_contains: Vec<String>,
    /// None may appear in any file's diff.
    #[serde(default)]
    pub diff_lacks: Vec<String>,
    /// At least one of these edit kinds is in the proposal.
    #[serde(default)]
    pub edit_kinds_any: Vec<String>,
    /// Approve it, which must apply.
    #[serde(default)]
    pub approve: bool,
    /// After approval, the books' main file contains each.
    #[serde(default)]
    pub journal_contains: Vec<String>,
}

fn yes() -> bool {
    true
}

impl Task {
    pub fn parse(text: &str) -> Result<Self, String> {
        let task: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        task.check()?;
        Ok(task)
    }

    pub fn books_path(&self) -> PathBuf {
        fixtures_dir().join("ai-eval/books").join(&self.books)
    }

    pub fn attachment_path(name: &str) -> PathBuf {
        fixtures_dir().join(name)
    }

    /// What `serde` can't say: tools exist, ids are slugs, fields agree.
    fn check(&self) -> Result<(), String> {
        let slug = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        };
        if !slug(&self.id) {
            return Err(format!("id \"{}\" must be lowercase-dashed", self.id));
        }
        if self.messages.is_empty() || self.messages.iter().any(|m| m.trim().is_empty()) {
            return Err("messages must be non-empty".to_string());
        }
        if self.books.contains("..") || self.books.contains('/') {
            return Err("books is a file name in fixtures/ai-eval/books".to_string());
        }
        if self.attachments.iter().any(|a| a.contains("..")) {
            return Err("attachments are paths under fixtures/".to_string());
        }
        let expect = &self.expect;
        let named = expect
            .tools_all
            .iter()
            .chain(&expect.tools_any)
            .chain(&expect.forbid_tools)
            .chain(expect.calls.iter().map(|c| &c.tool));
        if let Some(unknown) = named
            .clone()
            .find(|name| !KNOWN_TOOLS.contains(&name.as_str()))
        {
            return Err(format!("unknown tool \"{unknown}\""));
        }
        if let Some(both) = expect
            .tools_all
            .iter()
            .chain(&expect.tools_any)
            .find(|name| expect.forbid_tools.contains(name))
        {
            return Err(format!("\"{both}\" is both required and forbidden"));
        }
        if expect.no_proposal && expect.proposal.is_some() {
            return Err("no_proposal and [expect.proposal] contradict".to_string());
        }
        if expect
            .calls
            .iter()
            .any(|c| c.pointer.is_none() && (!c.one_of.is_empty() || c.contains.is_some()))
        {
            return Err("a call's one_of/contains needs a pointer".to_string());
        }
        if self.tier != Tier::Propose && expect.proposal.is_some() {
            return Err("only the propose tier can expect a proposal".to_string());
        }
        if let Some(p) = &expect.proposal
            && !p.journal_contains.is_empty()
            && !p.approve
        {
            return Err("journal_contains needs approve = true".to_string());
        }
        Ok(())
    }
}

/// Every task in `dir`, sorted by file name.
pub fn load_dir(dir: &Path) -> Result<Vec<Task>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    let tasks = files
        .iter()
        .map(|path| {
            std::fs::read_to_string(path)
                .map_err(|error| error.to_string())
                .and_then(|text| Task::parse(&text))
                .map_err(|error| format!("{}: {error}", path.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    ids.sort_unstable();
    if let Some(pair) = ids.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("task id \"{}\" is used twice", pair[0]));
    }
    Ok(tasks)
}
