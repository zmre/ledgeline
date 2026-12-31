//! Income statement / P&L — port of `web/src/lib/reports/incomeStatement.ts`,
//! plus the grouped/valued adaptive-GAAP report.

use super::ReportError;
use super::account_groups::{GroupSource, humanized_segment, nearest_declared};
use super::account_types::{AccountType, AccountTypes, is_category};
use super::aggregate::{
    PostingFilter, account_totals, at_depth, effective_date, roll_up, slot_mut,
};
use super::balance_sheet::{Valuation, signed, valued_keeping_unpriced};
use super::budget::RangeGoals;
use super::conversion::{CommodityTally, Conversion, Converted, Converter, ReportPrices, admit};
use super::mixed_amount::MixedAmount;
use super::outline::{OutlineKind, OutlineNode, label_for, outline};
use super::periods::{BucketSpan, Interval, add_days, days_between, range_buckets};
use super::prices::{PriceDb, ValuationMeta};
use super::sections::build_section;
use super::types::{ReportMeta, SectionedReport};
use crate::model::{AccountDeclaration, Commodity, Journal, Transaction};
use crate::price_table::PriceSet;
use crate::scope::{Entries, Entry};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Revenues + expenses over `[from, to]` (both INCLUSIVE). Presentation matches
/// `hledger is`: revenues are sign-flipped (positive = earned); `grand_total` =
/// revenues(displayed) − expenses = net income.
///
/// `declared` carries the journal's `type:` declarations so a cost booked
/// outside an `expenses:` root still counts as an expense.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn income_statement<'t>(
    txns: impl Into<Entries<'t>>,
    from: &str,
    to: &str,
    depth: usize,
    declared: &BTreeMap<String, AccountType>,
) -> Result<SectionedReport, ReportError> {
    let direct = account_totals(
        txns,
        &PostingFilter {
            from: Some(from),
            to: Some(to),
            ..PostingFilter::default()
        },
    )?;
    let clamped = at_depth(&roll_up(&direct)?, depth);
    let revenues = build_section(
        "Revenues",
        AccountType::Revenue,
        &direct,
        &clamped,
        declared,
        true,
    )?;
    let expenses = build_section(
        "Expenses",
        AccountType::Expense,
        &direct,
        &clamped,
        declared,
        false,
    )?;
    let grand_total = revenues.total.ma_add(&expenses.total.ma_neg()?)?;
    Ok(SectionedReport {
        as_of: None,
        from: Some(from.to_string()),
        to: Some(to.to_string()),
        sections: vec![revenues, expenses],
        grand_total,
    })
}

// ===========================================================================
// Grouped, valued income statement
// ===========================================================================

/// The `account` tag that picks an income-statement box.
pub const IS_SECTION_TAG: &str = "issection";

/// One of the seven boxes an income-statement account can land in — the closed
/// vocabulary of the [`IS_SECTION_TAG`] tag.
///
/// Closed, and CODED, for the reason recorded in `account-type-not-name`: a
/// classification that decides MEMBERSHIP must never match English words,
/// because the failure mode is a section that reads zero and a chart of accounts
/// may be in any language. `isgroup:` is free text for the same reason inverted
/// — it only decides which LINE an account prints on inside a box it is already
/// in, so there is no table for it to fail to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IsSectionKind {
    /// Revenue / turnover. Displayed sign-flipped, so it reads positive.
    Revenue,
    /// Cost of revenue (COGS) — what Gross profit is measured against.
    Cogs,
    /// Operating expenses; titled plain "Expenses" in the simple two-box form.
    Opex,
    /// Depreciation & amortization, split out of `opex` so EBITDA can exist.
    Depreciation,
    /// Interest expense.
    Interest,
    /// Income taxes.
    Tax,
    /// Everything non-operating, revenue and expense alike. The one genuinely
    /// MIXED box — a grant and a lawsuit settlement can share it — so it is
    /// presented as a signed net contribution and is allowed to print negative.
    Other,
}

/// A subtotal ruled between two boxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsSubtotalKind {
    /// Revenue − cost of revenue.
    GrossProfit,
    /// Gross profit − operating expenses, ABOVE the D&A box.
    Ebitda,
    /// EBITDA − depreciation & amortization.
    OperatingIncome,
    /// Operating income + other income & expense − interest.
    PretaxIncome,
}

/// Inputs to [`income_statement_grouped`].
#[derive(Debug, Clone)]
pub struct IsOpts<'a> {
    /// Inclusive range start.
    pub from: &'a str,
    /// Inclusive range end.
    pub to: &'a str,
    /// The basis every displayed number is on.
    pub value: Valuation,
    /// Override the valuation target; defaults to `prices.base_commodity()`.
    pub value_in: Option<Commodity>,
    /// Also report the immediately preceding window of equal length. Ignored by
    /// [`income_statement_columns`], which has no prior comparison.
    pub compare: bool,
    /// Clip each group's rows to this many account segments, as
    /// `hledger is --depth N` does: a deeper account folds into its ancestor
    /// rather than disappearing. `None` lists every account (the P&L's
    /// default); `Some(0)` lists none. Totals never change.
    pub depth: Option<usize>,
    /// Each account's OWN declared `name:` tag (not inherited), the row labels
    /// of the outline. Empty: every label is a humanized segment.
    pub names: &'a BTreeMap<String, String>,
    /// The Budget column: each goal account's OWN goal firings over
    /// `[from, to]`, as written in its `~` rules ([`super::budget::range_goals`]).
    /// `None` leaves every `budget` figure `None` and
    /// [`IncomeStatementReport::budgeted`] false; `Some` places each goal on
    /// the outline. Goals on accounts this statement
    /// doesn't show (an asset savings goal) are ignored.
    pub budget: Option<&'a RangeGoals>,
}

/// An inclusive date range — the window a set of `prior` figures covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateRange {
    /// Inclusive start.
    pub from: String,
    /// Inclusive end.
    pub to: String,
}

/// One figure per window: the current period's, plus the prior window's when
/// comparing — the shape of the Total-mode statement.
///
/// `prior` is `None` for the WHOLE report or for none of it — it mirrors
/// [`IsOpts::compare`] — because every figure is cut from the same window list
/// (see [`Figures`]): a line present in only one period is a
/// `MixedAmount::new()` on the other side, never a missing `prior`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Amounts {
    /// The reported window's figure.
    pub current: MixedAmount,
    /// The equal-length preceding window's, when comparing.
    pub prior: Option<MixedAmount>,
}

impl Amounts {
    /// The Total-mode shape of `[current]` or `[current, prior]`. Fallible only
    /// to share one signature with [`Columns::shaped`].
    fn shaped(figures: Figures) -> Result<Self, ReportError> {
        let mut windows = figures.0.into_iter();
        Ok(Self {
            current: windows.next().unwrap_or_default(),
            prior: windows.next(),
        })
    }
}

/// One figure per interval bucket plus their Total — the shape of the
/// interval-mode statement ([`income_statement_columns`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Columns {
    /// One figure per [`IncomeStatementReport::buckets`] entry, oldest → newest.
    pub values: Vec<MixedAmount>,
    /// The sum of `values` — the Total column. Under market valuation each
    /// bucket is valued at ITS OWN end, so this is deliberately NOT one
    /// whole-range valuation: it is what the columns to its left add up to.
    pub total: MixedAmount,
}

impl Columns {
    /// The interval-mode shape of one figure per bucket.
    fn shaped(figures: Figures) -> Result<Self, ReportError> {
        let total = figures
            .0
            .iter()
            .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?;
        Ok(Self {
            values: figures.0,
            total,
        })
    }
}

/// One figure per reported window, in window order — the currency EVERY total
/// in this report is computed in, whichever shape it is finally handed out as.
///
/// Total mode's windows are `[current, prior?]` (shaped into [`Amounts`]),
/// interval mode's are its buckets (shaped into [`Columns`]). One summing path
/// for both is what keeps a group total, a section total and net income
/// agreeing in either.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Figures(Vec<MixedAmount>);

impl Figures {
    /// The additive identity over `windows` windows.
    fn zero(windows: usize) -> Self {
        Self(vec![MixedAmount::new(); windows])
    }

    /// Commodity-wise addition, window by window. The shapes always agree by
    /// construction: every figure is cut from the same window list.
    fn ma_add(&self, other: &Self) -> Result<Self, ReportError> {
        Ok(Self(
            self.0
                .iter()
                .zip(&other.0)
                .map(|(mine, theirs)| mine.ma_add(theirs))
                .collect::<Result<_, _>>()?,
        ))
    }

    /// Negated in every window.
    fn ma_neg(&self) -> Result<Self, ReportError> {
        self.signed(true)
    }

    /// Negated in every window when the section is displayed sign-flipped —
    /// [`super::balance_sheet::signed`], applied per window so the two
    /// statements cannot disagree about what a flip is.
    fn signed(&self, flip: bool) -> Result<Self, ReportError> {
        Ok(Self(
            self.0
                .iter()
                .map(|ma| signed(ma, flip))
                .collect::<Result<_, _>>()?,
        ))
    }

    /// True when every window is empty.
    fn is_zero(&self) -> bool {
        self.0.iter().all(MixedAmount::is_zero)
    }
}

/// One account's line inside an expanded group.
///
/// `A` is the figure shape — [`Amounts`] in Total mode, [`Columns`] in interval
/// mode — here and on every statement type below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsRow<A = Amounts> {
    /// What the row is in the group's outline: a heading prints
    /// its label only; an account or `(other)` row prints its figure.
    pub kind: OutlineKind,
    /// What to print: the account's own `name:` tag, else its humanized last
    /// segment (`(other)` appended on an [`OutlineKind::Other`] row).
    pub label: String,
    /// Indent within the group, 0 = directly under the group heading.
    pub level: usize,
    /// Full, colon-delimited account name (shown on hover).
    pub account: String,
    /// Number of `:`-separated segments in `account`.
    pub depth: usize,
    /// The figure of the members this row stands for, displayed with its
    /// section's sign: a heading's or a clipped account's whole subtree within
    /// the group, an `(other)` row's own postings. Group and section totals
    /// never sum these rows; they sum the members directly, so nothing here is
    /// counted twice.
    pub amounts: A,
    /// The goals placed on this row or beneath it, displayed
    /// with the section's sign, over the report's whole `[from, to]`. `None`
    /// when no goal sits here or the Budget column is off.
    pub budget: Option<MixedAmount>,
}

/// One line of a box: an `isgroup:` name or a humanized path segment, plus the
/// accounts behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsGroup<A = Amounts> {
    /// Display name — an `isgroup:` tag verbatim, or a humanized segment.
    pub name: String,
    /// Which resolution step named it ([`GroupSource::Tag`] or
    /// [`GroupSource::Segment`]; this statement has no built-in groups).
    pub source: GroupSource,
    /// The group's outline rows in display order: its members,
    /// clipped to the report's depth, with headings where two or more share
    /// an ancestor.
    pub rows: Vec<IsRow<A>>,
    /// Summed over the group's MEMBERS, not over `rows` (RPT-1/RPT-4) — the two
    /// coincide here, and the test that says so is what keeps them coinciding.
    pub total: A,
    /// Every goal placed in this group, summed. `None` when there
    /// is none or the Budget column is off.
    pub budget: Option<MixedAmount>,
}

/// A subtotal ruled beneath the box it follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsSubtotal<A = Amounts> {
    /// Which rung of the ladder.
    pub kind: IsSubtotalKind,
    /// Display label.
    pub label: String,
    /// A running total of every box printed ABOVE it — never of anything below.
    pub total: A,
    /// The same running total over the boxes' goals; `None` when no box above
    /// has one or the Budget column is off.
    pub budget: Option<MixedAmount>,
}

/// One box of the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsSection<A = Amounts> {
    /// Which box.
    pub kind: IsSectionKind,
    /// Display title (which, for `opex` alone, depends on
    /// [`IncomeStatementReport::multi_step`]).
    pub title: String,
    /// Lines, sorted by name.
    pub groups: Vec<IsGroup<A>>,
    /// Summed over the section's MEMBERS, not over `groups`.
    pub total: A,
    /// Subtotals printed after this box. They hang off a section rather than
    /// floating in the section list so a subtotal can never outlive the box it
    /// follows — when a box is omitted, its subtotals fall to the previous one.
    pub trailing: Vec<IsSubtotal<A>>,
    /// Every goal in this box, placed in a group or not. `None` when there is
    /// none or the Budget column is off.
    pub budget: Option<MixedAmount>,
    /// Goals whose accounts are spread over several groups: no
    /// single row's actual matches them, so they count only in
    /// [`budget`](Self::budget), and the view footnotes them.
    pub budget_unplaced: Vec<UnplacedBudget>,
}

/// A goal shown only in its section's total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnplacedBudget {
    /// The goal account's full path.
    pub account: String,
    /// Its outline label, for the footnote.
    pub label: String,
}

/// A grouped, valued income statement with an adaptive GAAP subtotal ladder.
///
/// `A = Amounts` is the Total-mode statement ([`income_statement_grouped`]),
/// `A = Columns` the interval-mode one ([`income_statement_columns`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomeStatementReport<A = Amounts> {
    /// Inclusive range start.
    pub from: String,
    /// Inclusive range end.
    pub to: String,
    /// The window the `prior` figures cover, when comparing. Always `None` in
    /// interval mode.
    pub prior: Option<DateRange>,
    /// Interval mode's columns, oldest → newest — one per [`Columns::values`]
    /// entry, the first clamped to `from` and the last to `to`. Empty in Total
    /// mode.
    pub buckets: Vec<BucketSpan>,
    /// The commodity everything is valued into — `Some` only when
    /// [`Valuation::Market`] found a target. On a converted statement
    /// ([`income_statement_converted`]), [`Converter::shown_in`].
    pub base: Option<Commodity>,
    /// Non-empty sections only, in ladder order.
    pub sections: Vec<IsSection<A>>,
    /// `−sum(every classified account)`, in each window.
    pub net_income: A,
    /// Whether the Budget column was asked for ([`IsOpts::budget`] is `Some`):
    /// the switch that says every `budget` figure in the tree is meaningful.
    pub budgeted: bool,
    /// The goals' contribution to net income, `None` when no goal is on the
    /// statement.
    pub net_income_budget: Option<MixedAmount>,
    /// Whether the GAAP ladder materialised — see [`multi_step`].
    pub multi_step: bool,
    /// The deepest account (in `:`-segments) among the statement's members,
    /// unclipped: the Depth slider's max, so it spans this P&L rather than the
    /// whole journal. 0 for a statement with no members.
    pub max_depth: usize,
    /// Commodities the market valuation could not reach (sorted, deduped).
    pub meta: ReportMeta,
}

/// Parse an [`IS_SECTION_TAG`] value, case-insensitively; `None` when it is not
/// one of the seven codes.
///
/// Deliberately WITHOUT the forgiving superset
/// [`super::account_types::parse_account_type_tag`] grew. That one had to accept
/// plurals because hledger rejects the directive outright and ours could not, so
/// the choice was between a superset and a silent misfiling. Here there is no
/// such constraint — this tag is ours alone — so the third option is available
/// and is the right one: [`account_sections_from`] treats anything unrecognised
/// as undeclared and
/// [`journal_to_tag_diagnostics`](crate::wire::journal_to_tag_diagnostics)
/// reports it as an `account-tag` finding naming the account, the value and the
/// alternatives.
#[must_use]
pub fn parse_is_section_tag(value: &str) -> Option<IsSectionKind> {
    match value.trim().to_lowercase().as_str() {
        "revenue" => Some(IsSectionKind::Revenue),
        "cogs" => Some(IsSectionKind::Cogs),
        "opex" => Some(IsSectionKind::Opex),
        "depreciation" => Some(IsSectionKind::Depreciation),
        "interest" => Some(IsSectionKind::Interest),
        "tax" => Some(IsSectionKind::Tax),
        "other" => Some(IsSectionKind::Other),
        _ => None,
    }
}

/// Declared `issection:` values per account, read off a parsed journal's
/// `account` directives — the section analogue of
/// [`super::account_types::declared_types`].
#[must_use]
pub fn account_sections(journal: &Journal) -> BTreeMap<String, IsSectionKind> {
    account_sections_from(&journal.accounts)
}

/// [`account_sections`] over a bare slice of declarations.
///
/// An EMPTY value reads as no declaration at all, exactly as
/// [`super::account_groups::declared_groups_from`] treats one: `; issection:`
/// with nothing after it names no section, and the two tag readers answering
/// differently about the same syntax would be its own trap.
///
/// An UNRECOGNISED value reads the same way — as no declaration — so the
/// account falls back to its type-inferred section and the statement still
/// renders. It is not silent: the typo is reported as an `account-tag`
/// diagnostic by [`journal_to_tag_diagnostics`](crate::wire::journal_to_tag_diagnostics),
/// which is where every closed-vocabulary account tag now answers for itself.
/// This function used to refuse the whole report instead, on the argument that a
/// silent fallback leaves the user's box reading zero with nothing on screen to
/// say why. The second half of that argument was right and is preserved by the
/// diagnostic; the first half made one typo take the entire P&L tab down.
#[must_use]
pub fn account_sections_from(accounts: &[AccountDeclaration]) -> BTreeMap<String, IsSectionKind> {
    accounts
        .iter()
        .filter_map(|decl| {
            decl.tags
                .iter()
                .find(|(key, _)| key == IS_SECTION_TAG)
                .map(|(_, value)| value.trim())
                .filter(|value| !value.is_empty())
                .and_then(parse_is_section_tag)
                .map(|kind| (decl.name.0.clone(), kind))
        })
        .collect()
}

/// One window's per-account figures on the display basis.
pub(crate) type Totals = BTreeMap<String, MixedAmount>;

/// How a statement hands its per-window [`Figures`] out: [`Amounts::shaped`]
/// (Total mode) or [`Columns::shaped`] (interval mode).
type Shape<A> = fn(Figures) -> Result<A, ReportError>;

/// When a subtotal is worth printing.
enum Guard {
    /// Only when the named box renders at all.
    Section(IsSectionKind),
    /// Only once the ladder has materialised.
    MultiStep,
}

impl Guard {
    fn holds(&self, present: &BTreeSet<IsSectionKind>, multi_step: bool) -> bool {
        match self {
            Self::Section(kind) => present.contains(kind),
            Self::MultiStep => multi_step,
        }
    }
}

/// One rung of the ladder: a box, what it is called, whether it is displayed
/// sign-flipped, and the subtotal ruled beneath it.
struct Rung {
    kind: IsSectionKind,
    /// Title in the simple two-box form.
    simple_title: &'static str,
    /// Title once the ladder has materialised, when it differs.
    multi_step_title: Option<&'static str>,
    /// Displayed as `−sum` rather than `+sum`.
    flip: bool,
    /// `(kind, label, guard)` for the subtotal printed after this box.
    trailing: Option<(IsSubtotalKind, &'static str, Guard)>,
}

impl Rung {
    fn title(&self, multi_step: bool) -> &'static str {
        match self.multi_step_title {
            Some(title) if multi_step => title,
            _ => self.simple_title,
        }
    }
}

/// The statement, in presentation order.
///
/// # Why EBITDA sits above D&A
///
/// It makes every subtotal a running total of everything printed above it, which
/// is the order a real statement uses and the property that stops any line being
/// the sum of things both above and below it. EBITDA is suppressed when there is
/// no D&A box because it would then be numerically identical to Operating
/// income — the duplicate-total complaint this whole report exists to fix.
///
/// # Why `flip` is one field and not two
///
/// A section's contribution to net income is `−sum(members)` for ALL seven,
/// whatever `flip` says: `flip` negates the DISPLAYED figure, and for a flipped
/// section the contribution is `+displayed` while for an unflipped one it is
/// `−displayed`. Both reduce to `−sum`. So `flip` is purely presentational and
/// the ladder arithmetic never consults it — which is what makes `other`, the
/// mixed box, need no special case at all.
const LADDER: [Rung; 7] = [
    Rung {
        kind: IsSectionKind::Revenue,
        simple_title: "Revenue",
        multi_step_title: None,
        flip: true,
        trailing: None,
    },
    Rung {
        kind: IsSectionKind::Cogs,
        simple_title: "Cost of revenue",
        multi_step_title: None,
        flip: false,
        trailing: Some((
            IsSubtotalKind::GrossProfit,
            "Gross profit",
            Guard::Section(IsSectionKind::Cogs),
        )),
    },
    Rung {
        kind: IsSectionKind::Opex,
        // The same section either way: only the label moves, so no account
        // changes box when a journal grows its first `cogs:` tag.
        simple_title: "Expenses",
        multi_step_title: Some("Operating expenses"),
        flip: false,
        trailing: Some((
            IsSubtotalKind::Ebitda,
            "EBITDA",
            Guard::Section(IsSectionKind::Depreciation),
        )),
    },
    Rung {
        kind: IsSectionKind::Depreciation,
        simple_title: "Depreciation & amortization",
        multi_step_title: None,
        flip: false,
        trailing: Some((
            IsSubtotalKind::OperatingIncome,
            "Operating income",
            Guard::MultiStep,
        )),
    },
    Rung {
        kind: IsSectionKind::Other,
        simple_title: "Other income & expense",
        multi_step_title: None,
        flip: true,
        trailing: None,
    },
    Rung {
        kind: IsSectionKind::Interest,
        simple_title: "Interest",
        multi_step_title: None,
        flip: false,
        trailing: Some((
            IsSubtotalKind::PretaxIncome,
            "Income before taxes",
            Guard::Section(IsSectionKind::Tax),
        )),
    },
    Rung {
        kind: IsSectionKind::Tax,
        simple_title: "Income taxes",
        multi_step_title: None,
        flip: false,
        trailing: None,
    },
];

/// Every reported window's figures, keyed by account, in window order.
struct Windows {
    totals: Vec<Totals>,
}

impl Windows {
    /// One account's figure in each window. ABSENT reads as zero, which is
    /// precisely what a line present in only some windows must show in the
    /// others — the union merge, in one line.
    fn amounts(&self, account: &str) -> Figures {
        Figures(
            self.totals
                .iter()
                .map(|totals| totals.get(account).cloned().unwrap_or_default())
                .collect(),
        )
    }

    /// Commodity-wise sum over `accounts`, in each window.
    ///
    /// EVERY total in this report comes through here, over a set of MEMBER
    /// account names — never over displayed rows — so a group total, a section
    /// total and net income cannot disagree (RPT-1/RPT-4).
    fn sum(&self, accounts: &BTreeSet<String>) -> Result<Figures, ReportError> {
        self.sum_of(accounts)
    }

    /// [`sum`](Self::sum) over any run of member names.
    fn sum_of<'a>(
        &self,
        accounts: impl IntoIterator<Item = &'a String>,
    ) -> Result<Figures, ReportError> {
        accounts
            .into_iter()
            .try_fold(Figures::zero(self.totals.len()), |acc, account| {
                acc.ma_add(&self.amounts(account))
            })
    }
}

/// The immediately preceding window of EQUAL length: `prior_to = from − 1 day`,
/// `prior_from = prior_to − (to − from)`.
///
/// No calendar special-casing. A full calendar year already yields the prior
/// calendar year (`2026-01-01..2026-12-31` → `2025-01-01..2025-12-31`), and
/// every other range gets an honest apples-to-apples duration whose dates the
/// caller can put in the column header.
pub(super) fn prior_window(current: &DateRange) -> DateRange {
    let to = add_days(&current.from, -1);
    let span = days_between(&current.from, &current.to);
    DateRange {
        from: add_days(&to, -span),
        to,
    }
}

/// The windows a Total-mode statement over `window` reports: the window itself,
/// then its [`prior_window`] when `compare` is on.
#[must_use]
pub fn compared_windows(window: &DateRange, compare: bool) -> Vec<DateRange> {
    std::iter::once(window.clone())
        .chain(compare.then(|| prior_window(window)))
        .collect()
}

impl From<&BucketSpan> for DateRange {
    fn from(span: &BucketSpan) -> Self {
        Self {
            from: span.from.clone(),
            to: span.to.clone(),
        }
    }
}

/// One window's per-account figures on the display basis, restricted to the
/// accounts this statement shows.
///
/// The window is valued at ITS OWN end, so the prior column agrees with the
/// `hledger is -V` you would have run over that range last year. Valuing both at
/// the report's `to` would make a cleaner change column and a prior column that
/// disagrees with the report it is being compared against; parity wins.
fn window_totals(
    direct: Totals,
    window: &DateRange,
    opts: &IsOpts,
    prices: &PriceDb,
    target: Option<&Commodity>,
    on_statement: &impl Fn(&str) -> bool,
    meta: &mut ValuationMeta,
) -> Result<Totals, ReportError> {
    // RPT-2: membership is decided on the DIRECT totals, before anything is
    // valued or summed. Narrowing here also keeps `meta.unpriced` to commodities
    // the reader can actually see on this statement.
    let on_sheet = direct
        .into_iter()
        .filter(|(account, _)| on_statement(account));
    match (opts.value, target) {
        (Valuation::Market, Some(base)) => on_sheet
            .map(|(account, ma)| {
                Ok((
                    account,
                    valued_keeping_unpriced(&ma, base, prices, &window.to, meta)?,
                ))
            })
            .collect(),
        _ => Ok(on_sheet.collect()),
    }
}

/// One window's DIRECT per-account totals: every posting dated inside it,
/// summed as written, or at cost when `at_cost`. What [`window_totals`] narrows
/// and values; a projection's real side keeps them for its lookback windows.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub(crate) fn window_direct(
    txns: &[Transaction],
    window: &DateRange,
    at_cost: bool,
) -> Result<Totals, ReportError> {
    Ok(account_totals(
        txns,
        &PostingFilter {
            from: Some(&window.from),
            to: Some(&window.to),
            at_cost,
            ..PostingFilter::default()
        },
    )?)
}

/// The segment index the untagged fallback names a group from: the first
/// segment AFTER the prefix every member of the section shares, capped at
/// `min_segments − 1`.
///
/// The cap is what makes the rule total — it guarantees at least one segment
/// remains for the shortest member, so a direct posting to a section root still
/// gets a line rather than an empty name.
///
/// | Section members | shared | index |
/// |---|---|---|
/// | `income:salary`, `income:dividends` | `income` | 1 (Salary, Dividends) |
/// | `expenses:food:groceries`, `expenses:housing:rent` | `expenses` | 1 (Food, Housing) |
/// | `cogs:materials`, `expenses:rent` | *(none)* | 0 (Cogs, Expenses) |
/// | `expenses`, `expenses:food:groceries` | *(capped)* | 0 (Expenses) |
///
/// On a single-rooted chart — which `assets:`/`liabilities:`/`equity:` always
/// are — this is EXACTLY the balance sheet's "second path segment", so the two
/// statements group alike rather than contradicting each other.
fn group_segment_index(members: &BTreeSet<String>) -> usize {
    let mut names = members.iter();
    let Some(first) = names.next() else {
        return 0;
    };
    let first: Vec<&str> = first.split(':').collect();
    let common = names.fold(first.len(), |common, account| {
        account
            .split(':')
            .zip(first.iter().copied())
            .take(common)
            .take_while(|(segment, shared)| segment == shared)
            .count()
    });
    let min_segments = members
        .iter()
        .map(|account| account.split(':').count())
        .min()
        .unwrap_or(1);
    common.min(min_segments.saturating_sub(1))
}

/// The line an account prints on inside its box: `isgroup:` on the account
/// itself, else on its nearest declared ANCESTOR (it inherits, like `type:`),
/// else the humanized segment at `index`.
///
/// There is no type or commodity step here, unlike the balance sheet's: an
/// income-statement account has already been placed in a box by `issection:`,
/// and neither signal would say anything further about which line it belongs on.
fn resolve_group(
    account: &str,
    declared: &BTreeMap<String, String>,
    index: usize,
) -> (String, GroupSource) {
    match nearest_declared(declared, account) {
        Some(name) => (name.clone(), GroupSource::Tag),
        None => (
            // The last segment for one shorter than any the index is from.
            humanized_segment(
                account
                    .split(':')
                    .take(index + 1)
                    .last()
                    .unwrap_or_default(),
            ),
            GroupSource::Segment,
        ),
    }
}

/// The line each of a box's accounts prints on, resolved once for the whole box.
///
/// [`build_groups`] inverts this into the box's lines and [`super::flows`] reads
/// it to name a Sankey node, so a group cannot be called one thing in the table
/// and another in the diagram above it. `named_among` is the box's accounts that
/// decide the names: `members`, or under a filter the whole books', so a line
/// keeps the name it has without one.
pub(super) fn section_groups(
    members: &BTreeSet<String>,
    named_among: &BTreeSet<String>,
    declared: &BTreeMap<String, String>,
) -> BTreeMap<String, (String, GroupSource)> {
    let index = group_segment_index(named_among);
    members
        .iter()
        .map(|account| (account.clone(), resolve_group(account, declared, index)))
        .collect()
}

/// The box an account prints in, or `None` when it is not on this statement at
/// all. This is the five-step resolution [`income_statement_grouped`] documents.
///
/// A function rather than a closure inside that report because [`super::flows`]
/// draws the same accounts and must partition them identically; two copies of
/// this walk is two answers to "is this account revenue", and the diagram would
/// disagree with the box beneath it about what is in it.
pub(super) fn section_resolver<'a>(
    sections: &'a BTreeMap<String, IsSectionKind>,
    types: &'a AccountTypes,
) -> impl Fn(&str) -> Option<IsSectionKind> + 'a {
    move |account: &str| section_by_type(sections, account, types.resolve(account))
}

/// [`section_resolver`] for a budget goal's account, which may be a parent
/// standing for the accounts beneath it, so the group rule types it
/// ([`AccountTypes::resolve_group`]).
fn goal_section_resolver<'a>(
    sections: &'a BTreeMap<String, IsSectionKind>,
    types: &'a AccountTypes,
) -> impl Fn(&str) -> Option<IsSectionKind> + 'a {
    move |account: &str| section_by_type(sections, account, types.resolve_group(account))
}

/// The box an account of type `ty` reads in: none for a balance-sheet type,
/// else its nearest `issection:`, else Revenue or Opex by type.
fn section_by_type(
    sections: &BTreeMap<String, IsSectionKind>,
    account: &str,
    ty: Option<AccountType>,
) -> Option<IsSectionKind> {
    let is = |category| is_category(ty, category);
    if is(AccountType::Asset) || is(AccountType::Liability) || is(AccountType::Equity) {
        return None;
    }
    nearest_declared(sections, account).copied().or_else(|| {
        if is(AccountType::Revenue) {
            Some(IsSectionKind::Revenue)
        } else if is(AccountType::Expense) {
            Some(IsSectionKind::Opex)
        } else {
            None
        }
    })
}

/// One box's lines, sorted by name (a `BTreeMap` of buckets, so the sort is the
/// collection).
///
/// A group every one of whose members is exactly zero in every window is
/// dropped, matching hledger's own omission of all-zero accounts and the
/// balance sheet's rule: a heading with nothing under it is noise, and since its
/// total is zero by definition, dropping it cannot move the section total. Zero
/// ROWS inside a non-empty group are kept — that is exactly how a line present
/// in only one period shows its zero.
#[allow(clippy::too_many_arguments)]
fn build_groups<'g, A>(
    members: &BTreeSet<String>,
    named_among: &BTreeSet<String>,
    declared: &BTreeMap<String, String>,
    windows: &Windows,
    flip: bool,
    opts: &IsOpts,
    shape: Shape<A>,
    goals: &'g [Goal],
) -> Result<(Vec<IsGroup<A>>, Vec<&'g Goal>), ReportError> {
    let mut buckets: BTreeMap<String, (GroupSource, BTreeSet<String>)> = BTreeMap::new();
    for (account, (name, source)) in section_groups(members, named_among, declared) {
        buckets
            .entry(name)
            .or_insert_with(|| (source, BTreeSet::new()))
            .1
            .insert(account);
    }
    // A goal lands in a group only when every member it covers is in
    // that one group (and in this one box); otherwise only the box total has it.
    let touches = |goal: &Goal, accounts: &BTreeSet<String>| !goal.members.is_disjoint(accounts);
    let (placed, unplaced): (Vec<&Goal>, Vec<&Goal>) = goals.iter().partition(|goal| {
        !goal.spans_sections
            && buckets
                .values()
                .filter(|(_, accounts)| touches(goal, accounts))
                .count()
                == 1
    });
    let groups = buckets
        .into_iter()
        // A group a goal touches is kept even at zero: its row is where the
        // goal reads.
        .filter(|(_, (_, accounts))| {
            accounts
                .iter()
                .any(|account| !windows.amounts(account).is_zero())
                || goals.iter().any(|goal| touches(goal, accounts))
        })
        .map(|(name, (source, accounts))| {
            let mine: Vec<&Goal> = placed
                .iter()
                .copied()
                .filter(|goal| touches(goal, &accounts))
                .collect();
            Ok(IsGroup {
                name,
                source,
                rows: group_rows(&accounts, windows, flip, opts, shape, &mine)?,
                total: shape(windows.sum(&accounts)?.signed(flip)?)?,
                budget: displayed(goal_sum(mine.iter().map(|goal| &goal.amount))?, flip)?,
            })
        })
        .collect::<Result<_, ReportError>>()?;
    Ok((groups, unplaced))
}

/// One goal on this statement: its account, its OWN goal
/// over `[from, to]` on the display basis but in hledger's sign, and the
/// statement members it covers (the account itself and every member beneath
/// it, the accounts whose actuals `remap_account` would gather onto it).
#[derive(Debug, Clone)]
struct Goal {
    account: String,
    amount: MixedAmount,
    members: BTreeSet<String>,
    /// Its members sit in more than one box, so it is footnoted in the first.
    spans_sections: bool,
}

/// `account` itself or a descendant of it.
fn at_or_under(member: &str, account: &str) -> bool {
    member
        .strip_prefix(account)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// The accounts of `goals` that are members in their own right, with the box
/// each reads in: no member is at or beneath one, and no other goal is.
fn bare_goals<'g>(
    goals: &[&'g String],
    members: &BTreeMap<IsSectionKind, BTreeSet<String>>,
    resolve_section: &impl Fn(&str) -> Option<IsSectionKind>,
) -> Vec<(IsSectionKind, &'g String)> {
    goals
        .iter()
        .filter(|account| {
            !members
                .values()
                .flatten()
                .any(|member| at_or_under(member, account))
        })
        .filter(|account| {
            !goals
                .iter()
                .any(|other| other != *account && at_or_under(other, account))
        })
        .filter_map(|account| resolve_section(account).map(|kind| (kind, *account)))
        .collect()
}

/// Every P&L goal in `budget`, by the box it reads in (the first box in ladder
/// order holding one of its members). A goal with no member at or beneath it
/// becomes a member itself, a zero-actual row, when it resolves to a box and
/// no other goal sits beneath it (a parent goal aggregates its children's, so
/// those children stand for it). Goals off the statement are dropped.
fn statement_goals(
    budget: &BTreeMap<String, MixedAmount>,
    members: &mut BTreeMap<IsSectionKind, BTreeSet<String>>,
    resolve_section: &impl Fn(&str) -> Option<IsSectionKind>,
    mut value: impl FnMut(&MixedAmount) -> Result<MixedAmount, ReportError>,
) -> Result<BTreeMap<IsSectionKind, Vec<Goal>>, ReportError> {
    let covered = |members: &BTreeMap<IsSectionKind, BTreeSet<String>>, account: &str| {
        members
            .iter()
            .flat_map(|(kind, set)| set.iter().map(move |member| (*kind, member)))
            .filter(|(_, member)| at_or_under(member, account))
            .map(|(kind, member)| (kind, member.clone()))
            .collect::<Vec<_>>()
    };
    let accounts: Vec<&String> = budget.keys().collect();
    for (kind, account) in bare_goals(&accounts, members, resolve_section) {
        members.entry(kind).or_default().insert(account.clone());
    }
    let mut out: BTreeMap<IsSectionKind, Vec<Goal>> = BTreeMap::new();
    for (account, amount) in budget {
        let under = covered(members, account);
        let kinds: BTreeSet<IsSectionKind> = under.iter().map(|(kind, _)| *kind).collect();
        let Some(home) = LADDER
            .iter()
            .map(|rung| rung.kind)
            .find(|kind| kinds.contains(kind))
        else {
            continue;
        };
        out.entry(home).or_default().push(Goal {
            account: account.clone(),
            amount: value(amount)?,
            members: under.into_iter().map(|(_, member)| member).collect(),
            spans_sections: kinds.len() > 1,
        });
    }
    Ok(out)
}

/// The sum of `goals`, or `None` when there are none.
fn goal_sum<'a>(
    goals: impl IntoIterator<Item = &'a MixedAmount>,
) -> Result<Option<MixedAmount>, ReportError> {
    goals
        .into_iter()
        .try_fold(None, |acc: Option<MixedAmount>, goal| {
            Ok(Some(acc.unwrap_or_default().ma_add(goal)?))
        })
}

/// A goal sum with its section's displayed sign.
fn displayed(goal: Option<MixedAmount>, flip: bool) -> Result<Option<MixedAmount>, ReportError> {
    goal.map(|ma| signed(&ma, flip)).transpose()
}

/// Where one goal reads in a group's outline: the row whose
/// members are exactly the goal's, else, when the goal covers the whole
/// group, the group Total (`None`), else the smallest row containing it (the
/// goal's account was folded by depth or collapsed as a lone child), else the group
/// Total. `(other)` rows stand for a heading's own postings and are never a
/// goal's row.
fn place_goal(
    nodes: &[OutlineNode],
    group: &BTreeSet<String>,
    goal: &BTreeSet<String>,
) -> Option<usize> {
    let candidates = || {
        nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.kind != OutlineKind::Other)
    };
    let contains = |node: &OutlineNode| goal.iter().all(|member| node.members.contains(member));
    candidates()
        .find(|(_, node)| node.members.len() == goal.len() && contains(node))
        .map(|(index, _)| index)
        .or_else(|| {
            (goal != group)
                .then(|| {
                    candidates()
                        .filter(|(_, node)| contains(node))
                        .min_by_key(|(_, node)| (node.members.len(), Reverse(node.level)))
                        .map(|(index, _)| index)
                })
                .flatten()
        })
}

/// The index just past row `index`'s descendants.
fn subtree_end(nodes: &[OutlineNode], index: usize) -> usize {
    nodes[index + 1..]
        .iter()
        .position(|node| node.level <= nodes[index].level)
        .map_or(nodes.len(), |offset| index + 1 + offset)
}

/// One group's rows: the readable outline of its members
/// ([`outline`]), CLIPPED to `opts.depth` segments first, as
/// `hledger is --depth N` does: `expenses:people-costs:wages-salaries:george`
/// is not dropped but folded into `expenses:people-costs:wages-salaries`,
/// which may not be a member itself. `Some(0)` is hledger's totals-only: no
/// rows. `None` is no clamp, the Reports tab's default.
///
/// Each row's figure is the sum of exactly the members the outline says it
/// shows, so an ancestor shared with another group never borrows its figures;
/// and totals are summed over members, never over these rows, so nothing here
/// can move a number.
///
/// `goals` are the goals that read in this group. Each is placed by
/// [`place_goal`]; a row's `budget` is every goal placed on it or beneath it.
/// A goal placed on a heading adds a `Total <label>` row right after the
/// heading's children (the exception), carrying the heading's figure.
fn group_rows<A>(
    accounts: &BTreeSet<String>,
    windows: &Windows,
    flip: bool,
    opts: &IsOpts,
    shape: Shape<A>,
    goals: &[&Goal],
) -> Result<Vec<IsRow<A>>, ReportError> {
    let nodes = outline(accounts, opts.depth, opts.names);
    let placed: Vec<(usize, &MixedAmount)> = goals
        .iter()
        .filter_map(|goal| place_goal(&nodes, accounts, &goal.members).map(|at| (at, &goal.amount)))
        .collect();
    let ends: Vec<usize> = (0..nodes.len()).map(|i| subtree_end(&nodes, i)).collect();
    let budget_at = |index: usize| {
        displayed(
            goal_sum(
                placed
                    .iter()
                    .filter(|(at, _)| (index..ends[index]).contains(at))
                    .map(|(_, amount)| *amount),
            )?,
            flip,
        )
    };
    let row = |node: &OutlineNode, kind: OutlineKind, label: String, index: usize| {
        Ok::<_, ReportError>(IsRow {
            amounts: shape(windows.sum_of(&node.members)?.signed(flip)?)?,
            depth: node.account.split(':').count(),
            kind,
            label,
            level: node.level,
            account: node.account.clone(),
            budget: budget_at(index)?,
        })
    };
    let totals: BTreeSet<usize> = placed
        .iter()
        .map(|(at, _)| *at)
        .filter(|at| nodes[*at].kind == OutlineKind::Heading)
        .collect();
    let mut out = Vec::with_capacity(nodes.len() + totals.len());
    for at in 0..=nodes.len() {
        // The Total rows closing just before row `at`, innermost first.
        let mut closing: Vec<usize> = totals.iter().copied().filter(|h| ends[*h] == at).collect();
        closing.sort_by_key(|h| Reverse(nodes[*h].level));
        for heading in closing {
            let node = &nodes[heading];
            out.push(row(
                node,
                OutlineKind::Total,
                format!("Total {}", node.label),
                heading,
            )?);
        }
        if let Some(node) = nodes.get(at) {
            out.push(row(node, node.kind, node.label.clone(), at)?);
        }
    }
    Ok(out)
}

/// A grouped, market-valued income statement whose GAAP subtotal ladder appears
/// line by line, only as the journal's tags ask for it.
///
/// # The shape is adaptive, and that is the whole design
///
/// An untagged journal gets two boxes — Revenue and Expenses — and a single Net
/// income figure, with no subtotals at all. That is the entire personal-finance
/// experience and it requires no tags. Each rung of the ladder materialises only
/// when the sections it needs exist, so there is no mode switch, no empty box
/// and no jargon a household journal never asked for. See [`LADDER`].
///
/// # Section resolution — first match wins
///
/// 0. An account whose effective type is a balance-sheet one (asset,
///    liability, equity) is never on this statement, whatever it is tagged.
///    A contra-asset such as accumulated depreciation tagged `issection:` used
///    to land in its box beside the expense it offsets. The two cancelled, and
///    depreciation silently dropped out of net income.
/// 1. `issection:` on the account itself.
/// 2. `issection:` on the nearest declared ANCESTOR (it inherits, like `type:`).
/// 3. Effective account type is `Revenue` → `revenue`.
/// 4. Effective account type is `Expense` → `opex`.
/// 5. Otherwise the account is not on this statement at all.
///
/// There is deliberately NO inference for `cogs`, `tax`, `interest` or
/// `depreciation`. Every rule that could produce them from an untagged journal
/// would be a name match, which is the `account-type-not-name` failure. A
/// journal rooted at `cogs:` with `type: X` lands in operating expenses and
/// reads correctly; splitting it out is one tag.
///
/// # Why the two periods are merged HERE
///
/// Sections, groups and their names are resolved once over the UNION of both
/// windows' accounts, and each window's figures are then filled in — so a line
/// present in only one period appears with a zero on the other side rather than
/// vanishing, and the same account cannot be named two different things in two
/// columns. Resolving over the current window alone would be worse than untidy:
/// a section with prior activity and none this period would be omitted outright,
/// and the prior column's boxes would no longer sum to the prior net income.
///
/// Doing this join in the client was rejected for the same reason it
/// is done over a union here — it is exactly the kind of key matching that
/// silently drops rows.
///
/// # Totals
///
/// Every one is summed over MEMBERS (see [`Windows::sum`]), never over displayed
/// rows, so a collapsed group and an expanded one report the same number
/// (RPT-1/RPT-4), and membership is decided before any valuation (RPT-2).
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn income_statement_grouped(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &IsOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<IncomeStatementReport, ReportError> {
    let current = DateRange {
        from: opts.from.to_string(),
        to: opts.to.to_string(),
    };
    let windows = compared_windows(&current, opts.compare);
    Ok(IncomeStatementReport {
        prior: windows.get(1).cloned(),
        ..statement(
            txns,
            explicit_prices,
            opts,
            &windows,
            declared,
            sections,
            groups,
            Amounts::shaped,
        )?
    })
}

/// [`income_statement_grouped`] in INTERVAL mode: one column per `interval`
/// bucket across `[opts.from, opts.to]` (the first clamped to `from`, the last
/// to `to`) plus a Total, and no prior comparison — `opts.compare` is ignored.
///
/// Everything else is the Total-mode statement's, because it is the same code:
/// sections, groups and their names are resolved once over the UNION of every
/// bucket's accounts, so a line with activity in only some months still has
/// one row with zeros elsewhere, and every total is summed over members.
///
/// Each bucket is valued at ITS OWN end, exactly as the prior window is in Total
/// mode, and [`Columns::total`] is the SUM of the buckets — what QuickBooks
/// prints. Under market valuation that can differ from a single whole-range
/// valuation of the same dates, and that is intended: a Total column that does
/// not add up to the columns beside it would be the worse surprise.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub fn income_statement_columns(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &IsOpts,
    interval: Interval,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<IncomeStatementReport<Columns>, ReportError> {
    let buckets = range_buckets(opts.from, opts.to, Some(interval))?;
    let windows: Vec<DateRange> = buckets.iter().map(DateRange::from).collect();
    Ok(IncomeStatementReport {
        buckets,
        ..statement(
            txns,
            explicit_prices,
            opts,
            &windows,
            declared,
            sections,
            groups,
            Columns::shaped,
        )?
    })
}

/// [`income_statement_columns`] from each column's DIRECT totals
/// ([`window_direct`], at cost exactly when `opts.value` is
/// [`Valuation::Cost`]), one per [`range_buckets`] span of `[opts.from,
/// opts.to]`, and an already-built price table. Everything after the posting
/// pass is the same code, so the two cannot disagree.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
#[allow(clippy::too_many_arguments)]
pub(crate) fn income_statement_columns_from(
    direct: Vec<Totals>,
    prices: &PriceDb,
    opts: &IsOpts,
    interval: Interval,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<IncomeStatementReport<Columns>, ReportError> {
    let buckets = range_buckets(opts.from, opts.to, Some(interval))?;
    let tables = vec![prices; buckets.len()];
    income_statement_windows(direct, buckets, &tables, opts, declared, sections, groups)
}

/// [`income_statement_columns_from`] over explicit columns, each valued
/// through ITS OWN price table: `direct[i]` is [`window_direct`] over
/// `buckets[i]`, valued at its end through `prices[i]`. A projection backtest
/// sets an actual block and an as-projected block side by side this
/// way, so the sections, `multi_step` and the subtotal ladder are resolved
/// over both blocks at once. Every bucket key is kept as given. The target is
/// `opts.value_in`, else the first table's base.
///
/// # Errors
/// [`ReportError::InvalidBucketKey`] when `prices` and `buckets` differ in
/// length; [`ReportError`] on decimal overflow.
#[allow(clippy::too_many_arguments)]
pub(crate) fn income_statement_windows(
    direct: Vec<Totals>,
    buckets: Vec<BucketSpan>,
    prices: &[&PriceDb],
    opts: &IsOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<IncomeStatementReport<Columns>, ReportError> {
    if prices.len() != buckets.len() || direct.len() != buckets.len() {
        return Err(ReportError::InvalidBucketKey(format!(
            "{} columns, {} direct totals and {} price tables",
            buckets.len(),
            direct.len(),
            prices.len()
        )));
    }
    let windows: Vec<DateRange> = buckets.iter().map(DateRange::from).collect();
    Ok(IncomeStatementReport {
        buckets,
        ..statement_from(
            direct,
            None,
            prices,
            opts,
            &windows,
            declared,
            sections,
            groups,
            Columns::shaped,
        )?
    })
}

/// [`income_statement_grouped`] with its amounts filtered and shown as
/// `conversion` says, through `prices`, and the commodities block over the
/// statement's postings. `opts.value` and `opts.value_in` are not read: the
/// conversion decides.
///
/// Each kept posting is valued at its own date (hledger's `--value=then`), so
/// a line is what its postings were worth when they happened, and each of the
/// Budget column's goals is valued on the day its rule fires. Everything after
/// the posting pass is [`income_statement_grouped`]'s, so the two read the same
/// sections, groups and ladder.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the statement converts into; [`ReportError`] on decimal overflow.
pub fn income_statement_converted<'t>(
    txns: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &IsOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<Converted<IncomeStatementReport>, ReportError> {
    let current = DateRange {
        from: opts.from.to_string(),
        to: opts.to.to_string(),
    };
    let windows = compared_windows(&current, opts.compare);
    let entries = txns.into();
    let Converted {
        report,
        commodities,
    } = converted_statement(
        entries,
        entries.is_filtered().then(|| entries.books()),
        prices,
        conversion,
        opts,
        &windows,
        &StatementInputs {
            declared,
            sections,
            groups,
        },
        Amounts::shaped,
    )?;
    Ok(Converted {
        report: IncomeStatementReport {
            prior: windows.get(1).cloned(),
            ..report
        },
        commodities,
    })
}

/// [`income_statement_converted`] in interval mode, as
/// [`income_statement_columns`] is [`income_statement_grouped`]'s.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the statement converts into; [`ReportError`] on decimal overflow or bad
/// bucket math.
#[allow(clippy::too_many_arguments)]
pub fn income_statement_columns_converted<'t>(
    txns: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &IsOpts,
    interval: Interval,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    let entries = txns.into();
    columns_converted(
        entries,
        entries.is_filtered().then(|| entries.books()),
        prices,
        conversion,
        opts,
        interval,
        &StatementInputs {
            declared,
            sections,
            groups,
        },
    )
}

/// [`income_statement_columns_converted`] over transactions that aren't one
/// list: a projection's, real and forecast.
///
/// # Errors
/// As [`income_statement_columns_converted`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn income_statement_columns_over<'t>(
    txns: impl IntoIterator<Item = &'t Transaction>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &IsOpts,
    interval: Interval,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    columns_converted(
        txns,
        None,
        prices,
        conversion,
        opts,
        interval,
        &StatementInputs {
            declared,
            sections,
            groups,
        },
    )
}

fn columns_converted<'t>(
    txns: impl IntoIterator<Item: Into<Entry<'t>>>,
    books: Option<&[Transaction]>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &IsOpts,
    interval: Interval,
    inputs: &StatementInputs<'_>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    let buckets = range_buckets(opts.from, opts.to, Some(interval))?;
    let windows: Vec<DateRange> = buckets.iter().map(DateRange::from).collect();
    let Converted {
        report,
        commodities,
    } = converted_statement(
        txns,
        books,
        prices,
        conversion,
        opts,
        &windows,
        inputs,
        Columns::shaped,
    )?;
    Ok(Converted {
        report: IncomeStatementReport { buckets, ..report },
        commodities,
    })
}

/// One block of columns of [`income_statement_blocks_converted`]: the
/// transactions its columns read, the prices those convert through, and the
/// columns themselves.
pub struct ConvertedBlock<'a> {
    pub txns: Vec<&'a Transaction>,
    pub prices: &'a ReportPrices,
    pub buckets: Vec<BucketSpan>,
}

/// [`income_statement_columns_converted`] over blocks of columns set side by
/// side, each block's postings converted through its own prices: a projection
/// backtest's actual periods beside the same periods as projected. The
/// sections, `multi_step` and the subtotal ladder are resolved over every
/// block at once, and every bucket key is kept as given.
///
/// `base` and the commodities block are the first block's, `meta` every
/// block's. Nothing is refused: a comparison rides on a run that already
/// admitted the conversion, so what a block cannot convert stays as its own
/// commodity and is named in `meta`.
///
/// # Errors
/// [`ReportError`] on decimal overflow.
pub fn income_statement_blocks_converted(
    blocks: &[ConvertedBlock<'_>],
    conversion: &Conversion,
    opts: &IsOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    let types = AccountTypes::from_declared(declared.clone());
    let resolve_section = section_resolver(sections, &types);
    let on_statement = |account: &str| resolve_section(account).is_some();
    let mut direct = Vec::new();
    let mut first = None;
    let mut meta = ReportMeta::default();
    for block in blocks {
        let windows: Vec<DateRange> = block.buckets.iter().map(DateRange::from).collect();
        let mut converter = Converter::new(conversion, block.prices);
        let mut tally = CommodityTally::default();
        direct.extend(converted_direct(
            block.txns.iter().copied(),
            &mut converter,
            &mut tally,
            &windows,
            &on_statement,
        )?);
        if first.is_none() {
            let dates: Vec<&str> = windows.iter().map(|window| window.to.as_str()).collect();
            first = Some((
                converter.shown_in(),
                tally.commodities(block.prices, &dates)?,
            ));
        }
        meta = meta.merged(converter.meta());
    }
    let (base, commodities) = first.unwrap_or_default();
    let buckets: Vec<BucketSpan> = blocks
        .iter()
        .flat_map(|block| block.buckets.iter().cloned())
        .collect();
    let windows: Vec<DateRange> = buckets.iter().map(DateRange::from).collect();
    let tables: Vec<&PriceDb> = blocks
        .iter()
        .flat_map(|block| std::iter::repeat_n(block.prices.db(), block.buckets.len()))
        .collect();
    let report = statement_from(
        direct,
        None,
        &tables,
        &IsOpts {
            value: Valuation::None,
            value_in: None,
            budget: None,
            ..opts.clone()
        },
        &windows,
        declared,
        sections,
        groups,
        Columns::shaped,
    )?;
    Ok(Converted {
        report: IncomeStatementReport {
            buckets,
            base,
            meta,
            ..report
        },
        commodities,
    })
}

/// The journal's declarations a statement reads.
struct StatementInputs<'a> {
    declared: &'a BTreeMap<String, AccountType>,
    sections: &'a BTreeMap<String, IsSectionKind>,
    groups: &'a BTreeMap<String, String>,
}

/// The converted posting pass over `windows` (non-overlapping): every
/// statement posting in one of them noted in `tally`, and, when the filter
/// keeps it, added to its window's direct totals at its own date's value.
/// Zero commodities are dropped at the end, as [`window_direct`] does.
fn converted_direct<'t>(
    txns: impl IntoIterator<Item: Into<Entry<'t>>>,
    converter: &mut Converter<'_>,
    tally: &mut CommodityTally,
    windows: &[DateRange],
    on_statement: &dyn Fn(&str) -> bool,
) -> Result<Vec<Totals>, ReportError> {
    let window_of = window_finder(windows);
    let conversion = converter.conversion();
    let mut direct: Vec<Totals> = vec![Totals::new(); windows.len()];
    for entry in txns {
        let entry = entry.into();
        for posting in entry.postings() {
            let date = effective_date(entry.txn, posting);
            let Some(window) = window_of(date) else {
                continue;
            };
            let account = posting.account.0.as_str();
            if !on_statement(account) {
                continue;
            }
            tally.note(posting, conversion)?;
            if converter.keeps(posting) {
                converter.flow(
                    posting,
                    date,
                    slot_mut(&mut direct[window], account, MixedAmount::new),
                )?;
            }
        }
    }
    for totals in &mut direct {
        totals.values_mut().for_each(MixedAmount::drop_zeros);
    }
    Ok(direct)
}

/// What a statement of the whole books calls its boxes and lines, for one of
/// part of them: an untagged line's name depends on the other accounts in its
/// box ([`group_segment_index`]), and "Operating expenses" on the other boxes.
struct Naming {
    members: BTreeMap<IsSectionKind, BTreeSet<String>>,
    multi_step: bool,
}

impl Naming {
    /// From the whole books' `totals` in the statement's windows, and every
    /// account with a goal.
    fn of(
        totals: &[Totals],
        goals: &[&String],
        section: &impl Fn(&str) -> Option<IsSectionKind>,
        goal_section: &impl Fn(&str) -> Option<IsSectionKind>,
    ) -> Self {
        let mut members: BTreeMap<IsSectionKind, BTreeSet<String>> = BTreeMap::new();
        let mut shown: BTreeSet<IsSectionKind> = BTreeSet::new();
        for (account, figure) in totals.iter().flatten() {
            if let Some(kind) = section(account) {
                members.entry(kind).or_default().insert(account.clone());
                if !figure.is_zero() {
                    shown.insert(kind);
                }
            }
        }
        for (kind, account) in bare_goals(goals, &members, goal_section) {
            members.entry(kind).or_default().insert(account.clone());
        }
        // A box a goal reads in is there even at zero.
        shown.extend(
            members
                .iter()
                .filter(|(_, accounts)| {
                    accounts
                        .iter()
                        .any(|account| goals.iter().any(|goal| at_or_under(account, goal)))
                })
                .map(|(kind, _)| *kind),
        );
        Self {
            members,
            multi_step: is_multi_step(&shown),
        }
    }
}

/// Whether the ladder materialises over the boxes `present`.
fn is_multi_step(present: &BTreeSet<IsSectionKind>) -> bool {
    present
        .iter()
        .any(|kind| !matches!(kind, IsSectionKind::Revenue | IsSectionKind::Opex))
}

/// The converted statement over `windows` (non-overlapping), every figure
/// handed out through `shape`. `books` is every transaction when `txns` is
/// part of them: the names are the whole statement's.
#[allow(clippy::too_many_arguments)]
fn converted_statement<'t, A>(
    txns: impl IntoIterator<Item: Into<Entry<'t>>>,
    books: Option<&[Transaction]>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &IsOpts,
    windows: &[DateRange],
    inputs: &StatementInputs<'_>,
    shape: Shape<A>,
) -> Result<Converted<IncomeStatementReport<A>>, ReportError> {
    let types = AccountTypes::from_declared(inputs.declared.clone());
    let resolve_section = section_resolver(inputs.sections, &types);

    let mut tally = CommodityTally::default();
    let mut converter = Converter::new(conversion, prices);
    let direct = converted_direct(txns, &mut converter, &mut tally, windows, &|account| {
        resolve_section(account).is_some()
    })?;
    let dates: Vec<&str> = windows.iter().map(|window| window.to.as_str()).collect();
    admit(&tally, conversion, prices, &dates)?;

    // Each goal valued on the day its rule fires, as `bal --budget
    // --value=then,X` values the goal transactions it generates.
    let goals = opts
        .budget
        .map(|budget| budget.valued(opts.to, |goal, fired| Ok(converter.goal(goal, fired)?)))
        .transpose()?;
    let unvalued = IsOpts {
        value: Valuation::None,
        value_in: None,
        budget: goals.as_ref(),
        ..opts.clone()
    };
    let naming = books
        .map(|books| {
            let totals = converted_direct(
                books,
                &mut Converter::new(conversion, prices),
                &mut CommodityTally::default(),
                windows,
                &|account| resolve_section(account).is_some(),
            )?;
            let goals: Vec<&String> = opts
                .budget
                .iter()
                .flat_map(|budget| budget.every_account())
                .collect();
            Ok::<_, ReportError>(Naming::of(
                &totals,
                &goals,
                &resolve_section,
                &goal_section_resolver(inputs.sections, &types),
            ))
        })
        .transpose()?;
    let report = statement_from(
        direct,
        naming.as_ref(),
        &vec![prices.db(); windows.len()],
        &unvalued,
        windows,
        inputs.declared,
        inputs.sections,
        inputs.groups,
        shape,
    )?;
    Ok(Converted {
        report: IncomeStatementReport {
            base: converter.shown_in(),
            meta: converter.meta(),
            ..report
        },
        commodities: tally.commodities(prices, &dates)?,
    })
}

/// The index of the window of `windows` (non-overlapping) a date falls in,
/// by binary search over their starts.
fn window_finder(windows: &[DateRange]) -> impl Fn(&str) -> Option<usize> + '_ {
    let mut order: Vec<usize> = (0..windows.len()).collect();
    order.sort_by(|a, b| windows[*a].from.cmp(&windows[*b].from));
    move |date: &str| {
        let after = order.partition_point(|&index| windows[index].from.as_str() <= date);
        let index = *order.get(after.checked_sub(1)?)?;
        (date <= windows[index].to.as_str()).then_some(index)
    }
}

/// One rendered box before the ladder titles it.
struct SectionBox<A> {
    lines: Vec<IsGroup<A>>,
    total: A,
    budget: Option<MixedAmount>,
    unplaced: Vec<UnplacedBudget>,
}

/// The statement over `windows`, every figure handed out through `shape`. The
/// caller fills in which windows those were (`prior` or `buckets`).
#[allow(clippy::too_many_arguments)]
fn statement<A>(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &IsOpts,
    windows: &[DateRange],
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
    shape: Shape<A>,
) -> Result<IncomeStatementReport<A>, ReportError> {
    let direct = windows
        .iter()
        .map(|window| window_direct(txns, window, opts.value == Valuation::Cost))
        .collect::<Result<Vec<_>, ReportError>>()?;
    let db = PriceDb::from_source(explicit_prices);
    statement_from(
        direct,
        None,
        &vec![&db; windows.len()],
        opts,
        windows,
        declared,
        sections,
        groups,
        shape,
    )
}

/// [`statement`] from each window's direct totals: `direct[i]` is
/// [`window_direct`] over `windows[i]`, valued through `prices[i]` (one table
/// per window, the same one repeated outside a backtest). `naming` is given
/// when `direct` is part of the books.
#[allow(clippy::too_many_arguments)]
fn statement_from<A>(
    direct: Vec<Totals>,
    naming: Option<&Naming>,
    prices: &[&PriceDb],
    opts: &IsOpts,
    windows: &[DateRange],
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
    shape: Shape<A>,
) -> Result<IncomeStatementReport<A>, ReportError> {
    let types = AccountTypes::from_declared(declared.clone());
    let resolve_section = section_resolver(sections, &types);
    let goal_section = goal_section_resolver(sections, &types);
    let on_statement = |account: &str| resolve_section(account).is_some();

    let target: Option<Commodity> = opts
        .value_in
        .clone()
        .or_else(|| prices.first().and_then(|db| db.base_commodity().cloned()));

    let mut meta = ValuationMeta::default();
    let windows = Windows {
        totals: direct
            .into_iter()
            .zip(windows)
            .zip(prices)
            .map(|((direct, window), prices)| {
                window_totals(
                    direct,
                    window,
                    opts,
                    prices,
                    target.as_ref(),
                    &on_statement,
                    &mut meta,
                )
            })
            .collect::<Result<_, ReportError>>()?,
    };

    let mut members: BTreeMap<IsSectionKind, BTreeSet<String>> = BTreeMap::new();
    for account in windows.totals.iter().flat_map(BTreeMap::keys) {
        if let Some(kind) = resolve_section(account) {
            members.entry(kind).or_default().insert(account.clone());
        }
    }
    // Goals are valued like the Total column's span: at `to`, through the
    // current window's price table.
    let mut goals =
        match opts.budget {
            Some(budget) => statement_goals(
                &budget.written()?,
                &mut members,
                &goal_section,
                |goal| match (opts.value, target.as_ref(), prices.first()) {
                    (Valuation::Market, Some(base), Some(db)) => {
                        valued_keeping_unpriced(goal, base, db, opts.to, &mut meta)
                    }
                    _ => Ok(goal.clone()),
                },
            )?,
            None => BTreeMap::new(),
        };
    let max_depth = members
        .values()
        .flatten()
        .map(|account| account.split(':').count())
        .max()
        .unwrap_or(0);

    // Pass 1: which boxes exist and what they hold. `multi_step` — and with it
    // every title and the Operating income guard — depends on the answer, so it
    // cannot be decided while emitting.
    let mut boxes: BTreeMap<IsSectionKind, SectionBox<A>> = BTreeMap::new();
    let mut contributions: BTreeMap<IsSectionKind, Figures> = BTreeMap::new();
    // Each box's goals, in hledger's sign: what it adds to the budget ladder.
    let mut goal_sums: BTreeMap<IsSectionKind, MixedAmount> = BTreeMap::new();
    for rung in &LADDER {
        let section_members = members.remove(&rung.kind).unwrap_or_default();
        let section_goals = goals.remove(&rung.kind).unwrap_or_default();
        let sum = windows.sum(&section_members)?;
        contributions.insert(rung.kind, sum.ma_neg()?);
        let named_among = naming
            .and_then(|naming| naming.members.get(&rung.kind))
            .unwrap_or(&section_members);
        let (lines, unplaced) = build_groups(
            &section_members,
            named_among,
            groups,
            &windows,
            rung.flip,
            opts,
            shape,
            &section_goals,
        )?;
        let goal = goal_sum(section_goals.iter().map(|goal| &goal.amount))?;
        if let Some(goal) = &goal {
            goal_sums.insert(rung.kind, goal.clone());
        }
        if !lines.is_empty() {
            boxes.insert(
                rung.kind,
                SectionBox {
                    lines,
                    total: shape(sum.signed(rung.flip)?)?,
                    budget: displayed(goal, rung.flip)?,
                    unplaced: unplaced
                        .iter()
                        .map(|goal| UnplacedBudget {
                            account: goal.account.clone(),
                            label: label_for(&goal.account, opts.names),
                        })
                        .collect(),
                },
            );
        }
    }
    // Taken from the boxes that RENDER, not from raw membership. The rule is
    // "any member resolves to a section other than revenue or opex", which
    // is the same thing except for a tagged account whose balance is zero across
    // both windows: that section is omitted entirely, and letting it retitle
    // every box and print an Operating income line beneath a box that is not
    // there would contradict "no empty boxes" for no reader's benefit.
    let present: BTreeSet<IsSectionKind> = boxes.keys().copied().collect();
    let multi_step = is_multi_step(&present);
    let titled_multi_step = multi_step || naming.is_some_and(|naming| naming.multi_step);

    // Pass 2: emit in ladder order, accumulating the running total each subtotal
    // is a prefix of.
    let mut rendered: Vec<IsSection<A>> = Vec::with_capacity(present.len());
    let mut running = Figures::zero(windows.totals.len());
    let mut running_budget: Option<MixedAmount> = None;
    for rung in &LADDER {
        running = running.ma_add(&contributions[&rung.kind])?;
        if let Some(goal) = goal_sums.get(&rung.kind) {
            running_budget = Some(running_budget.unwrap_or_default().ma_add(&goal.ma_neg()?)?);
        }
        if let Some(section) = boxes.remove(&rung.kind) {
            rendered.push(IsSection {
                kind: rung.kind,
                title: rung.title(titled_multi_step).to_string(),
                groups: section.lines,
                total: section.total,
                trailing: Vec::new(),
                budget: section.budget,
                budget_unplaced: section.unplaced,
            });
        }
        // A subtotal attaches to the last box PRINTED, which is this rung's when
        // it rendered and the previous surviving one when it did not — so
        // omitting the D&A box moves Operating income up under Expenses rather
        // than leaving it floating. With no box above it at all there is nothing
        // for it to be a subtotal OF, and it is dropped.
        if let Some((kind, label, guard)) = &rung.trailing
            && guard.holds(&present, multi_step)
            && let Some(last) = rendered.last_mut()
        {
            last.trailing.push(IsSubtotal {
                kind: *kind,
                label: (*label).to_string(),
                total: shape(running.clone())?,
                budget: running_budget.clone(),
            });
        }
    }

    meta.unpriced.sort();
    meta.unpriced.dedup();
    Ok(IncomeStatementReport {
        from: opts.from.to_string(),
        to: opts.to.to_string(),
        prior: None,
        buckets: Vec::new(),
        base: match opts.value {
            Valuation::Market => target,
            Valuation::Cost | Valuation::None => None,
        },
        sections: rendered,
        net_income: shape(running)?,
        budgeted: opts.budget.is_some(),
        net_income_budget: running_budget,
        multi_step,
        max_depth,
        meta: ReportMeta {
            unpriced: meta.unpriced,
            from_costs: Vec::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{mixed, txn, usd};
    use super::*;
    use crate::reports::mixed_amount::MixedAmount;

    fn sample() -> Vec<Transaction> {
        vec![
            // Before the range:
            txn(
                1,
                "2025-12-31",
                vec![
                    ("income:salary", vec![usd(-500_000)]),
                    ("assets:bank:checking", vec![usd(500_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-15",
                vec![
                    ("income:salary", vec![usd(-400_000)]),
                    ("assets:bank:checking", vec![usd(400_000)]),
                ],
            ),
            txn(
                3,
                "2026-02-20",
                vec![
                    ("expenses:food:groceries", vec![usd(15_000)]),
                    ("liabilities:cc", vec![usd(-15_000)]),
                ],
            ),
            // "revenues" root categorizes as revenue alongside "income":
            txn(
                4,
                "2026-03-05",
                vec![
                    ("revenues:consulting", vec![usd(-20_000)]),
                    ("assets:bank:checking", vec![usd(20_000)]),
                ],
            ),
            // After the range:
            txn(
                5,
                "2026-07-01",
                vec![
                    ("expenses:food", vec![usd(9999)]),
                    ("assets:bank:checking", vec![usd(-9999)]),
                ],
            ),
        ]
    }

    fn usd_ma(cents: i128) -> MixedAmount {
        mixed(&[("$", cents, 2)])
    }

    #[test]
    fn sign_flipped_revenues_and_natural_expenses_over_inclusive_range() {
        let report =
            income_statement(&sample(), "2026-01-01", "2026-06-30", 2, &BTreeMap::new()).unwrap();
        assert_eq!(report.from.as_deref(), Some("2026-01-01"));
        assert_eq!(report.to.as_deref(), Some("2026-06-30"));
        assert_eq!(
            report
                .sections
                .iter()
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>(),
            ["Revenues", "Expenses"]
        );

        let revenues = &report.sections[0];
        assert_eq!(
            revenues
                .rows
                .iter()
                .map(|r| (r.account.as_str(), r.inclusive.clone()))
                .collect::<Vec<_>>(),
            [
                ("income", usd_ma(400_000)), // displayed positive; Dec txn out of range
                ("income:salary", usd_ma(400_000)),
                ("revenues", usd_ma(20_000)),
                ("revenues:consulting", usd_ma(20_000)),
            ]
        );
        assert_eq!(revenues.total, usd_ma(420_000)); // sums BOTH revenue roots

        let expenses = &report.sections[1];
        assert_eq!(
            expenses
                .rows
                .iter()
                .map(|r| (r.account.as_str(), r.inclusive.clone()))
                .collect::<Vec<_>>(),
            [
                ("expenses", usd_ma(15_000)), // July txn out of range
                ("expenses:food", usd_ma(15_000)),
            ]
        );
        assert_eq!(expenses.total, usd_ma(15_000));

        assert_eq!(report.grand_total, usd_ma(405_000)); // revenues − expenses
    }

    #[test]
    fn range_boundaries_inclusive_on_both_ends() {
        let report =
            income_statement(&sample(), "2025-12-31", "2026-07-01", 1, &BTreeMap::new()).unwrap();
        assert_eq!(report.sections[0].total, usd_ma(920_000)); // 5000 + 4000 + 200
        assert_eq!(report.sections[1].total, usd_ma(24_999)); // 150.00 + 99.99
        assert_eq!(report.grand_total, usd_ma(895_001));
    }

    // --- group rows are the readable outline ---------------------------------

    /// Each `(account, cents)` as one expense posting in January 2026, the
    /// opex box's groups under `groups` (`isgroup:`) and `names` (own `name:`).
    fn opex_groups(
        postings: &[(&str, i128)],
        groups: &[(&str, &str)],
        names: &[(&str, &str)],
        depth: Option<usize>,
    ) -> IncomeStatementReport {
        opex_report(postings, groups, names, depth, None)
    }

    /// [`opex_groups`] with the Budget column on: `goals` are each account's
    /// own goal, in cents.
    fn budgeted(
        postings: &[(&str, i128)],
        groups: &[(&str, &str)],
        depth: Option<usize>,
        goals: &[(&str, i128)],
    ) -> IncomeStatementReport {
        let goals: BTreeMap<String, MixedAmount> = goals
            .iter()
            .map(|(account, cents)| ((*account).to_string(), usd_ma(*cents)))
            .collect();
        opex_report(postings, groups, &[], depth, Some(&goals))
    }

    fn opex_report(
        postings: &[(&str, i128)],
        groups: &[(&str, &str)],
        names: &[(&str, &str)],
        depth: Option<usize>,
        budget: Option<&BTreeMap<String, MixedAmount>>,
    ) -> IncomeStatementReport {
        let txns = postings
            .iter()
            .zip(1..)
            .map(|((account, cents), index)| {
                txn(
                    index,
                    "2026-01-15",
                    vec![
                        (*account, vec![usd(*cents)]),
                        ("assets:bank", vec![usd(-*cents)]),
                    ],
                )
            })
            .collect::<Vec<_>>();
        let to_map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        let names = to_map(names);
        let budget = budget.map(|goals| RangeGoals::summed(goals.clone(), "2026-01-01"));
        income_statement_grouped(
            &txns,
            &[],
            &IsOpts {
                from: "2026-01-01",
                to: "2026-01-31",
                value: Valuation::Cost,
                value_in: None,
                compare: false,
                depth,
                names: &names,
                budget: budget.as_ref(),
            },
            &BTreeMap::new(),
            &BTreeMap::new(),
            &to_map(groups),
        )
        .expect("income statement")
    }

    /// `(kind, label, level, account, cents)` of one group's rows.
    fn outline_of(
        report: &IncomeStatementReport,
        group: &str,
    ) -> Vec<(OutlineKind, String, usize, String, MixedAmount)> {
        report
            .sections
            .iter()
            .flat_map(|section| &section.groups)
            .find(|g| g.name == group)
            .unwrap_or_else(|| panic!("group {group}"))
            .rows
            .iter()
            .map(|row| {
                (
                    row.kind,
                    row.label.clone(),
                    row.level,
                    row.account.clone(),
                    row.amounts.current.clone(),
                )
            })
            .collect()
    }

    fn row(
        kind: OutlineKind,
        label: &str,
        level: usize,
        account: &str,
        cents: i128,
    ) -> (OutlineKind, String, usize, String, MixedAmount) {
        (
            kind,
            label.to_string(),
            level,
            account.to_string(),
            usd_ma(cents),
        )
    }

    /// Lone children across subtrees: payroll processing has no sibling in the group so
    /// prints as one leaf; accounting and legal roll up under a heading whose
    /// figure is their subtree. The group total is still the members' sum.
    #[test]
    fn group_rows_outline_a_cross_subtree_group() {
        let report = opex_groups(
            &[
                ("expenses:people-costs:payroll-processing-fees", 5_000),
                ("expenses:people-costs:wages", 90_000),
                ("expenses:professional-fees:accounting", 20_000),
                ("expenses:professional-fees:legal", 30_000),
            ],
            &[
                (
                    "expenses:people-costs:payroll-processing-fees",
                    "Professional Services",
                ),
                ("expenses:professional-fees", "Professional Services"),
            ],
            &[],
            None,
        );
        use OutlineKind::{Account, Heading};
        assert_eq!(
            outline_of(&report, "Professional Services"),
            [
                row(
                    Account,
                    "People Costs · Payroll Processing Fees",
                    0,
                    "expenses:people-costs:payroll-processing-fees",
                    5_000
                ),
                row(
                    Heading,
                    "Professional Fees",
                    0,
                    "expenses:professional-fees",
                    50_000
                ),
                row(
                    Account,
                    "Accounting",
                    1,
                    "expenses:professional-fees:accounting",
                    20_000
                ),
                row(
                    Account,
                    "Legal",
                    1,
                    "expenses:professional-fees:legal",
                    30_000
                ),
            ]
        );
        let group = report.sections[0]
            .groups
            .iter()
            .find(|g| g.name == "Professional Services")
            .expect("group");
        assert_eq!(group.total.current, usd_ma(55_000));
        // `depth` stays the account's own segment count.
        assert_eq!(
            group.rows.iter().map(|r| r.depth).collect::<Vec<_>>(),
            [3, 2, 3, 3]
        );
    }

    /// A group's top account with its own postings shows them as a first
    /// `(other)` row, so the rows add up to the group total.
    #[test]
    fn group_rows_list_a_parents_own_postings_as_other() {
        let report = opex_groups(
            &[
                ("expenses:travel", 1_000),
                ("expenses:travel:airfare", 120_000),
                ("expenses:travel:ground-transport", 34_000),
            ],
            &[],
            &[],
            None,
        );
        use OutlineKind::{Account, Other};
        assert_eq!(
            outline_of(&report, "Travel"),
            [
                row(Other, "Travel (other)", 0, "expenses:travel", 1_000),
                row(Account, "Airfare", 0, "expenses:travel:airfare", 120_000),
                row(
                    Account,
                    "Ground Transport",
                    0,
                    "expenses:travel:ground-transport",
                    34_000
                ),
            ]
        );
    }

    /// Depth clips members first, so a lower depth folds leaves into
    /// their ancestor row, whose figure is the whole subtree. Totals never move.
    #[test]
    fn group_rows_fold_under_depth() {
        // `expenses:food` keeps Travel one group (the untagged fallback names
        // groups after the first segment the section's members don't share).
        let postings = [
            ("expenses:food", 500),
            ("expenses:travel:airfare", 120_000),
            ("expenses:travel:lodging:hotels", 90_000),
            ("expenses:travel:lodging:rentals", 41_000),
        ];
        use OutlineKind::{Account, Heading};
        let full = opex_groups(&postings, &[], &[], None);
        assert_eq!(
            outline_of(&full, "Travel"),
            [
                row(Account, "Airfare", 0, "expenses:travel:airfare", 120_000),
                row(Heading, "Lodging", 0, "expenses:travel:lodging", 131_000),
                row(
                    Account,
                    "Hotels",
                    1,
                    "expenses:travel:lodging:hotels",
                    90_000
                ),
                row(
                    Account,
                    "Rentals",
                    1,
                    "expenses:travel:lodging:rentals",
                    41_000
                ),
            ]
        );
        let three = opex_groups(&postings, &[], &[], Some(3));
        assert_eq!(
            outline_of(&three, "Travel"),
            [
                row(Account, "Airfare", 0, "expenses:travel:airfare", 120_000),
                row(Account, "Lodging", 0, "expenses:travel:lodging", 131_000),
            ]
        );
        let two = opex_groups(&postings, &[], &[], Some(2));
        assert_eq!(
            outline_of(&two, "Travel"),
            [row(Account, "Travel", 0, "expenses:travel", 251_000)]
        );
        assert!(
            opex_groups(&postings, &[], &[], Some(0)).sections[0]
                .groups
                .iter()
                .all(|g| g.rows.is_empty())
        );
        for report in [&full, &three, &two] {
            assert_eq!(report.sections[0].total.current, usd_ma(251_500));
            // The slider's max is the deepest member, whatever the clip.
            assert_eq!(report.max_depth, 4);
        }
    }

    /// An account's own `name:` is its label; a child never borrows it.
    #[test]
    fn group_rows_label_from_own_name_tag() {
        let report = opex_groups(
            &[
                ("expenses:food", 500),
                ("expenses:travel:airfare", 120_000),
                ("expenses:travel:lodging:hotels", 90_000),
                ("expenses:travel:lodging:rentals", 41_000),
            ],
            &[],
            &[
                ("expenses:travel:airfare", "Flights"),
                ("expenses:travel:lodging", "Accommodation"),
            ],
            None,
        );
        let labels = outline_of(&report, "Travel")
            .into_iter()
            .map(|(_, label, ..)| label)
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Flights", "Accommodation", "Hotels", "Rentals"]);
    }

    // --- the Budget column ---------------------------------------------------

    /// `(kind, label, level, actual cents, budget cents)` of one group's rows.
    fn budget_rows(
        report: &IncomeStatementReport,
        group: &str,
    ) -> Vec<(OutlineKind, String, usize, MixedAmount, Option<MixedAmount>)> {
        the_group(report, group)
            .rows
            .iter()
            .map(|row| {
                (
                    row.kind,
                    row.label.clone(),
                    row.level,
                    row.amounts.current.clone(),
                    row.budget.clone(),
                )
            })
            .collect()
    }

    fn the_group<'r>(report: &'r IncomeStatementReport, group: &str) -> &'r IsGroup {
        report
            .sections
            .iter()
            .flat_map(|section| &section.groups)
            .find(|g| g.name == group)
            .unwrap_or_else(|| panic!("group {group}"))
    }

    fn brow(
        kind: OutlineKind,
        label: &str,
        level: usize,
        cents: i128,
        budget: Option<i128>,
    ) -> (OutlineKind, String, usize, MixedAmount, Option<MixedAmount>) {
        (
            kind,
            label.to_string(),
            level,
            usd_ma(cents),
            budget.map(usd_ma),
        )
    }

    const TRAVEL: [(&str, i128); 3] = [
        ("expenses:travel:airfare", 10_000),
        ("expenses:travel:lodging:hotels", 20_000),
        ("expenses:travel:lodging:rentals", 5_000),
    ];

    const TRAVEL_GROUP: [(&str, &str); 1] = [("expenses:travel", "Travel")];

    #[test]
    fn budget_off_leaves_every_budget_empty() {
        let report = opex_groups(&TRAVEL, &TRAVEL_GROUP, &[], None);
        assert!(!report.budgeted);
        assert_eq!(report.net_income_budget, None);
        let group = the_group(&report, "Travel");
        assert_eq!(group.budget, None);
        assert!(group.rows.iter().all(|row| row.budget.is_none()));
        assert!(report.sections.iter().all(|s| s.budget.is_none()));
    }

    #[test]
    fn budget_goal_on_a_leaf_reads_on_its_row() {
        use OutlineKind::{Account, Heading};
        let report = budgeted(
            &TRAVEL,
            &TRAVEL_GROUP,
            None,
            &[("expenses:travel:airfare", 15_000)],
        );
        assert!(report.budgeted);
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 10_000, Some(15_000)),
                brow(Heading, "Lodging", 0, 25_000, None),
                brow(Account, "Hotels", 1, 20_000, None),
                brow(Account, "Rentals", 1, 5_000, None),
            ]
        );
        assert_eq!(the_group(&report, "Travel").budget, Some(usd_ma(15_000)));
        assert_eq!(report.sections[0].budget, Some(usd_ma(15_000)));
        assert!(report.sections[0].budget_unplaced.is_empty());
        // An expense goal reduces the budgeted net income.
        assert_eq!(report.net_income_budget, Some(usd_ma(-15_000)));
    }

    #[test]
    fn budget_goal_on_a_heading_adds_its_total_row() {
        use OutlineKind::{Account, Heading, Total};
        let report = budgeted(
            &TRAVEL,
            &TRAVEL_GROUP,
            None,
            &[
                ("expenses:travel:lodging", 30_000),
                ("expenses:travel:lodging:hotels", 18_000),
            ],
        );
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 10_000, None),
                brow(Heading, "Lodging", 0, 25_000, Some(48_000)),
                brow(Account, "Hotels", 1, 20_000, Some(18_000)),
                brow(Account, "Rentals", 1, 5_000, None),
                // The heading's subtree actual beside its goal, plus the
                // child goal beneath it, as hledger's parent goals aggregate.
                brow(Total, "Total Lodging", 0, 25_000, Some(48_000)),
            ]
        );
        assert_eq!(the_group(&report, "Travel").budget, Some(usd_ma(48_000)));
    }

    #[test]
    fn budget_nested_heading_totals_close_innermost_first() {
        use OutlineKind::{Account, Heading, Total};
        let report = budgeted(
            &[
                ("expenses:travel:lodging:hotels:city", 1_000),
                ("expenses:travel:lodging:hotels:resort", 2_000),
                ("expenses:travel:lodging:rentals", 3_000),
                ("expenses:travel:airfare", 4_000),
            ],
            &TRAVEL_GROUP,
            None,
            &[
                ("expenses:travel:lodging", 7_000),
                ("expenses:travel:lodging:hotels", 2_500),
            ],
        );
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 4_000, None),
                brow(Heading, "Lodging", 0, 6_000, Some(9_500)),
                brow(Heading, "Hotels", 1, 3_000, Some(2_500)),
                brow(Account, "City", 2, 1_000, None),
                brow(Account, "Resort", 2, 2_000, None),
                brow(Total, "Total Hotels", 1, 3_000, Some(2_500)),
                brow(Account, "Rentals", 1, 3_000, None),
                brow(Total, "Total Lodging", 0, 6_000, Some(9_500)),
            ]
        );
    }

    #[test]
    fn budget_goal_on_the_whole_group_reads_on_its_total() {
        let report = budgeted(&TRAVEL, &TRAVEL_GROUP, None, &[("expenses:travel", 40_000)]);
        let group = the_group(&report, "Travel");
        assert_eq!(group.budget, Some(usd_ma(40_000)));
        assert!(group.rows.iter().all(|row| row.budget.is_none()));
        assert!(group.rows.iter().all(|row| row.kind != OutlineKind::Total));
    }

    #[test]
    fn budget_goal_folded_by_depth_reads_on_the_shown_ancestor() {
        use OutlineKind::Account;
        let report = budgeted(
            &TRAVEL,
            &TRAVEL_GROUP,
            Some(3),
            &[("expenses:travel:lodging:hotels", 18_000)],
        );
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 10_000, None),
                brow(Account, "Lodging", 0, 25_000, Some(18_000)),
            ]
        );
    }

    #[test]
    fn budget_goal_collapsed_by_a_lone_chain_reads_on_its_leaf() {
        use OutlineKind::Account;
        // `lodging` holds one member, so it collapses into Hotels.
        let report = budgeted(
            &[
                ("expenses:travel:airfare", 10_000),
                ("expenses:travel:lodging:hotels", 20_000),
            ],
            &TRAVEL_GROUP,
            None,
            &[("expenses:travel:lodging", 22_000)],
        );
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 10_000, None),
                brow(Account, "Lodging · Hotels", 0, 20_000, Some(22_000)),
            ]
        );
    }

    #[test]
    fn budget_goal_spanning_groups_reads_only_in_the_section_total() {
        let report = budgeted(
            &[
                ("expenses:people-costs:payroll-processing-fees", 1_000),
                ("expenses:people-costs:wages", 50_000),
                ("expenses:professional-fees:legal", 3_000),
            ],
            &[
                (
                    "expenses:people-costs:payroll-processing-fees",
                    "Professional Services",
                ),
                ("expenses:professional-fees", "Professional Services"),
                ("expenses:people-costs:wages", "People"),
            ],
            None,
            &[
                ("expenses:people-costs", 60_000),
                ("expenses:professional-fees:legal", 2_000),
            ],
        );
        let section = &report.sections[0];
        assert_eq!(section.budget, Some(usd_ma(62_000)));
        assert_eq!(
            section.budget_unplaced,
            vec![UnplacedBudget {
                account: "expenses:people-costs".to_string(),
                label: "People Costs".to_string(),
            }]
        );
        assert_eq!(the_group(&report, "People").budget, None);
        assert_eq!(
            the_group(&report, "Professional Services").budget,
            Some(usd_ma(2_000))
        );
        assert!(
            section
                .groups
                .iter()
                .flat_map(|g| &g.rows)
                .all(
                    |row| row.account == "expenses:professional-fees:legal" || row.budget.is_none()
                )
        );
    }

    #[test]
    fn budget_parent_goal_measures_its_childrens_actuals() {
        use OutlineKind::{Account, Heading, Total};
        // `remap_account` semantics: `food` has no postings of its own, so its
        // goal is measured against everything beneath it, beside the child
        // goal `groceries` keeps for itself. Actuals never move.
        let report = budgeted(
            &[
                ("expenses:food:dining", 5_000),
                ("expenses:food:groceries", 10_000),
                ("expenses:travel:airfare", 7_000),
            ],
            &[("expenses:food", "Living"), ("expenses:travel", "Living")],
            None,
            &[
                ("expenses:food", 40_000),
                ("expenses:food:groceries", 12_000),
            ],
        );
        assert_eq!(
            budget_rows(&report, "Living"),
            vec![
                brow(Heading, "Food", 0, 15_000, Some(52_000)),
                brow(Account, "Dining", 1, 5_000, None),
                brow(Account, "Groceries", 1, 10_000, Some(12_000)),
                brow(Total, "Total Food", 0, 15_000, Some(52_000)),
                brow(Account, "Travel · Airfare", 0, 7_000, None),
            ]
        );
        let group = the_group(&report, "Living");
        assert_eq!(group.total.current, usd_ma(22_000), "actuals don't move");
        assert_eq!(group.budget, Some(usd_ma(52_000)));
    }

    #[test]
    fn budget_goal_without_actuals_gets_a_zero_row() {
        use OutlineKind::Account;
        let report = budgeted(
            &[("expenses:travel:airfare", 10_000)],
            &[("expenses:travel", "Travel")],
            None,
            &[
                ("expenses:travel:lodging", 9_000),
                ("assets:savings", 5_000),
            ],
        );
        assert_eq!(
            budget_rows(&report, "Travel"),
            vec![
                brow(Account, "Airfare", 0, 10_000, None),
                brow(Account, "Lodging", 0, 0, Some(9_000)),
            ]
        );
        // The asset goal isn't on the P&L at all.
        assert_eq!(report.net_income_budget, Some(usd_ma(-9_000)));
    }
}
