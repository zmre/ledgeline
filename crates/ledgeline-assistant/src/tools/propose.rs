//! The propose tier's tools: `propose_changes` and
//! `revise_proposal`. Neither writes: they stage, check and show. Only the
//! user's approval writes (`/api/ai/sessions/{id}/proposals/{p}/approve`).

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput};
use crate::config::Tier;
use crate::proposal::{self, ProposalInput, StageError, Staged};
use crate::session::{EventBody, ProposalState};

/// A string property with a description.
pub(super) fn text(description: &str) -> Json {
    json!({"type": "string", "description": description})
}

/// One variant of a tagged shape: `tag` fixed to `name` (an enum of one, the
/// form every schema reader takes), the rest as given.
fn variant(tag: &str, name: &str, properties: Json, required: &[&str]) -> Json {
    let mut all = serde_json::Map::new();
    all.insert(tag.to_string(), json!({"type": "string", "enum": [name]}));
    if let Json::Object(properties) = properties {
        all.extend(properties);
    }
    let required: Vec<&str> = std::iter::once(tag)
        .chain(required.iter().copied())
        .collect();
    json!({"type": "object", "properties": all, "required": required, "additionalProperties": false})
}

pub(super) fn posting() -> Json {
    json!({
        "type": "object",
        "properties": {
            "account": text("full account name"),
            "amount": text("with its commodity in the books' style, e.g. \"$2.99\"; leave out on one posting to let hledger infer it"),
            "comment": {"type": "string"}
        },
        "required": ["account"],
        "additionalProperties": false
    })
}

/// How an existing transaction is named: all three must match, so an edit
/// aimed at the wrong one is refused.
fn named() -> Json {
    json!({
        "index": {"type": "integer", "minimum": 1, "description": "its tindex, from transactions or show_transaction"},
        "date": text("its current date, YYYY-MM-DD"),
        "description": text("its current description, exactly")
    })
}

fn with_named(extra: Json) -> Json {
    let mut all = named();
    if let (Json::Object(all), Json::Object(extra)) = (&mut all, extra) {
        all.extend(extra);
    }
    all
}

/// The proposal's shape: one variant per edit kind, op and invariant, so a
/// server that constrains tool calls to the schema can't send a wrong one,
/// and a model reads each shape whole.
#[cfg(test)]
fn input_schema() -> Json {
    input_schema_for(false)
}

/// [`input_schema`], with `set_account_tag` among the edits when
/// `account_tags` (a host that sets up accounts: Reporter).
fn input_schema_for(account_tags: bool) -> Json {
    let date = || text("YYYY-MM-DD");
    let accounts = || json!({"type": "array", "items": {"type": "string"}});
    let ops = json!([
        variant(
            "op",
            "set_description",
            json!({"value": {"type": "string"}}),
            &["value"]
        ),
        variant("op", "set_date", json!({"value": date()}), &["value"]),
        variant(
            "op",
            "set_status",
            json!({"value": {"type": "string", "enum": ["cleared", "pending", "unmarked"]}}),
            &["value"]
        ),
        variant(
            "op",
            "set_posting_account",
            json!({
                "posting": {"type": "integer", "minimum": 0, "description": "0-based position, from show_transaction"},
                "account": {"type": "string"}
            }),
            &["posting", "account"]
        ),
        variant(
            "op",
            "set_tag",
            json!({"name": {"type": "string"}, "value": text("leave out to remove the tag")}),
            &["name"]
        ),
        variant(
            "op",
            "set_comment",
            json!({"value": {"type": "string"}}),
            &["value"]
        ),
        variant(
            "op",
            "replace_postings",
            json!({
                "postings": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "0-based positions to replace"},
                "with": {"type": "array", "items": posting(), "description": "a split replaces one posting with several"}
            }),
            &["postings", "with"]
        ),
    ]);
    let bulk_ops = json!([
        variant(
            "op",
            "rename_account",
            json!({"from": {"type": "string"}, "to": {"type": "string"}}),
            &["from", "to"]
        ),
        variant(
            "op",
            "set_tag",
            json!({"name": {"type": "string"}, "value": text("leave out to remove the tag")}),
            &["name"]
        ),
        variant("op", "delete", json!({}), &[]),
        variant(
            "op",
            "move_amount_into_price",
            json!({
                "commodity": {"type": "string"},
                "value_accounts": accounts(),
                "units": {"type": "integer", "minimum": 1}
            }),
            &["commodity", "value_accounts"]
        ),
    ]);
    let edits = json!([
        variant(
            "kind",
            "add_transaction",
            json!({
                "date": date(),
                "description": {"type": "string"},
                "postings": {"type": "array", "minItems": 2, "items": posting()},
                "comment": {"type": "string"}
            }),
            &["date", "description", "postings"]
        ),
        variant(
            "kind",
            "edit_transaction",
            with_named(json!({
                "ops": {"type": "array", "minItems": 1, "items": {"anyOf": ops}}
            })),
            &["index", "date", "description", "ops"]
        ),
        variant(
            "kind",
            "delete_transaction",
            named(),
            &["index", "date", "description"]
        ),
        variant(
            "kind",
            "declare_account",
            json!({
                "account": {"type": "string"},
                "type": text("A, L, E, R, X, C or V")
            }),
            &["account"]
        ),
        variant(
            "kind",
            "declare_commodity",
            json!({
                "format": text("an amount showing its style, with a decimal mark: \"1.00 HOUSE\", \"$1,000.00\"")
            }),
            &["format"]
        ),
        variant(
            "kind",
            "add_prices",
            json!({
                "commodity": text("the commodity priced, e.g. HOUSE"),
                "prices": {"type": "array", "minItems": 1, "items": {
                    "type": "object",
                    "properties": {"date": date(), "price": text("one unit's value with its currency, e.g. \"$410,000.00\"")},
                    "required": ["date", "price"],
                    "additionalProperties": false
                }}
            }),
            &["commodity", "prices"]
        ),
        variant(
            "kind",
            "bulk",
            json!({
                "query": text("an hledger query selecting the transactions, e.g. \"acct:expenses:coffee\""),
                "op": {"anyOf": bulk_ops}
            }),
            &["query", "op"]
        ),
        variant(
            "kind",
            "remove_account",
            json!({"account": text("a declared account nothing will post to after this proposal")}),
            &["account"]
        ),
        variant(
            "kind",
            "edit_line",
            json!({
                "file": text("as list_files shows it"),
                "line": {"type": "integer", "minimum": 1, "description": "the line number read_file or grep shows"},
                "old": text("the line's text now, exactly"),
                "new": text("its new text: a comment, blank or account directive; \"\" deletes the line")
            }),
            &["file", "line", "old", "new"]
        ),
    ]);
    let edits = if account_tags {
        let mut edits = edits;
        if let Json::Array(list) = &mut edits {
            list.push(variant(
                "kind",
                "set_account_tag",
                json!({
                    "account": {"type": "string"},
                    "name": text("the tag, e.g. type, track, unit, better"),
                    "value": text("leave out to remove the tag; no commas (space-separate a list)")
                }),
                &["account", "name"],
            ));
        }
        edits
    } else {
        edits
    };
    let terms = || json!({"type": "array", "items": {"type": "string"}, "description": "hledger query terms"});
    let invariants = json!([
        variant(
            "kind",
            "balance_unchanged",
            json!({
                "query": terms(),
                "monthly": {"type": "boolean"},
                "valuation": {"type": "string", "enum": ["cost", "market"]},
                "depth": {"type": "integer", "minimum": 1, "description": "roll subaccounts up to this depth first"}
            }),
            &["query"]
        ),
        variant(
            "kind",
            "register_unchanged",
            json!({"query": terms()}),
            &["query"]
        ),
        variant(
            "kind",
            "transaction_count",
            json!({"delta": {"type": "integer"}}),
            &["delta"]
        ),
        variant(
            "kind",
            "only_accounts_touched",
            json!({
                "accounts": {"type": "array", "items": {"type": "string"}, "description": "names (covering subaccounts) or prefix*"}
            }),
            &["accounts"]
        ),
    ]);
    json!({
        "type": "object",
        "properties": {
            "title": text("a short title for the user"),
            "rationale": text("why, in a sentence or two"),
            "edits": {"type": "array", "minItems": 1, "items": {"anyOf": edits},
                "description": "Use one bulk edit for a change to many transactions."},
            "invariants": {"type": "array", "items": {"anyOf": invariants},
                "description": "What must NOT change, checked by {app}. Only claim what this change truly leaves alone."}
        },
        "required": ["title", "rationale", "edits"],
        "additionalProperties": false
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
pub(super) async fn stage(
    ctx: &ToolContext,
    input: &ProposalInput,
    tool: &str,
) -> Result<Staged, ToolError> {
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
pub(super) fn record(
    ctx: &ToolContext,
    input: ProposalInput,
    staged: Staged,
) -> (String, ToolOutput) {
    record_with(ctx, input, staged, None)
}

/// [`record`], for a host proposal that writes whole files too.
pub(crate) fn record_with(
    ctx: &ToolContext,
    input: ProposalInput,
    staged: Staged,
    host_part: Option<std::sync::Arc<crate::files::FileProposal>>,
) -> (String, ToolOutput) {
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
            let mark = match (check.ok, check.note) {
                (Some(true), _) => "pass",
                (Some(false), _) => "FAIL",
                (None, true) => "NOTE",
                (None, false) => "not run",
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
    let next = next_step(approvable, &staged.checks);
    let id = ctx.session.add_proposal(input, staged, host_part);
    ctx.session.log(EventBody::Proposal {
        id: id.clone(),
        title: title.clone(),
        approvable,
        files,
        failed: failed.clone(),
    });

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

/// What the model should do after staging. A failed built-in check (parse,
/// balance, hledger, untouched transactions) means the edits are wrong. When
/// only the model's own invariants fail, either the edits or the invariant
/// is wrong, and it must decide which: a common miss is an invariant that
/// claims something the change alters by design.
fn next_step(approvable: bool, checks: &[proposal::Check]) -> &'static str {
    let failed = |declared: bool| {
        checks
            .iter()
            .any(|check| check.ok == Some(false) && check.declared == declared)
    };
    if approvable {
        "It is shown to the user with its diff. Nothing is written until they approve it. Don't \
         claim it is done."
    } else if failed(false) {
        "It can't be approved while a check fails. Read each FAIL above, change only the edits \
         it names, and call revise_proposal with this id and the whole corrected proposal."
    } else {
        "It can't be approved: only invariants you declared failed. An invariant states what the \
         change must NOT alter, so decide which is wrong. If the edits do what the user asked \
         and the invariant claims something this change alters by design (moving amounts between \
         accounts changes both balances; turning an account into a priced commodity changes its \
         market value but not its cost), narrow it (a query without the moved accounts, or depth \
         to roll subaccounts up) or drop it, and say why in the rationale. If the edits changed \
         what they shouldn't, fix the edits. Then call revise_proposal with this id and the \
         whole proposal."
    }
}

#[derive(Default)]
pub(crate) struct ProposeChanges {
    /// Offer `set_account_tag` (Reporter's account setup).
    pub(crate) account_tags: bool,
}

#[async_trait]
impl Tool for ProposeChanges {
    fn name(&self) -> &'static str {
        "propose_changes"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose a change to the books as typed edits. {app} stages it on a copy, checks it \
         (parses, balances, hledger check, nothing else changed, and your invariants) and shows \
         the user a diff. Nothing is written unless the user approves. Declare invariants for \
         anything that must not change."
    }
    fn schema(&self) -> Json {
        input_schema_for(self.account_tags)
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let input = parse_input(arguments, self.name())?;
        let staged = stage(ctx, &input, self.name()).await?;
        Ok(record(ctx, input, staged).1)
    }
}

#[derive(Default)]
pub(crate) struct ReviseProposal {
    /// As [`ProposeChanges::account_tags`].
    pub(crate) account_tags: bool,
}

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
            "properties": {"id": {"type": "string", "description": "e.g. p1"}, "proposal": input_schema_for(self.account_tags)},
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
        if let Some(files) = &old.files {
            let tool = files.stager.tool();
            return Err(ToolError(format!(
                "proposal {id} came from {tool}; call {tool} again with revises \"{}\"",
                old.id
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
    let from_csv = editor.journal().csv_data(&txn.source_file);
    let source = match from_csv {
        // It has no journal text of its own; what an entry of it would be.
        Some(_) => editor.render_transaction(txn.index).ok().flatten()?,
        None => editor.transaction_source(txn.index)?,
    };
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
        match from_csv.and_then(|data| data.rules.as_ref()) {
            Some(rules) => format!(
                "It can't be edited: it is made from that row of CSV data, by the rules in {}, \
                 each time the books are read. Changing it means changing one of those files.",
                rules.display()
            ),
            None => format!(
                "To name it in an edit: \"index\": {index}, \"date\": {}, \"description\": {}.",
                Json::from(txn.date.as_str()),
                Json::from(txn.description.trim())
            ),
        },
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
            let mut guard = state
                .lock_editor()
                .map_err(|_| ToolError("the books can't be read right now".to_string()))?;
            let editor = crate::host::bound(&*state, &mut guard)
                .map_err(|_| ToolError("these books can't be edited here".to_string()))?;
            show_transaction(editor, index).ok_or_else(|| {
                ToolError(format!(
                    "there is no transaction #{index}; find it with transactions"
                ))
            })
        })
        .await?;
        let text = ctx.state.redact(&text);
        Ok(ToolOutput {
            content: super::clip(&text, ctx.budget.max_bytes).0,
            summary: format!("transaction #{index}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of JSON Schema the proposal schema uses, enough to hold it
    /// to the examples the error messages show.
    fn conforms(schema: &Json, value: &Json, at: &str) -> Result<(), String> {
        if let Some(options) = schema["anyOf"].as_array() {
            return options
                .iter()
                .any(|option| conforms(option, value, at).is_ok())
                .then_some(())
                .ok_or_else(|| format!("{at}: no variant takes {value}"));
        }
        if let Some(allowed) = schema["enum"].as_array()
            && !allowed.contains(value)
        {
            return Err(format!("{at}: {value} not in {allowed:?}"));
        }
        let typed = match schema["type"].as_str() {
            Some("object") => value.is_object(),
            Some("array") => value.is_array(),
            Some("string") => value.is_string(),
            Some("integer") => value.is_i64() || value.is_u64(),
            Some("boolean") => value.is_boolean(),
            _ => true,
        };
        if !typed {
            return Err(format!("{at}: {value} is not {}", schema["type"]));
        }
        if let Some(object) = value.as_object() {
            for key in schema["required"].as_array().into_iter().flatten() {
                let key = key.as_str().expect("names");
                if !object.contains_key(key) {
                    return Err(format!("{at}: missing {key}"));
                }
            }
            for (key, item) in object {
                match schema["properties"].get(key) {
                    Some(property) => conforms(property, item, &format!("{at}.{key}"))?,
                    None if schema["additionalProperties"] == false => {
                        return Err(format!("{at}: unexpected {key}"));
                    }
                    None => {}
                }
            }
        }
        if let (Some(items), Some(schema)) = (value.as_array(), schema.get("items")) {
            for (n, item) in items.iter().enumerate() {
                conforms(schema, item, &format!("{at}[{n}]"))?;
            }
        }
        Ok(())
    }

    #[test]
    fn the_schema_takes_every_example_shape_and_has_no_others() {
        use crate::proposal::input::{BULK_OPS, INVARIANTS, KINDS, OPS};
        let schema = input_schema();
        let parse = |shape: &str| serde_json::from_str::<Json>(shape).expect("an example");
        let proposal = |edit: Json, invariant: Option<Json>| json!({"title": "t", "rationale": "r", "edits": [edit], "invariants": invariant.into_iter().collect::<Vec<_>>()});
        let check = |value: Json| conforms(&schema, &value, "proposal").expect("conforms");
        for (_, shape) in KINDS {
            check(proposal(parse(shape), None));
        }
        for (_, shape) in OPS {
            check(proposal(
                json!({"kind": "edit_transaction", "index": 1, "date": "2026-01-01", "description": "d", "ops": [parse(shape)]}),
                None,
            ));
        }
        for (_, shape) in BULK_OPS {
            check(proposal(
                json!({"kind": "bulk", "query": "acct:x", "op": parse(shape)}),
                None,
            ));
        }
        for (_, shape) in INVARIANTS {
            check(proposal(parse(KINDS[0].1), Some(parse(shape))));
        }
        // Wrong shapes the models really sent are refused.
        let wrong = proposal(
            json!({"kind": "edit_transaction", "index": 1, "date": "2026-01-01", "description": "d",
                   "ops": [{"op": "replace_postings", "posting": 2, "with": []}]}),
            None,
        );
        assert!(conforms(&schema, &wrong, "p").is_err());
        let variants = |path: &str| {
            schema
                .pointer(path)
                .and_then(Json::as_array)
                .map_or(0, Vec::len)
        };
        assert_eq!(variants("/properties/edits/items/anyOf"), KINDS.len());
        assert_eq!(
            variants("/properties/edits/items/anyOf/1/properties/ops/items/anyOf"),
            OPS.len()
        );
        assert_eq!(
            variants("/properties/edits/items/anyOf/6/properties/op/anyOf"),
            BULK_OPS.len()
        );
        assert_eq!(
            variants("/properties/invariants/items/anyOf"),
            INVARIANTS.len()
        );
    }

    #[test]
    fn a_failed_invariant_alone_asks_which_is_wrong() {
        let check = |ok: bool, declared: bool| proposal::Check {
            name: "c".into(),
            ok: Some(ok),
            detail: String::new(),
            declared,
            note: false,
        };
        assert!(next_step(true, &[check(true, false)]).starts_with("It is shown to the user"));
        // A built-in failure: the edits are wrong, whatever else failed.
        let edits = next_step(false, &[check(false, false), check(false, true)]);
        assert!(edits.contains("change only the edits"), "{edits}");
        // Only the model's own invariant: it decides which side is wrong.
        let own = next_step(false, &[check(true, false), check(false, true)]);
        assert!(
            own.contains("only invariants you declared failed") && own.contains("by design"),
            "{own}"
        );
    }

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

    #[test]
    fn an_entry_made_from_csv_data_shows_that_it_cannot_be_edited() {
        let folder = tempfile::tempdir().expect("temp dir");
        for (name, text) in [
            ("main.journal", "include bank.csv\n"),
            ("bank.csv", "2026-01-03,cafe,-4.50\n"),
            (
                "bank.csv.rules",
                "fields date, description, amount\ncurrency $\naccount1 assets:bank\n",
            ),
        ] {
            std::fs::write(folder.path().join(name), text).expect("writes");
        }
        let editor =
            ledgeline_core::JournalEditor::open(folder.path().join("main.journal")).expect("opens");
        let text = show_transaction(&editor, 1).expect("found");
        assert!(
            text.contains("bank.csv, line 1.\nIt can't be edited"),
            "{text}"
        );
        assert!(text.contains("bank.csv.rules"), "{text}");
        assert!(!text.contains("To name it"), "{text}");
        assert!(text.contains("2026-01-03 cafe\n    assets:bank"), "{text}");
    }
}
