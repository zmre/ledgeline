//! hledger's `-O json` reports as typed values (spike S3).
//!
//! One decoder for both apps: Ledgeline's assistant turns these into datasets,
//! Reporter into report tables. Each type deserializes straight from hledger's
//! output (`serde_json::from_str::<PeriodicReport>(&stdout)`), and the shapes
//! are the ones hledger 2.0 (and 1.4x/1.5x, which agree) actually writes:
//!
//! | Command / flags                                    | Type                    |
//! | -------------------------------------------------- | ----------------------- |
//! | `balance` with no interval (also `-%`)             | [`BalanceReport`]       |
//! | `balance -M`/`-D`/…, `--pivot`, `-H`, `--count`, `-T -A` | [`PeriodicReport`] |
//! | `balance --budget`                                 | [`BudgetReport`]        |
//! | `register`                                         | `Vec<`[`RegisterRow`]`>` |
//! | `aregister`                                        | `Vec<`[`AregisterRow`]`>` |
//! | `print`                                            | `Vec<`[`Transaction`]`>` |
//! | `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow` | [`CompoundReport`] |
//!
//! # Amounts are exact
//!
//! Every quantity is built from `aquantity.decimalMantissa` and
//! `decimalPlaces` into a [`Dec`]; `floatingPoint` is never read (it is a
//! binary float: `0.1` is not `0.1` there). An empty commodity (`""`) is a
//! bare number: a `--count`, or timedot hours. Each amount keeps hledger's
//! `astyle` as a [`model::AmountStyle`](crate::model::AmountStyle), so it can be
//! shown the way the journal writes that commodity; a style that does not
//! decode is dropped (`None`) rather than failing the report — it is a display
//! hint, and the number is what matters.
//!
//! # What is left out
//!
//! Lot bases (`acostbasis`) and source positions (`tsourcepos`, `baposition`,
//! which carry absolute file paths) are not decoded. Unknown fields are
//! ignored, so a later hledger adding one breaks nothing. Costs (`acost`) and
//! balance assertions (`pbalanceassertion`) are decoded, because an imported
//! entry carries both and the import oracle compares them.

use std::sync::Arc;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::Dec;
use crate::model::{AmountStyle, CommoditySide, CostKind, DigitGroups};

/// One single-commodity amount.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "RawAmount")]
pub struct Amount {
    /// The commodity symbol; empty for a bare number.
    pub commodity: String,
    /// The exact quantity.
    pub quantity: Dec,
    /// How the journal displays this commodity, when hledger said so.
    pub style: Option<AmountStyle>,
    /// Its `@`/`@@` cost, when written or inferred.
    pub cost: Option<Box<Cost>>,
}

/// An amount's cost: `@ UNIT` or `@@ TOTAL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cost {
    /// Unit (`@`) or total (`@@`).
    pub kind: CostKind,
    /// The cost amount (it never has a cost of its own).
    pub amount: Amount,
}

/// A posting's balance assertion (`= AMT`, `== AMT`, `=* AMT`, `==* AMT`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BalanceAssertion {
    /// The asserted amount.
    #[serde(rename = "baamount")]
    pub amount: Amount,
    /// `*`: subaccounts included.
    #[serde(rename = "bainclusive", default)]
    pub inclusive: bool,
    /// `==`: every other commodity must be zero.
    #[serde(rename = "batotal", default)]
    pub total: bool,
}

/// A mixed amount: one [`Amount`] per commodity, in hledger's order. Empty is
/// zero.
pub type MixedAmount = Vec<Amount>;

/// A report period: `[start, end)`, ISO dates. `None` for an open end.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(from = "(Option<RawDay>, Option<RawDay>)")]
pub struct Span {
    /// The first day in the period.
    pub start: Option<String>,
    /// The first day after it.
    pub end: Option<String>,
}

impl Span {
    /// A column heading for this period: `2026-01` for a calendar month,
    /// `2026` for a calendar year, `2026Q2` for a calendar quarter, else the
    /// start date (a week, a day, or a period that does not line up with the
    /// calendar). An open start reads as the empty string.
    #[must_use]
    pub fn label(&self) -> String {
        let start = self.start.as_deref().unwrap_or("");
        let end = self.end.as_deref().unwrap_or("");
        let months = |a: &str, b: &str| -> Option<i32> {
            let year = |s: &str| s.get(0..4)?.parse::<i32>().ok();
            let month = |s: &str| s.get(5..7)?.parse::<i32>().ok();
            Some((year(b)? - year(a)?) * 12 + month(b)? - month(a)?)
        };
        let prefix = |len: usize| start.get(..len).unwrap_or(start).to_string();
        match (start.get(8..10), end.get(8..10), months(start, end)) {
            (Some("01"), Some("01"), Some(1)) => prefix(7),
            (Some("01"), Some("01"), Some(12)) if start.get(5..7) == Some("01") => prefix(4),
            (Some("01"), Some("01"), Some(3)) => {
                let quarter = start
                    .get(5..7)
                    .and_then(|m| m.parse::<u32>().ok())
                    .map_or(1, |m| (m.max(1) - 1) / 3 + 1);
                format!("{}Q{quarter}", prefix(4))
            }
            _ => start.to_string(),
        }
    }
}

/// `balance` without an interval: `[[row, …], total]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "(Vec<BalanceRow>, MixedAmount)")]
pub struct BalanceReport {
    /// One row per account shown.
    pub rows: Vec<BalanceRow>,
    /// The grand total.
    pub total: MixedAmount,
}

/// One row of a [`BalanceReport`]: `[name, display name, indent, amounts]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "(String, String, u32, MixedAmount)")]
pub struct BalanceRow {
    /// The full account name.
    pub name: String,
    /// The name as displayed (shortened in tree mode).
    pub display_name: String,
    /// The tree-mode indent level.
    pub indent: u32,
    /// The balance.
    pub amounts: MixedAmount,
}

/// A periodic report (`prDates`, `prRows`, `prTotals`): `balance` with an
/// interval. Without one hledger 2.0.99 writes a [`BalanceReport`], whatever
/// else is given (`--pivot`, `-H`, `--count`, `-T`, `-A`; checked
/// 2026-12-19). `C` is what one cell holds — a [`MixedAmount`], or a [`BudgetCell`] in a [`BudgetReport`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(bound(deserialize = "C: Deserialize<'de>"))]
pub struct PeriodicReport<C = MixedAmount> {
    /// The periods, one per column.
    #[serde(rename = "prDates")]
    pub dates: Vec<Span>,
    /// One row per account (or pivot value).
    #[serde(rename = "prRows")]
    pub rows: Vec<PeriodicRow<C>>,
    /// The totals row; its [`name`](PeriodicRow::name) is `None`.
    #[serde(rename = "prTotals")]
    pub totals: PeriodicRow<C>,
}

/// One row of a [`PeriodicReport`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(bound(deserialize = "C: Deserialize<'de>"))]
pub struct PeriodicRow<C = MixedAmount> {
    /// The account (or pivot value). `None` on a totals row, which hledger
    /// writes as `[]`.
    #[serde(rename = "prrName", deserialize_with = "name_or_none")]
    pub name: Option<String>,
    /// One cell per period, in [`PeriodicReport::dates`] order.
    #[serde(rename = "prrAmounts")]
    pub amounts: Vec<C>,
    /// The row total (also present when `-T` was not asked for).
    #[serde(rename = "prrTotal")]
    pub total: C,
    /// The row average (also present when `-A` was not asked for).
    #[serde(rename = "prrAverage")]
    pub average: C,
}

/// One cell of a budget report: `[actual, goal]`, either of which hledger
/// writes as `null` when there is none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(from = "(Option<MixedAmount>, Option<MixedAmount>)")]
pub struct BudgetCell {
    /// What happened in the period.
    pub actual: Option<MixedAmount>,
    /// The goal for it, from the `~` periodic rules.
    pub budget: Option<MixedAmount>,
}

/// `balance --budget`.
pub type BudgetReport = PeriodicReport<BudgetCell>;

/// A compound report (`balancesheet`, `balancesheetequity`,
/// `incomestatement`, `cashflow`): periodic subreports stacked, with a net
/// totals row.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompoundReport {
    /// `Monthly Balance Sheet 2026-10-31..2026-12-31` and the like.
    #[serde(rename = "cbrTitle")]
    pub title: String,
    /// The periods, one per column.
    #[serde(rename = "cbrDates")]
    pub dates: Vec<Span>,
    /// The sections, in hledger's order.
    #[serde(rename = "cbrSubreports")]
    pub subreports: Vec<Subreport>,
    /// The net row (its name is `None`).
    #[serde(rename = "cbrTotals")]
    pub totals: PeriodicRow,
}

/// One section of a [`CompoundReport`]: `[title, report, increases total]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "(String, PeriodicReport, bool)")]
pub struct Subreport {
    /// `Assets`, `Revenues`…
    pub title: String,
    /// The section's rows and totals.
    pub report: PeriodicReport,
    /// Whether this section adds to the net row (`true`) or is subtracted
    /// from it (liabilities, expenses).
    pub increases_total: bool,
}

/// A cleared status: unmarked, `!` or `*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Status {
    /// No mark.
    #[default]
    Unmarked,
    /// `!`
    Pending,
    /// `*`
    Cleared,
}

/// Whether a posting is real, `(virtual)` or `[balanced virtual]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum PostingKind {
    /// An ordinary posting (hledger 1.x: `RegularPosting`).
    #[default]
    #[serde(rename = "RealPosting", alias = "RegularPosting")]
    Real,
    /// `(account)`: not required to balance.
    #[serde(rename = "VirtualPosting")]
    Virtual,
    /// `[account]`: balances among the bracketed postings.
    #[serde(rename = "BalancedVirtualPosting")]
    BalancedVirtual,
}

/// One posting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Posting {
    /// The account.
    #[serde(rename = "paccount")]
    pub account: String,
    /// The amount (empty for an amountless posting hledger could not infer).
    #[serde(rename = "pamount")]
    pub amount: MixedAmount,
    /// Its own status mark.
    #[serde(rename = "pstatus", default)]
    pub status: Status,
    /// Real or virtual. hledger 1.x calls the field `ptype`; 2.0 renamed it
    /// `preal` (same values).
    #[serde(rename = "preal", alias = "ptype", default)]
    pub kind: PostingKind,
    /// Its tags, inherited ones included, as `(name, value)`.
    #[serde(rename = "ptags", default)]
    pub tags: Vec<(String, String)>,
    /// Its comment text.
    #[serde(rename = "pcomment", default)]
    pub comment: String,
    /// Its balance assertion, if it has one.
    #[serde(rename = "pbalanceassertion", default)]
    pub balance_assertion: Option<BalanceAssertion>,
}

/// One transaction, as `print` writes it (and `aregister` embeds it).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Transaction {
    /// Its position in the journal (1-based; 0 for a generated one).
    #[serde(rename = "tindex", default)]
    pub index: u64,
    /// `YYYY-MM-DD`.
    #[serde(rename = "tdate")]
    pub date: String,
    /// The secondary date, when written.
    #[serde(rename = "tdate2", default)]
    pub date2: Option<String>,
    /// Its status mark.
    #[serde(rename = "tstatus", default)]
    pub status: Status,
    /// The `(code)`, or empty.
    #[serde(rename = "tcode", default)]
    pub code: String,
    /// The description (payee and note).
    #[serde(rename = "tdescription", default)]
    pub description: String,
    /// Its comment text.
    #[serde(rename = "tcomment", default)]
    pub comment: String,
    /// Its tags, as `(name, value)`.
    #[serde(rename = "ttags", default)]
    pub tags: Vec<(String, String)>,
    /// Its postings.
    #[serde(rename = "tpostings")]
    pub postings: Vec<Posting>,
}

/// One `register` line: `[date, date2, description, posting, running total]`.
/// The date and description are `null` on a transaction's second and later
/// postings. With a report interval (`register -M`) hledger puts the line's
/// period (`{"tag": "MonthPeriod", …}`) where the secondary date goes; that
/// reads as no secondary date, the date being the period's start.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "(Option<String>, DateOrPeriod, Option<String>, Posting, MixedAmount)")]
pub struct RegisterRow {
    /// The transaction's date, on its first line only.
    pub date: Option<String>,
    /// Its secondary date, when written, on its first line only.
    pub date2: Option<String>,
    /// Its description, on its first line only.
    pub description: Option<String>,
    /// The posting.
    pub posting: Posting,
    /// The running total.
    pub running: MixedAmount,
}

/// One `aregister` line: `[transaction as written, transaction as seen from
/// the account, split, other accounts, change, balance]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "(Transaction, Transaction, bool, Vec<String>, MixedAmount, MixedAmount)")]
pub struct AregisterRow {
    /// The transaction as the journal has it.
    pub original: Transaction,
    /// The transaction as the report sees it (after `--alias`, valuation…).
    pub transaction: Transaction,
    /// Whether the account's postings in it were split across several lines.
    pub split: bool,
    /// The other accounts it touches.
    pub other_accounts: Vec<String>,
    /// What it changed the account by.
    pub change: MixedAmount,
    /// The account's balance after it.
    pub balance: MixedAmount,
}

// ---------------------------------------------------------------------------
// The wire shapes, before they become the types above
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RawAmount {
    acommodity: String,
    aquantity: RawQuantity,
    #[serde(default, deserialize_with = "lenient_style")]
    astyle: Option<RawStyle>,
    #[serde(default)]
    acost: Option<RawCost>,
}

/// `{"tag": "UnitCost" | "TotalCost", "contents": amount}` (1.x and 2.x).
#[derive(Deserialize)]
struct RawCost {
    tag: RawCostTag,
    contents: Amount,
}

#[derive(Deserialize)]
enum RawCostTag {
    UnitCost,
    TotalCost,
}

#[derive(Deserialize)]
struct RawQuantity {
    #[serde(rename = "decimalMantissa", deserialize_with = "exact_mantissa")]
    mantissa: i128,
    #[serde(rename = "decimalPlaces")]
    places: u8,
}

#[derive(Deserialize)]
struct RawStyle {
    ascommodityside: RawSide,
    ascommodityspaced: bool,
    #[serde(default)]
    asdecimalmark: Option<char>,
    #[serde(default)]
    asdigitgroups: Option<(char, Vec<u8>)>,
    /// `None` for hledger's natural precision (show what the number has).
    #[serde(default)]
    asprecision: Option<u32>,
}

#[derive(Deserialize)]
enum RawSide {
    L,
    R,
}

#[derive(Deserialize)]
struct RawDay {
    contents: String,
}

impl From<RawAmount> for Amount {
    fn from(raw: RawAmount) -> Self {
        let quantity = Dec::new(raw.aquantity.mantissa, u32::from(raw.aquantity.places));
        let style = raw.astyle.map(|style| AmountStyle {
            side: match style.ascommodityside {
                RawSide::L => CommoditySide::Left,
                RawSide::R => CommoditySide::Right,
            },
            spaced: style.ascommodityspaced,
            decimal_mark: style.asdecimalmark,
            digit_groups: style
                .asdigitgroups
                .map(|(mark, sizes)| Arc::new(DigitGroups { mark, sizes })),
            precision: style.asprecision.unwrap_or(quantity.places),
        });
        let cost = raw.acost.map(|cost| {
            Box::new(Cost {
                kind: match cost.tag {
                    RawCostTag::UnitCost => CostKind::Unit,
                    RawCostTag::TotalCost => CostKind::Total,
                },
                amount: cost.contents,
            })
        });
        Self {
            commodity: raw.acommodity,
            quantity,
            style,
            cost,
        }
    }
}

impl From<(Option<RawDay>, Option<RawDay>)> for Span {
    fn from((start, end): (Option<RawDay>, Option<RawDay>)) -> Self {
        Self {
            start: start.map(|day| day.contents),
            end: end.map(|day| day.contents),
        }
    }
}

impl From<(Vec<BalanceRow>, MixedAmount)> for BalanceReport {
    fn from((rows, total): (Vec<BalanceRow>, MixedAmount)) -> Self {
        Self { rows, total }
    }
}

impl From<(String, String, u32, MixedAmount)> for BalanceRow {
    fn from((name, display_name, indent, amounts): (String, String, u32, MixedAmount)) -> Self {
        Self {
            name,
            display_name,
            indent,
            amounts,
        }
    }
}

impl From<(Option<MixedAmount>, Option<MixedAmount>)> for BudgetCell {
    fn from((actual, budget): (Option<MixedAmount>, Option<MixedAmount>)) -> Self {
        Self { actual, budget }
    }
}

impl From<(String, PeriodicReport, bool)> for Subreport {
    fn from((title, report, increases_total): (String, PeriodicReport, bool)) -> Self {
        Self {
            title,
            report,
            increases_total,
        }
    }
}

/// A register line's second field: a secondary date, `null`, or (with a
/// report interval) the line's period, which is not a date.
#[derive(Deserialize)]
#[serde(untagged)]
enum DateOrPeriod {
    Date(Option<String>),
    Period(IgnoredAny),
}

impl
    From<(
        Option<String>,
        DateOrPeriod,
        Option<String>,
        Posting,
        MixedAmount,
    )> for RegisterRow
{
    fn from(
        (date, date2, description, posting, running): (
            Option<String>,
            DateOrPeriod,
            Option<String>,
            Posting,
            MixedAmount,
        ),
    ) -> Self {
        Self {
            date,
            date2: match date2 {
                DateOrPeriod::Date(date2) => date2,
                DateOrPeriod::Period(_) => None,
            },
            description,
            posting,
            running,
        }
    }
}

impl
    From<(
        Transaction,
        Transaction,
        bool,
        Vec<String>,
        MixedAmount,
        MixedAmount,
    )> for AregisterRow
{
    fn from(
        (original, transaction, split, other_accounts, change, balance): (
            Transaction,
            Transaction,
            bool,
            Vec<String>,
            MixedAmount,
            MixedAmount,
        ),
    ) -> Self {
        Self {
            original,
            transaction,
            split,
            other_accounts,
            change,
            balance,
        }
    }
}

/// A row name: the string, or `None` for anything else (a totals row's `[]`).
fn name_or_none<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Name {
        Text(String),
        Other(IgnoredAny),
    }
    Ok(match Name::deserialize(deserializer)? {
        Name::Text(name) => Some(name),
        Name::Other(_) => None,
    })
}

/// A `decimalMantissa`, exactly. hledger writes one past about `1e19` in
/// scientific notation with every digit kept (`1.8415343874285714286e19`, from
/// a `-A` average at 10 places), which an integer read stops at, so the number
/// is read as its JSON text.
fn exact_mantissa<'de, D>(deserializer: D) -> Result<i128, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
    parse_mantissa(raw.get()).ok_or_else(|| {
        serde::de::Error::custom(format!(
            "decimalMantissa {} is not a whole number that fits",
            raw.get()
        ))
    })
}

/// A JSON number's text (`-5`, `123…`, `1.84e19`, `2E+3`) as an `i128`;
/// `None` when it isn't a whole number or doesn't fit.
fn parse_mantissa(text: &str) -> Option<i128> {
    let (number, exponent) = match text.split_once(['e', 'E']) {
        Some((number, exponent)) => (number, exponent.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits: i128 = format!("{whole}{fraction}").parse().ok()?;
    let shift = exponent.checked_sub(i32::try_from(fraction.len()).ok()?)?;
    let scale = 10_i128.checked_pow(shift.unsigned_abs())?;
    if shift >= 0 {
        digits.checked_mul(scale)
    } else {
        (digits % scale == 0).then(|| digits / scale)
    }
}

/// An `astyle`, or `None` when it is absent or has a shape we do not know —
/// see the module docs on why a style never fails an amount.
fn lenient_style<'de, D>(deserializer: D) -> Result<Option<RawStyle>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Style {
        Known(RawStyle),
        Other(IgnoredAny),
    }
    Ok(match Style::deserialize(deserializer)? {
        Style::Known(style) => Some(style),
        Style::Other(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usd(mantissa: i64, places: u64) -> serde_json::Value {
        json!({
            "acommodity": "$",
            "aquantity": {"decimalMantissa": mantissa, "decimalPlaces": places, "floatingPoint": 0.1},
            "astyle": {"ascommodityside": "L", "ascommodityspaced": false, "asdecimalmark": ".",
                       "asdigitgroups": [",", [3]], "asprecision": 2, "asrounding": "HardRounding"}
        })
    }

    #[test]
    fn amounts_are_exact_and_keep_their_style() {
        let amount: Amount = serde_json::from_value(usd(1, 2)).expect("amount");
        assert_eq!(amount.commodity, "$");
        assert_eq!(amount.quantity, Dec::new(1, 2));
        let style = amount.style.expect("style");
        assert_eq!(style.side, CommoditySide::Left);
        assert!(!style.spaced);
        assert_eq!(style.decimal_mark, Some('.'));
        assert_eq!(
            style.digit_groups.as_deref(),
            Some(&DigitGroups {
                mark: ',',
                sizes: vec![3]
            })
        );
        assert_eq!(style.precision, 2);
    }

    /// A mantissa past `i64` is still exact.
    #[test]
    fn a_wide_mantissa_is_kept() {
        let amount: Amount = serde_json::from_str(
            r#"{"acommodity": "", "aquantity": {"decimalMantissa": 123456789012345678901234, "decimalPlaces": 10}}"#,
        )
        .expect("amount");
        assert_eq!(
            amount.quantity,
            Dec::new(123_456_789_012_345_678_901_234, 10)
        );
        assert_eq!(amount.style, None, "no astyle, no style");
    }

    /// hledger's scientific-notation mantissa (a `-A` average of large
    /// numbers) decodes exactly, from text and from a `Value`.
    #[test]
    fn a_scientific_mantissa_is_exact() {
        let text = r#"{"acommodity": "TOK", "aquantity": {"decimalMantissa": 1.8415343874285714286e19, "decimalPlaces": 10}}"#;
        let amount: Amount = serde_json::from_str(text).expect("amount");
        assert_eq!(amount.quantity, Dec::new(18_415_343_874_285_714_286, 10));
        let value: serde_json::Value = serde_json::from_str(text).expect("value");
        assert!(
            Amount::deserialize(&value).is_ok(),
            "a Value (f64 digits) still decodes"
        );
    }

    #[test]
    fn mantissa_text_forms() {
        assert_eq!(parse_mantissa("-5"), Some(-5));
        assert_eq!(parse_mantissa("2E+3"), Some(2000));
        assert_eq!(parse_mantissa("-1.5e1"), Some(-15));
        assert_eq!(parse_mantissa("1.20e1"), Some(12));
        assert_eq!(parse_mantissa("1.5"), None, "not whole");
        assert_eq!(parse_mantissa("1e40"), None, "past i128");
    }

    /// A style we cannot read is dropped; the number survives.
    #[test]
    fn an_odd_style_is_dropped_not_fatal() {
        let amount: Amount = serde_json::from_value(json!({
            "acommodity": "€",
            "aquantity": {"decimalMantissa": -5, "decimalPlaces": 0},
            "astyle": {"ascommodityside": "M"}
        }))
        .expect("amount");
        assert_eq!(amount.quantity, Dec::new(-5, 0));
        assert_eq!(amount.style, None);
        let natural: Amount = serde_json::from_value(json!({
            "acommodity": "X",
            "aquantity": {"decimalMantissa": 15, "decimalPlaces": 1},
            "astyle": {"ascommodityside": "R", "ascommodityspaced": true,
                       "asdecimalmark": null, "asdigitgroups": null, "asprecision": null}
        }))
        .expect("natural precision");
        assert_eq!(natural.style.expect("style").precision, 1);
    }

    #[test]
    fn period_labels() {
        let span = |a: &str, b: &str| Span {
            start: Some(a.to_string()),
            end: Some(b.to_string()),
        };
        assert_eq!(span("2026-03-01", "2026-04-01").label(), "2026-03");
        assert_eq!(span("2026-12-01", "2027-01-01").label(), "2026-12");
        assert_eq!(span("2026-01-01", "2027-01-01").label(), "2026");
        assert_eq!(span("2026-04-01", "2026-07-01").label(), "2026Q2");
        assert_eq!(span("2026-03-02", "2026-03-09").label(), "2026-03-02");
        assert_eq!(Span::default().label(), "");
    }

    #[test]
    fn a_budget_cell_is_a_pair_with_optional_halves() {
        let cell: BudgetCell = serde_json::from_value(json!([[usd(100, 0)], null])).expect("cell");
        assert_eq!(cell.actual.expect("actual")[0].quantity, Dec::new(100, 0));
        assert_eq!(cell.budget, None);
        let cell: BudgetCell = serde_json::from_value(json!([null, []])).expect("cell");
        assert_eq!(cell.actual, None);
        assert_eq!(cell.budget, Some(Vec::new()));
    }

    #[test]
    fn costs_and_balance_assertions_decode() {
        let posting: Posting = serde_json::from_value(json!({
            "paccount": "assets:broker",
            "pamount": [{
                "acommodity": "AAPL",
                "aquantity": {"decimalMantissa": 10, "decimalPlaces": 0},
                "acost": {"tag": "TotalCost", "contents": usd(5000, 2)}
            }],
            "pbalanceassertion": {"baamount": usd(-15123, 2), "bainclusive": false,
                                  "batotal": true, "baposition": {"sourceLine": 3}}
        }))
        .expect("posting");
        let cost = posting.amount[0].cost.as_deref().expect("cost");
        assert_eq!(cost.kind, CostKind::Total);
        assert_eq!(cost.amount.quantity, Dec::new(5000, 2));
        let assertion = posting.balance_assertion.expect("assertion");
        assert!(assertion.total && !assertion.inclusive);
        assert_eq!(assertion.amount.quantity, Dec::new(-15123, 2));
        let unit: Amount = serde_json::from_value(json!({
            "acommodity": "X",
            "aquantity": {"decimalMantissa": 1, "decimalPlaces": 0},
            "acost": {"tag": "UnitCost", "contents": usd(5, 0)}
        }))
        .expect("unit cost");
        assert_eq!(unit.cost.expect("cost").kind, CostKind::Unit);
    }

    /// `register -M` writes the line's period where the secondary date goes.
    #[test]
    fn an_interval_register_line_has_a_period_not_a_date2() {
        let posting = json!({"paccount": "expenses:food", "pamount": [usd(100, 2)]});
        let row: RegisterRow = serde_json::from_value(json!([
            "2025-01-01", {"tag": "MonthPeriod", "contents": [2025, 1]}, null, posting, [usd(100, 2)]
        ]))
        .expect("an interval line");
        assert_eq!(row.date.as_deref(), Some("2025-01-01"));
        assert_eq!(row.date2, None);
        let row: RegisterRow =
            serde_json::from_value(json!(["2025-01-01", "2025-01-03", "Shop", posting, []]))
                .expect("a plain line");
        assert_eq!(row.date2.as_deref(), Some("2025-01-03"));
    }
}
