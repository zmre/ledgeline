//! `hledger register`: the postings a query selects, one row each in date
//! order with a running total; with an interval, one summary row per
//! account and period. As hledger 2.0.99 computes it (its
//! `postingsReport`).
//!
//! What it does, checked on hledger 2.0.99, 2026-12-20:
//!
//! - **The span** is the report period (`-b`/`-e`/`-p`, `date:` and
//!   `date2:` terms, all intersected), its open ends filled from the
//!   journal's dates, primary and secondary both (`balance` reads one kind),
//!   then widened to whole intervals as [`ReportOptions::span`] does.
//! - **Postings** are selected one at a time as `balance` selects them: the
//!   query ([`Query::matches_as`](crate::query::Query::matches_as), the
//!   pivoted name or the posting's own account for account terms), `-C`,
//!   `-P`, `-U` (a posting's own mark, else its transaction's) and `-R`.
//!   Each is dated by its own date (a `date:` tag, else its transaction's;
//!   with `--date2` its secondary date first, a `date2:` tag, else its
//!   transaction's, which then also orders, groups and shows the rows).
//!   Positive `cur:` and `amt:` terms then keep only a posting's matching
//!   amounts, and drop a posting left with none.
//! - **The span selects** by one kind of date ([`selects_by_date2`]), which
//!   needn't be the kind the rows are ordered by: postings after the span
//!   are left out, and, in row order, those up to the first not before its
//!   start only start `-H`'s running total. So `reg date2:2026-02` lists
//!   an entry dated in February whose secondary date is in January when an
//!   earlier row is in the span, as hledger does. With an interval, a row
//!   whose own date is outside the columns is left out.
//! - **`--related`** shows, for every transaction with a selected posting,
//!   its other postings instead: those the query (with the span's end)
//!   doesn't select, whatever their date, amount-filtered the same way.
//! - **Order:** by date; postings on one date stay in journal order.
//! - **Zero amounts** are hidden unless `-E` or `-A`, judged at each
//!   amount's own precision ([`amounts::looks_zero`]); an amountless
//!   posting is a zero.
//! - **The running total** adds each row's amount; `-H` starts it from the
//!   selected postings before the span (`--cumulative` is the default).
//!   `-A` shows the running average instead: after the n-th row,
//!   `avg + (amount - avg) / n`, with `-H` counting from the postings
//!   before the span and starting from their average. hledger writes a
//!   quantity with at most ten decimal places.
//! - **With an interval**, each period's postings become one summary
//!   posting per account, its name clipped to the depth first, in name
//!   order, a zero one hidden unless `-E`/`-A`. With `-E` a period with no
//!   postings is one row with no account and no amount. A summary posting
//!   is a real posting with no description, dated its period's start.
//! - **Dates and descriptions:** a row shows its date when it is the first
//!   of its transaction or its date differs from the row before; the
//!   description only on a transaction's first row. Summary rows show the
//!   date on each period's first row and never a description.
//! - **`--depth`** clips account names (to `...` at 0). `--drop` changes
//!   only hledger's text output, not its JSON, so nothing here.
//! - **`--invert`** negates every amount before anything is added, `-H`'s
//!   starting total included.

use std::borrow::Cow;

use crate::Dec;
use crate::hledger::json;
use crate::model::{Journal, Posting, PostingType, Status, Transaction};
use crate::query::Query;
use crate::report_options::{
    Accumulation, Calculation, DataRange, DateSpan, JournalDates, ReportOptions, report_span,
};
use crate::reports::mixed_amount::MixedAmount;

use super::CommandError;
use super::balance::amounts::{self, Precisions, Styles};
use super::balance::{Pivot, clip, posting_date};
use super::value::{Periods, Valuer};

/// `hledger register` over `files` (one per `-f`, in order): one row per
/// line of hledger's `reg -O json`.
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `register` yet (see [`refuse_options`]); otherwise what
/// [`super::load`] refuses.
pub fn register(
    files: &[&Journal],
    options: &ReportOptions,
) -> Result<Vec<json::RegisterRow>, CommandError> {
    refuse_options(options)?;
    let journal = super::load(files, options)?;
    let dates = both_dates(&journal, &options.today);
    let span = options.span(&dates)?;
    let columns = span.columns();
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return Ok(Vec::new());
    };
    let matcher = Matcher::new(&journal, options);
    let valuer = valuer(&journal, options, &dates, &last.end)?;
    let lines = select(&journal, &matcher, &last.end, valuer.as_ref())?;
    // A prefix, not a filter: the rows are in date order, which needn't be
    // the order of the dates the span selects by.
    let (before, during) = lines.split_at(
        lines
            .iter()
            .position(|line| line.selected_by >= first.start.as_str())
            .unwrap_or(lines.len()),
    );
    let show_empty = options.empty || options.average;
    let shown: Vec<Shown<'_>> = if options.interval.is_some() {
        summarise(during, columns, options, show_empty)?
    } else {
        during
            .iter()
            .filter(|line| show_empty || !amounts::looks_zero(&line.amount, &line.precisions))
            .map(|line| Shown {
                line: Some(line),
                account: clip(&line.account, options),
                date: line.date,
                amount: line.amount.clone(),
                period: None,
            })
            .collect()
    };
    let historical = options.accumulation == Accumulation::Historical;
    let running = Running::new(
        options.average,
        historical,
        before.iter().map(|l| &l.amount),
    )?;
    let styles = Styles::of(&journal);
    // A `balance:` term tests the running balance from the start, `-H` or
    // not.
    let row_query = options.query.rows();
    let mut balance = MixedAmount::new();
    if row_query.has_balance() {
        for line in before {
            amounts::add(&mut balance, &line.amount)?;
        }
    }
    let tests = RowTests {
        query: row_query,
        balance,
    };
    rows(&shown, running, tests, &matcher.tags, &styles)
}

/// The query's `change:` and `balance:` terms, which pick the rows shown
/// after the running totals are made (a hidden row still counts in them),
/// and the balance before the next row.
struct RowTests<'a> {
    query: &'a crate::query::RowQuery,
    balance: MixedAmount,
}

/// What `register` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    let refused: [(bool, &str); 1] = [(
        options.calculation != Calculation::Sum,
        "register with a calculation other than --sum",
    )];
    if let Some((_, what)) = refused.iter().find(|(set, _)| *set) {
        return Err(CommandError::Unsupported((*what).to_string()));
    }
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// How `register` with `options` values amounts, if it does: every posting
/// before `end` (the report's), those before its start too, `end` at the
/// end of the period each falls in. hledger values them over a span from
/// the journal's first date (`dates`) to `end`, so its periods start at
/// a natural boundary (the 1st of the month for `-M`) even when `-b`
/// doesn't. When one `date2:` term alone bounds a report by primary
/// dates without an interval, `end` is the journal's last day, as nothing bounds
/// the primary dates (checked on hledger 2.0.99, 2026-12-27).
fn valuer<'a>(
    journal: &Journal,
    options: &'a ReportOptions,
    dates: &JournalDates,
    end: &str,
) -> Result<Option<Valuer<'a>>, CommandError> {
    if options.valuation.is_none() {
        return Ok(None);
    }
    let unbounded = options.interval.is_none() && !options.date2 && selects_by_date2(options);
    let (end, last_price) = if unbounded {
        (None, dates.last_price.as_deref())
    } else {
        (Some(end), None)
    };
    let span = report_span(
        None,
        end,
        options.interval,
        dates.range.as_ref(),
        last_price,
    )?;
    let periods = Periods::new(span.columns(), options.interval.is_some());
    Ok(Valuer::of(journal, options, periods))
}

/// The journal's dates as `register` fills a report's open ends from them:
/// every transaction's and posting's primary and secondary date, and the
/// latest `P` date on or before `today`.
fn both_dates(journal: &Journal, today: &str) -> JournalDates {
    JournalDates {
        range: DataRange::of_both_dates(&journal.transactions),
        last_price: JournalDates::last_price_of(journal, today),
    }
}

/// Whether `register` selects postings by their secondary dates (hledger's
/// `dateqtype`): when its one date term is a `date2:` term, or `-b`/`-e`/`-p`
/// with `--date2`; or when every date term is a primary one (`date:` terms,
/// and `-b`/`-e`/`-p` without `--date2`, which hledger merges into one) and
/// `--date2` is given. Any other mix (two `date2:` terms, or one with a
/// primary term) selects by primary dates, over the span all of them make.
/// Checked on hledger 2.0.99, 2026-12-21.
pub(super) fn selects_by_date2(options: &ReportOptions) -> bool {
    let dates = &options.dates;
    let period = usize::from(dates.period.is_some());
    let (primary, secondary) = if options.date2 {
        (0, period)
    } else {
        (period, 0)
    };
    let primary = primary + usize::from(dates.date.is_some());
    let secondary = secondary + dates.date2.len();
    match (primary, secondary) {
        (0, 1) => true,
        (1.., 0) => options.date2,
        _ => false,
    }
}

/// One selected posting: the name it goes by (pivoted, not yet clipped),
/// its date, the date the span selected it by, and the amounts it adds
/// (filtered and inverted), with their precisions.
pub(super) struct Line<'j> {
    pub(super) txn: &'j Transaction,
    pub(super) posting: &'j Posting,
    pub(super) account: String,
    pub(super) date: &'j str,
    pub(super) selected_by: &'j str,
    pub(super) amount: MixedAmount,
    pub(super) precisions: Precisions,
}

/// The postings `register` reads, before `end`, in date order (journal
/// order within a date), valued by `valuer` if there is one.
fn select<'j>(
    journal: &'j Journal,
    matcher: &Matcher<'_>,
    end: &str,
    valuer: Option<&Valuer<'_>>,
) -> Result<Vec<Line<'j>>, CommandError> {
    let by_date2 = selects_by_date2(matcher.options);
    let mut lines = Vec::new();
    for txn in &journal.transactions {
        let candidates = txn
            .postings
            .iter()
            .filter(|posting| !crate::lots::is_assertion_carrier(posting))
            .map(|posting| {
                let (account, selected) = matcher.selects(txn, posting)?;
                let date = posting_date(txn, posting, matcher.options.date2);
                let selected_by = posting_date(txn, posting, by_date2);
                Ok((
                    posting,
                    account,
                    date,
                    selected_by,
                    selected && selected_by < end,
                ))
            })
            .collect::<Result<Vec<_>, CommandError>>()?;
        let any_selected = candidates.iter().any(|(.., selected)| *selected);
        for (posting, account, date, selected_by, selected) in candidates {
            let shown = if matcher.options.related {
                any_selected && !selected
            } else {
                selected
            };
            if !shown {
                continue;
            }
            if let Some((amount, precisions)) = matcher.kept_amount(posting)? {
                let (amount, precisions) = match valuer {
                    Some(valuer) => {
                        let primary = posting_date(txn, posting, false);
                        valuer.posting(&amount, &precisions, primary, date)?
                    }
                    None => (amount, precisions),
                };
                let amount = if matcher.options.invert {
                    amounts::negate(&amount)?
                } else {
                    amount
                };
                lines.push(Line {
                    txn,
                    posting,
                    account,
                    date,
                    selected_by,
                    amount,
                    precisions,
                });
            }
        }
    }
    lines.sort_by(|a, b| a.date.cmp(b.date));
    Ok(lines)
}

/// The tags a journal's account and commodity declarations give postings.
pub(super) struct Tags<'a> {
    account: std::collections::HashMap<&'a str, &'a [(String, String)]>,
    commodity: std::collections::HashMap<&'a str, &'a [(String, String)]>,
}

impl<'a> Tags<'a> {
    pub(super) fn new(journal: &'a Journal) -> Self {
        Self {
            account: crate::wire::account_tag_map(&journal.accounts),
            commodity: crate::wire::commodity_tag_map(&journal.commodity_tags),
        }
    }

    /// The tags a query sees on `posting` beyond its transaction's.
    pub(super) fn for_query(&self, posting: &Posting) -> Vec<(String, String)> {
        crate::wire::posting_tags_for_query(posting, &self.account, &self.commodity)
    }

    /// `posting`'s tags as hledger's JSON lists them.
    pub(super) fn for_json(&self, posting: &Posting) -> Vec<(String, String)> {
        crate::wire::posting_tags(posting, &self.account, &self.commodity)
    }
}

/// How a report's query, status and realness flags and `--pivot` select
/// postings, with the journal's tags and account types at hand.
pub(super) struct Matcher<'a> {
    pub(super) options: &'a ReportOptions,
    /// The query [`Self::selects`] tests: the report's.
    pub(super) query: Cow<'a, Query>,
    pub(super) tags: Tags<'a>,
    types: crate::lots::config::Config,
    /// `--pivot`, if the report has one.
    pub(super) pivot: Option<Pivot<'a>>,
    /// The commodities' display styles, read only for a `find:` query.
    styles: Option<std::collections::BTreeMap<crate::model::Commodity, crate::model::AmountStyle>>,
}

impl<'a> Matcher<'a> {
    pub(super) fn new(journal: &'a Journal, options: &'a ReportOptions) -> Self {
        Self {
            options,
            query: Cow::Borrowed(&options.query),
            tags: Tags::new(journal),
            types: super::load::account_types(journal),
            pivot: Pivot::of(journal, options),
            styles: options
                .query
                .finds()
                .then(|| crate::lots::config::canonical_styles(journal)),
        }
    }

    /// The account type `name` has, as hledger's `type:` reads it.
    pub(super) fn account_type(&self, name: &str) -> Option<crate::lots::config::AcctType> {
        self.types.account_type(name)
    }

    /// Whether `-C`/`-P`/`-U` (a posting's own mark, else its transaction's)
    /// and `-R` keep `posting`.
    pub(super) fn flags_keep(&self, txn: &Transaction, posting: &Posting) -> bool {
        let options = self.options;
        let status = if posting.status == Status::Unmarked {
            txn.status
        } else {
            posting.status
        };
        (options.statuses.is_empty() || options.statuses.contains(&status))
            && !(options.real && posting.ptype != PostingType::Regular)
    }

    /// The name `posting` goes by (its `--pivot` name, or its account), and
    /// whether the query, `-C`/`-P`/`-U` and `-R` select it. Dates aren't
    /// looked at.
    pub(super) fn selects(
        &self,
        txn: &Transaction,
        posting: &Posting,
    ) -> Result<(String, bool), CommandError> {
        let flags = self.flags_keep(txn, posting);
        let tags = self.tags.for_query(posting);
        let tags_of = |p: &Posting| self.tags.for_query(p);
        // How `any:` and `all:` read a posting's siblings.
        let sibling_names = |txn: &Transaction, p: &Posting| match &self.pivot {
            None => vec![p.account.0.clone()],
            Some(pivot) => vec![pivot.name(txn, p, &tags_of), p.account.0.clone()],
        };
        let sight = crate::query::Sight {
            inherited: &tags_of,
            names: &sibling_names,
            type_of: &|name, _| self.account_type(name),
            styles: self.styles.as_ref(),
        };
        Ok(match &self.pivot {
            None => {
                let matched = flags
                    && self
                        .query
                        .matches_as(txn, posting, &tags, &[&posting.account.0], &sight);
                (posting.account.0.clone(), matched)
            }
            Some(pivot) => {
                let pivoted = pivot.name(txn, posting, &tags_of);
                let matched = flags
                    && self.query.matches_as(
                        txn,
                        posting,
                        &tags,
                        &[&pivoted, &posting.account.0],
                        &sight,
                    );
                (pivoted, matched)
            }
        })
    }

    /// The amounts of `posting` a report keeps, as one amount
    /// ([`amounts::kept`]).
    pub(super) fn kept_amount(
        &self,
        posting: &Posting,
    ) -> Result<Option<(MixedAmount, Precisions)>, CommandError> {
        amounts::kept(posting, self.options)
    }
}

/// One row to show: a posting (`line`), or a summary posting (no `line`,
/// with its period's index).
struct Shown<'j> {
    line: Option<&'j Line<'j>>,
    account: String,
    date: &'j str,
    amount: MixedAmount,
    period: Option<usize>,
}

/// The summary postings of `lines` over `columns`: per period, one per
/// account clipped to the depth, in name order.
fn summarise<'j>(
    lines: &'j [Line<'j>],
    columns: &'j [DateSpan],
    options: &ReportOptions,
    show_empty: bool,
) -> Result<Vec<Shown<'j>>, CommandError> {
    let mut shown = Vec::new();
    let start = columns.first().map_or("", |column| column.start.as_str());
    let mut rest = &lines[lines.partition_point(|line| line.date < start)..];
    for (k, column) in columns.iter().enumerate() {
        let inside = rest.partition_point(|line| line.date < column.end.as_str());
        let (here, later) = rest.split_at(inside);
        rest = later;
        if here.is_empty() {
            if show_empty {
                shown.push(Shown {
                    line: None,
                    account: clip("", options),
                    date: &column.start,
                    amount: MixedAmount::new(),
                    period: Some(k),
                });
            }
            continue;
        }
        let mut by_account: std::collections::BTreeMap<String, (MixedAmount, Precisions)> =
            std::collections::BTreeMap::new();
        for line in here {
            let (sum, precisions) = by_account.entry(clip(&line.account, options)).or_default();
            amounts::add(sum, &line.amount)?;
            precisions.merge(&line.precisions);
        }
        shown.extend(
            by_account
                .into_iter()
                .filter(|(_, (sum, precisions))| {
                    show_empty || !amounts::looks_zero(sum, precisions)
                })
                .map(|(account, (amount, _))| Shown {
                    line: None,
                    account,
                    date: &column.start,
                    amount,
                    period: Some(k),
                }),
        );
    }
    Ok(shown)
}

/// hledger's JSON writes a quantity with at most this many decimal places,
/// rounding half to even.
const JSON_PLACES: u32 = 10;

/// The places a running average is carried at between rows: more than the
/// JSON shows, so a long average drifts less from hledger's (which carries
/// its quotients exactly).
const AVERAGE_PLACES: u32 = 12;

/// A running total, or with `-A` a running average, and the number of the
/// next row.
pub(super) struct Running {
    average: bool,
    so_far: MixedAmount,
    next: usize,
}

impl Running {
    /// Starting from `before` (the amounts preceding the report) when
    /// `historical`, else from nothing.
    pub(super) fn new<'a>(
        average: bool,
        historical: bool,
        before: impl ExactSizeIterator<Item = &'a MixedAmount>,
    ) -> Result<Self, CommandError> {
        if !historical {
            return Ok(Self {
                average,
                so_far: MixedAmount::new(),
                next: 1,
            });
        }
        let count = before.len();
        let mut sum = MixedAmount::new();
        for amount in before {
            amounts::add(&mut sum, amount)?;
        }
        Self::starting(average, sum, count)
    }

    /// Starting from `sum` over `count` earlier items (their average, with
    /// `-A`).
    pub(super) fn starting(
        average: bool,
        sum: MixedAmount,
        count: usize,
    ) -> Result<Self, CommandError> {
        let so_far = if average {
            divide(&sum, count, AVERAGE_PLACES)?
        } else {
            sum
        };
        Ok(Self {
            average,
            so_far,
            next: count + 1,
        })
    }

    /// The total (or average) after `amount`.
    pub(super) fn add(&mut self, amount: &MixedAmount) -> Result<MixedAmount, CommandError> {
        if self.average {
            let mut change = amount.clone();
            amounts::add(&mut change, &amounts::negate(&self.so_far)?)?;
            amounts::add(
                &mut self.so_far,
                &divide(&change, self.next, AVERAGE_PLACES)?,
            )?;
        } else {
            amounts::add(&mut self.so_far, amount)?;
        }
        self.next += 1;
        Ok(self.so_far.clone())
    }
}

/// `amount` divided by `count` (unchanged for none), to `places`.
fn divide(amount: &MixedAmount, count: usize, places: u32) -> Result<MixedAmount, CommandError> {
    let Ok(divisor) = i128::try_from(count) else {
        return Err(CommandError::Unsupported(
            "a report with too many rows".to_string(),
        ));
    };
    if divisor == 0 {
        return Ok(amount.clone());
    }
    let mut quotient = MixedAmount::new();
    for (commodity, quantity) in amount.iter() {
        let (value, _) = quantity
            .div(Dec::new(divisor, 0), places)
            .map_err(amounts::overflow)?;
        quotient
            .accumulate(commodity, value)
            .map_err(amounts::overflow)?;
    }
    Ok(quotient)
}

/// `amount` as hledger's JSON writes it: each commodity in the journal's
/// style, at most [`JSON_PLACES`] decimal places.
pub(super) fn json_amount(styles: &Styles, amount: &MixedAmount) -> json::MixedAmount {
    let mut shown = styles.json(amount);
    for amount in &mut shown {
        amount.quantity = amount.quantity.rounded_even(JSON_PLACES);
    }
    shown
}

/// `posting` in hledger's JSON shape, going by `account` with `amount`.
pub(super) fn json_posting(
    tags: &Tags<'_>,
    styles: &Styles,
    posting: &Posting,
    account: String,
    amount: &MixedAmount,
) -> json::Posting {
    json::Posting {
        account,
        amount: json_amount(styles, amount),
        status: json_status(posting.status),
        kind: match posting.ptype {
            PostingType::Regular => json::PostingKind::Real,
            PostingType::Virtual => json::PostingKind::Virtual,
            PostingType::BalancedVirtual => json::PostingKind::BalancedVirtual,
        },
        tags: tags.for_json(posting),
        comment: posting.comment.clone(),
        balance_assertion: posting.balance_assertion.as_ref().map(|assertion| {
            json::BalanceAssertion {
                amount: json::Amount {
                    commodity: assertion.amount.commodity.0.clone(),
                    quantity: assertion.amount.quantity,
                    style: Some(assertion.amount.style.clone()),
                    cost: None,
                },
                inclusive: assertion.inclusive,
                total: assertion.total,
            }
        }),
    }
}

/// A status in hledger's JSON shape.
pub(super) fn json_status(status: Status) -> json::Status {
    match status {
        Status::Unmarked => json::Status::Unmarked,
        Status::Pending => json::Status::Pending,
        Status::Cleared => json::Status::Cleared,
    }
}

/// The rows of `shown`, each with its running total, date and description.
/// A row failing the query's `change:`/`balance:` tests is left out, but
/// still counts in the running total.
fn rows(
    shown: &[Shown<'_>],
    mut running: Running,
    mut tests: RowTests<'_>,
    tags: &Tags<'_>,
    styles: &Styles,
) -> Result<Vec<json::RegisterRow>, CommandError> {
    let mut previous: Option<&Shown<'_>> = None;
    let mut out = Vec::with_capacity(shown.len());
    for row in shown {
        let total = running.add(&row.amount)?;
        if tests.query.has_balance() {
            amounts::add(&mut tests.balance, &row.amount)?;
        }
        if !tests.query.matches(&row.amount, &tests.balance) {
            continue;
        }
        let (show_date, show_description) = match (row.period, row.line) {
            (Some(period), _) => (previous.is_none_or(|p| p.period != Some(period)), false),
            (None, Some(line)) => {
                let first_in_txn = previous
                    .and_then(|p| p.line)
                    .is_none_or(|p| !std::ptr::eq(p.txn, line.txn));
                let new_date = previous.is_none_or(|p| p.date != row.date);
                (first_in_txn || new_date, first_in_txn)
            }
            (None, None) => (true, false),
        };
        let posting = match row.line {
            Some(line) => {
                json_posting(tags, styles, line.posting, row.account.clone(), &row.amount)
            }
            None => json::Posting {
                account: row.account.clone(),
                amount: json_amount(styles, &row.amount),
                status: json::Status::Unmarked,
                kind: json::PostingKind::Real,
                tags: Vec::new(),
                comment: String::new(),
                balance_assertion: None,
            },
        };
        out.push(json::RegisterRow {
            date: show_date.then(|| row.date.to_string()),
            date2: None,
            description: row
                .line
                .filter(|_| show_description)
                .map(|line| line.txn.description.clone()),
            posting,
            running: json_amount(styles, &total),
        });
        previous = Some(row);
    }
    Ok(out)
}

#[cfg(test)]
pub(super) mod tests;
