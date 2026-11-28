//! Reading a proposal from what a model sent.
//!
//! Local models get the shapes nearly right. Two slips are unambiguous and
//! forgiven: `posting` for `postings` (and the reverse, for one posting), a
//! single number where a list of one was meant, and a whole number where an
//! amount or price string was meant (its decimal text is exact). Nothing else
//! is guessed. Every other problem is reported per edit and op — what was
//! received, and the exact shape that was expected — and every edit is
//! checked, so one reply can fix them all.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value as Json};

use super::{BulkOp, EditInput, InvariantInput, OpInput, ProposalInput};

/// Each edit kind, with a complete example of its shape.
pub(crate) const KINDS: &[(&str, &str)] = &[
    (
        "add_transaction",
        r#"{"kind": "add_transaction", "date": "2026-03-15", "description": "Grocer", "postings": [{"account": "expenses:food", "amount": "$12.50"}, {"account": "assets:bank"}]}"#,
    ),
    (
        "edit_transaction",
        r#"{"kind": "edit_transaction", "index": 12, "date": "2026-03-14", "description": "Apple", "ops": [{"op": "set_posting_account", "posting": 1, "account": "expenses:software"}]}"#,
    ),
    (
        "delete_transaction",
        r#"{"kind": "delete_transaction", "index": 12, "date": "2026-03-14", "description": "Apple"}"#,
    ),
    (
        "declare_account",
        r#"{"kind": "declare_account", "account": "expenses:software", "type": "X"}"#,
    ),
    (
        "declare_commodity",
        r#"{"kind": "declare_commodity", "format": "1.00 HOUSE"}"#,
    ),
    (
        "add_prices",
        r#"{"kind": "add_prices", "commodity": "HOUSE", "prices": [{"date": "2026-01-01", "price": "$500,000.00"}]}"#,
    ),
    (
        "bulk",
        r#"{"kind": "bulk", "query": "acct:expenses:coffee", "op": {"op": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"}}"#,
    ),
];

/// Each `edit_transaction` op, with an example.
pub(crate) const OPS: &[(&str, &str)] = &[
    (
        "set_description",
        r#"{"op": "set_description", "value": "Apple Store"}"#,
    ),
    ("set_date", r#"{"op": "set_date", "value": "2026-03-15"}"#),
    ("set_status", r#"{"op": "set_status", "value": "cleared"}"#),
    (
        "set_posting_account",
        r#"{"op": "set_posting_account", "posting": 1, "account": "expenses:software"}"#,
    ),
    (
        "set_tag",
        r#"{"op": "set_tag", "name": "project", "value": "kitchen"}"#,
    ),
    (
        "set_comment",
        r#"{"op": "set_comment", "value": "paid by Sam"}"#,
    ),
    (
        "replace_postings",
        r#"{"op": "replace_postings", "postings": [1], "with": [{"account": "expenses:icloud", "amount": "$2.99"}, {"account": "expenses:movies", "amount": "$27.22"}]}"#,
    ),
];

/// Each `bulk` op, with an example.
pub(crate) const BULK_OPS: &[(&str, &str)] = &[
    (
        "rename_account",
        r#"{"op": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"}"#,
    ),
    ("set_tag", r#"{"op": "set_tag", "name": "project"}"#),
    ("delete", r#"{"op": "delete"}"#),
    (
        "move_amount_into_price",
        r#"{"op": "move_amount_into_price", "commodity": "HOUSE", "value_accounts": ["assets:home:cost", "assets:home:unrealized"], "units": 1}"#,
    ),
];

/// Each invariant kind, with an example.
pub(crate) const INVARIANTS: &[(&str, &str)] = &[
    (
        "balance_unchanged",
        r#"{"kind": "balance_unchanged", "query": ["assets"], "monthly": true, "valuation": "market", "depth": 1}"#,
    ),
    (
        "register_unchanged",
        r#"{"kind": "register_unchanged", "query": ["liabilities:card"]}"#,
    ),
    (
        "transaction_count",
        r#"{"kind": "transaction_count", "delta": -3}"#,
    ),
    (
        "only_accounts_touched",
        r#"{"kind": "only_accounts_touched", "accounts": ["assets:home", "equity:*unrealized"]}"#,
    ),
];

const TOP_KEYS: [&str; 4] = ["title", "rationale", "edits", "invariants"];

/// The most problems one answer lists.
const MAX_PROBLEMS: usize = 10;

/// Read a proposal from a tool call's arguments (already a JSON value; see
/// [`super::super::tools::args`] for the string form). `Err` lists every
/// problem found, one per line, each naming its edit and op.
pub(crate) fn read_input(arguments: Json) -> Result<ProposalInput, String> {
    let Json::Object(mut top) = arguments else {
        return Err(format!(
            "the proposal must be a JSON object with {}",
            TOP_KEYS.join(", ")
        ));
    };
    let mut problems = Vec::new();
    let unknown: Vec<&String> = top
        .keys()
        .filter(|key| !TOP_KEYS.contains(&key.as_str()))
        .collect();
    if !unknown.is_empty() {
        problems.push(format!(
            "the proposal has unknown key(s) {}; it takes only {}",
            quote_all(unknown),
            TOP_KEYS.join(", ")
        ));
    }
    let text = |top: &mut Map<String, Json>, key: &str, problems: &mut Vec<String>| match top
        .remove(key)
    {
        Some(Json::String(text)) => text,
        Some(other) => {
            problems.push(format!(
                "\"{key}\" must be a string, not {}",
                type_of(&other)
            ));
            String::new()
        }
        None => {
            problems.push(format!("the proposal needs a \"{key}\" (a short string)"));
            String::new()
        }
    };
    let title = text(&mut top, "title", &mut problems);
    let rationale = text(&mut top, "rationale", &mut problems);

    let edits = match top.remove("edits") {
        Some(Json::Array(edits)) if !edits.is_empty() => {
            let total = edits.len();
            edits
                .into_iter()
                .enumerate()
                .filter_map(|(at, edit)| read_edit(at + 1, total, edit, &mut problems))
                .collect()
        }
        Some(Json::Array(_)) | None => {
            problems.push(format!(
                "the proposal needs \"edits\": a list of at least one edit, e.g. [{}]",
                example(KINDS, "edit_transaction")
            ));
            Vec::new()
        }
        Some(other) => {
            problems.push(format!(
                "\"edits\" must be a list of edits, not {}",
                type_of(&other)
            ));
            Vec::new()
        }
    };

    let invariants = match top.remove("invariants") {
        None | Some(Json::Null) => Vec::new(),
        Some(Json::Array(items)) => items
            .into_iter()
            .enumerate()
            .filter_map(|(at, item)| {
                tagged::<InvariantInput>(
                    &format!("invariant {}", at + 1),
                    "kind",
                    INVARIANTS,
                    item,
                    &mut problems,
                )
            })
            .collect(),
        Some(other) => {
            problems.push(format!(
                "\"invariants\" must be a list, not {}",
                type_of(&other)
            ));
            Vec::new()
        }
    };

    if problems.is_empty() {
        Ok(ProposalInput {
            title,
            rationale,
            edits,
            invariants,
        })
    } else {
        Err(listed(problems))
    }
}

/// One edit, or `None` with its problems recorded.
fn read_edit(n: usize, total: usize, edit: Json, problems: &mut Vec<String>) -> Option<EditInput> {
    let what = format!("edit {n} of {total}");
    let Json::Object(mut edit) = edit else {
        problems.push(format!(
            "{what} is {}, not an edit object like {}",
            type_of(&edit),
            example(KINDS, "edit_transaction")
        ));
        return None;
    };
    let kind = edit.get("kind").and_then(Json::as_str).map(str::to_string);
    match kind.as_deref() {
        Some("edit_transaction") => {
            if let Some(Json::Array(ops)) = edit.get_mut("ops") {
                ops.iter_mut().for_each(forgive_op);
            }
        }
        Some("add_transaction") => forgive_postings(edit.get_mut("postings")),
        Some("add_prices") => {
            if let Some(Json::Array(prices)) = edit.get_mut("prices") {
                for price in prices {
                    if let Some(price) = price.as_object_mut().and_then(|p| p.get_mut("price")) {
                        forgive_number(price);
                    }
                }
            }
        }
        Some("bulk") => forgive_query(edit.get_mut("query")),
        _ => {}
    }
    let edit = Json::Object(edit);
    // An op that is wrong is named on its own, so the model fixes that op.
    let before = problems.len();
    match kind.as_deref() {
        Some("edit_transaction") => {
            if let Some(Json::Array(ops)) = edit.get("ops") {
                for (at, op) in ops.iter().enumerate() {
                    let _ = tagged::<OpInput>(
                        &format!("{what}, op {}", at + 1),
                        "op",
                        OPS,
                        op.clone(),
                        problems,
                    );
                }
            }
        }
        Some("bulk") => {
            if let Some(op) = edit.get("op") {
                let _ =
                    tagged::<BulkOp>(&format!("{what}, op"), "op", BULK_OPS, op.clone(), problems);
            }
        }
        _ => {}
    }
    if problems.len() > before {
        return None;
    }
    tagged::<EditInput>(&what, "kind", KINDS, edit, problems)
}

/// A value of an internally tagged enum (`tag` names its variant), or `None`
/// with a problem saying what was wrong and what was expected.
fn tagged<T: DeserializeOwned>(
    what: &str,
    tag: &str,
    shapes: &[(&str, &str)],
    value: Json,
    problems: &mut Vec<String>,
) -> Option<T> {
    let names = || {
        shapes
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some(object) = value.as_object() else {
        problems.push(format!(
            "{what} is {}, not an object; one of: {}",
            type_of(&value),
            names()
        ));
        return None;
    };
    let name = match object.get(tag) {
        Some(Json::String(name)) => name.clone(),
        _ => {
            // A known name under another key (`"type": "rename_account"`) is
            // pointed out, not moved: the model writes the key itself.
            let meant = object.iter().find_map(|(key, value)| {
                let value = value.as_str()?;
                let (_, shape) = shapes.iter().find(|(known, _)| *known == value)?;
                Some(format!(
                    " Did you mean \"{tag}\": \"{value}\" in place of \"{key}\"? Expected: {shape}"
                ))
            });
            problems.push(format!(
                "{what} has no \"{tag}\" (it has {}); \"{tag}\" is one of: {}.{}",
                keys(object),
                names(),
                meant.unwrap_or_default()
            ));
            return None;
        }
    };
    let Some((_, shape)) = shapes.iter().find(|(known, _)| *known == name) else {
        problems.push(format!(
            "{what}: \"{tag}\": \"{name}\" is not one; it is one of: {}",
            names()
        ));
        return None;
    };
    match serde_json::from_value::<T>(value.clone()) {
        Ok(parsed) => Some(parsed),
        Err(error) => {
            let error = error.to_string();
            let hint = if error.contains("floating point") {
                " Write amounts and prices as strings with their commodity, e.g. \"$2.99\" or \"194028.97 HOUSE\"."
            } else {
                ""
            };
            problems.push(format!(
                "{what} ({name}): {error}.{hint} It has {}. Expected: {shape}",
                keys(object)
            ));
            None
        }
    }
}

/// Forgive the unambiguous slips in one `edit_transaction` op.
fn forgive_op(op: &mut Json) {
    let Some(object) = op.as_object_mut() else {
        return;
    };
    match object.get("op").and_then(Json::as_str) {
        Some("replace_postings") => {
            if !object.contains_key("postings")
                && let Some(value) = object.remove("posting")
            {
                object.insert("postings".to_string(), value);
            }
            if let Some(single @ Json::Number(_)) = object.get("postings").cloned() {
                object.insert("postings".to_string(), Json::Array(vec![single]));
            }
            forgive_postings(object.get_mut("with"));
        }
        Some("set_posting_account") => {
            if !object.contains_key("posting")
                && let Some(value) = object.get("postings").cloned()
            {
                let single = match value {
                    Json::Number(_) => Some(value),
                    Json::Array(mut items) if items.len() == 1 => items.pop(),
                    _ => None,
                };
                if let Some(single) = single {
                    object.remove("postings");
                    object.insert("posting".to_string(), single);
                }
            }
        }
        _ => {}
    }
}

/// A bulk query sent as a list of hledger query terms (as invariants take
/// it) becomes the one query string those terms make, when that is exact:
/// no term has a space (which would need quoting).
fn forgive_query(query: Option<&mut Json>) {
    let Some(query) = query else {
        return;
    };
    let Json::Array(terms) = &*query else {
        return;
    };
    let terms: Option<Vec<&str>> = terms
        .iter()
        .map(|term| {
            term.as_str()
                .filter(|t| !t.is_empty() && !t.contains(char::is_whitespace))
        })
        .collect();
    if let Some(terms) = terms.filter(|terms| !terms.is_empty()) {
        *query = Json::String(terms.join(" "));
    }
}

/// Forgive whole-number amounts in a list of postings.
fn forgive_postings(postings: Option<&mut Json>) {
    if let Some(Json::Array(postings)) = postings {
        for posting in postings {
            if let Some(amount) = posting.as_object_mut().and_then(|p| p.get_mut("amount")) {
                forgive_number(amount);
            }
        }
    }
}

/// A whole number becomes its decimal text, exactly. A fraction is left for
/// the parse to refuse: JSON readers hold it as a binary float, which can't
/// say for sure which decimal the model wrote.
fn forgive_number(value: &mut Json) {
    if let Json::Number(number) = value
        && (number.is_i64() || number.is_u64())
    {
        *value = Json::String(number.to_string());
    }
}

fn example<'a>(shapes: &[(&str, &'a str)], name: &str) -> &'a str {
    shapes
        .iter()
        .find(|(known, _)| *known == name)
        .map_or("", |(_, shape)| shape)
}

fn keys(object: &Map<String, Json>) -> String {
    if object.is_empty() {
        "no keys".to_string()
    } else {
        format!("keys {}", quote_all(object.keys()))
    }
}

fn quote_all<'a>(names: impl IntoIterator<Item = &'a String>) -> String {
    names
        .into_iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn type_of(value: &Json) -> &'static str {
    match value {
        Json::Null => "null",
        Json::Bool(_) => "true/false",
        Json::Number(_) => "a number",
        Json::String(_) => "a string",
        Json::Array(_) => "a list",
        Json::Object(_) => "an object",
    }
}

/// `problems` as one message, at most [`MAX_PROBLEMS`] of them.
pub(crate) fn listed(problems: Vec<String>) -> String {
    let more = problems.len().saturating_sub(MAX_PROBLEMS);
    let mut lines: Vec<String> = problems
        .into_iter()
        .take(MAX_PROBLEMS)
        .map(|problem| format!("- {problem}"))
        .collect();
    if more > 0 {
        lines.push(format!("- …and {more} more"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit_transaction(ops: Json) -> Json {
        json!({"title": "t", "rationale": "r", "edits": [
            {"kind": "edit_transaction", "index": 16, "date": "2025-01-01", "description": "Opening Balance", "ops": ops}
        ]})
    }

    #[test]
    fn every_example_is_a_valid_shape() {
        for (name, shape) in KINDS {
            let edit: Json = serde_json::from_str(shape).expect(name);
            serde_json::from_value::<EditInput>(edit).expect(name);
        }
        for (name, shape) in OPS {
            serde_json::from_value::<OpInput>(serde_json::from_str(shape).expect(name))
                .expect(name);
        }
        for (name, shape) in BULK_OPS {
            serde_json::from_value::<BulkOp>(serde_json::from_str(shape).expect(name)).expect(name);
        }
        for (name, shape) in INVARIANTS {
            serde_json::from_value::<InvariantInput>(serde_json::from_str(shape).expect(name))
                .expect(name);
        }
    }

    #[test]
    fn posting_and_postings_are_forgiven_when_unambiguous() {
        let read = read_input(edit_transaction(json!([
            {"op": "replace_postings", "posting": 21, "with": [{"account": "a", "amount": 5}]},
        ])))
        .expect("forgiven");
        let EditInput::EditTransaction { ops, .. } = &read.edits[0] else {
            panic!("an edit_transaction");
        };
        assert_eq!(
            ops[0],
            OpInput::ReplacePostings {
                postings: vec![21],
                with: vec![super::super::PostingInput {
                    account: "a".into(),
                    amount: Some("5".into()),
                    comment: None,
                }],
            }
        );
        let read = read_input(edit_transaction(json!([
            {"op": "set_posting_account", "postings": [3], "account": "b"},
        ])))
        .expect("forgiven");
        let EditInput::EditTransaction { ops, .. } = &read.edits[0] else {
            panic!("an edit_transaction");
        };
        assert_eq!(
            ops[0],
            OpInput::SetPostingAccount {
                posting: 3,
                account: "b".into()
            }
        );
        // Two postings for one account is not a slip: refused, with the shape.
        let error = read_input(edit_transaction(json!([
            {"op": "set_posting_account", "postings": [3, 4], "account": "b"},
        ])))
        .expect_err("ambiguous");
        assert!(
            error.contains("edit 1 of 1, op 1 (set_posting_account)"),
            "{error}"
        );
        assert!(error.contains(r#""posting": 1, "account""#), "{error}");
    }

    #[test]
    fn a_bulk_query_list_is_its_terms_and_a_misplaced_tag_is_pointed_out() {
        // Both from a real eval run (gemma, propose-bulk-rename): it took
        // three refusals to get here.
        let proposal = |op: Json, query: Json| json!({"title": "t", "rationale": "r", "edits": [{"kind": "bulk", "query": query, "op": op}]});
        let rename = json!({"op": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"});
        let read =
            read_input(proposal(rename.clone(), json!(["expenses:coffee"]))).expect("forgiven");
        assert!(
            matches!(&read.edits[0], EditInput::Bulk { query, .. } if query == "expenses:coffee"),
            "{read:?}"
        );
        let read = read_input(proposal(
            rename.clone(),
            json!(["acct:expenses", "date:2026"]),
        ))
        .expect("forgiven");
        assert!(
            matches!(&read.edits[0], EditInput::Bulk { query, .. } if query == "acct:expenses date:2026")
        );
        // A term with a space would need quoting: not guessed.
        assert!(read_input(proposal(rename, json!(["desc:Bean There"]))).is_err());

        let error = read_input(proposal(
            json!({"type": "rename_account", "from": "expenses:coffee", "to": "expenses:dining:coffee"}),
            json!("expenses:coffee"),
        ))
        .expect_err("no op");
        assert!(
            error.contains(r#"edit 1 of 1, op has no "op" (it has keys "type", "from", "to")"#)
                && error.contains(r#"Did you mean "op": "rename_account" in place of "type"?"#)
                && error.contains(r#"Expected: {"op": "rename_account", "from""#),
            "{error}"
        );
    }

    #[test]
    fn a_fractional_amount_is_refused_with_how_to_write_it() {
        let error = read_input(edit_transaction(json!([
            {"op": "replace_postings", "postings": [2], "with": [{"account": "a", "amount": 194028.97}]},
        ])))
        .expect_err("a float");
        assert!(error.contains("as strings with their commodity"), "{error}");
    }

    #[test]
    fn every_problem_is_named_with_its_edit_and_op() {
        let error = read_input(json!({"title": "t", "rationale": "r", "edits": [
            {"kind": "declare_commodity", "format": "1.00 HOUSE"},
            {"kind": "edit_transaction", "index": 1, "date": "2025-01-01", "description": "x",
             "ops": [{"op": "set_status", "value": "cleared"}, {"op": "split_posting", "posting": 1}]},
            {"kind": "move_transaction", "index": 2},
            {"kind": "delete_transaction", "index": 3, "date": "2025-01-02"},
        ], "invariants": [{"kind": "balance_unchanged"}]}))
        .expect_err("four problems");
        let lines: Vec<&str> = error.lines().collect();
        assert_eq!(lines.len(), 4, "{error}");
        assert!(
            lines[0].contains("edit 2 of 4, op 2")
                && lines[0].contains("\"split_posting\" is not one")
                && lines[0].contains("replace_postings"),
            "{error}"
        );
        assert!(
            lines[1].contains("edit 3 of 4")
                && lines[1].contains("add_transaction, edit_transaction"),
            "{error}"
        );
        assert!(
            lines[2].contains("edit 4 of 4 (delete_transaction): missing field `description`")
                && lines[2].contains(r#"It has keys "kind", "index", "date""#)
                && lines[2].contains(r#"Expected: {"kind": "delete_transaction""#),
            "{error}"
        );
        assert!(
            lines[3].starts_with("- invariant 1 (balance_unchanged)"),
            "{error}"
        );
    }

    #[test]
    fn the_real_slip_names_the_op_and_shows_its_shape() {
        // From a real session with a local model: `posting` on a
        // replace_postings that also had `postings` is not forgiven (it is
        // not one slip but two keys), and the answer shows the shape.
        let error = read_input(edit_transaction(json!([
            {"op": "replace_postings", "postings": [21], "posting": 21, "with": []},
        ])))
        .expect_err("unknown field");
        assert!(
            error.contains("edit 1 of 1, op 1 (replace_postings): unknown field `posting`"),
            "{error}"
        );
        assert!(
            error.contains(r#"Expected: {"op": "replace_postings", "postings": [1]"#),
            "{error}"
        );
    }
}
