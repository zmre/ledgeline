//! `hledger print`: the transactions a query selects, whole, in date order.
//!
//! What hledger 2.0.99 does, checked 2026-12-19:
//!
//! - A transaction is printed whole when the query matches it as a whole
//!   ([`Query::matches_transaction`](crate::query::Query::matches_transaction)):
//!   `-b`/`-e`/`date:` against its own date, `-C`/`-P`/`-U` against its own
//!   mark, `-R` keeps transactions with a real posting (and doesn't drop
//!   their virtual ones).
//! - In date order; transactions on one date stay in the order they were
//!   read (forecast ones after each file's own).
//! - `--depth`, `-D`…`-Y` and `-E` change nothing, except that `-D`…`-Y`
//!   split the span `--value=end` values each posting at the end of a
//!   period of ([`super::value`]).
//! - `-B` converts amounts to cost ([`super::cost`]); market values then
//!   value each one on its posting's valuation day.
//! - `--invert` negates every posting amount and balance assertion amount;
//!   a unit cost stays as written.
//! - `--pivot=F[:G…]` replaces each posting's account with the fields'
//!   values joined by `:`; a tag missing from the posting (its own tags, its
//!   transaction's and those its account inherits) reads `-`.

use crate::hledger::json;
use crate::model::{Journal, Posting, Status, Transaction};
use crate::report_options::{PivotField, ReportOptions};

use super::CommandError;
use super::value::Valuer;

/// `hledger print` over `files` (one per `-f`, in order).
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `print` yet (`--lots`, `--date2`, inferred costs or equity, an
/// unsupported query, a pivot on amounts); otherwise what [`super::load`]
/// refuses.
pub fn print(
    files: &[&Journal],
    options: &ReportOptions,
) -> Result<Vec<json::Transaction>, CommandError> {
    refuse_options(options)?;
    let journal = super::load(files, options)?;
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let commodity_tags = crate::wire::commodity_tag_map(&journal.commodity_tags);
    let tags_of = |posting: &Posting| {
        crate::wire::posting_tags_for_query(posting, &account_tags, &commodity_tags)
    };
    let types = super::load::account_types(&journal);
    let type_of = |name: &str| types.account_type(name);
    let mut selected: Vec<Transaction> = journal
        .transactions
        .iter()
        .filter(|txn| selects(options, txn, &tags_of, &type_of))
        .cloned()
        .collect();
    selected.sort_by(|a, b| a.date.cmp(&b.date));
    if let Some(fields) = &options.pivot {
        for txn in &mut selected {
            pivot(txn, fields, &tags_of)?;
        }
    }
    if let Some(mode) = options.cost {
        for txn in &mut selected {
            to_cost(txn, mode)?;
        }
    }
    if let Some(valuer) = Valuer::over(&journal, options, &selected)? {
        for txn in &mut selected {
            value(txn, &valuer)?;
        }
    }
    let printed = Journal {
        transactions: selected,
        ..journal
    };
    let mut transactions = crate::wire::journal_to_print(&printed);
    if options.invert {
        transactions.iter_mut().for_each(invert);
    }
    Ok(transactions)
}

/// What `print` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    let refused = [
        (options.infer_costs, "--infer-costs"),
        (options.infer_equity, "--infer-equity"),
        (options.lots, "print --lots"),
        (options.date2, "--date2"),
    ];
    if let Some((_, what)) = refused.iter().find(|(set, _)| *set) {
        return Err(CommandError::Unsupported((*what).to_string()));
    }
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// Whether `print` with `options` shows `txn`.
fn selects(
    options: &ReportOptions,
    txn: &Transaction,
    tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
    type_of: &dyn Fn(&str) -> Option<crate::lots::config::AcctType>,
) -> bool {
    let in_span = options
        .begin
        .as_ref()
        .is_none_or(|begin| txn.date >= *begin)
        && options.end.as_ref().is_none_or(|end| txn.date < *end);
    in_span
        && (options.statuses.is_empty() || options.statuses.contains(&txn.status))
        && (!options.real
            || txn
                .postings
                .iter()
                .any(|p| p.ptype == crate::model::PostingType::Regular))
        && options.query.matches_transaction(txn, tags_of, type_of)
}

/// `txn` at cost ([`super::cost`]): each posting's amounts converted, and
/// the postings a report at cost leaves out dropped.
fn to_cost(
    txn: &mut Transaction,
    mode: crate::report_options::CostMode,
) -> Result<(), CommandError> {
    let postings = std::mem::take(&mut txn.postings);
    for mut posting in postings {
        if let Some(converted) = super::cost::kept_at_cost(&posting, mode, None)? {
            posting.amounts = converted;
            txn.postings.push(posting);
        }
    }
    Ok(())
}

/// `txn` with each posting's amounts valued on its date's valuation day
/// ([`Valuer::day`]); a valued amount has no cost, and amounts of one
/// commodity with none are added together, as hledger's do.
fn value(txn: &mut Transaction, valuer: &Valuer<'_>) -> Result<(), CommandError> {
    let txn_date = txn.date.clone();
    for posting in &mut txn.postings {
        let date = posting.date.as_deref().unwrap_or(&txn_date);
        let day = valuer.day(date, date);
        let valued = posting
            .amounts
            .iter()
            .map(|amount| valuer.amount(amount, &day))
            .collect::<Result<Vec<_>, _>>()?;
        posting.amounts = super::cost::merged(valued)?;
    }
    Ok(())
}

/// Each posting's account replaced with the `--pivot` fields' values.
fn pivot(
    txn: &mut Transaction,
    fields: &[PivotField],
    tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
) -> Result<(), CommandError> {
    let names = txn
        .postings
        .iter()
        .map(|posting| {
            fields
                .iter()
                .map(|field| pivot_value(txn, posting, field, tags_of))
                .collect::<Result<Vec<_>, _>>()
                .map(|values| values.join(":"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (posting, name) in txn.postings.iter_mut().zip(names) {
        posting.account.0 = name;
    }
    Ok(())
}

/// One `--pivot` field's value for `posting`.
pub(super) fn pivot_value(
    txn: &Transaction,
    posting: &Posting,
    field: &PivotField,
    tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
) -> Result<String, CommandError> {
    let status = |status: Status| match status {
        Status::Unmarked => "",
        Status::Pending => "!",
        Status::Cleared => "*",
    };
    Ok(match field {
        PivotField::Status => status(if posting.status == Status::Unmarked {
            txn.status
        } else {
            posting.status
        })
        .to_string(),
        PivotField::Code => txn.code.clone(),
        PivotField::Description => txn.description.clone(),
        PivotField::Payee => txn
            .description
            .split_once('|')
            .map_or(txn.description.as_str(), |(payee, _)| payee.trim())
            .to_string(),
        PivotField::Note => txn
            .description
            .split_once('|')
            .map_or(txn.description.as_str(), |(_, note)| note.trim())
            .to_string(),
        PivotField::Account => posting.account.0.clone(),
        PivotField::Tag(name) => tags_of(posting)
            .into_iter()
            .chain(txn.tags.iter().cloned())
            .find(|(tag, _)| tag == name)
            .map_or_else(|| "-".to_string(), |(_, value)| value),
        PivotField::Amount | PivotField::Commodity | PivotField::Cost => {
            return Err(CommandError::Unsupported(
                "print --pivot on amt, comm or cost".to_string(),
            ));
        }
    })
}

/// `txn` with every posting amount and balance assertion amount negated.
fn invert(txn: &mut json::Transaction) {
    let negate = |amount: &mut json::Amount| {
        amount.quantity.mantissa = -amount.quantity.mantissa;
        if let Some(cost) = amount.cost.as_deref_mut()
            && cost.kind == crate::model::CostKind::Total
        {
            cost.amount.quantity.mantissa = -cost.amount.quantity.mantissa;
        }
    };
    for posting in &mut txn.postings {
        posting.amount.iter_mut().for_each(negate);
        if let Some(assertion) = &mut posting.balance_assertion {
            assertion.amount.quantity.mantissa = -assertion.amount.quantity.mantissa;
        }
    }
}
