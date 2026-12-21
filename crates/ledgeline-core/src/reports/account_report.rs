//! Every account per period, each section read the way that kind of account
//! is read: the Accounts tab on Reports and on Projections (2026-10-28).
//!
//! | Section | Each column | The last column |
//! | --- | --- | --- |
//! | Assets, Liabilities | the BALANCE at the period's end (`hledger balance -H`) | **Δ**: the change over the whole window, closing at the end minus opening at the start |
//! | Equity, Revenue, Expenses, Other | the NET CHANGE within the period (`hledger balance`) | **Total**: the sum of the periods |
//!
//! A balance is the useful reading of an account that holds money; what moved
//! in a month is the useful reading of one that only measures a flow. Summing
//! balances means nothing, so their last column is the window's Δ instead —
//! which is also exactly the sum of their per-period changes, so the two last
//! columns are one computation.
//!
//! Sections come from the account's effective type ([`AccountTypes`]:
//! declared, inherited from an ancestor, then inferred from the name), never
//! from a name test here. Cash is an asset and conversion is equity, as on the
//! balance sheet; gains are revenue. An account no type reaches is "Other",
//! read as a flow. Each section is rolled up and clamped on its own, so a
//! parent never folds two kinds of figure into one row.
//!
//! [`account_report`] shows amounts as written, in natural signs (revenue
//! negative), with no valuation — the raw ledger, as `hledger balance` shows
//! it. [`account_report_converted`] filters and converts them as a
//! [`Conversion`] says. Each column's figures come from
//! [`super::account_periods`]' own pass ([`pivot`], [`cumulative`],
//! [`shown`]), so this report and that one cannot disagree.

use std::collections::{BTreeMap, HashMap};

use super::ReportError;
use super::account_periods::{before, cumulative, shown};
use super::account_types::{AccountType, AccountTypes};
use super::aggregate::{effective_date, slot_mut};
use super::cash_flow::{bucket_totals, pivot, sum};
use super::conversion::{
    CommodityTally, Conversion, Converted, Converter, ReportPrices, ShowIn, admit,
};
use super::mixed_amount::MixedAmount;
use super::periods::{Interval, add_days, range_buckets};
use super::prices::{PriceDb, ValuationMeta, value_at};
use super::types::ReportMeta;
use crate::model::{Commodity, Transaction};

/// Which kind of account a section holds, in the order sections are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountSection {
    /// Assets, cash included.
    Assets,
    /// Liabilities.
    Liabilities,
    /// Equity, conversion included.
    Equity,
    /// Revenue, gains included.
    Revenue,
    /// Expenses.
    Expenses,
    /// Anything no type reaches.
    Other,
}

impl AccountSection {
    /// Every section, in display order.
    pub const ALL: [Self; 6] = [
        Self::Assets,
        Self::Liabilities,
        Self::Equity,
        Self::Revenue,
        Self::Expenses,
        Self::Other,
    ];

    /// The section `account` belongs to.
    #[must_use]
    pub fn of(account: &str, types: &AccountTypes) -> Self {
        [
            (AccountType::Asset, Self::Assets),
            (AccountType::Liability, Self::Liabilities),
            (AccountType::Equity, Self::Equity),
            (AccountType::Revenue, Self::Revenue),
            (AccountType::Expense, Self::Expenses),
        ]
        .into_iter()
        .find(|(kind, _)| types.is_type(account, *kind))
        .map_or(Self::Other, |(_, section)| section)
    }

    /// How this section's columns read.
    #[must_use]
    pub fn reading(self) -> Reading {
        match self {
            Self::Assets | Self::Liabilities => Reading::Balance,
            Self::Equity | Self::Revenue | Self::Expenses | Self::Other => Reading::Change,
        }
    }

    /// The wire and display code.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::Liabilities => "liabilities",
            Self::Equity => "equity",
            Self::Revenue => "revenue",
            Self::Expenses => "expenses",
            Self::Other => "other",
        }
    }
}

/// What a section's columns hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// The balance at each period's end; the last column is the window's Δ.
    Balance,
    /// The net change within each period; the last column is their Total.
    Change,
}

/// One account's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReportRow {
    /// Full account name.
    pub account: String,
    /// Number of `:`-separated segments in `account`.
    pub depth: usize,
    /// One figure per period, oldest → newest, read as the section reads.
    pub values: Vec<MixedAmount>,
    /// The last column: the Δ over the window for a balance, the Total of the
    /// periods for a change. Either way, the sum of the row's per-period
    /// changes.
    pub summary: MixedAmount,
}

/// One section: its rows and its total row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReportSection {
    pub section: AccountSection,
    pub reading: Reading,
    pub rows: Vec<AccountReportRow>,
    /// The section's figure per period, summed over its UNCLAMPED accounts, so
    /// it never moves with `depth`.
    pub totals: Vec<MixedAmount>,
    /// The total row's last column.
    pub summary: MixedAmount,
}

/// The report: one column per period, the sections that have any account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReport {
    /// Bucket keys, oldest → newest.
    pub buckets: Vec<String>,
    pub sections: Vec<AccountReportSection>,
    /// What a conversion could not convert, and the cost-implied prices it
    /// used ([`account_report_converted`]); empty as written.
    pub meta: ReportMeta,
}

/// Options for [`account_report`].
#[derive(Debug, Clone, Copy)]
pub struct AccountReportOpts<'a> {
    /// Inclusive start of the first column.
    pub from: &'a str,
    /// Inclusive end of the last column.
    pub to: &'a str,
    /// The column grain; `None` is one column over the whole range.
    pub interval: Option<Interval>,
    /// Roll-up depth. Never clamps a section's totals.
    pub depth: usize,
    /// Accounts shown even when every column is zero (hledger's `-E
    /// --declared`), or `None` to hide every all-zero row.
    pub known: Option<&'a [String]>,
    /// How each account is classified.
    pub types: &'a AccountTypes,
}

/// [`AccountReport`] over `txns`.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub fn account_report(
    txns: &[Transaction],
    opts: &AccountReportOpts<'_>,
) -> Result<AccountReport, ReportError> {
    let ranges: Vec<(String, String)> = range_buckets(opts.from, opts.to, opts.interval)?
        .into_iter()
        .map(|span| (span.from, span.to))
        .collect();
    let direct = bucket_totals(txns, &ranges, &|_| true)?;
    account_report_from(direct, || before(txns, opts.from), opts)
}

/// [`account_report`] from each column's direct totals and the balances
/// before `opts.from` — what a projection's cached real side already holds.
/// Asked for only when a balance section has an account.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub(crate) fn account_report_from(
    direct: Vec<BTreeMap<String, MixedAmount>>,
    opening: impl FnOnce() -> Result<BTreeMap<String, MixedAmount>, ReportError>,
    opts: &AccountReportOpts<'_>,
) -> Result<AccountReport, ReportError> {
    let buckets: Vec<String> = range_buckets(opts.from, opts.to, opts.interval)?
        .into_iter()
        .map(|span| span.key)
        .collect();
    account_report_restarting(direct, opening, None, buckets, opts)
}

/// [`account_report_from`] over explicit bucket keys, where a balance may
/// START AGAIN: with `restart = Some((at, opening))`, the balance sections'
/// columns from `at` on are read from `opening` instead of carrying on from
/// the columns before. A projection backtest sets an actual block
/// and an as-projected block side by side this way, each opening from its own
/// real balances. Change sections, and every row's `summary`, are per-column
/// sums either way.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub(crate) fn account_report_restarting(
    direct: Vec<BTreeMap<String, MixedAmount>>,
    opening: impl FnOnce() -> Result<BTreeMap<String, MixedAmount>, ReportError>,
    restart: Option<(usize, BTreeMap<String, MixedAmount>)>,
    buckets: Vec<String>,
    opts: &AccountReportOpts<'_>,
) -> Result<AccountReport, ReportError> {
    let section_of = |account: &str| AccountSection::of(account, opts.types);
    let only = |section: AccountSection,
                map: &BTreeMap<String, MixedAmount>|
     -> BTreeMap<String, MixedAmount> {
        map.iter()
            .filter(|(account, _)| section_of(account) == section)
            .map(|(account, ma)| (account.clone(), ma.clone()))
            .collect()
    };
    let mut opening = Some(opening);
    let mut opened: Option<BTreeMap<String, MixedAmount>> = None;
    let mut sections = Vec::new();
    for section in AccountSection::ALL {
        let changes: Vec<BTreeMap<String, MixedAmount>> =
            direct.iter().map(|column| only(section, column)).collect();
        let known: Option<Vec<String>> = opts.known.map(|known| {
            known
                .iter()
                .filter(|account| section_of(account) == section)
                .cloned()
                .collect()
        });
        // The per-period changes give every row's last column (a Total, or
        // the window's Δ, which is the same sum) and, for a change section,
        // its columns too.
        let (change_rows, change_totals) = pivot(&changes, opts.depth)?;
        let summaries: BTreeMap<String, MixedAmount> = change_rows
            .iter()
            .map(|row| (row.account.clone(), row.total.clone().unwrap_or_default()))
            .collect();
        let summary = sum(&change_totals)?;
        let (rows, totals) = match section.reading() {
            Reading::Change => (change_rows, change_totals),
            Reading::Balance => {
                if opened.is_none() {
                    opened = Some(
                        opening
                            .take()
                            .map_or_else(|| Ok(BTreeMap::new()), |open| open())?,
                    );
                }
                let start = only(section, opened.as_ref().expect("opened above"));
                let balances = match &restart {
                    None => cumulative(start, changes)?,
                    Some((at, second)) => {
                        let mut first = changes;
                        let rest = first.split_off((*at).min(first.len()));
                        let mut balances = cumulative(start, first)?;
                        balances.extend(cumulative(only(section, second), rest)?);
                        balances
                    }
                };
                pivot(&balances, opts.depth)?
            }
        };
        let rows: Vec<AccountReportRow> = shown(rows, known.as_deref(), opts.depth, buckets.len())
            .into_iter()
            .map(|row| AccountReportRow {
                summary: summaries.get(&row.account).cloned().unwrap_or_default(),
                account: row.account,
                depth: row.depth,
                values: row.values,
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        sections.push(AccountReportSection {
            section,
            reading: section.reading(),
            rows,
            totals,
            summary,
        });
    }
    Ok(AccountReport {
        buckets,
        sections,
        meta: ReportMeta::default(),
    })
}

/// [`account_report`] with its amounts filtered and shown as `conversion`
/// says, through `prices`, and the commodities block over every posting it
/// reads (through `opts.to`: a balance section's history included).
///
/// - A **change** (equity, revenue, expenses, other) values each kept posting
///   at its own date, hledger's `--value=then`, so a row's Total is still the
///   sum of its columns.
/// - A **balance** (assets, liabilities) is the kept amounts through each
///   period's end, valued at that end (hledger's `--value=end`), and its Δ is
///   the valued closing balance less the opening one valued the day before
///   `opts.from`, so the price move is in it.
///
/// What no price reaches stays as itself and is named in the report's `meta`,
/// and a figure valued through a cost-implied price names that price there.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing in
/// the report converts into; [`ReportError`] on decimal overflow or bad bucket
/// math.
pub fn account_report_converted(
    txns: &[Transaction],
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &AccountReportOpts<'_>,
) -> Result<Converted<AccountReport>, ReportError> {
    let spans = range_buckets(opts.from, opts.to, opts.interval)?;
    let ends: Vec<&str> = spans.iter().map(|span| span.to.as_str()).collect();
    let mut tally = CommodityTally::default();
    let mut converter = Converter::new(conversion, prices);
    let mut direct: Vec<BTreeMap<String, MixedAmount>> = vec![BTreeMap::new(); spans.len()];
    let mut opening: BTreeMap<String, MixedAmount> = BTreeMap::new();
    let mut readings: HashMap<&str, Reading> = HashMap::new();
    for txn in txns {
        for posting in &txn.postings {
            let date = effective_date(txn, posting);
            if date > opts.to {
                continue;
            }
            let account = posting.account.0.as_str();
            let reading = *readings
                .entry(account)
                .or_insert_with(|| AccountSection::of(account, opts.types).reading());
            let column = if date < opts.from {
                // Before the window only a balance has anything to carry.
                if reading == Reading::Change {
                    continue;
                }
                &mut opening
            } else {
                let index = spans.partition_point(|span| span.to.as_str() < date);
                match direct.get_mut(index) {
                    Some(column) => column,
                    None => continue,
                }
            };
            tally.note(posting, conversion)?;
            if !converter.keeps(posting) {
                continue;
            }
            let slot = slot_mut(column, account, MixedAmount::new);
            match reading {
                Reading::Balance => converter.recorded(posting, slot)?,
                Reading::Change => converter.flow(posting, date, slot)?,
            }
        }
    }
    admit(&tally, conversion, prices, &ends)?;
    for column in direct.iter_mut().chain(std::iter::once(&mut opening)) {
        column.values_mut().for_each(MixedAmount::drop_zeros);
    }

    let mut report = account_report_from(direct, || Ok(opening), opts)?;
    if conversion.show_in != ShowIn::AsRecorded {
        let opened = add_days(opts.from, -1);
        for section in &mut report.sections {
            if section.reading != Reading::Balance {
                continue;
            }
            for row in &mut section.rows {
                value_balance(
                    &mut row.values,
                    &mut row.summary,
                    &ends,
                    &opened,
                    &mut converter,
                )?;
            }
            value_balance(
                &mut section.totals,
                &mut section.summary,
                &ends,
                &opened,
                &mut converter,
            )?;
        }
    }
    report.meta = converter.meta();
    Ok(Converted {
        report,
        commodities: tally.commodities(prices, &ends)?,
    })
}

/// One balance row's columns valued at their ends, and its Δ re-read as the
/// valued closing balance less the opening one valued on `opened`.
fn value_balance(
    values: &mut [MixedAmount],
    summary: &mut MixedAmount,
    ends: &[&str],
    opened: &str,
    converter: &mut Converter<'_>,
) -> Result<(), ReportError> {
    let closing = values.last().cloned().unwrap_or_default();
    let opening = closing.ma_add(&summary.ma_neg()?)?;
    for (value, end) in values.iter_mut().zip(ends) {
        *value = converter.balance(value, end)?;
    }
    let valued_opening = converter.balance(&opening, opened)?;
    let mut delta = values
        .last()
        .cloned()
        .unwrap_or_default()
        .ma_add(&valued_opening.ma_neg()?)?;
    delta.drop_zeros();
    *summary = delta;
    Ok(())
}

impl AccountReport {
    /// Every commodity the report mentions, most-used first (ties lexical):
    /// a count of the amounts that hold it, over every cell, summary and
    /// total. The web's `rankCommodities` tally, so a picker fed from here
    /// opens on the same commodity as one fed from the cells.
    #[must_use]
    pub fn commodities(&self) -> Vec<Commodity> {
        let mut counts: BTreeMap<&Commodity, usize> = BTreeMap::new();
        let amounts = self.sections.iter().flat_map(|section| {
            std::iter::once(&section.summary)
                .chain(&section.totals)
                .chain(
                    section
                        .rows
                        .iter()
                        .flat_map(|row| std::iter::once(&row.summary).chain(&row.values)),
                )
        });
        for amount in amounts {
            for (commodity, _) in amount.iter() {
                *counts.entry(commodity).or_insert(0) += 1;
            }
        }
        let mut ranked: Vec<(&Commodity, usize)> = counts.into_iter().collect();
        ranked.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        ranked
            .into_iter()
            .map(|(commodity, _)| commodity.clone())
            .collect()
    }
}

/// How [`value_account_report`] converts a report.
#[derive(Debug, Clone, Copy)]
pub struct AccountValuation<'a> {
    /// Narrow every figure to this commodity first; `None` values the whole
    /// of each figure.
    pub only: Option<&'a Commodity>,
    /// The commodity every figure is shown in.
    pub target: &'a Commodity,
    /// The prices it is valued through.
    pub prices: &'a PriceDb,
}

/// `report` (built by [`account_report`] with `opts`) with every figure
/// valued in `valuation.target` at its period's END — hledger's
/// `--value=end,COMMODITY`, the rule the income statement and balance sheet
/// already value by. Optionally narrowed to one commodity first, so "AAPL
/// shown as $" is the AAPL holdings' market value, not the account's whole
/// value.
///
/// - A column is valued at its bucket's last day.
/// - A balance section's Δ is the valued closing balance minus the valued
///   opening balance (the day before `opts.from`), so it includes the change
///   in price — what the holding's value did over the window.
/// - A change section's Total is the sum of its valued columns, so the row
///   still adds up on screen.
///
/// Commodities no price reaches the target from at some date are left out of
/// that figure and named in `meta`.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub fn value_account_report(
    report: &AccountReport,
    opts: &AccountReportOpts<'_>,
    valuation: &AccountValuation<'_>,
    meta: &mut ValuationMeta,
) -> Result<AccountReport, ReportError> {
    let ends: Vec<String> = range_buckets(opts.from, opts.to, opts.interval)?
        .into_iter()
        .map(|span| span.to)
        .collect();
    let opened = add_days(opts.from, -1);
    let narrow = |amount: &MixedAmount| match valuation.only {
        None => amount.clone(),
        Some(commodity) => amount.get(commodity).map_or_else(MixedAmount::new, |qty| {
            MixedAmount::single(commodity.clone(), qty)
        }),
    };
    let mut value = |amount: &MixedAmount, as_of: &str| -> Result<MixedAmount, ReportError> {
        let qty = value_at(
            &narrow(amount),
            valuation.target,
            valuation.prices,
            as_of,
            Some(&mut *meta),
        )?;
        Ok(if qty.is_zero() {
            MixedAmount::new()
        } else {
            MixedAmount::single(valuation.target.clone(), qty)
        })
    };
    // One row's (or one total row's) columns and last column, valued.
    let mut line = |reading: Reading,
                    values: &[MixedAmount],
                    summary: &MixedAmount|
     -> Result<(Vec<MixedAmount>, MixedAmount), ReportError> {
        let valued = values
            .iter()
            .zip(&ends)
            .map(|(amount, end)| value(amount, end))
            .collect::<Result<Vec<_>, _>>()?;
        let summary = match reading {
            Reading::Change => sum(&valued)?,
            Reading::Balance => {
                let closing = values.last().cloned().unwrap_or_default();
                let opening = closing.ma_add(&summary.ma_neg()?)?;
                let valued_opening = value(&opening, &opened)?;
                let mut delta = valued
                    .last()
                    .cloned()
                    .unwrap_or_default()
                    .ma_add(&valued_opening.ma_neg()?)?;
                delta.drop_zeros();
                delta
            }
        };
        Ok((valued, summary))
    };
    let sections = report
        .sections
        .iter()
        .map(|section| {
            let rows = section
                .rows
                .iter()
                .map(|row| {
                    let (values, summary) = line(section.reading, &row.values, &row.summary)?;
                    Ok(AccountReportRow {
                        account: row.account.clone(),
                        depth: row.depth,
                        values,
                        summary,
                    })
                })
                .collect::<Result<Vec<_>, ReportError>>()?;
            let (totals, summary) = line(section.reading, &section.totals, &section.summary)?;
            Ok(AccountReportSection {
                section: section.section,
                reading: section.reading,
                rows,
                totals,
                summary,
            })
        })
        .collect::<Result<Vec<_>, ReportError>>()?;
    Ok(AccountReport {
        buckets: report.buckets.clone(),
        sections,
        meta: ReportMeta::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{mixed, txn, usd};
    use super::*;
    use crate::model::PriceDirective;
    use crate::reports::account_types::AccountType;

    fn usd_ma(cents: i128) -> MixedAmount {
        mixed(&[("$", cents, 2)])
    }

    /// The user's case (2026-10-28): cash that holds six figures, a transfer
    /// between two banks, payroll, and a charge on a card — the transfer's
    /// both sides must show, and the cash must read as BALANCES.
    fn journal() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-05-20",
                vec![
                    ("assets:mercury:checking", vec![usd(15_000_000)]),
                    ("assets:mercury:savings", vec![usd(5_000_000)]),
                    ("equity:opening", vec![usd(-20_000_000)]),
                ],
            ),
            txn(
                2,
                "2026-06-15",
                vec![
                    ("expenses:payroll", vec![usd(6_000_000)]),
                    ("assets:mercury:checking", vec![usd(-6_000_000)]),
                ],
            ),
            txn(
                3,
                "2026-06-20",
                vec![
                    ("assets:mercury:savings", vec![usd(3_000_000)]),
                    ("assets:mercury:checking", vec![usd(-3_000_000)]),
                ],
            ),
            txn(
                4,
                "2026-07-03",
                vec![
                    ("assets:mercury:checking", vec![usd(4_000_000)]),
                    ("revenue:sales", vec![usd(-4_000_000)]),
                ],
            ),
            txn(
                5,
                "2026-07-05",
                vec![
                    ("expenses:rent", vec![usd(500_000)]),
                    ("liabilities:card", vec![usd(-500_000)]),
                ],
            ),
        ]
    }

    fn types() -> AccountTypes {
        AccountTypes::from_declared(
            [
                ("assets".to_string(), AccountType::Asset),
                ("liabilities".to_string(), AccountType::Liability),
                ("equity".to_string(), AccountType::Equity),
                ("revenue".to_string(), AccountType::Revenue),
                ("expenses".to_string(), AccountType::Expense),
            ]
            .into_iter()
            .collect(),
        )
    }

    fn report(depth: usize) -> AccountReport {
        let types = types();
        account_report(
            &journal(),
            &AccountReportOpts {
                from: "2026-06-01",
                to: "2026-07-31",
                interval: Some(Interval::Monthly),
                depth,
                known: None,
                types: &types,
            },
        )
        .expect("report")
    }

    fn row<'a>(report: &'a AccountReport, account: &str) -> &'a AccountReportRow {
        report
            .sections
            .iter()
            .flat_map(|section| &section.rows)
            .find(|row| row.account == account)
            .unwrap_or_else(|| panic!("a row for {account}"))
    }

    #[test]
    fn sections_come_in_order_each_read_its_own_way() {
        let report = report(3);
        let shape: Vec<(AccountSection, Reading)> = report
            .sections
            .iter()
            .map(|section| (section.section, section.reading))
            .collect();
        assert_eq!(
            shape,
            [
                (AccountSection::Assets, Reading::Balance),
                (AccountSection::Liabilities, Reading::Balance),
                // No Equity: its one posting (the opening) is before the
                // window, so nothing changed in it — and a change section
                // with no row is not shown.
                (AccountSection::Revenue, Reading::Change),
                (AccountSection::Expenses, Reading::Change),
            ]
        );
    }

    /// Assets read as balances, opening included, and both sides of a
    /// transfer between two banks show — as `hledger balance -H -M`.
    #[test]
    fn assets_and_liabilities_are_balances_with_the_window_s_delta() {
        let report = report(3);
        let checking = row(&report, "assets:mercury:checking");
        assert_eq!(checking.values, [usd_ma(6_000_000), usd_ma(10_000_000)]);
        // Δ: closing 100,000 − opening 150,000.
        assert_eq!(checking.summary, usd_ma(-5_000_000));
        let savings = row(&report, "assets:mercury:savings");
        assert_eq!(savings.values, [usd_ma(8_000_000), usd_ma(8_000_000)]);
        assert_eq!(savings.summary, usd_ma(3_000_000));
        let card = row(&report, "liabilities:card");
        assert_eq!(card.values, [MixedAmount::new(), usd_ma(-500_000)]);
        assert_eq!(card.summary, usd_ma(-500_000));
        let assets = &report.sections[0];
        assert_eq!(assets.totals, [usd_ma(14_000_000), usd_ma(18_000_000)]);
        assert_eq!(assets.summary, usd_ma(-2_000_000));
    }

    /// Equity, revenue and expenses read as each period's change, with a Total.
    #[test]
    fn equity_revenue_and_expenses_are_changes_with_a_total() {
        let report = report(3);
        let payroll = row(&report, "expenses:payroll");
        assert_eq!(payroll.values, [usd_ma(6_000_000), MixedAmount::new()]);
        assert_eq!(payroll.summary, usd_ma(6_000_000));
        let sales = row(&report, "revenue:sales");
        assert_eq!(sales.values, [MixedAmount::new(), usd_ma(-4_000_000)]);
        // The opening balance is before the window: no change in it.
        assert!(
            report
                .sections
                .iter()
                .all(|s| s.section != AccountSection::Equity)
        );
    }

    /// A brokerage holding AAPL bought before the window and topped up in it,
    /// a euro expense, and prices for both: the "Show as" cases.
    fn valued_journal() -> (Vec<Transaction>, ReportPrices) {
        use super::super::test_support::{amount, price};
        let txns = vec![
            txn(
                1,
                "2026-05-10",
                vec![
                    ("assets:brokerage", vec![amount("AAPL", 10, 0)]),
                    ("equity:opening", vec![amount("AAPL", -10, 0)]),
                ],
            ),
            txn(
                2,
                "2026-06-10",
                vec![
                    ("assets:brokerage", vec![amount("AAPL", 5, 0)]),
                    ("equity:opening", vec![amount("AAPL", -5, 0)]),
                ],
            ),
            txn(
                3,
                "2026-06-15",
                vec![
                    ("expenses:travel", vec![amount("EUR", 10_000, 2)]),
                    ("assets:cash", vec![amount("EUR", -10_000, 2)]),
                ],
            ),
        ];
        let directives = vec![
            price("2026-05-31", "AAPL", usd(10_000)),
            price("2026-06-30", "AAPL", usd(11_000)),
            price("2026-07-31", "AAPL", usd(12_000)),
            price("2026-06-01", "EUR", usd(110)),
        ];
        let prices = ReportPrices::new(&txns, &directives, &[]).expect("prices");
        (txns, prices)
    }

    fn valued(only: &str, target: &str) -> AccountReport {
        use super::super::conversion::CommodityFilter;
        let (txns, prices) = valued_journal();
        let types = types();
        let opts = AccountReportOpts {
            from: "2026-06-01",
            to: "2026-07-31",
            interval: Some(Interval::Monthly),
            depth: 3,
            known: None,
            types: &types,
        };
        let conversion = Conversion {
            filter: CommodityFilter::Only([Commodity(only.to_string())].into()),
            at_cost: false,
            show_in: ShowIn::In(Commodity(target.to_string())),
        };
        account_report_converted(&txns, &prices, &conversion, &opts)
            .expect("valued")
            .report
    }

    /// A balance is valued at each period's end, and its Δ is closing value
    /// minus opening value — the price move included.
    #[test]
    fn a_holding_shown_as_dollars_is_its_market_value_at_each_period_end() {
        let report = valued("AAPL", "$");
        let brokerage = row(&report, "assets:brokerage");
        // 15 × $110 at June's end, 15 × $120 at July's.
        assert_eq!(brokerage.values, [usd_ma(165_000), usd_ma(180_000)]);
        // $1,800 − 10 × $100 on May 31.
        assert_eq!(brokerage.summary, usd_ma(80_000));
        // Nothing else holds AAPL: the euro account has no row at all.
        assert!(
            report
                .sections
                .iter()
                .flat_map(|section| &section.rows)
                .all(|row| row.account != "assets:cash")
        );
        assert!(report.meta.unpriced.is_empty());
    }

    /// A change is valued at its own date and its Total adds up the row.
    #[test]
    fn euros_shown_as_dollars_convert_each_posting_and_total_the_row() {
        let report = valued("EUR", "$");
        let travel = row(&report, "expenses:travel");
        assert_eq!(travel.values, [usd_ma(11_000), MixedAmount::new()]);
        assert_eq!(travel.summary, usd_ma(11_000));
    }

    /// A date before any price reaching the target is reported, never
    /// guessed: the opening balance stays in AAPL, and AAPL is named.
    #[test]
    fn a_missing_price_is_reported() {
        let report = valued("AAPL", "EUR");
        assert_eq!(report.meta.unpriced, [Commodity("AAPL".into())]);
        assert!(!row(&report, "assets:brokerage").values[0].is_empty());
    }

    /// As recorded, the converted report is the plain one.
    #[test]
    fn as_recorded_is_the_plain_report() {
        let types = types();
        let opts = AccountReportOpts {
            from: "2026-06-01",
            to: "2026-07-31",
            interval: Some(Interval::Monthly),
            depth: 3,
            known: None,
            types: &types,
        };
        let prices =
            ReportPrices::new(&journal(), &Vec::<PriceDirective>::new(), &[]).expect("prices");
        let converted =
            account_report_converted(&journal(), &prices, &Conversion::default(), &opts)
                .expect("converted");
        assert_eq!(converted.report, report(3));
        assert_eq!(converted.commodities.present, [Commodity("$".into())]);
        assert!(converted.commodities.show_in.is_empty());
    }

    /// The depth clamp rolls up within a section and never moves its totals.
    #[test]
    fn depth_rolls_up_within_each_section() {
        let report = report(1);
        let assets = row(&report, "assets");
        assert_eq!(assets.values, [usd_ma(14_000_000), usd_ma(18_000_000)]);
        assert_eq!(assets.summary, usd_ma(-2_000_000));
        assert_eq!(
            report.sections[0].totals,
            self::report(3).sections[0].totals
        );
    }
}
