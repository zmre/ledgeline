//! `suggest_account_setup` (plan 57 §8): what the books' accounts are
//! missing, each finding with a ready edit for `propose_changes`
//! (`declare_account`, `set_account_tag`), so the user approves the setup
//! on a card as for any other change.
//!
//! The rules are a server-side subset of the shared accounts editor's
//! suggestions (`packages/ui/src/accounts/suggestions.ts`), read from the
//! same core facts (`ledgeline_core::accounts::overview`, Track's
//! inference):
//!
//! | Rule | Finding | Edit |
//! | --- | --- | --- |
//! | S0 | posted to, never declared | `declare_account` (with S1's type when the name says it) |
//! | S1 | type only guessed from the name | `set_account_tag` type |
//! | S2 | no type, real postings | none: the user picks A, L, E, R, X, C or V |
//! | T1 | an inferred tracker | `set_account_tag` track (and unit) |
//! | T2 | a tracker with one commodity and no `unit:` | `set_account_tag` unit |
//! | T3 | a sum, level or score with no `better:` | none: up or down |
//!
//! Left to the editor: S3–S9 and T4 (cash, settlement roles, deferred
//! revenue, terms, sibling consistency, clearing, chips). The rules exist
//! twice (here in Rust, there in TS) until the editor reads them from core.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use async_trait::async_trait;
use ledgeline_assistant::config::Tier;
use ledgeline_assistant::tools::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use ledgeline_core::accounts::overview::{AccountOverview, TypeSource, overview};
use ledgeline_core::model::Journal;
use reporter_core::track::{Kind, Source, Trackers};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{blocking, today};

/// One thing an account is missing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Finding {
    pub(crate) account: String,
    pub(crate) rule: &'static str,
    pub(crate) problem: String,
    /// A `propose_changes` edit that fixes it, when there is one answer.
    pub(crate) edit: Option<Json>,
    /// The answers to ask the user for when there is no one edit.
    pub(crate) choices: &'static [&'static str],
}

const TYPES: &[&str] = &["A", "L", "E", "R", "X", "C", "V"];

fn tag_edit(account: &str, name: &str, value: &str) -> Json {
    json!({"kind": "set_account_tag", "account": account, "name": name, "value": value})
}

/// The account's own or nearest declared ancestor's tag `name`.
fn declared_tag<'j>(journal: &'j Journal, account: &str, name: &str) -> Option<&'j str> {
    let mut at = Some(account);
    while let Some(here) = at {
        if let Some(value) = journal
            .accounts
            .iter()
            .filter(|d| d.name.as_str() == here)
            .flat_map(|d| d.tags.iter())
            .find(|(tag, _)| tag == name)
            .map(|(_, value)| value.as_str())
        {
            return Some(value);
        }
        at = here.rsplit_once(':').map(|(parent, _)| parent);
    }
    None
}

/// Whether `account` is one the user asked about (`wanted` empty: all): a
/// name or a `:`-boundary prefix, any case.
fn wanted(account: &str, wanted: &[String]) -> bool {
    wanted.is_empty()
        || wanted.iter().any(|w| {
            let w = w.trim().trim_end_matches(':').to_lowercase();
            let a = account.to_lowercase();
            a == w || a.starts_with(&format!("{w}:"))
        })
}

/// Every finding for the accounts `filter` picks, in account order.
pub(crate) fn findings(journal: &Journal, today: &str, filter: &[String]) -> Vec<Finding> {
    let declared = |name: &str| journal.accounts.iter().any(|d| d.name.as_str() == name);
    let accounts: BTreeMap<String, AccountOverview> = overview(journal, today)
        .into_iter()
        .map(|a| (a.name.clone(), a))
        .collect();
    let trackers = Trackers::read(journal);
    let mut out = Vec::new();
    for (name, info) in accounts.iter().filter(|(n, _)| wanted(n, filter)) {
        let money = info.postings > 0 && !info.virtual_only;
        let guessed = (info.type_source == TypeSource::Name)
            .then_some(info.type_code)
            .flatten();
        if money && !declared(name) {
            let mut edit = json!({"kind": "declare_account", "account": name});
            if let Some(code) = guessed {
                edit["type"] = json!(code);
            }
            out.push(Finding {
                account: name.clone(),
                rule: "S0",
                problem: match guessed {
                    Some(code) => format!(
                        "posted to but never declared; its type ({code}) is only guessed from \
                         the name"
                    ),
                    None => "posted to but never declared".to_string(),
                },
                edit: Some(edit),
                choices: &[],
            });
        } else if let Some(code) = guessed.filter(|_| money) {
            out.push(Finding {
                account: name.clone(),
                rule: "S1",
                problem: format!(
                    "its type ({code}) is only guessed from the name; renaming the root would \
                     drop it from the reports"
                ),
                edit: Some(tag_edit(name, "type", code)),
                choices: &[],
            });
        }
        if money && info.type_code.is_none() {
            out.push(Finding {
                account: name.clone(),
                rule: "S2",
                problem: "no type, so the balance sheet, P&L and cash flow leave it out; ask \
                          what it is"
                    .to_string(),
                edit: None,
                choices: TYPES,
            });
        }
    }
    for tracker in trackers.list.iter().filter(|t| wanted(&t.account, filter)) {
        let name = &tracker.account;
        let one_commodity = accounts
            .get(name)
            .filter(|a| a.commodities.len() == 1)
            .and_then(|a| a.commodities.first())
            .filter(|c| !c.is_empty());
        let has_unit = declared_tag(journal, name, "unit").is_some();
        let needs_unit = !matches!(tracker.kind, Kind::Check | Kind::Duration) && !has_unit;
        match &tracker.source {
            Source::Inferred(evidence) => {
                let mut problem = format!(
                    "a {} tracker only by inference (from {}); a different entry could change \
                     the guess",
                    tracker.kind,
                    evidence.phrase()
                );
                let mut edits = vec![tag_edit(name, "track", tracker.kind.name())];
                if let Some(unit) = one_commodity.filter(|_| needs_unit) {
                    edits.push(tag_edit(name, "unit", unit));
                    let _ = write!(problem, "; every entry uses {unit}");
                }
                for edit in edits {
                    out.push(Finding {
                        account: name.clone(),
                        rule: "T1",
                        problem: problem.clone(),
                        edit: Some(edit),
                        choices: &[],
                    });
                }
            }
            Source::Declared | Source::Inherited { .. } => {
                if let Some(unit) = one_commodity.filter(|_| needs_unit) {
                    out.push(Finding {
                        account: name.clone(),
                        rule: "T2",
                        problem: format!("no unit: tag; every entry so far uses {unit}"),
                        edit: Some(tag_edit(name, "unit", unit)),
                        choices: &[],
                    });
                }
            }
        }
        if matches!(tracker.kind, Kind::Sum | Kind::Level | Kind::Score) && tracker.better.is_none()
        {
            out.push(Finding {
                account: name.clone(),
                rule: "T3",
                problem: "no better: tag, so charts can't colour a change good or bad; ask \
                          which way is better"
                    .to_string(),
                edit: None,
                choices: &["up", "down"],
            });
        }
    }
    out
}

/// What the model is told: a summary by rule, the findings, and the edits
/// to pass to `propose_changes`.
fn describe(findings: &[Finding], max_rows: usize) -> String {
    if findings.is_empty() {
        return "Nothing to set up: every account posted to is declared with a type, and every \
                tracker is tagged."
            .to_string();
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in findings {
        *counts.entry(f.rule).or_default() += 1;
    }
    let mut out = format!(
        "{} findings ({}).\n\n",
        findings.len(),
        counts
            .iter()
            .map(|(rule, n)| format!("{rule}: {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for f in findings.iter().take(max_rows) {
        let _ = write!(out, "- {} [{}]: {}", f.account, f.rule, f.problem);
        if !f.choices.is_empty() {
            let _ = write!(out, " (one of: {})", f.choices.join(", "));
        }
        out.push('\n');
    }
    if findings.len() > max_rows {
        let _ = writeln!(
            out,
            "- … {} more; name accounts to see them",
            findings.len() - max_rows
        );
    }
    let edits: Vec<&Json> = findings
        .iter()
        .take(max_rows)
        .filter_map(|f| f.edit.as_ref())
        .collect();
    if !edits.is_empty() {
        let _ = write!(
            out,
            "\nEdits for propose_changes (one proposal; ask the user about the findings with \
             choices first):\n{}\n",
            serde_json::to_string(&edits).unwrap_or_default()
        );
    }
    out
}

pub(crate) struct SuggestAccountSetup;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupArgs {
    #[serde(default)]
    accounts: Vec<String>,
}

#[async_trait]
impl Tool for SuggestAccountSetup {
    fn name(&self) -> &'static str {
        "suggest_account_setup"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Find what the accounts are missing: accounts posted to but never declared, types only \
         guessed from the name or missing, trackers known only by inference, trackers with no \
         unit: or better: tag. Each finding comes with a ready propose_changes edit \
         (declare_account or set_account_tag) or the choices to ask the user. Name accounts or \
         prefixes (habits) to look at some; default all."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "accounts": {"type": "array", "items": {"type": "string"}, "description": "account names or prefixes; default all"}
            },
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let SetupArgs { accounts } = args(arguments)?;
        let state = ctx.state.clone();
        let found =
            blocking(move || Ok(findings(&state.snapshot().raw, &today(), &accounts))).await?;
        Ok(ToolOutput {
            content: clip(&describe(&found, ctx.budget.max_rows), ctx.budget.max_bytes).0,
            summary: format!("{} account setup findings", found.len()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal(text: &str) -> Journal {
        ledgeline_core::parse_journal(text, "").expect("parses")
    }

    fn rules(found: &[Finding]) -> Vec<(String, &'static str, Option<Json>)> {
        found
            .iter()
            .map(|f| (f.account.clone(), f.rule, f.edit.clone()))
            .collect()
    }

    #[test]
    fn money_accounts_need_a_declaration_and_a_type() {
        let j = journal(
            "account assets:bank  ; type: A\naccount expenses:food\n\n\
             2026-01-02 Shop\n    expenses:food  $5\n    assets:bank\n\n\
             2026-01-03 Odd\n    stuff:misc  $1\n    assets:bank\n",
        );
        let found = findings(&j, "2026-01-10", &[]);
        let got = rules(&found);
        assert!(
            got.contains(&(
                "expenses:food".into(),
                "S1",
                Some(tag_edit("expenses:food", "type", "X"))
            )),
            "{got:?}"
        );
        assert!(
            got.contains(&(
                "stuff:misc".into(),
                "S0",
                Some(json!({"kind": "declare_account", "account": "stuff:misc"}))
            )),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|(a, r, e)| a == "stuff:misc" && *r == "S2" && e.is_none())
        );
        assert!(!got.iter().any(|(a, _, _)| a == "assets:bank"), "{got:?}");
    }

    #[test]
    fn trackers_get_their_tags() {
        let j = journal(
            "account fitness:run  ; track: sum\n\n\
             2026-01-02 run\n    (fitness:run)  3.1 mi\n\n\
             2026-01-02 habits\n    (habits:floss)  1\n",
        );
        let found = findings(&j, "2026-01-10", &[]);
        let got = rules(&found);
        assert!(
            got.contains(&(
                "habits:floss".into(),
                "T1",
                Some(tag_edit("habits:floss", "track", "check"))
            )),
            "{got:?}"
        );
        assert!(
            got.contains(&(
                "fitness:run".into(),
                "T2",
                Some(tag_edit("fitness:run", "unit", "mi"))
            )),
            "{got:?}"
        );
        assert!(got.iter().any(|(a, r, _)| a == "fitness:run" && *r == "T3"));
        assert!(
            !got.iter()
                .any(|(a, r, _)| a == "habits:floss" && *r == "T3"),
            "a check has no better"
        );
        // Virtual-only accounts need no money type.
        assert!(
            !got.iter()
                .any(|(a, r, _)| a == "habits:floss" && r.starts_with('S'))
        );
    }

    #[test]
    fn a_filter_picks_accounts_by_prefix() {
        let j = journal("2026-01-02 x\n    (habits:floss)  1\n    (fitness:run)  2\n");
        let found = findings(&j, "2026-01-10", &["habits".into()]);
        assert!(
            found.iter().all(|f| f.account.starts_with("habits")),
            "{found:?}"
        );
        assert!(!found.is_empty());
    }

    #[test]
    fn the_answer_carries_the_edits() {
        let j = journal("2026-01-02 x\n    (habits:floss)  1\n");
        let text = describe(&findings(&j, "2026-01-10", &[]), 50);
        assert!(text.contains("Edits for propose_changes"), "{text}");
        assert!(text.contains("\"set_account_tag\""), "{text}");
        assert!(describe(&[], 50).starts_with("Nothing to set up"));
    }
}
