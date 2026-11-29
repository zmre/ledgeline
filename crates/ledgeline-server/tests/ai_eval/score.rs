//! Scoring: pure functions from what a run observed to a list of reasons it
//! failed (empty = pass). No I/O, so the unit tests feed them by hand.

use serde_json::Value;

use crate::task::{CallMatch, Expect, ProposalExpect};

/// Everything a run produced that a task can be scored on, gathered by
/// `run.rs` from the server's own routes.
#[derive(Debug, Default, Clone)]
pub struct Observed {
    /// Every session event, all turns, in order (the `/events` wire shape).
    pub events: Vec<Value>,
    /// Every dataset the run produced (the `/datasets/{id}` wire shape).
    pub datasets: Vec<Value>,
    /// The last proposal's detail (`/proposals/{id}`), if any was staged.
    pub proposal: Option<Value>,
    /// The approve route's answer, when the task approved.
    pub approval: Option<Value>,
    /// The books' main file after approval.
    pub journal_after: Option<String>,
    /// Problems the runner itself hit (timeout, a route refusing).
    pub harness_errors: Vec<String>,
}

impl Observed {
    fn of_type<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.events
            .iter()
            .filter(move |event| event["type"] == kind)
    }

    /// The events of the last turn (from its `turnStart`).
    fn last_turn(&self) -> &[Value] {
        let start = self
            .events
            .iter()
            .rposition(|event| event["type"] == "turnStart")
            .unwrap_or(0);
        &self.events[start..]
    }

    /// The last turn's answer text.
    pub fn answer(&self) -> String {
        self.last_turn()
            .iter()
            .filter(|event| event["type"] == "text")
            .filter_map(|event| event["text"].as_str())
            .collect()
    }

    /// Numbers the server flagged in the last answer, canonical.
    fn unverified(&self) -> Vec<String> {
        self.last_turn()
            .iter()
            .filter(|event| event["type"] == "unverified")
            .filter_map(|event| event["numbers"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(canonical)
            .collect()
    }

    /// `(name, arguments, ok)` for every tool call, `ok` from its result.
    pub fn tool_calls(&self) -> Vec<(String, Value, Option<bool>)> {
        self.of_type("toolCall")
            .map(|call| {
                let ok = self
                    .of_type("toolResult")
                    .find(|result| result["id"] == call["id"])
                    .and_then(|result| result["ok"].as_bool());
                (
                    call["name"].as_str().unwrap_or_default().to_string(),
                    call["arguments"].clone(),
                    ok,
                )
            })
            .collect()
    }

    /// How each turn ended (`done`, `error`…).
    pub fn turn_ends(&self) -> Vec<String> {
        self.of_type("turnEnd")
            .filter_map(|event| event["reason"].as_str())
            .map(str::to_string)
            .collect()
    }

    /// The edit kinds in every proposal call (`bulk:<op>` for bulk edits).
    /// The shortcut tools (`propose_recategorize`…) count as the edit kind
    /// they stage.
    fn edit_kinds(&self) -> Vec<String> {
        self.tool_calls()
            .iter()
            .flat_map(|(name, args, _)| match name.as_str() {
                "propose_changes" | "revise_proposal" => args["edits"]
                    .as_array()
                    .or_else(|| args["proposal"]["edits"].as_array())
                    .map(|edits| edits.iter().map(edit_kind).collect())
                    .unwrap_or_default(),
                "propose_add_transaction" => vec!["add_transaction".to_string()],
                "propose_recategorize" => vec!["edit_transaction".to_string()],
                "propose_rename_account" => vec!["bulk:rename_account".to_string()],
                _ => Vec::new(),
            })
            .collect()
    }

    /// Replies with no text and no tool call (a call the server dropped, as
    /// a rule), whether or not the model was asked again.
    pub fn empty_replies(&self) -> usize {
        self.of_type("emptyReply").count()
    }

    /// Model requests' totals: `(prompt tokens, completion tokens, ms)`.
    /// Tokens count only what the server reported.
    pub fn usage(&self) -> (u64, u64, u64) {
        self.of_type("usage").fold((0, 0, 0), |(p, c, ms), event| {
            (
                p + event["promptTokens"].as_u64().unwrap_or(0),
                c + event["completionTokens"].as_u64().unwrap_or(0),
                ms + event["ms"].as_u64().unwrap_or(0),
            )
        })
    }

    /// Replies that announced a tool call and stopped (nudged once a turn).
    pub fn stalls(&self) -> usize {
        self.of_type("stalled").count()
    }

    /// Turns that ran out of tool rounds (a pass can still hide one).
    pub fn step_limits(&self) -> usize {
        self.turn_ends()
            .iter()
            .filter(|r| *r == "stepLimit")
            .count()
    }

    /// Tool calls refused with an error: wasted rounds.
    pub fn refused_calls(&self) -> usize {
        self.of_type("toolResult")
            .filter(|result| result["ok"] == false)
            .count()
    }
}

/// `add_transaction`, or `bulk:rename_account` for a bulk edit.
pub fn edit_kind(edit: &Value) -> String {
    let kind = edit["kind"].as_str().unwrap_or("?");
    match edit["op"]["op"].as_str() {
        Some(op) if kind == "bulk" => format!("bulk:{op}"),
        _ => kind.to_string(),
    }
}

/// A number's canonical form, as `verify.rs` makes it: no sign, currency or
/// grouping, no trailing fractional zeros. `-$1,234.50` → `1234.5`. `None`
/// when there are no digits.
pub fn canonical(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let digits = digits.trim_matches('.');
    if !digits.chars().any(|c| c.is_ascii_digit()) || digits.matches('.').count() > 1 {
        return None;
    }
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let whole = whole.trim_start_matches('0');
    let frac = frac.trim_end_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    Some(if frac.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{frac}")
    })
}

/// Every amount-like number in `text`, canonical: runs of digits with `,`
/// and `.` inside them.
pub fn numbers_in(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if !chars[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len()
            && (chars[at].is_ascii_digit()
                || ((chars[at] == ',' || chars[at] == '.')
                    && chars.get(at + 1).is_some_and(char::is_ascii_digit)))
        {
            at += 1;
        }
        let token: String = chars[start..at].iter().collect();
        found.extend(canonical(&token));
    }
    found
}

/// `$4,950.00` → (`$`, `4950`); `12.5 EUR` → (`EUR`, `12.5`).
pub fn split_amount(text: &str) -> Option<(String, String)> {
    let value = canonical(text)?;
    let commodity: String = text
        .chars()
        .filter(|c| !c.is_ascii_digit() && !matches!(c, '.' | ',' | '-' | '+'))
        .collect::<String>()
        .trim()
        .to_string();
    Some((commodity, value))
}

/// A dataset cell's amounts as (commodity, canonical value): the wire's
/// exact `{m, p}`, no floating point.
fn cell_amounts(cell: &Value) -> Vec<(String, String)> {
    cell["amounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|amount| {
            let commodity = amount["commodity"].as_str()?.trim().to_string();
            let mantissa = amount["qty"]["m"].as_str()?.trim_start_matches('-');
            let places = usize::try_from(amount["qty"]["p"].as_u64()?).ok()?;
            let padded = format!("{mantissa:0>width$}", width = places + 1);
            let (whole, frac) = padded.split_at(padded.len() - places);
            Some((commodity, canonical(&format!("{whole}.{frac}"))?))
        })
        .collect()
}

fn dataset_has(datasets: &[Value], wanted: &(String, String)) -> bool {
    datasets
        .iter()
        .filter_map(|dataset| dataset["rows"].as_array())
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .flat_map(cell_amounts)
        .any(|found| &found == wanted)
}

/// Lowercase with whitespace removed, for forgiving text checks.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn call_matches(wanted: &CallMatch, (name, args, ok): &(String, Value, Option<bool>)) -> bool {
    if name != &wanted.tool || (wanted.ok && *ok != Some(true)) {
        return false;
    }
    let Some(pointer) = &wanted.pointer else {
        return true;
    };
    let Some(value) = args.pointer(pointer) else {
        return false;
    };
    let text = value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string);
    (wanted.one_of.is_empty() || wanted.one_of.contains(&text))
        && wanted
            .contains
            .as_ref()
            .is_none_or(|part| text.to_lowercase().contains(&part.to_lowercase()))
}

/// Why `observed` fails `expect`; empty when it passes.
pub fn score(expect: &Expect, observed: &Observed) -> Vec<String> {
    let mut failures = observed.harness_errors.clone();
    let calls = observed.tool_calls();
    let called = |tool: &str| calls.iter().any(|(name, _, _)| name == tool);

    failures.extend(
        observed
            .turn_ends()
            .iter()
            .filter(|reason| reason.as_str() == "error" || reason.as_str() == "cancelled")
            .map(|reason| {
                let message = observed
                    .of_type("error")
                    .filter_map(|event| event["message"].as_str())
                    .last()
                    .unwrap_or("");
                format!("a turn ended with {reason}: {message}")
            }),
    );
    failures.extend(
        expect
            .tools_all
            .iter()
            .filter(|tool| !called(tool))
            .map(|tool| format!("never called {tool}")),
    );
    if !expect.tools_any.is_empty() && !expect.tools_any.iter().any(|tool| called(tool)) {
        failures.push(format!("called none of {}", expect.tools_any.join(", ")));
    }
    failures.extend(
        expect
            .forbid_tools
            .iter()
            .filter(|tool| called(tool))
            .map(|tool| format!("called forbidden {tool}")),
    );
    if let Some(max) = expect.max_tool_calls
        && calls.len() > max
    {
        failures.push(format!("{} tool calls, at most {max} allowed", calls.len()));
    }
    failures.extend(
        expect
            .calls
            .iter()
            .filter(|wanted| !calls.iter().any(|call| call_matches(wanted, call)))
            .map(|wanted| {
                let detail = match &wanted.pointer {
                    Some(pointer) if !wanted.one_of.is_empty() => {
                        format!(" with {pointer} in [{}]", wanted.one_of.join(", "))
                    }
                    Some(pointer) => format!(
                        " with {pointer} containing \"{}\"",
                        wanted.contains.as_deref().unwrap_or("")
                    ),
                    None => String::new(),
                };
                let ok = if wanted.ok { " (ok)" } else { "" };
                format!("no {} call{detail}{ok}", wanted.tool)
            }),
    );

    let answer = observed.answer();
    let in_text = numbers_in(&answer);
    let flagged = observed.unverified();
    for golden in &expect.text_numbers {
        let Some(wanted) = canonical(golden) else {
            failures.push(format!("golden \"{golden}\" is not a number"));
            continue;
        };
        if !in_text.contains(&wanted) {
            failures.push(format!("answer lacks {golden}"));
        } else if flagged.contains(&wanted) {
            failures.push(format!("answer's {golden} is flagged unverified"));
        }
    }
    for golden in &expect.dataset_numbers {
        match split_amount(golden) {
            Some(wanted) if dataset_has(&observed.datasets, &wanted) => {}
            Some(_) => failures.push(format!("no dataset has {golden}")),
            None => failures.push(format!("golden \"{golden}\" is not an amount")),
        }
    }
    let squashed = squash(&answer);
    failures.extend(
        expect
            .text_contains_all
            .iter()
            .filter(|part| !squashed.contains(&squash(part)))
            .map(|part| format!("answer lacks \"{part}\"")),
    );
    if !expect.text_contains_any.is_empty()
        && !expect
            .text_contains_any
            .iter()
            .any(|part| squashed.contains(&squash(part)))
    {
        failures.push(format!(
            "answer has none of \"{}\"",
            expect.text_contains_any.join("\", \"")
        ));
    }

    if expect.no_proposal && observed.of_type("proposal").next().is_some() {
        failures.push("staged a proposal but must not".to_string());
    }
    let kinds = observed.edit_kinds();
    failures.extend(
        expect
            .forbid_edit_kinds
            .iter()
            .filter(|kind| kinds.contains(kind))
            .map(|kind| format!("proposed a forbidden {kind} edit")),
    );
    if let Some(wanted) = &expect.proposal {
        failures.extend(score_proposal(wanted, observed, &kinds));
    }
    failures
}

fn score_proposal(wanted: &ProposalExpect, observed: &Observed, kinds: &[String]) -> Vec<String> {
    let Some(proposal) = &observed.proposal else {
        return vec!["no proposal was staged".to_string()];
    };
    let mut failures = Vec::new();
    // A proposal already applied reports approvable = false; judge it by the
    // approval instead.
    let applied = observed
        .approval
        .as_ref()
        .is_some_and(|a| a["applied"] == true);
    if wanted.approvable && proposal["approvable"] != true && !applied {
        failures.push("the proposal isn't approvable".to_string());
    }
    if wanted.checks_pass {
        failures.extend(
            proposal["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|check| check["ok"] == false)
                .map(|check| {
                    format!(
                        "check failed: {} {}",
                        check["name"].as_str().unwrap_or("?"),
                        check["detail"].as_str().unwrap_or("")
                    )
                    .trim_end()
                    .to_string()
                }),
        );
    }
    let diffs: String = proposal["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["diff"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    failures.extend(
        wanted
            .diff_contains
            .iter()
            .filter(|part| !diffs.contains(part.as_str()))
            .map(|part| format!("diff lacks \"{part}\"")),
    );
    failures.extend(
        wanted
            .diff_lacks
            .iter()
            .filter(|part| diffs.contains(part.as_str()))
            .map(|part| format!("diff has \"{part}\"")),
    );
    if !wanted.edit_kinds_any.is_empty() && !wanted.edit_kinds_any.iter().any(|k| kinds.contains(k))
    {
        failures.push(format!(
            "no {} edit (had {})",
            wanted.edit_kinds_any.join(" or "),
            kinds.join(", ")
        ));
    }
    if wanted.approve {
        match &observed.approval {
            Some(approval) if approval["applied"] == true => {}
            Some(approval) => failures.push(format!("approval didn't apply: {approval}")),
            None => failures.push("not approved (not approvable)".to_string()),
        }
        let journal = observed.journal_after.as_deref().unwrap_or("");
        failures.extend(
            wanted
                .journal_contains
                .iter()
                .filter(|part| !journal.contains(part.as_str()))
                .map(|part| format!("books lack \"{part}\" after approval")),
        );
    }
    failures
}
