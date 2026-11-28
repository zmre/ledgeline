//! The propose tier's tools (plan 49 §5.4): `propose_changes` and
//! `revise_proposal`. Neither writes: they stage, check and show. Only the
//! user's approval writes (`/api/ai/sessions/{id}/proposals/{p}/approve`).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput};
use crate::ai::config::Tier;
use crate::ai::proposal::{self, ProposalInput, StageError, Staged};
use crate::ai::session::{EventBody, ProposalState};

fn input_schema() -> Json {
    let posting = json!({
        "type": "object",
        "properties": {
            "account": {"type": "string"},
            "amount": {"type": "string", "description": "in the books' style, e.g. $2.99; leave out on one posting to let hledger infer it"},
            "comment": {"type": "string"}
        },
        "required": ["account"]
    });
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string", "description": "a short title for the user"},
            "rationale": {"type": "string", "description": "why, in a sentence or two"},
            "edits": {"type": "array", "minItems": 1, "items": {"type": "object", "description":
                "One of: {kind:add_transaction, date:YYYY-MM-DD, description, postings:[posting], comment?}; \
                 {kind:edit_transaction, index, date, description, ops:[op]} (index, date and description as find_entries shows them); \
                 {kind:delete_transaction, index, date, description}. \
                 ops: {op:set_description, value}, {op:set_date, value}, {op:set_status, value: cleared|pending|unmarked}, \
                 {op:set_posting_account, posting:<0-based>, account}, {op:set_tag, name, value|null}, {op:set_comment, value}, \
                 {op:replace_postings, postings:[0-based positions], with:[posting]} (a split replaces one posting with several); \
                 {kind:declare_account, account, type?}; {kind:declare_commodity, format with a decimal mark (e.g. \"1.00 HOUSE\")}; \
                 {kind:add_prices, commodity, prices:[{date, price}]}; \
                 {kind:bulk, query (hledger query), op} where op is {op:rename_account, from, to}, {op:set_tag, name, value|null}, \
                 {op:delete}, or {op:move_amount_into_price, commodity, value_accounts:[accounts], units?} (each matched \
                 revaluation becomes a P price of the running value). Use bulk for changes to many transactions."}},
            "invariants": {"type": "array", "items": {"type": "object", "description":
                "What must NOT change, checked by Ledgeline: {kind:balance_unchanged, query:[hledger query terms], monthly?:bool, valuation?:cost|market, depth?:int}; \
                 {kind:register_unchanged, query:[terms]}; {kind:transaction_count, delta:int}; {kind:only_accounts_touched, accounts:[names or prefix*]}."}}
        },
        "required": ["title", "rationale", "edits"],
        "$defs": {"posting": posting}
    })
}

fn parse_input(arguments: Json) -> Result<ProposalInput, ToolError> {
    super::args(arguments).map_err(|error| {
        ToolError(format!(
            "{error}. Check the edit and op shapes in the tool description."
        ))
    })
}

/// Stage on the blocking pool.
async fn stage(ctx: &ToolContext, input: &ProposalInput) -> Result<Staged, ToolError> {
    let (state, input) = (ctx.state.clone(), input.clone());
    tokio::task::spawn_blocking(move || proposal::stage(&state, &input, None))
        .await
        .map_err(|_| ToolError("staging failed".to_string()))?
        .map_err(|error| match error {
            StageError::Edits(message) => {
                ToolError(format!("the proposal doesn't apply: {message}"))
            }
            StageError::Unavailable(message) => ToolError(message),
        })
}

/// Keep a staged proposal, tell the chat, and tell the model how it went.
fn record(ctx: &ToolContext, input: ProposalInput, staged: Staged) -> (String, ToolOutput) {
    let approvable = staged.approvable();
    let failed: Vec<String> = staged
        .checks
        .iter()
        .filter(|check| check.ok == Some(false))
        .map(|check| check.name.clone())
        .collect();
    let report: Vec<String> = staged
        .checks
        .iter()
        .map(|check| {
            let mark = match check.ok {
                Some(true) => "pass",
                Some(false) => "FAIL",
                None => "not run",
            };
            if check.detail.is_empty() {
                format!("- {mark}: {}", check.name)
            } else {
                format!(
                    "- {mark}: {}\n  {}",
                    check.name,
                    check.detail.replace('\n', "\n  ")
                )
            }
        })
        .collect();
    let title = input.title.clone();
    let files = staged.files.len();
    let id = ctx.session.add_proposal(input, staged);
    ctx.session.log(EventBody::Proposal {
        id: id.clone(),
        title: title.clone(),
        approvable,
        files,
        failed: failed.clone(),
    });
    let next = if approvable {
        "It is shown to the user with its diff. Nothing is written until they approve it. Don't claim it is done."
    } else {
        "It can't be approved while a check fails. Fix it with revise_proposal (or tell the user why the check is wrong)."
    };
    let output = ToolOutput {
        content: format!(
            "Proposal {id} \"{title}\" staged: {files} file(s) would change.\nChecks:\n{}\n{next}",
            report.join("\n")
        ),
        summary: if approvable {
            format!("proposal {id}: {title}")
        } else {
            format!("proposal {id} failed {} check(s)", failed.len())
        },
    };
    (id, output)
}

pub(crate) struct ProposeChanges;

#[async_trait]
impl Tool for ProposeChanges {
    fn name(&self) -> &'static str {
        "propose_changes"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose a change to the books as typed edits. Ledgeline stages it on a copy, checks it \
         (parses, balances, hledger check, nothing else changed, and your invariants) and shows \
         the user a diff. Nothing is written unless the user approves. Declare invariants for \
         anything that must not change."
    }
    fn schema(&self) -> Json {
        input_schema()
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let input = parse_input(arguments)?;
        let staged = stage(ctx, &input).await?;
        Ok(record(ctx, input, staged).1)
    }
}

pub(crate) struct ReviseProposal;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviseArgs {
    id: String,
    proposal: Json,
}

#[async_trait]
impl Tool for ReviseProposal {
    fn name(&self) -> &'static str {
        "revise_proposal"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Replace a pending proposal (after a failed check or the user's comments) with a new one, \
         staged and checked again from scratch."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {"id": {"type": "string", "description": "e.g. p1"}, "proposal": input_schema()},
            "required": ["id", "proposal"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ReviseArgs { id, proposal } = super::args(arguments)?;
        let old = ctx
            .session
            .proposal(id.trim())
            .ok_or_else(|| ToolError(format!("no proposal \"{id}\"")))?;
        if !matches!(old.state, ProposalState::Pending | ProposalState::SentBack) {
            return Err(ToolError(format!(
                "proposal {id} is no longer open; make a new one with propose_changes"
            )));
        }
        let input = parse_input(proposal)?;
        let staged = stage(ctx, &input).await?;
        let (by, output) = record(ctx, input, staged);
        let state = ProposalState::Superseded { by };
        ctx.session
            .update_proposal(&old.id, |p| p.state = state.clone());
        ctx.session
            .log(EventBody::ProposalState { id: old.id, state });
        Ok(output)
    }
}
