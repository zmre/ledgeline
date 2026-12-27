//! `hledger aregister ACCTPAT [QUERY]`: one account's transactions, one row
//! each, with the other accounts they touch, what they changed the account
//! by and its running balance. As hledger 2.0.99 computes it (its
//! `accountTransactionsReport`).
//!
//! What it does, checked on hledger 2.0.99, 2026-12-20:
//!
//! - **The account** is the alphabetically first account name, declared or
//!   posted to (parents included), that `ACCTPAT` matches (a
//!   case-insensitive infix regular expression). Its postings are those to
//!   it or its subaccounts (case-sensitively); with `--pivot`, by the
//!   pivoted name or the posting's own account.
//! - **Transactions** are those with a posting to the account (among the
//!   postings `-C`/`-P`/`-U`, `-R` and the positive `status:` and `real:`
//!   terms keep, when given; negated ones don't narrow it). Positive `cur:` and
//!   `amt:` terms then keep only matching amounts, as written, in every posting,
//!   and drop postings left with none; the rest of the query reads the
//!   amounts as shown (valued, at cost with `-B`, without their costs). A transaction shows when the query, the flags
//!   and the date terms select one of its postings, each term by its own
//!   kind of date ([`dates_select`]: `-b`/`-e`/`-p` with `--date2` by both).
//! - **Its row:** the date is the earliest of its selected postings to the
//!   account, else the transaction's. The change is what those postings
//!   add up to; when the query selects none of them (`areg checking
//!   expenses`), the negated sum of its other selected postings. The other
//!   accounts are the other selected postings' accounts, one per posting
//!   (real ones only, when there are any); with none, the account's own.
//!   It is split when they name more than one account.
//! - **`--date2`** dates the postings and the row by secondary dates (a
//!   posting's, else its transaction's, else the primary ones), which then
//!   order the rows too.
//! - **Order:** by date, then journal order.
//! - **Balance:** historical by default (from the account's selected
//!   postings before the start [`prior_cutoff`] picks, when there is one),
//!   `--cumulative` from zero. `-A` shows the running average change per transaction and
//!   starts from zero unless `-H` (then from the average over the earlier
//!   transactions). A transaction that changes nothing is hidden unless
//!   `-E` or `-A`, but still counts.
//! - **`--invert`** negates the changes and the running balance, but not
//!   the balance brought forward from before the period.
//! - **Market values** value each posting of the account's transactions,
//!   as `print` values them ([`super::value::Valuer::over`]): `end` at the
//!   end of a span from the requested period, its open ends filled from
//!   those transactions' dates.
//!   One known difference: a `not:cur:` or `not:amt:` term tests the amounts
//!   as written, as `balance` and `register` do. hledger's `aregister` tests
//!   them valued, so euros shown in dollars pass its `not:cur:€` (checked on
//!   2.0.99, 2026-12-27).
//! - **Ignored:** an interval, `--depth`, `--related` (the default), and
//!   `--drop` (only hledger's text output drops names, not its JSON).

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};

use crate::hledger::json;
use crate::model::{Amount, Journal, Posting, PostingType, Transaction};
use crate::report_options::{Accumulation, Calculation, ReportOptions};
use crate::reports::mixed_amount::MixedAmount;

use super::CommandError;
use super::balance::amounts::{self, Precisions, Styles};
use super::balance::posting_date;
use super::register::{Matcher, Running, Tags, json_amount, json_posting, json_status};
use super::value::Valuer;

/// `hledger aregister` over `files` (one per `-f`, in order): one row per
/// line of hledger's `areg -O json`.
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `aregister` yet (see [`refuse_options`]); [`CommandError::Invalid`]
/// with no account pattern, or one that matches no account, as hledger
/// refuses; otherwise what [`super::load`] refuses.
pub fn aregister(
    files: &[&Journal],
    options: &ReportOptions,
) -> Result<Vec<json::AregisterRow>, CommandError> {
    refuse_options(options)?;
    let journal = super::load(files, options)?;
    let mut matcher = Matcher::new(&journal, options);
    // `cur:` and `amt:` only pick amounts; the rest reads them as shown.
    matcher.query = Cow::Owned(options.query.without_amount_terms());
    let named = named_postings(&journal, &matcher)?;
    let account = chosen_account(&journal, &named, options.account.as_deref())?;
    let in_account = |names: &Names| names.iter().any(|name| is_within(name, &account));
    let account_txns: Vec<_> = journal
        .transactions
        .iter()
        .zip(&named)
        .filter(|(txn, postings)| {
            postings.iter().any(|(posting, names)| {
                in_account(names)
                    && matcher.flags_keep(txn, posting)
                    && options.query.status_and_real_keep(txn, posting)
            })
        })
        .collect();
    let valuer = Valuer::over(&journal, options, account_txns.iter().map(|(txn, _)| *txn))?;
    let mut items = Vec::new();
    let mut prior = Prior::default();
    let cutoff = prior_cutoff(options);
    for (txn, postings) in account_txns {
        let kept = kept_postings(txn, postings, &matcher, valuer.as_ref(), cutoff.as_ref())?;
        prior.add(&kept, &in_account)?;
        if let Some(item) = Item::of(txn, kept, &in_account, options.date2)? {
            items.push(item);
        }
    }
    items.sort_by(|a, b| a.date.cmp(&b.date).then(a.txn.index.0.cmp(&b.txn.index.0)));
    let mut running = if historical(options) {
        Running::starting(options.average, prior.sum.clone(), prior.transactions)?
    } else {
        Running::starting(options.average, MixedAmount::new(), 0)?
    };
    let styles = Styles::of(&journal);
    let show_empty = options.empty || options.average;
    // The query's `change:` and `balance:` terms pick the rows shown, each
    // by its change to the account and the account's balance after it,
    // from the start whether or not the report shows it so; a hidden row
    // still counts in the running balance.
    let row_query = options.query.rows();
    let mut real_balance = if row_query.has_balance() {
        prior.sum.clone()
    } else {
        MixedAmount::new()
    };
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let balance = running.add(&item.change)?;
        if row_query.has_balance() {
            amounts::add(&mut real_balance, &item.change)?;
        }
        if !row_query.matches(&item.change, &real_balance) {
            continue;
        }
        if !show_empty && amounts::looks_zero(&item.change, &item.precisions) {
            continue;
        }
        rows.push(item.row(&balance, &matcher.tags, &styles));
    }
    Ok(rows)
}

/// What `aregister` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    if options.calculation != Calculation::Sum {
        return Err(CommandError::Unsupported(
            "aregister with a calculation other than --sum".to_string(),
        ));
    }
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// Whether the balance runs from before the period: by default, but not
/// with `--cumulative`, nor with `-A` unless `-H`.
fn historical(options: &ReportOptions) -> bool {
    match options.accumulation {
        Accumulation::Historical => true,
        Accumulation::Cumulative => false,
        Accumulation::Change => !options.average,
    }
}

/// The names a posting goes by: its pivoted name and its own account with
/// `--pivot`, else its account. The first is the one shown.
type Names = Vec<String>;

/// Each transaction's postings (balance assertion carriers left out), with
/// the names each goes by.
fn named_postings<'j>(
    journal: &'j Journal,
    matcher: &Matcher<'_>,
) -> Result<Vec<Vec<(&'j Posting, Names)>>, CommandError> {
    journal
        .transactions
        .iter()
        .map(|txn| {
            txn.postings
                .iter()
                .filter(|posting| !crate::lots::is_assertion_carrier(posting))
                .map(|posting| {
                    let names = match &matcher.pivot {
                        None => vec![posting.account.0.clone()],
                        Some(pivot) => vec![
                            pivot.name(txn, posting, &|p| matcher.tags.for_query(p)),
                            posting.account.0.clone(),
                        ],
                    };
                    Ok((posting, names))
                })
                .collect()
        })
        .collect()
}

/// The account `pattern` picks: the alphabetically first declared or
/// posted-to account name (parents included) it matches.
fn chosen_account(
    journal: &Journal,
    named: &[Vec<(&Posting, Names)>],
    pattern: Option<&str>,
) -> Result<String, CommandError> {
    const HELP: &str = "aregister needs an ACCTPAT argument to select an account";
    let Some(pattern) = pattern else {
        return Err(CommandError::Invalid(format!(
            "{HELP}.\nPlease provide an account name or a (case-insensitive, infix, regexp) pattern."
        )));
    };
    let regex = regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .map_err(|_| {
            CommandError::Unsupported(format!(
                "the aregister account pattern `{}`",
                pattern.escape_debug()
            ))
        })?;
    let mut names: BTreeSet<&str> = journal
        .accounts
        .iter()
        .map(|declared| declared.name.0.as_str())
        .collect();
    for (_, posting_names) in named.iter().flatten() {
        let shown = posting_names[0].as_str();
        names.extend(
            shown
                .match_indices(':')
                .map(|(at, _)| &shown[..at])
                .chain([shown]),
        );
    }
    names
        .into_iter()
        .find(|name| regex.is_match(name))
        .map(str::to_string)
        .ok_or_else(|| {
            CommandError::Invalid(format!(
                "{HELP}, but {pattern:?} did not match any account."
            ))
        })
}

/// Whether `name` is `account` or one of its subaccounts.
fn is_within(name: &str, account: &str) -> bool {
    name.strip_prefix(account)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// A posting after the `cur:`/`amt:` filter: the amount kept (`raw`), as
/// shown (`shown`, negated with `--invert`), its precisions, its date,
/// whether the query, flags and date terms select it, and whether (ignoring
/// the date terms) it is selected before `-H`'s start.
struct Kept<'j> {
    posting: &'j Posting,
    names: Names,
    raw: MixedAmount,
    shown: MixedAmount,
    precisions: Precisions,
    date: &'j str,
    selected: bool,
    before_start: bool,
}

/// Whether the date terms select a posting dated `primary` (its own date,
/// else its transaction's) and `secondary` (its secondary date, else its
/// transaction's, else `primary`), each term by its own kind of date, as
/// hledger matches its report query: `-b`/`-e`/`-p` by primary dates, and
/// with `--date2` by secondary dates too; `date:` by primary dates; each
/// `date2:` by secondary dates. Checked on hledger 2.0.99, 2026-12-21.
fn dates_select(options: &ReportOptions, primary: &str, secondary: &str) -> bool {
    let dates = &options.dates;
    dates.period.as_ref().is_none_or(|period| {
        period.contains(primary) && (!options.date2 || period.contains(secondary))
    }) && dates
        .date
        .as_ref()
        .is_none_or(|date| date.contains(primary))
        && dates.date2.iter().all(|date2| date2.contains(secondary))
}

/// The day `-H` brings the balance forward from, and whether postings are
/// compared with it by their secondary dates (hledger's `tostartdateq`):
/// the latest start among the date terms of the report's kind (secondary
/// with `--date2`), else among the other kind's. `-b`/`-e`/`-p` count as
/// primary terms always, and with `--date2` as secondary ones too. `None`
/// without a start.
fn prior_cutoff(options: &ReportOptions) -> Option<(bool, String)> {
    let dates = &options.dates;
    let period = dates.period.as_ref().and_then(|p| p.begin.as_deref());
    let primary = [period, dates.date.as_ref().and_then(|d| d.begin.as_deref())]
        .into_iter()
        .flatten()
        .max();
    let secondary = options
        .date2
        .then_some(period)
        .flatten()
        .into_iter()
        .chain(dates.date2.iter().filter_map(|d| d.begin.as_deref()))
        .max();
    let (first, second) = if options.date2 {
        ((true, secondary), (false, primary))
    } else {
        ((false, primary), (true, secondary))
    };
    [first, second]
        .into_iter()
        .find_map(|(by_date2, start)| start.map(|start| (by_date2, start.to_string())))
}

/// A transaction's postings that survive the `cur:`/`amt:` filter (their
/// kept amounts valued by `valuer`, if there is one), each judged against
/// the query (its amounts as shown in place of its own), the flags and the
/// date terms, and against `cutoff` ([`prior_cutoff`]) for `-H`.
fn kept_postings<'j>(
    txn: &'j Transaction,
    postings: &[(&'j Posting, Names)],
    matcher: &Matcher<'_>,
    valuer: Option<&Valuer<'_>>,
    cutoff: Option<&(bool, String)>,
) -> Result<Vec<Kept<'j>>, CommandError> {
    let options = matcher.options;
    let reads_amounts = matcher.query.reads_amounts();
    let mut kept = Vec::new();
    for (posting, names) in postings {
        let Some((raw, precisions)) = matcher.kept_amount(posting)? else {
            continue;
        };
        let primary = posting_date(txn, posting, false);
        let secondary = posting_date(txn, posting, true);
        let date = if options.date2 { secondary } else { primary };
        let (raw, precisions) = match valuer {
            Some(valuer) => valuer.posting(&raw, &precisions, primary, date)?,
            None => (raw, precisions),
        };
        let shown = if options.invert {
            amounts::negate(&raw)?
        } else {
            raw.clone()
        };
        let shown_posting;
        let judged: &Posting = if reads_amounts {
            shown_posting = with_amounts(posting, &raw, &precisions);
            &shown_posting
        } else {
            posting
        };
        let (_, matched) = matcher.selects(txn, judged)?;
        let before_start = cutoff.is_some_and(|(by_date2, start)| {
            (if *by_date2 { secondary } else { primary }) < start.as_str()
        });
        kept.push(Kept {
            posting,
            names: names.clone(),
            raw,
            shown,
            precisions,
            date,
            selected: matched && dates_select(options, primary, secondary),
            before_start: matched && before_start,
        });
    }
    Ok(kept)
}

/// `posting` holding `amounts`, without costs, as the query reads it.
fn with_amounts(posting: &Posting, amounts: &MixedAmount, precisions: &Precisions) -> Posting {
    let amounts = amounts.iter().map(|(commodity, quantity)| Amount {
        commodity: commodity.clone(),
        quantity: *quantity,
        style: amounts::plain_style(
            precisions
                .get(commodity)
                .unwrap_or(0)
                .max(quantity.normalized().places),
        ),
        cost: None,
        lot: None,
        commodity_as_written: None,
    });
    Posting {
        amounts: amounts.collect(),
        ..posting.clone()
    }
}

/// The account's postings before the period, which `-H` starts from: how
/// many transactions have one, and what they add up to (never inverted).
#[derive(Default)]
struct Prior {
    transactions: usize,
    sum: MixedAmount,
}

impl Prior {
    /// A transaction's postings to the account before the period, if any.
    fn add(
        &mut self,
        kept: &[Kept<'_>],
        in_account: &dyn Fn(&Names) -> bool,
    ) -> Result<(), CommandError> {
        let mut any = false;
        for posting in kept
            .iter()
            .filter(|k| k.before_start && in_account(&k.names))
        {
            amounts::add(&mut self.sum, &posting.raw)?;
            any = true;
        }
        if any {
            self.transactions += 1;
        }
        Ok(())
    }
}

/// One transaction's row, before its balance is known.
struct Item<'j> {
    txn: &'j Transaction,
    kept: Vec<Kept<'j>>,
    date: String,
    change: MixedAmount,
    precisions: Precisions,
    other_accounts: Vec<String>,
    split: bool,
}

impl<'j> Item<'j> {
    /// `txn`'s row, or `None` when the query selects none of its postings.
    /// With `date2`, dated by secondary dates.
    fn of(
        txn: &'j Transaction,
        kept: Vec<Kept<'j>>,
        in_account: &dyn Fn(&Names) -> bool,
        date2: bool,
    ) -> Result<Option<Self>, CommandError> {
        let selected: Vec<&Kept<'_>> = kept.iter().filter(|k| k.selected).collect();
        if selected.is_empty() {
            return Ok(None);
        }
        let (this, other): (Vec<&Kept<'_>>, Vec<&Kept<'_>>) =
            selected.iter().partition(|k| in_account(&k.names));
        let distinct_others: HashSet<&str> = other.iter().map(|k| k.names[0].as_str()).collect();
        let summarised = if distinct_others.is_empty() {
            &this
        } else {
            &other
        };
        let any_real = summarised
            .iter()
            .any(|k| k.posting.ptype == PostingType::Regular);
        let other_accounts = summarised
            .iter()
            .filter(|k| !any_real || k.posting.ptype == PostingType::Regular)
            .map(|k| k.names[0].clone())
            .collect();
        let (counted, negated) = if this.is_empty() {
            (&other, true)
        } else {
            (&this, false)
        };
        let mut change = MixedAmount::new();
        let mut precisions = Precisions::default();
        for k in counted {
            amounts::add(&mut change, &k.shown)?;
            precisions.merge(&k.precisions);
        }
        if negated {
            change = amounts::negate(&change)?;
        }
        let date = this
            .iter()
            .map(|k| k.date)
            .min()
            .unwrap_or_else(|| {
                txn.date2
                    .as_deref()
                    .filter(|_| date2)
                    .unwrap_or(txn.date.as_str())
            })
            .to_string();
        let split = distinct_others.len() > 1;
        Ok(Some(Self {
            txn,
            kept,
            date,
            change,
            precisions,
            other_accounts,
            split,
        }))
    }

    /// The row in hledger's JSON shape, with the balance after it.
    fn row(self, balance: &MixedAmount, tags: &Tags<'_>, styles: &Styles) -> json::AregisterRow {
        let posting =
            |k: &Kept<'_>| json_posting(tags, styles, k.posting, k.names[0].clone(), &k.shown);
        let transaction = |date: &str, postings: Vec<json::Posting>| json::Transaction {
            index: u64::from(self.txn.index.0),
            date: date.to_string(),
            date2: self.txn.date2.clone(),
            status: json_status(self.txn.status),
            code: self.txn.code.clone(),
            description: self.txn.description.clone(),
            comment: self.txn.comment.clone(),
            tags: self.txn.tags.clone(),
            postings,
        };
        json::AregisterRow {
            original: transaction(&self.txn.date, self.kept.iter().map(posting).collect()),
            transaction: transaction(
                &self.date,
                self.kept
                    .iter()
                    .filter(|k| k.selected)
                    .map(posting)
                    .collect(),
            ),
            split: self.split,
            other_accounts: self.other_accounts,
            change: json_amount(styles, &self.change),
            balance: json_amount(styles, balance),
        }
    }
}

#[cfg(test)]
mod tests;
