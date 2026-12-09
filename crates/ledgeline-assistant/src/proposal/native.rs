//! The hledger-backed invariants, checked without hledger (plan 49 on iOS).
//!
//! `balance_unchanged` and `register_unchanged` normally run hledger on a
//! scratch copy of the books before and after. Where there is no hledger to
//! run (the iOS app) or no scratch copy can be made, they are checked here
//! instead, over the parsed journals, with the same query language
//! ([`Query`], hledger's own semantics) and exact amounts:
//!
//! - **balance**: per account (rolled up to `depth`), per month when
//!   `monthly`, per commodity, the sum of every matching posting. Equal month
//!   by month is equal at every month end, which is what `-H -M` compares;
//!   `valuation = "cost"` sums each amount at its cost. Market valuation needs
//!   hledger's price graph and is refused, so the promise counts as not kept.
//! - **register**: the multiset of matching postings as date, description,
//!   account and amount — what the hledger comparison reads off each row.
//!
//! Either way, a promise this module can't check is reported as an error,
//! which fails the proposal (A10), never as a pass.

use std::collections::{BTreeMap, HashMap};

use ledgeline_core::decimal::Dec;
use ledgeline_core::model::{Journal, Posting, Transaction};
use ledgeline_core::query::Query;

use super::super::datasets::Styles;

/// The model's query terms (already checked by `query_terms`) as one query.
fn query(terms: &[String]) -> Result<Query, String> {
    let raw = terms
        .iter()
        .map(|term| quoted(term))
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    let query = Query::parse(&raw);
    match query.unsupported() {
        Some(why) => Err(format!("its query can't be checked here: {why}")),
        None => Ok(query),
    }
}

/// One argv-style term as query text: quoted when it holds a space or a
/// quote, so it stays one term.
fn quoted(term: &str) -> Result<String, String> {
    let plain = !term.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'');
    if plain {
        Ok(term.to_string())
    } else if !term.contains('"') {
        Ok(format!("\"{term}\""))
    } else if !term.contains('\'') {
        Ok(format!("'{term}'"))
    } else {
        Err(format!("query term {term} mixes both kinds of quote"))
    }
}

/// The date hledger reports a posting on: its own `date:`, else its
/// transaction's.
fn posting_date<'a>(txn: &'a Transaction, posting: &'a Posting) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

/// `account` cut to its first `depth` components.
fn rolled_up(account: &str, depth: Option<u32>) -> String {
    match depth {
        Some(depth) => account
            .split(':')
            .take(depth.clamp(1, 20) as usize)
            .collect::<Vec<_>>()
            .join(":"),
        None => account.to_string(),
    }
}

/// (account, month or "", commodity) → exact sum.
type Totals = BTreeMap<(String, String, String), Dec>;

fn totals(
    journal: &Journal,
    query: &Query,
    monthly: bool,
    at_cost: bool,
    depth: Option<u32>,
) -> Result<Totals, String> {
    let overflow = |_| "a total is too large to add up".to_string();
    query
        .matching_postings(journal)
        .into_iter()
        .flat_map(|(txn, posting)| {
            let date = posting_date(txn, posting);
            let month = if monthly {
                date.get(..7).unwrap_or(date).to_string()
            } else {
                String::new()
            };
            let account = rolled_up(posting.account.as_str(), depth);
            posting
                .amounts
                .iter()
                .map(move |amount| (account.clone(), month.clone(), amount))
        })
        .try_fold(Totals::new(), |mut totals, (account, month, amount)| {
            let (commodity, quantity) = if at_cost {
                amount
                    .at_cost()
                    .map(|(commodity, quantity)| (commodity.to_string(), quantity))
                    .map_err(overflow)?
            } else {
                (amount.commodity.to_string(), amount.quantity)
            };
            let slot = totals
                .entry((account, month, commodity))
                .or_insert_with(Dec::zero);
            *slot = slot.add(quantity).map_err(overflow)?;
            Ok(totals)
        })
}

/// `balance_unchanged` without hledger: every difference, as
/// `account [month]: before → after`.
pub(super) fn balance_differences(
    base: &Journal,
    staged: &Journal,
    terms: &[String],
    monthly: bool,
    valuation: Option<&str>,
    depth: Option<u32>,
    styles: &Styles,
) -> Result<Vec<String>, String> {
    let at_cost = match valuation.map(str::trim) {
        None | Some("" | "none") => false,
        Some("cost") => true,
        Some("market") => {
            return Err(
                "market valuation needs hledger, which this device doesn't have; promise the \
                 balance at cost or without valuation instead"
                    .to_string(),
            );
        }
        Some(other) => return Err(format!("valuation \"{other}\" is not cost/market/none")),
    };
    let query = query(terms)?;
    let old = totals(base, &query, monthly, at_cost, depth)?;
    let new = totals(staged, &query, monthly, at_cost, depth)?;
    let zero = Dec::zero();
    let mut keys: Vec<&(String, String, String)> = old.keys().chain(new.keys()).collect();
    keys.sort();
    keys.dedup();
    Ok(keys
        .into_iter()
        .filter_map(|key| {
            let before = *old.get(key).unwrap_or(&zero);
            let after = *new.get(key).unwrap_or(&zero);
            (before != after).then(|| {
                let (account, month, commodity) = key;
                let when = if month.is_empty() {
                    String::new()
                } else {
                    format!(" {month}")
                };
                format!(
                    "{account}{when}: {} → {}",
                    styles.amount(commodity, before),
                    styles.amount(commodity, after)
                )
            })
        })
        .collect())
}

/// Matching postings as `date | description | account | amount`, counted.
fn register_rows(journal: &Journal, query: &Query, styles: &Styles) -> HashMap<String, i64> {
    query
        .matching_postings(journal)
        .into_iter()
        .map(|(txn, posting)| {
            let amount = posting
                .amounts
                .iter()
                .map(|amount| styles.amount(amount.commodity.as_str(), amount.quantity))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{} | {} | {} | {amount}",
                posting_date(txn, posting),
                txn.description,
                posting.account.0
            )
        })
        .fold(HashMap::new(), |mut counts, row| {
            *counts.entry(row).or_insert(0) += 1;
            counts
        })
}

/// `register_unchanged` without hledger: postings gone or changed, and new
/// ones, in the hledger comparison's words.
pub(super) fn register_differences(
    base: &Journal,
    staged: &Journal,
    terms: &[String],
    styles: &Styles,
) -> Result<Vec<String>, String> {
    let query = query(terms)?;
    let (old, new) = (
        register_rows(base, &query, styles),
        register_rows(staged, &query, styles),
    );
    let mut differences: Vec<String> = old
        .iter()
        .filter(|(row, count)| new.get(*row) != Some(count))
        .map(|(row, _)| format!("gone or changed: {row}"))
        .chain(
            new.iter()
                .filter(|(row, count)| old.get(*row) != Some(count))
                .map(|(row, _)| format!("new: {row}")),
        )
        .collect();
    differences.sort();
    Ok(differences)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::parse_journal;

    const BEFORE: &str = "2026-01-05 rent\n    expenses:home:rent  $1000\n    assets:bank\n\n\
                          2026-02-05 rent\n    expenses:home:rent  $1000\n    assets:bank\n\n\
                          2026-02-09 shares\n    assets:broker  2 ACME @ $50\n    assets:bank\n";

    fn journal(text: &str) -> Journal {
        parse_journal(text, "main.journal").expect("parses")
    }

    fn terms(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_move_between_subaccounts_keeps_the_rolled_up_balance() {
        let before = journal(BEFORE);
        let after = journal(&BEFORE.replacen("expenses:home:rent", "expenses:home:housing", 1));
        let styles = Styles::of(&before);
        let check = |depth| {
            balance_differences(
                &before,
                &after,
                &terms(&["expenses"]),
                true,
                None,
                depth,
                &styles,
            )
            .expect("checks")
        };
        assert_eq!(check(Some(2)), Vec::<String>::new());
        assert_eq!(
            check(None),
            [
                "expenses:home:housing 2026-01: 0 $ → 1000 $",
                "expenses:home:rent 2026-01: 1000 $ → 0 $"
            ]
        );
    }

    #[test]
    fn moving_money_to_another_month_shows_in_monthly_balances_only() {
        let before = journal(BEFORE);
        let after = journal(&BEFORE.replacen("2026-01-05", "2026-02-01", 1));
        let styles = Styles::of(&before);
        let check = |monthly| {
            balance_differences(
                &before,
                &after,
                &terms(&["bank"]),
                monthly,
                None,
                None,
                &styles,
            )
            .expect("checks")
        };
        assert_eq!(check(false), Vec::<String>::new());
        assert_eq!(check(true).len(), 2, "{:?}", check(true));
    }

    #[test]
    fn cost_valuation_sums_at_cost_and_market_is_refused() {
        let before = journal(BEFORE);
        let after = journal(&BEFORE.replace("2 ACME @ $50", "4 ACME @ $25"));
        let styles = Styles::of(&before);
        let check = |valuation| {
            balance_differences(
                &before,
                &after,
                &terms(&["broker"]),
                false,
                valuation,
                None,
                &styles,
            )
        };
        assert_eq!(check(Some("cost")), Ok(vec![]));
        assert_eq!(check(None).expect("checks").len(), 1);
        assert!(check(Some("market")).unwrap_err().contains("hledger"));
        assert!(check(Some("fair")).is_err());
    }

    #[test]
    fn register_reports_changed_postings_by_row() {
        let before = journal(BEFORE);
        let after = journal(&BEFORE.replacen("2026-02-05 rent", "2026-02-05 rent paid", 1));
        let styles = Styles::of(&before);
        let differences =
            register_differences(&before, &after, &terms(&["desc:rent paid"]), &styles)
                .expect("checks");
        assert_eq!(differences.len(), 2, "{differences:?}");
        assert!(
            differences
                .iter()
                .all(|d| d.starts_with("new: 2026-02-05 | rent paid"))
        );
        assert_eq!(
            register_differences(&before, &after, &terms(&["broker"]), &styles),
            Ok(vec![])
        );
    }

    #[test]
    fn a_query_core_cannot_read_is_an_error_not_a_pass() {
        let before = journal(BEFORE);
        let styles = Styles::of(&before);
        assert!(
            balance_differences(
                &before,
                &before,
                &terms(&["expr:a OR b"]),
                false,
                None,
                None,
                &styles
            )
            .is_err()
        );
        assert!(quoted("it's \"odd\"").is_err());
        assert_eq!(
            quoted("desc:team lunch").as_deref(),
            Ok("\"desc:team lunch\"")
        );
    }
}
