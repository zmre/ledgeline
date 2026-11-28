//! Shortcut proposal tools: the three changes asked for most, each in a flat
//! shape a small model gets right first time. Ledgeline builds the full
//! proposal from it (posting positions, the account declarations hledger's
//! accounts check needs, and invariants that hold by construction), then
//! stages and checks it exactly like `propose_changes`. Nothing is written
//! until the user approves.

use async_trait::async_trait;
use ledgeline_core::Journal;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::propose::{posting, record, stage, text};
use super::{Tool, ToolContext, ToolError, ToolOutput};
use crate::ai::config::Tier;
use crate::ai::proposal::{
    self, EditInput, InvariantInput, OpInput, PostingInput, ProposalInput, StageError,
};

/// The books as they are now, read on the blocking pool.
async fn books(ctx: &ToolContext) -> Result<std::sync::Arc<Journal>, ToolError> {
    let state = ctx.state.clone();
    super::books::blocking(move || {
        proposal::current_editor(&state)
            .map(|editor| editor.journal().clone())
            .map_err(|error| match error {
                StageError::Edits(message) | StageError::Unavailable(message) => ToolError(message),
            })
    })
    .await
}

/// Stage `input`, keep it, and answer as `propose_changes` does.
async fn propose(
    ctx: &ToolContext,
    input: ProposalInput,
    tool: &str,
) -> Result<ToolOutput, ToolError> {
    let staged = stage(ctx, &input, tool).await?;
    Ok(record(ctx, input, staged).1)
}

/// Every account the books name: declared, or posted to.
fn known_accounts(books: &Journal) -> std::collections::BTreeSet<&str> {
    books
        .accounts
        .iter()
        .map(|d| d.name.0.as_str())
        .chain(
            books
                .transactions
                .iter()
                .flat_map(|t| t.postings.iter().map(|p| p.account.0.as_str())),
        )
        .collect()
}

/// The declarations a change from `source` to `target` accounts needs when
/// the books declare their accounts (hledger's accounts check refuses an
/// undeclared one): each target not yet declared, typed as its source is.
/// Books that declare nothing get nothing.
fn declarations(books: &Journal, pairs: &[(String, String)]) -> Vec<EditInput> {
    if books.accounts.is_empty() {
        return Vec::new();
    }
    let declared = |name: &str| books.accounts.iter().any(|d| d.name.0 == name);
    let type_of = |name: &str| {
        books
            .accounts
            .iter()
            .find(|d| d.name.0 == name)
            .and_then(|d| d.tags.iter().find(|(key, _)| key == "type"))
            .map(|(_, value)| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let mut seen = std::collections::BTreeSet::new();
    pairs
        .iter()
        .filter(|(_, target)| !declared(target) && seen.insert(target.clone()))
        .map(|(source, target)| EditInput::DeclareAccount {
            account: target.clone(),
            account_type: type_of(source),
        })
        .collect()
}

fn rationale(given: Option<String>, otherwise: String) -> String {
    given
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .unwrap_or(otherwise)
}

fn arguments<T: serde::de::DeserializeOwned>(
    arguments: Json,
    example: &str,
) -> Result<T, ToolError> {
    super::args(arguments)
        .map_err(|ToolError(error)| ToolError(format!("{error}. Expected, e.g.: {example}")))
}

// ---------------------------------------------------------------------------

pub(crate) struct ProposeAddTransaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddArgs {
    date: String,
    description: String,
    postings: Vec<PostingInput>,
    #[serde(default)]
    comment: Option<String>,
    /// Accounts the user asked to create; any other unknown name is refused.
    #[serde(default)]
    new_accounts: Vec<String>,
    #[serde(default)]
    rationale: Option<String>,
}

const ADD_EXAMPLE: &str = r#"{"date": "2026-03-28", "description": "Bean There", "postings": [{"account": "expenses:coffee", "amount": "$23.40"}, {"account": "liabilities:card"}]}"#;

/// The proposal for one new transaction: unknown accounts are refused unless
/// the user asked for them (then they are declared, when the books declare).
fn add_transaction(books: &Journal, args: AddArgs) -> Result<ProposalInput, String> {
    let known = known_accounts(books);
    let new: Vec<&str> = args.new_accounts.iter().map(|a| a.trim()).collect();
    let unknown: Vec<&str> = args
        .postings
        .iter()
        .map(|p| p.account.trim())
        .filter(|a| !known.contains(a) && !new.contains(a))
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "the books have no account {}. Check the name with the accounts tool; if the user \
             asked for a new account, list it in new_accounts.",
            unknown
                .iter()
                .map(|a| format!("\"{a}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let created: Vec<(String, String)> = new
        .iter()
        .filter(|a| !known.contains(*a))
        .map(|a| (String::new(), (*a).to_string()))
        .collect();
    let mut edits = declarations(books, &created);
    edits.push(EditInput::AddTransaction {
        date: args.date.clone(),
        description: args.description.clone(),
        postings: args.postings,
        comment: args.comment,
    });
    Ok(ProposalInput {
        title: format!("Add {} {}", args.date.trim(), args.description.trim()),
        rationale: rationale(args.rationale, "Requested by the user.".to_string()),
        edits,
        invariants: vec![InvariantInput::TransactionCount { delta: 1 }],
    })
}

#[async_trait]
impl Tool for ProposeAddTransaction {
    fn name(&self) -> &'static str {
        "propose_add_transaction"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose one new transaction. Ledgeline stages and checks it and shows the user a diff; \
         nothing is written unless they approve. Amounts are strings with their commodity; leave \
         the amount out on one posting to let hledger infer it. Accounts must exist unless \
         listed in new_accounts."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "date": text("YYYY-MM-DD"),
                "description": text("payee or description"),
                "postings": {"type": "array", "minItems": 2, "items": posting()},
                "comment": {"type": "string"},
                "new_accounts": {"type": "array", "items": {"type": "string"}, "description": "accounts the user asked to create"},
                "rationale": text("why, in a sentence (optional)")
            },
            "required": ["date", "description", "postings"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let args: AddArgs = self::arguments(arguments, ADD_EXAMPLE)?;
        let input = add_transaction(&*books(ctx).await?, args).map_err(ToolError)?;
        propose(ctx, input, self.name()).await
    }
}

// ---------------------------------------------------------------------------

pub(crate) struct ProposeRecategorize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    index: u32,
    date: String,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecategorizeArgs {
    transactions: Vec<Named>,
    from: String,
    to: String,
    #[serde(default)]
    rationale: Option<String>,
}

const RECATEGORIZE_EXAMPLE: &str = r#"{"transactions": [{"index": 12, "date": "2026-03-14", "description": "Apple"}], "from": "expenses:apple", "to": "expenses:software"}"#;

/// The most transactions one recategorize names; more is a bulk edit.
const MAX_RECATEGORIZE: usize = 100;

/// The proposal moving each named transaction's `from` postings to `to`.
fn recategorize(books: &Journal, args: RecategorizeArgs) -> Result<ProposalInput, String> {
    let (from, to) = (args.from.trim().to_string(), args.to.trim().to_string());
    if args.transactions.is_empty() || args.transactions.len() > MAX_RECATEGORIZE {
        return Err(format!(
            "name 1 to {MAX_RECATEGORIZE} transactions; to move every posting of an account, use \
             propose_rename_account"
        ));
    }
    if from == to {
        return Err("from and to are the same account".to_string());
    }
    let mut problems = Vec::new();
    let mut edits = declarations(books, &[(from.clone(), to.clone())]);
    for named in &args.transactions {
        let Some(txn) = books.transactions.iter().find(|t| t.index.0 == named.index) else {
            problems.push(format!(
                "there is no transaction #{}; find it with transactions",
                named.index
            ));
            continue;
        };
        let ops: Vec<OpInput> = proposal::written(txn)
            .filter(|(_, p)| p.account.0 == from)
            .map(|(position, _)| OpInput::SetPostingAccount {
                posting: position,
                account: to.clone(),
            })
            .collect();
        if ops.is_empty() {
            problems.push(format!(
                "transaction #{} has no posting to {from}; its accounts are {}",
                named.index,
                proposal::written(txn)
                    .map(|(_, p)| p.account.0.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        }
        edits.push(EditInput::EditTransaction {
            index: named.index,
            date: named.date.clone(),
            description: named.description.clone(),
            ops,
        });
    }
    if !problems.is_empty() {
        return Err(proposal::input::listed(problems));
    }
    let count = args.transactions.len();
    Ok(ProposalInput {
        title: if count == 1 {
            format!("Recategorize one transaction from {from} to {to}")
        } else {
            format!("Recategorize {count} transactions from {from} to {to}")
        },
        rationale: rationale(
            args.rationale,
            format!("Move these postings from {from} to {to}."),
        ),
        edits,
        invariants: vec![
            InvariantInput::TransactionCount { delta: 0 },
            InvariantInput::OnlyAccountsTouched {
                accounts: vec![from, to],
            },
        ],
    })
}

#[async_trait]
impl Tool for ProposeRecategorize {
    fn name(&self) -> &'static str {
        "propose_recategorize"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose moving the postings to one account (from) onto another (to) in the named \
         transactions: name each by index, date and description as transactions shows them. \
         Ledgeline finds the postings, declares the new account if the books declare theirs, \
         stages and checks the change, and shows the user a diff; nothing is written unless \
         they approve."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "transactions": {"type": "array", "minItems": 1, "items": {
                    "type": "object",
                    "properties": {
                        "index": {"type": "integer", "minimum": 1, "description": "tindex"},
                        "date": text("its current date, YYYY-MM-DD"),
                        "description": text("its current description, exactly")
                    },
                    "required": ["index", "date", "description"],
                    "additionalProperties": false
                }},
                "from": text("the account the postings are in now"),
                "to": text("the account they should be in"),
                "rationale": text("why, in a sentence (optional)")
            },
            "required": ["transactions", "from", "to"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let args: RecategorizeArgs = self::arguments(arguments, RECATEGORIZE_EXAMPLE)?;
        let input = recategorize(&*books(ctx).await?, args).map_err(ToolError)?;
        propose(ctx, input, self.name()).await
    }
}

// ---------------------------------------------------------------------------

pub(crate) struct ProposeRenameAccount;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameArgs {
    from: String,
    to: String,
    #[serde(default)]
    rationale: Option<String>,
}

const RENAME_EXAMPLE: &str = r#"{"from": "expenses:coffee", "to": "expenses:dining:coffee"}"#;

/// The proposal renaming `from` (and its subaccounts) everywhere.
fn rename_account(books: &Journal, args: RenameArgs) -> Result<ProposalInput, String> {
    let (from, to) = (args.from.trim().to_string(), args.to.trim().to_string());
    if from == to {
        return Err("from and to are the same account".to_string());
    }
    if proposal::under(&to, &from) {
        // `a` to `a:b` would rename `a:b` to `a:b:b` as well.
        return Err(format!(
            "{to} is under {from}; rename into a sibling or parent instead"
        ));
    }
    let known = known_accounts(books);
    if !known.iter().any(|a| proposal::under(a, &from)) {
        return Err(format!(
            "the books have no account {from}; check the name with the accounts tool"
        ));
    }
    // Every declared account under `from` is declared again under `to`.
    let pairs: Vec<(String, String)> = std::iter::once((from.clone(), to.clone()))
        .chain(
            books
                .accounts
                .iter()
                .map(|d| d.name.0.as_str())
                .filter(|name| proposal::under(name, &from))
                .map(|name| (name.to_string(), format!("{to}{}", &name[from.len()..]))),
        )
        .collect();
    let mut edits = declarations(books, &pairs);
    edits.push(EditInput::Bulk {
        query: format!("acct:{}", regex::escape(&from)),
        op: proposal::BulkOp::RenameAccount {
            from: from.clone(),
            to: to.clone(),
        },
    });
    let top = |name: &str| name.split(':').next().unwrap_or_default().to_string();
    let mut invariants = vec![
        InvariantInput::TransactionCount { delta: 0 },
        InvariantInput::OnlyAccountsTouched {
            accounts: vec![from.clone(), to.clone()],
        },
    ];
    if top(&from) == top(&to) {
        // Within one top-level account, its total can't change.
        invariants.push(InvariantInput::BalanceUnchanged {
            query: vec![format!("^{}(:|$)", regex::escape(&top(&from)))],
            monthly: true,
            valuation: None,
            depth: Some(1),
        });
    }
    Ok(ProposalInput {
        title: format!("Rename {from} to {to}"),
        rationale: rationale(args.rationale, format!("Rename {from} to {to} everywhere.")),
        edits,
        invariants,
    })
}

#[async_trait]
impl Tool for ProposeRenameAccount {
    fn name(&self) -> &'static str {
        "propose_rename_account"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose renaming an account (and its subaccounts) in every transaction. Ledgeline \
         declares the new names if the books declare theirs, stages and checks the change, and \
         shows the user a diff; nothing is written unless they approve."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "from": text("the account's current full name"),
                "to": text("its new full name"),
                "rationale": text("why, in a sentence (optional)")
            },
            "required": ["from", "to"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let args: RenameArgs = self::arguments(arguments, RENAME_EXAMPLE)?;
        let input = rename_account(&*books(ctx).await?, args).map_err(ToolError)?;
        propose(ctx, input, self.name()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOKS: &str = "\
commodity $1,000.00
account assets:bank  ; type: A
account liabilities:card  ; type: L
account expenses:apple  ; type: X
account expenses:coffee  ; type: X
account expenses:coffee:beans  ; type: X

2026-03-14 Apple
    liabilities:card  -$30.21
    expenses:apple

2026-03-20 Bean There
    expenses:coffee  $4.50
    expenses:coffee:beans  $12.00
    liabilities:card
";

    fn books() -> Journal {
        ledgeline_core::parse_journal(BOOKS, "t").expect("parses")
    }

    fn json<T: serde::de::DeserializeOwned>(value: Json) -> T {
        serde_json::from_value(value).expect("arguments")
    }

    /// Whatever a shortcut builds must expand against the books.
    fn expands(books: &Journal, input: &ProposalInput) {
        let edits: Vec<&EditInput> = input.edits.iter().collect();
        proposal::expand(books, &edits).expect("expands");
    }

    #[test]
    fn recategorize_finds_the_posting_and_declares_the_new_account() {
        let input = recategorize(
            &books(),
            json(
                json!({"transactions": [{"index": 1, "date": "2026-03-14", "description": "Apple"}],
                        "from": "expenses:apple", "to": "expenses:software"}),
            ),
        )
        .expect("built");
        assert_eq!(
            input.edits,
            [
                EditInput::DeclareAccount {
                    account: "expenses:software".into(),
                    account_type: Some("X".into())
                },
                EditInput::EditTransaction {
                    index: 1,
                    date: "2026-03-14".into(),
                    description: "Apple".into(),
                    ops: vec![OpInput::SetPostingAccount {
                        posting: 1,
                        account: "expenses:software".into()
                    }],
                },
            ]
        );
        expands(&books(), &input);
        let error = recategorize(
            &books(),
            json(json!({"transactions": [{"index": 2, "date": "2026-03-20", "description": "Bean There"}, {"index": 9, "date": "x", "description": "y"}],
                        "from": "expenses:apple", "to": "expenses:software"})),
        )
        .expect_err("two problems");
        assert_eq!(
            error,
            "- transaction #2 has no posting to expenses:apple; its accounts are expenses:coffee, \
             expenses:coffee:beans, liabilities:card\n\
             - there is no transaction #9; find it with transactions"
        );
    }

    #[test]
    fn rename_moves_subaccounts_and_declares_each() {
        let input = rename_account(
            &books(),
            json(json!({"from": "expenses:coffee", "to": "expenses:dining:coffee"})),
        )
        .expect("built");
        let declared: Vec<&str> = input
            .edits
            .iter()
            .filter_map(|e| match e {
                EditInput::DeclareAccount { account, .. } => Some(account.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            declared,
            ["expenses:dining:coffee", "expenses:dining:coffee:beans"]
        );
        assert!(matches!(
            input.edits.last(),
            Some(EditInput::Bulk { query, .. }) if query == "acct:expenses:coffee"
        ));
        assert!(
            input
                .invariants
                .iter()
                .any(|i| matches!(i, InvariantInput::BalanceUnchanged { depth: Some(1), .. }))
        );
        expands(&books(), &input);
        assert!(
            rename_account(
                &books(),
                json(json!({"from": "expenses:tea", "to": "expenses:x"}))
            )
            .expect_err("unknown")
            .contains("no account expenses:tea")
        );
        assert!(
            rename_account(
                &books(),
                json(json!({"from": "expenses", "to": "expenses:old"}))
            )
            .expect_err("under itself")
            .contains("is under")
        );
    }

    #[test]
    fn add_refuses_unknown_accounts_unless_asked_for() {
        let args = |new: Json| {
            json::<AddArgs>(json!({"date": "2026-03-28", "description": "Bean There",
                "postings": [{"account": "expenses:cofee", "amount": "$23.40"}, {"account": "liabilities:card"}],
                "new_accounts": new}))
        };
        let error = add_transaction(&books(), args(json!([]))).expect_err("a typo");
        assert!(
            error.starts_with("the books have no account \"expenses:cofee\""),
            "{error}"
        );
        let input = add_transaction(&books(), args(json!(["expenses:cofee"]))).expect("asked for");
        assert!(matches!(
            &input.edits[0],
            EditInput::DeclareAccount { account, account_type: None } if account == "expenses:cofee"
        ));
        assert_eq!(
            input.invariants,
            [InvariantInput::TransactionCount { delta: 1 }]
        );
        expands(&books(), &input);
    }
}
