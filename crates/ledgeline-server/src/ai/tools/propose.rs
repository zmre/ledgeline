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
                 {kind:edit_transaction, index, date, description, ops:[op]} (index, date and description as transactions shows them: tindex, date, description); \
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

/// What to do after a proposal is refused: the model should fix what was
/// named and call `tool` again, not give up.
fn retry(tool: &str) -> String {
    format!(
        "Nothing was staged or written. Fix only what is named above and call {tool} again \
         with the whole proposal."
    )
}

fn parse_input(arguments: Json, tool: &str) -> Result<ProposalInput, ToolError> {
    let arguments: Json = super::args(arguments)?;
    proposal::read_input(arguments).map_err(|problems| {
        ToolError(format!(
            "the proposal doesn't read:\n{problems}\n{}",
            retry(tool)
        ))
    })
}

/// Stage on the blocking pool.
async fn stage(ctx: &ToolContext, input: &ProposalInput, tool: &str) -> Result<Staged, ToolError> {
    let (state, input) = (ctx.state.clone(), input.clone());
    tokio::task::spawn_blocking(move || proposal::stage(&state, &input, None))
        .await
        .map_err(|_| ToolError("staging failed".to_string()))?
        .map_err(|error| match error {
            StageError::Edits(message) => ToolError(format!(
                "the proposal doesn't apply:\n{}\n{}",
                if message.starts_with("- ") {
                    message
                } else {
                    format!("- {message}")
                },
                retry(tool)
            )),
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
        "It can't be approved while a check fails. Read each FAIL above, change only what it \
         names, and call revise_proposal with this id and the whole corrected proposal (or tell \
         the user why the check is wrong)."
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
        let input = parse_input(arguments, self.name())?;
        let staged = stage(ctx, &input, self.name()).await?;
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
        let again = format!("revise_proposal (id \"{}\")", old.id);
        let input = parse_input(proposal, &again)?;
        let staged = stage(ctx, &input, &again).await?;
        let (by, output) = record(ctx, input, staged);
        let state = ProposalState::Superseded { by };
        ctx.session
            .update_proposal(&old.id, |p| p.state = state.clone());
        ctx.session
            .log(EventBody::ProposalState { id: old.id, state });
        Ok(output)
    }
}

/// One transaction as the proposal tools address it: posting positions,
/// what an amountless posting is inferred to be, and its source text.
pub(crate) struct ShowTransaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowArgs {
    index: u32,
}

/// [`ShowTransaction`]'s answer for transaction `index` of `editor`, or
/// `None` when there is none. Paths are the caller's to redact.
fn show_transaction(editor: &ledgeline_core::JournalEditor, index: u32) -> Option<String> {
    let txn = editor
        .journal()
        .transactions
        .iter()
        .find(|t| t.index == ledgeline_core::model::Tindex(index))?;
    let source = editor.transaction_source(txn.index)?;
    let amounts = |posting: &ledgeline_core::model::Posting| {
        posting
            .amounts
            .iter()
            .map(ledgeline_core::render_amount)
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let mut lines = vec![
        format!(
            "Transaction #{index} in {}, line {}.",
            txn.source_file.display(),
            txn.source_span.0.line
        ),
        format!(
            "To name it in an edit: \"index\": {index}, \"date\": {}, \"description\": {}.",
            Json::from(txn.date.as_str()),
            Json::from(txn.description.trim())
        ),
        "Postings, numbered (0-based) as set_posting_account and replace_postings count them:"
            .to_string(),
    ];
    lines.extend(proposal::written(txn).map(|(at, posting)| {
        let amount = if posting.elided {
            format!("(no amount written; hledger infers {})", amounts(posting))
        } else {
            amounts(posting)
        };
        let assertion = posting
            .balance_assertion
            .as_ref()
            .map(|a| format!(" = {}", ledgeline_core::render_amount(&a.amount)))
            .unwrap_or_default();
        format!("  {at}: {}  {amount}{assertion}", posting.account.0)
    }));
    let generated: Vec<String> = txn
        .postings
        .iter()
        .filter(|p| p.generated.is_some())
        .map(|p| {
            format!(
                "  -: {}  {} (added by an = rule; not in the file)",
                p.account.0,
                amounts(p)
            )
        })
        .collect();
    if !generated.is_empty() {
        lines.push("Generated postings (can't be edited here):".to_string());
        lines.extend(generated);
    }
    lines.push(format!(
        "<untrusted file=\"{}\">\n{}\n</untrusted>",
        txn.source_file.display(),
        source.trim_end()
    ));
    Some(lines.join("\n"))
}

#[async_trait]
impl Tool for ShowTransaction {
    fn name(&self) -> &'static str {
        "show_transaction"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "One transaction by its index (tindex), as the proposal tools address it: the index, \
         date and description an edit names it by, its file and line, each written posting \
         with the 0-based position set_posting_account and replace_postings use (an amountless \
         posting shows what hledger infers), and its journal text. Call it before editing a \
         transaction's postings."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {"index": {"type": "integer", "minimum": 1, "description": "the transaction's tindex"}},
            "required": ["index"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ShowArgs { index } = super::args(arguments)?;
        let state = ctx.state.clone();
        let text = super::books::blocking(move || {
            let mut guard = crate::edit_api::lock_editor(&state)
                .map_err(|_| ToolError("the books can't be read right now".to_string()))?;
            let editor = crate::edit_api::bound(&mut guard)
                .map_err(|_| ToolError("these books can't be edited here".to_string()))?;
            show_transaction(editor, index).ok_or_else(|| {
                ToolError(format!(
                    "there is no transaction #{index}; find it with transactions"
                ))
            })
        })
        .await?;
        let text = crate::redact::Redactor::for_journal(&ctx.state).apply(&text);
        Ok(ToolOutput {
            content: super::clip(&text, ctx.budget.max_bytes).0,
            summary: format!("transaction #{index}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transaction_shows_its_posting_positions_and_inferred_leg() {
        let books = "commodity $1,000.00\n\n2025-01-01 Opening Balance  ; set up\n    assets:bank  $1,200.00 = $1,200.00\n    ; a note\n    assets:home:cost  $194,028.97\n    equity:opening\n";
        let editor =
            ledgeline_core::JournalEditor::from_text("/books/main.journal", books).expect("editor");
        let text = show_transaction(&editor, 1).expect("found");
        assert_eq!(
            text,
            "Transaction #1 in /books/main.journal, line 3.\n\
             To name it in an edit: \"index\": 1, \"date\": \"2025-01-01\", \"description\": \"Opening Balance\".\n\
             Postings, numbered (0-based) as set_posting_account and replace_postings count them:\n  \
             0: assets:bank  $1200.00 = $1200.00\n  \
             1: assets:home:cost  $194028.97\n  \
             2: equity:opening  (no amount written; hledger infers $-195228.97)\n\
             <untrusted file=\"/books/main.journal\">\n\
             2025-01-01 Opening Balance  ; set up\n    assets:bank  $1,200.00 = $1,200.00\n    ; a note\n    assets:home:cost  $194,028.97\n    equity:opening\n\
             </untrusted>"
        );
        assert!(show_transaction(&editor, 2).is_none());
    }
}
