//! Statement of cash flows, indirect method.
//!
//! Net income, then the change in every non-cash balance-sheet account sorted
//! into operating, investing and financing, then the change in cash with the
//! cash balances on either side of it.
//!
//! # Why it always reconciles
//!
//! Every transaction sums to zero. Split the accounts into cash, P&L and
//! everything else on the balance sheet; then, in hledger's signs, over any
//! window,
//!
//! ```text
//! Δcash = −Δ(P&L) − Σ Δ(other) = net income + Σ (−Δ other)
//! ```
//!
//! So each non-cash balance-sheet line shows **−Δ** of its accounts, and the
//! sections add up to the change in cash exactly, commodity by commodity.
//! Three things are needed to keep that identity true, and each is deliberate:
//!
//! - **Non-cash amounts are taken at cost** ([`Amount::at_cost`]). Buying 10
//!   AAPL for $1,500 moves $1,500 of cash, so the brokerage account's change
//!   has to read as $1,500 too, not as 10 AAPL. The statement is therefore
//!   never market-valued.
//! - **Cash stays in the currency actually held,** because a euro account's
//!   balance is euros. Where a cash posting carries a cost (`500 EUR @
//!   $1.142`), its as-held and at-cost figures differ, and the difference is
//!   the **effect of exchange rates** line, as on a GAAP statement. Changing
//!   $571 into 500 EUR shows there as 500 EUR and −$571.
//! - **Unbalanced virtual postings are skipped** (`(account)` with
//!   parentheses). They do not sum to zero with the rest of their
//!   transaction by definition, so they cannot be part of an identity that
//!   rests on transactions balancing.
//! - **Closing entries are skipped** ([`is_closing_entry`]). Leaving out a
//!   transaction that touches no cash removes zero from both sides, so this
//!   changes the presentation (net income is not counted a second time in
//!   equity) without touching the reconciliation.
//!
//! The one thing that can still split the identity is a **posting date** that
//! puts one leg of a transaction in a different period from another. Each
//! period is then off by that leg, though the whole range still agrees.
//! [`CashFlowStatement::reconciles`] reports it rather than hiding it.
//!
//! # Shown in one commodity
//!
//! [`cash_flow_statement_converted`] shows the statement as a [`Conversion`]
//! says. The activities are flows, so each posting is valued at its own date
//! (hledger's `--value=then`); the cash balances are balances, so each is
//! valued at its own date, the day before a column starts or its last day.
//! The effect of exchange rates is then what keeps the identity: the change
//! in the valued cash balances, less the cash postings at cost valued at
//! their dates. That is the exchange difference written into costs, plus
//! the revaluation of cash held while rates moved, as on a GAAP statement.
//! A transaction whose legs are dated apart can still split it, as above.
//! A commodity filter can too, by leaving out one side of a transaction, and
//! the statement then reports that it does not reconcile.
//!
//! # Under a filter
//!
//! [`cash_flow_statement_converted`] given a [`Scope`](crate::scope::Scope)'s
//! entries counts the matching postings, which are no longer whole
//! transactions: of an owner's draw only one side may be there. What each such
//! transaction leaves over, at cost, is [`CashFlowStatement::from_rest`], a
//! line of its own, so the sections, it and the exchange line still add up to
//! the change in cash. It is the change over the period in the balance sheet's
//! line of the same name. What an entry that opens accounts leaves over is
//! [`CashFlowStatement::from_starting`] instead. Closing entries are judged whole and skipped whole,
//! and an account is an investment by what it has held in the whole books.

use super::ReportError;
use super::account_groups::{BsTerm, declared_bs_terms, declared_groups_from, nearest_declared};
use super::account_types::{AccountType, AccountTypes};
use super::aggregate::slot_mut;
use super::conversion::{
    CommodityTally, Conversion, Converted, Converter, ReportPrices, ShowIn, admit,
};
use super::income_statement::Columns;
use super::mixed_amount::MixedAmount;
use super::outline::{OutlineKind, OutlineNode, label_for, outline};
use super::periods::add_days;
use super::periods::{BucketSpan, Interval, range_buckets};
use super::prices::PriceDb;
use super::types::ReportMeta;
use crate::holdings::{ValuationRole, declared_valuation_roles};
use crate::model::{AccountDeclaration, Commodity, Journal, Posting, PostingType, Transaction};
use crate::scope::{Crossing, Entries, Entry};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The `account` tag that picks a cash-flow section.
pub const CF_SECTION_TAG: &str = "cfsection";

/// The `account` tag that names the line an account prints on.
pub const CF_GROUP_TAG: &str = "cfgroup";

/// The closed vocabulary of [`CF_SECTION_TAG`].
///
/// Closed and coded for the reason `IsSectionKind` gives: a classification
/// that decides membership must never match English words. There is no
/// "exclude" value on purpose. Leaving a balance-sheet account out would break
/// the reconciliation to cash without saying so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CfSectionKind {
    /// Cash flow from operating activities. Net income heads it.
    Operating,
    /// Cash flow from investing activities.
    Investing,
    /// Cash flow from financing activities.
    Financing,
    /// Counts as cash: in the cash balances, not an adjustment.
    Cash,
}

impl CfSectionKind {
    /// The tag value, as written in a journal.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Operating => "operating",
            Self::Investing => "investing",
            Self::Financing => "financing",
            Self::Cash => "cash",
        }
    }
}

/// Parse a `cfsection:` value; `None` for anything outside the vocabulary.
#[must_use]
pub fn parse_cf_section_tag(value: &str) -> Option<CfSectionKind> {
    match value.trim().to_lowercase().as_str() {
        "operating" => Some(CfSectionKind::Operating),
        "investing" => Some(CfSectionKind::Investing),
        "financing" => Some(CfSectionKind::Financing),
        "cash" => Some(CfSectionKind::Cash),
        _ => None,
    }
}

/// Declared `cfsection:` values per account. Empty or unrecognised values read
/// as no declaration, exactly as `issection:` does; the typo is reported by
/// [`journal_to_tag_diagnostics`](crate::wire::journal_to_tag_diagnostics).
#[must_use]
pub fn declared_cf_sections(accounts: &[AccountDeclaration]) -> BTreeMap<String, CfSectionKind> {
    accounts
        .iter()
        .filter_map(|decl| {
            decl.tags
                .iter()
                .find(|(key, _)| key == CF_SECTION_TAG)
                .and_then(|(_, value)| parse_cf_section_tag(value))
                .map(|kind| (decl.name.0.clone(), kind))
        })
        .collect()
}

/// Everything about a journal's accounts the statement reads, gathered once.
#[derive(Debug, Clone, Default)]
pub struct CfTags {
    /// Declared `type:` per account.
    pub types: BTreeMap<String, AccountType>,
    /// Declared `cfsection:` per account.
    pub sections: BTreeMap<String, CfSectionKind>,
    /// Declared `cfgroup:` per account.
    pub groups: BTreeMap<String, String>,
    /// Declared `bsterm:` per account.
    pub terms: BTreeMap<String, BsTerm>,
    /// Declared `valuation:` per account.
    pub valuation: BTreeMap<String, ValuationRole>,
    /// Each account's OWN `name:` tag (not inherited), for row labels.
    pub names: BTreeMap<String, String>,
    /// The journal's base commodity, as the balance sheet picks it. An asset
    /// that holds anything else is an investment, non-current by default.
    pub base: Option<Commodity>,
}

impl CfTags {
    /// Read every tag the statement uses off `accounts`.
    #[must_use]
    pub fn from_declarations(accounts: &[AccountDeclaration]) -> Self {
        Self {
            types: super::account_types::declared_types(&super::account_types::account_decls_from(
                accounts,
            )),
            sections: declared_cf_sections(accounts),
            groups: declared_groups_from(accounts, CF_GROUP_TAG),
            terms: declared_bs_terms(accounts),
            valuation: declared_valuation_roles(accounts),
            names: declared_groups_from(accounts, super::outline::NAME_TAG),
            base: None,
        }
    }

    /// [`CfTags::from_declarations`], plus the base commodity the balance
    /// sheet would use, from the journal's price directives.
    #[must_use]
    pub fn from_journal(journal: &Journal) -> Self {
        Self {
            base: PriceDb::from_table(&journal.prices)
                .base_commodity()
                .cloned(),
            ..Self::from_declarations(&journal.accounts)
        }
    }
}

/// What part an account plays in the statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CfRole {
    /// Revenue or expense: part of net income, never its own line.
    NetIncome,
    /// A cash account: in the cash balances.
    Cash,
    /// A non-cash balance-sheet account: a line in this section.
    Line(CfSectionKind),
}

/// The account role resolver, first match wins:
///
/// 1. Revenue/expense (gain included) is net income, whatever it is tagged.
/// 2. `cfsection:` on the account or its nearest declared ancestor.
/// 3. Effective type Cash is cash.
/// 4. A `valuation:` adjustment role (accumulated depreciation, a
///    mark-to-market account) is operating: a non-cash item added back.
/// 5. Asset or liability with `bsterm: noncurrent` is investing (assets) or
///    financing (liabilities). With no `bsterm:`, an asset in `investments`
///    (it has held a commodity other than the base one) counts as
///    non-current, exactly as the balance sheet's Investments group does.
/// 6. Any other asset or liability is operating.
/// 7. Equity (conversion included) is financing.
/// 8. No type at all is operating.
pub fn cf_role_resolver<'a>(
    tags: &'a CfTags,
    types: &'a AccountTypes,
    investments: &'a BTreeSet<String>,
) -> impl Fn(&str) -> CfRole + 'a {
    move |account: &str| {
        if types.is_type(account, AccountType::Revenue)
            || types.is_type(account, AccountType::Expense)
        {
            return CfRole::NetIncome;
        }
        if let Some(kind) = nearest_declared(&tags.sections, account) {
            return match kind {
                CfSectionKind::Cash => CfRole::Cash,
                other => CfRole::Line(*other),
            };
        }
        if types.is_cash(account) {
            return CfRole::Cash;
        }
        if nearest_declared(&tags.valuation, account) == Some(&ValuationRole::Adjustment) {
            return CfRole::Line(CfSectionKind::Operating);
        }
        let term = nearest_declared(&tags.terms, account);
        let noncurrent = term == Some(&BsTerm::NonCurrent);
        if types.is_type(account, AccountType::Asset) {
            let noncurrent = noncurrent || (term.is_none() && investments.contains(account));
            return CfRole::Line(if noncurrent {
                CfSectionKind::Investing
            } else {
                CfSectionKind::Operating
            });
        }
        if types.is_type(account, AccountType::Liability) {
            return CfRole::Line(if noncurrent {
                CfSectionKind::Financing
            } else {
                CfSectionKind::Operating
            });
        }
        if types.is_type(account, AccountType::Equity) {
            return CfRole::Line(CfSectionKind::Financing);
        }
        CfRole::Line(CfSectionKind::Operating)
    }
}

/// Whether `txn` is a closing entry: every posting is to a revenue/expense
/// account or an equity account, with at least one of each.
///
/// Structural, never by name, so `equity:retained-earnings` needs no tag. An
/// opening-balance entry always touches an asset or a liability, so it can
/// never be mistaken for one. Safe to skip by construction: such a
/// transaction touches no cash.
pub fn is_closing_entry(txn: &Transaction, types: &AccountTypes) -> bool {
    let mut pnl = false;
    let mut equity = false;
    for posting in &txn.postings {
        let account = posting.account.0.as_str();
        if types.is_type(account, AccountType::Revenue)
            || types.is_type(account, AccountType::Expense)
        {
            pnl = true;
        } else if types.is_type(account, AccountType::Equity) {
            equity = true;
        } else {
            return false;
        }
    }
    pnl && equity
}

/// Inputs to [`cash_flow_statement`].
#[derive(Debug, Clone)]
pub struct CfOpts<'a> {
    /// Inclusive range start.
    pub from: &'a str,
    /// Inclusive range end.
    pub to: &'a str,
    /// One column per bucket, or `None` for a single Total column.
    pub interval: Option<Interval>,
    /// Account lines without a `cfgroup:` roll up to this many segments.
    pub depth: usize,
}

/// Where a line's name came from. Ordered so a group line sorts before an
/// account line of the same name; they stay separate lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CfLineSource {
    /// A `cfgroup:` tag on the account or a declared ancestor.
    Group,
    /// The account itself, rolled up to the report's depth.
    Account,
}

/// One outline row inside a line: an account, a heading
/// over two or more of the line's accounts, or a heading's own postings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfRow {
    /// Full account name (shown on hover).
    pub account: String,
    /// What the row is. A heading's `amounts` are its subtree's sum, which
    /// a statement does not print.
    pub kind: OutlineKind,
    /// What to print.
    pub label: String,
    /// Indent within the line, 0 = directly under it.
    pub level: usize,
    /// The contribution (−Δ) per column, and their Total, of the line's
    /// accounts the row stands for.
    pub amounts: Columns,
}

/// One line of an operating/investing/financing section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfLine {
    /// A `cfgroup:` name verbatim, or the account path at the report's depth.
    pub name: String,
    /// Which of the two it is.
    pub source: CfLineSource,
    /// What to print: the `cfgroup:` name, or the account's outline label.
    pub label: String,
    /// The line's account (an account line), for hover; `None` for a group.
    pub account: Option<String>,
    /// The line's accounts, as an outline.
    pub rows: Vec<CfRow>,
    /// Summed over the line's accounts (a heading row is not counted twice).
    pub total: Columns,
}

/// One of the three activity sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfSection {
    /// Operating, investing or financing.
    pub kind: CfSectionKind,
    /// Display title.
    pub title: String,
    /// Lines by name. Operating's do not include net income, which is
    /// [`CashFlowStatement::net_income`].
    pub lines: Vec<CfLine>,
    /// Net cash from the activity. Operating's includes net income.
    pub total: Columns,
}

/// One outline row inside a cash line, as [`CfRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfCashRow {
    /// Full account name (shown on hover).
    pub account: String,
    /// What the row is.
    pub kind: OutlineKind,
    /// What to print.
    pub label: String,
    /// Indent within the line, 0 = directly under it.
    pub level: usize,
    /// Balance at the start of each column. The Total is the first column's.
    pub beginning: Columns,
    /// Balance at the end of each column. The Total is the last column's.
    pub ending: Columns,
}

/// One line of the cash balances: a `cfgroup:` or an account at depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfCashLine {
    /// A `cfgroup:` name verbatim, or the account path at the report's depth.
    pub name: String,
    /// Which of the two it is.
    pub source: CfLineSource,
    /// What to print, as [`CfLine::label`].
    pub label: String,
    /// The line's account, as [`CfLine::account`].
    pub account: Option<String>,
    /// The line's cash accounts, as an outline.
    pub rows: Vec<CfCashRow>,
    /// Summed over the line's accounts (a heading row is not counted twice).
    pub beginning: Columns,
    /// Summed over the line's accounts (a heading row is not counted twice).
    pub ending: Columns,
}

/// A statement of cash flows over `[from, to]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashFlowStatement {
    /// Inclusive range start.
    pub from: String,
    /// Inclusive range end.
    pub to: String,
    /// One per column, oldest first.
    pub buckets: Vec<BucketSpan>,
    /// Revenue minus expenses, at cost, closing entries left out.
    pub net_income: Columns,
    /// Operating always; investing and financing when they have a line.
    pub sections: Vec<CfSection>,
    /// Effect of exchange rates on cash: as-held minus at-cost, for cash
    /// postings that carry a cost. Empty in a single-currency journal.
    pub exchange: Columns,
    /// What moved between what is shown and the rest of the books: positive
    /// when it came in. Empty without a filter (see the module docs).
    pub from_rest: Columns,
    /// What the accounts shown held when the books began, where the filter
    /// leaves out the other side of the entry that opened them. Empty without
    /// a filter.
    pub from_starting: Columns,
    /// Net income plus every section's lines, plus `exchange`, `from_rest`
    /// and `from_starting`.
    pub net_change: Columns,
    /// The cash balances, by line.
    pub cash: Vec<CfCashLine>,
    /// Cash at the start of each column (Total: the first's).
    pub beginning_cash: Columns,
    /// Cash at the end of each column (Total: the last's).
    pub ending_cash: Columns,
    /// `net_change` equals `ending_cash − beginning_cash` in every column. See
    /// the module docs for the one way it can be false.
    pub reconciles: bool,
    /// Segments in the deepest account behind any line, cash included (at
    /// least 1): the depth past which the statement reads the same.
    pub max_depth: usize,
    /// The commodity everything is shown in, when a conversion names one
    /// ([`cash_flow_statement_converted`]); `None` as recorded.
    pub base: Option<Commodity>,
    /// What a conversion left as it was, and the cost-implied prices it used.
    /// Empty as recorded.
    pub meta: ReportMeta,
}

/// The statement of cash flows.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub fn cash_flow_statement(
    txns: &[Transaction],
    opts: &CfOpts,
    tags: &CfTags,
) -> Result<CashFlowStatement, ReportError> {
    let buckets = range_buckets(opts.from, opts.to, opts.interval)?;
    let classify = CfClassifier::new(tags);
    let mut sums = CfAccumulator::new(buckets, opts.to, tags.base.clone());
    for txn in txns {
        sums.add(txn, classify.is_closing(txn), &classify)?;
    }
    sums.finish(tags, opts)
}

/// [`cash_flow_statement`] with its amounts filtered and shown as
/// `conversion` says, through `prices`: the Cash flow tab, with the
/// commodities it can be filtered by and shown in.
///
/// Non-cash amounts are still taken at cost, whatever the choice; at cost
/// also takes the cash at cost, so its balances read as what they cost and
/// the exchange line is empty. See the module docs for how the statement
/// still reconciles once valued.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing
/// on the statement converts into; [`ReportError`] on decimal overflow or
/// bad bucket math.
pub fn cash_flow_statement_converted<'t>(
    txns: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &CfOpts,
    tags: &CfTags,
) -> Result<Converted<CashFlowStatement>, ReportError> {
    let buckets = range_buckets(opts.from, opts.to, opts.interval)?;
    let dates = valuation_dates(&buckets);
    let classify = CfClassifier::new(tags);
    let flows_conversion = Conversion {
        at_cost: true,
        ..conversion.clone()
    };
    let mut converters = CfConverters {
        cash: Converter::new(conversion, prices),
        flows: Converter::new(&flows_conversion, prices),
        tally: CommodityTally::default(),
    };
    let mut sums = CfAccumulator::new(buckets, opts.to, tags.base.clone());
    let entries = txns.into();
    if entries.is_filtered() {
        for txn in entries.books() {
            sums.note_investments(txn);
        }
    }
    for entry in entries {
        let closing = classify.is_closing(entry.txn);
        sums.add_converted(&entry, closing, &classify, &mut converters)?;
    }
    let date_refs: Vec<&str> = dates.iter().map(String::as_str).collect();
    admit(&converters.tally, conversion, prices, &date_refs)?;
    let mut report = sums.finish_with(tags, opts, Some(&mut converters))?;
    report.base = conversion.target().cloned();
    report.meta = converters.cash.meta().merged(converters.flows.meta());
    Ok(Converted {
        report,
        commodities: converters.tally.commodities(prices, &date_refs)?,
    })
}

/// Every date a converted statement values a balance at: the day before
/// each column starts and each column's last day, ascending, distinct.
fn valuation_dates(buckets: &[BucketSpan]) -> Vec<String> {
    let mut dates: Vec<String> = buckets
        .iter()
        .flat_map(|bucket| [add_days(&bucket.from, -1), bucket.to.clone()])
        .collect();
    dates.sort_unstable();
    dates.dedup();
    dates
}

/// What a converted statement reads its postings through.
pub(crate) struct CfConverters<'a> {
    /// Cash, as held (or at cost when asked): accumulated unvalued, its
    /// balances valued at their dates.
    cash: Converter<'a>,
    /// The activities and the cash postings' costs: always at cost, each
    /// valued at its posting's date.
    flows: Converter<'a>,
    /// The commodities block, over every posting the statement reads.
    tally: CommodityTally,
}

/// What an account is while postings are summed: its [`CfRole`] without the
/// section of a [`CfRole::Line`], which the `investments` set decides once
/// every posting is in (see [`CfAccumulator::finish`]). The role resolver
/// consults `investments` only to choose that section, so nothing summed here
/// depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CfClass {
    NetIncome,
    Cash,
    Line,
}

/// The account classifier and closing-entry test a [`CfAccumulator`] reads,
/// over one journal's tags.
pub(crate) struct CfClassifier<'a> {
    tags: &'a CfTags,
    types: AccountTypes,
    none: BTreeSet<String>,
}

impl<'a> CfClassifier<'a> {
    pub(crate) fn new(tags: &'a CfTags) -> Self {
        Self {
            tags,
            types: AccountTypes::from_declared(tags.types.clone()),
            none: BTreeSet::new(),
        }
    }

    /// [`is_closing_entry`] under this journal's declared types.
    pub(crate) fn is_closing(&self, txn: &Transaction) -> bool {
        is_closing_entry(txn, &self.types)
    }

    fn class(&self, account: &str) -> CfClass {
        match cf_role_resolver(self.tags, &self.types, &self.none)(account) {
            CfRole::NetIncome => CfClass::NetIncome,
            CfRole::Cash => CfClass::Cash,
            CfRole::Line(_) => CfClass::Line,
        }
    }
}

/// The posting pass of [`cash_flow_statement`], kept apart from the
/// presentation so a projection can seed it with its real history once and
/// add only the forecast per run. Summing is order-free (exact
/// decimals into ordered maps), so a seeded accumulator that is then given the
/// remaining transactions finishes into the same statement as one pass over
/// all of them.
#[derive(Debug, Clone)]
pub(crate) struct CfAccumulator {
    buckets: Vec<BucketSpan>,
    to: String,
    base: Option<Commodity>,
    net_income: Vec<MixedAmount>,
    /// Contribution (−Δ) per non-cash account per column.
    lines: BTreeMap<String, Vec<MixedAmount>>,
    /// Cash: balance before the range, then the change per column.
    opening: BTreeMap<String, MixedAmount>,
    cash_delta: BTreeMap<String, Vec<MixedAmount>>,
    /// As-held minus at-cost, for cash postings that carry a cost.
    exchange: Vec<MixedAmount>,
    /// Converted and valued only: the cash postings at cost, each valued at
    /// its date, per column — what the exchange line is reckoned against.
    cash_cost: Vec<MixedAmount>,
    /// What the entries a filter splits leave over, at cost, per column.
    from_rest: Vec<MixedAmount>,
    /// What the entries that open accounts leave over, likewise.
    from_starting: Vec<MixedAmount>,
    /// Every account that has held a commodity other than `base` on or before
    /// `to`: the balance sheet's Investments signal, read off postings rather
    /// than one closing balance so a position sold during the range still
    /// counts. Empty when there is no base commodity, as on the balance sheet.
    investments: BTreeSet<String>,
    classes: HashMap<String, CfClass>,
    /// Set by [`CfAccumulator::beside`]: from this column on, each cash
    /// account starts again from the second pass's own opening balance.
    restart: Option<(usize, BTreeMap<String, MixedAmount>)>,
}

impl CfAccumulator {
    /// An empty pass over `buckets`, counting postings dated on or before `to`.
    pub(crate) fn new(buckets: Vec<BucketSpan>, to: &str, base: Option<Commodity>) -> Self {
        let columns = buckets.len();
        Self {
            buckets,
            to: to.to_string(),
            base,
            net_income: vec![MixedAmount::new(); columns],
            lines: BTreeMap::new(),
            opening: BTreeMap::new(),
            cash_delta: BTreeMap::new(),
            exchange: vec![MixedAmount::new(); columns],
            cash_cost: vec![MixedAmount::new(); columns],
            from_rest: vec![MixedAmount::new(); columns],
            from_starting: vec![MixedAmount::new(); columns],
            investments: BTreeSet::new(),
            classes: HashMap::new(),
            restart: None,
        }
    }

    /// Two passes side by side as one: `self`'s columns, then `other`'s (a
    /// projection backtest's actual block, then its as-projected
    /// block). The cash balances start again at `other`'s first column from
    /// `other`'s own opening, so its block reads as it would alone. Every flow
    /// is per column, so it is unchanged. Sections are resolved at
    /// [`CfAccumulator::finish`] over the UNION of both `investments` sets, so
    /// an account sits in the same section in both blocks, and a line or a
    /// cash row present in either block is a row of both (zero where absent,
    /// which is exact for a flow). Neither pass may already be a joined one.
    #[must_use]
    pub(crate) fn beside(self, other: Self) -> Self {
        debug_assert!(self.restart.is_none() && other.restart.is_none());
        let left = self.buckets.len();
        let right = other.buckets.len();
        let join = |mut a: BTreeMap<String, Vec<MixedAmount>>,
                    b: BTreeMap<String, Vec<MixedAmount>>| {
            for (account, values) in b {
                a.entry(account)
                    .or_insert_with(|| vec![MixedAmount::new(); left])
                    .extend(values);
            }
            for values in a.values_mut() {
                values.resize(left + right, MixedAmount::new());
            }
            a
        };
        let concat = |mut a: Vec<MixedAmount>, b: Vec<MixedAmount>| {
            a.extend(b);
            a
        };
        let mut classes = self.classes;
        classes.extend(other.classes);
        Self {
            buckets: self.buckets.into_iter().chain(other.buckets).collect(),
            to: other.to,
            base: self.base,
            net_income: concat(self.net_income, other.net_income),
            lines: join(self.lines, other.lines),
            opening: self.opening,
            cash_delta: join(self.cash_delta, other.cash_delta),
            exchange: concat(self.exchange, other.exchange),
            cash_cost: concat(self.cash_cost, other.cash_cost),
            from_rest: concat(self.from_rest, other.from_rest),
            from_starting: concat(self.from_starting, other.from_starting),
            investments: self
                .investments
                .union(&other.investments)
                .cloned()
                .collect(),
            classes,
            restart: Some((left, other.opening)),
        }
    }

    /// Continue over more columns: `buckets` must START with the columns this
    /// pass already has, and `to` must not drop a posting already counted.
    /// The new columns start empty, which is exact when nothing summed so far
    /// falls in them.
    pub(crate) fn extend(&mut self, buckets: Vec<BucketSpan>, to: &str) {
        let columns = buckets.len();
        self.buckets = buckets;
        self.to = to.to_string();
        self.net_income.resize(columns, MixedAmount::new());
        self.exchange.resize(columns, MixedAmount::new());
        self.cash_cost.resize(columns, MixedAmount::new());
        self.from_rest.resize(columns, MixedAmount::new());
        self.from_starting.resize(columns, MixedAmount::new());
        for values in self.lines.values_mut().chain(self.cash_delta.values_mut()) {
            values.resize(columns, MixedAmount::new());
        }
    }

    /// Sum one transaction. `closing` is [`is_closing_entry`] of the WHOLE
    /// transaction, so a caller may pass a transaction holding only some of
    /// its postings (the rest summed earlier) and still judge it entire.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub(crate) fn add(
        &mut self,
        txn: &Transaction,
        closing: bool,
        classify: &CfClassifier<'_>,
    ) -> Result<(), ReportError> {
        let columns = self.buckets.len();
        for posting in &txn.postings {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            if date > self.to.as_str() {
                continue;
            }
            let account = posting.account.0.as_str();
            self.note_investment(account, posting);
            if closing || posting.ptype == PostingType::Virtual {
                continue;
            }
            let class = self.class_of(account, classify);
            let column = bucket_of(&self.buckets, date);
            for amount in posting.amounts_at_cost() {
                let (commodity, quantity) = amount.at_cost_basis()?;
                match (class, column) {
                    (CfClass::Cash, None) => {
                        slot_mut(&mut self.opening, account, MixedAmount::default)
                            .accumulate(&amount.commodity, amount.quantity)?;
                    }
                    (CfClass::Cash, Some(column)) => {
                        slot_mut(&mut self.cash_delta, account, || {
                            vec![MixedAmount::new(); columns]
                        })[column]
                            .accumulate(&amount.commodity, amount.quantity)?;
                        if amount.effective_cost().is_some() {
                            self.exchange[column].accumulate(&amount.commodity, amount.quantity)?;
                            self.exchange[column].accumulate(commodity, quantity.neg()?)?;
                        }
                    }
                    (CfClass::NetIncome, Some(column)) => {
                        self.net_income[column].accumulate(commodity, quantity.neg()?)?;
                    }
                    (CfClass::Line, Some(column)) => {
                        slot_mut(&mut self.lines, account, || {
                            vec![MixedAmount::new(); columns]
                        })[column]
                            .accumulate(commodity, quantity.neg()?)?;
                    }
                    (CfClass::NetIncome | CfClass::Line, None) => {}
                }
            }
        }
        Ok(())
    }

    /// [`Self::note_investment`] for every posting of `txn` by the end.
    fn note_investments(&mut self, txn: &Transaction) {
        for posting in &txn.postings {
            if posting.date.as_deref().unwrap_or(&txn.date) <= self.to.as_str() {
                self.note_investment(&posting.account.0, posting);
            }
        }
    }

    /// Whether `account` has held a commodity other than the base, as of
    /// `posting`: the balance sheet's Investments signal.
    fn note_investment(&mut self, account: &str, posting: &Posting) {
        if let Some(base) = &self.base
            && !self.investments.contains(account)
            && posting
                .amounts
                .iter()
                .any(|amount| &amount.commodity != base)
        {
            self.investments.insert(account.to_string());
        }
    }

    /// `account`'s class, memoized.
    fn class_of(&mut self, account: &str, classify: &CfClassifier<'_>) -> CfClass {
        if let Some(class) = self.classes.get(account) {
            return *class;
        }
        let class = classify.class(account);
        self.classes.insert(account.to_string(), class);
        class
    }

    /// [`CfAccumulator::add`] through `converters`: each kept amount as the
    /// conversion says. Cash accumulates unvalued (its balances are valued at
    /// their dates in [`CfAccumulator::finish_with`]); the activities are
    /// valued at each posting's date. Valued, a cash posting's cost is summed
    /// too, valued at its date: what the exchange line is reckoned against.
    /// So is every posting of an entry a filter splits: what it leaves over.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    fn add_converted(
        &mut self,
        entry: &Entry<'_>,
        closing: bool,
        classify: &CfClassifier<'_>,
        converters: &mut CfConverters<'_>,
    ) -> Result<(), ReportError> {
        let columns = self.buckets.len();
        let conversion = converters.cash.conversion();
        let valued = conversion.show_in != ShowIn::AsRecorded;
        for posting in entry.postings() {
            let date = posting.date.as_deref().unwrap_or(&entry.txn.date);
            if date > self.to.as_str() {
                continue;
            }
            let account = posting.account.0.as_str();
            self.note_investment(account, posting);
            if closing || posting.ptype == PostingType::Virtual {
                continue;
            }
            let class = self.class_of(account, classify);
            let column = bucket_of(&self.buckets, date);
            match (class, column) {
                (CfClass::Cash, _) => converters.tally.note(posting, conversion)?,
                // Taken at cost whatever the choice: only cash's costs make
                // At cost change anything.
                (CfClass::NetIncome | CfClass::Line, Some(_)) => {
                    converters
                        .tally
                        .note_at_cost(posting, converters.flows.conversion())?;
                }
                (CfClass::NetIncome | CfClass::Line, None) => {}
            }
            if !converters.cash.keeps(posting) {
                continue;
            }
            if let Some(column) = column {
                let line = match entry.crossing_of(posting) {
                    Crossing::None => None,
                    Crossing::Opening => Some(&mut self.from_starting),
                    Crossing::Rest | Crossing::Closing => Some(&mut self.from_rest),
                };
                if let Some(line) = line {
                    converters.flows.flow(posting, date, &mut line[column])?;
                }
            }
            match (class, column) {
                (CfClass::Cash, None) => {
                    converters.cash.recorded(
                        posting,
                        slot_mut(&mut self.opening, account, MixedAmount::default),
                    )?;
                }
                (CfClass::Cash, Some(column)) => {
                    converters.cash.recorded(
                        posting,
                        &mut slot_mut(&mut self.cash_delta, account, || {
                            vec![MixedAmount::new(); columns]
                        })[column],
                    )?;
                    if valued {
                        converters
                            .flows
                            .flow(posting, date, &mut self.cash_cost[column])?;
                    } else if !conversion.at_cost {
                        for amount in posting.amounts_at_cost() {
                            if amount.effective_cost().is_none()
                                || !conversion.filter.keeps(&amount.commodity)
                            {
                                continue;
                            }
                            let (commodity, quantity) = amount.at_cost_basis()?;
                            self.exchange[column].accumulate(&amount.commodity, amount.quantity)?;
                            self.exchange[column].accumulate(commodity, quantity.neg()?)?;
                        }
                    }
                }
                (CfClass::NetIncome, Some(column)) => {
                    let mut figure = MixedAmount::new();
                    converters.flows.flow(posting, date, &mut figure)?;
                    self.net_income[column].ma_add_assign(&figure.ma_neg()?)?;
                }
                (CfClass::Line, Some(column)) => {
                    let mut figure = MixedAmount::new();
                    converters.flows.flow(posting, date, &mut figure)?;
                    slot_mut(&mut self.lines, account, || {
                        vec![MixedAmount::new(); columns]
                    })[column]
                        .ma_add_assign(&figure.ma_neg()?)?;
                }
                (CfClass::NetIncome | CfClass::Line, None) => {}
            }
        }
        Ok(())
    }

    /// The statement over everything summed: sections resolved now, with the
    /// complete `investments` set, then the same presentation every caller
    /// gets.
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    pub(crate) fn finish(
        &self,
        tags: &CfTags,
        opts: &CfOpts,
    ) -> Result<CashFlowStatement, ReportError> {
        self.finish_with(tags, opts, None)
    }

    /// [`CfAccumulator::finish`], with the cash balances valued through
    /// `converters` when the conversion values (each beginning at the day
    /// before its column, each ending at its column's last day), and the
    /// exchange line then reckoned from them (see the module docs).
    ///
    /// # Errors
    /// Returns [`ReportError`] on decimal overflow.
    fn finish_with(
        &self,
        tags: &CfTags,
        opts: &CfOpts,
        mut converters: Option<&mut CfConverters<'_>>,
    ) -> Result<CashFlowStatement, ReportError> {
        let valued = converters
            .as_ref()
            .is_some_and(|c| c.cash.conversion().show_in != ShowIn::AsRecorded);
        let columns = self.buckets.len();
        let types = AccountTypes::from_declared(tags.types.clone());
        let resolve = cf_role_resolver(tags, &types, &self.investments);
        let line_key = |account: &str| match nearest_declared(&tags.groups, account) {
            Some(group) => (group.clone(), CfLineSource::Group),
            None => (clamp(account, opts.depth), CfLineSource::Account),
        };
        let kinds: BTreeMap<&str, CfSectionKind> = self
            .lines
            .keys()
            .map(|account| {
                let kind = match resolve(account) {
                    CfRole::Line(kind) => kind,
                    // Summed as a line, so it resolves to one; the arm only
                    // exists because the resolver's type has three.
                    CfRole::NetIncome | CfRole::Cash => CfSectionKind::Operating,
                };
                (account.as_str(), kind)
            })
            .collect();

        let net_income = flow(self.net_income.clone())?;
        let mut sections = Vec::new();
        for (kind, title) in [
            (CfSectionKind::Operating, "Operating activities"),
            (CfSectionKind::Investing, "Investing activities"),
            (CfSectionKind::Financing, "Financing activities"),
        ] {
            let mut by_line: BTreeMap<(String, CfLineSource), BTreeMap<String, Columns>> =
                BTreeMap::new();
            for (account, values) in self
                .lines
                .iter()
                .filter(|(account, _)| kinds.get(account.as_str()) == Some(&kind))
            {
                if values.iter().all(MixedAmount::is_zero) {
                    continue;
                }
                by_line
                    .entry(line_key(account))
                    .or_default()
                    .insert(account.clone(), flow(values.clone())?);
            }
            let lines: Vec<CfLine> = by_line
                .into_iter()
                .map(|((name, source), members)| {
                    let total = sum_columns(members.values(), columns)?;
                    let rows = outline_rows(
                        &members,
                        &tags.names,
                        |figures| sum_columns(figures.into_iter(), columns),
                        |node, amounts| CfRow {
                            account: node.account,
                            kind: node.kind,
                            label: node.label,
                            level: node.level,
                            amounts,
                        },
                    )?;
                    let (label, account) = line_heading(&name, source, &tags.names);
                    Ok(CfLine {
                        name,
                        source,
                        label,
                        account,
                        rows,
                        total,
                    })
                })
                .collect::<Result<_, ReportError>>()?;
            if kind != CfSectionKind::Operating && lines.is_empty() {
                continue;
            }
            let lines_total = sum_columns(lines.iter().map(|line| &line.total), columns)?;
            let total = if kind == CfSectionKind::Operating {
                add_columns(&lines_total, &net_income)?
            } else {
                lines_total
            };
            sections.push(CfSection {
                kind,
                title: title.to_string(),
                lines,
                total,
            });
        }
        // Every cash account with a balance or a movement anywhere in the range.
        let cash_accounts: Vec<&String> = {
            let restarted = self.restart.iter().flat_map(|(_, opening)| opening.keys());
            let mut names: Vec<&String> = self
                .opening
                .keys()
                .chain(self.cash_delta.keys())
                .chain(restarted)
                .collect();
            names.sort();
            names.dedup();
            names
        };
        let mut by_cash_line: BTreeMap<
            (String, CfLineSource),
            BTreeMap<String, (Columns, Columns)>,
        > = BTreeMap::new();
        for account in cash_accounts {
            let mut balance = self.opening.get(account).cloned().unwrap_or_default();
            let mut beginning = Vec::with_capacity(columns);
            let mut ending = Vec::with_capacity(columns);
            for column in 0..columns {
                if let Some((at, opening)) = &self.restart
                    && column == *at
                {
                    balance = opening.get(account).cloned().unwrap_or_default();
                }
                beginning.push(tidy(balance.clone()));
                if let Some(delta) = self.cash_delta.get(account) {
                    balance = balance.ma_add(&delta[column])?;
                }
                ending.push(tidy(balance.clone()));
            }
            if beginning.iter().chain(&ending).all(MixedAmount::is_zero) {
                continue;
            }
            if valued && let Some(converters) = converters.as_deref_mut() {
                for (column, bucket) in self.buckets.iter().enumerate() {
                    beginning[column] = converters
                        .cash
                        .balance(&beginning[column], &add_days(&bucket.from, -1))?;
                    ending[column] = converters.cash.balance(&ending[column], &bucket.to)?;
                }
            }
            by_cash_line.entry(line_key(account)).or_default().insert(
                account.clone(),
                (point(beginning, Edge::First), point(ending, Edge::Last)),
            );
        }
        let balances =
            |figures: Vec<&(Columns, Columns)>| -> Result<(Columns, Columns), ReportError> {
                Ok((
                    sum_points(figures.iter().map(|(b, _)| b), columns, Edge::First)?,
                    sum_points(figures.iter().map(|(_, e)| e), columns, Edge::Last)?,
                ))
            };
        let cash: Vec<CfCashLine> = by_cash_line
            .into_iter()
            .map(|((name, source), members)| {
                let (beginning, ending) = balances(members.values().collect())?;
                let rows = outline_rows(
                    &members,
                    &tags.names,
                    balances,
                    |node, (beginning, ending)| CfCashRow {
                        account: node.account,
                        kind: node.kind,
                        label: node.label,
                        level: node.level,
                        beginning,
                        ending,
                    },
                )?;
                let (label, account) = line_heading(&name, source, &tags.names);
                Ok(CfCashLine {
                    name,
                    source,
                    label,
                    account,
                    beginning,
                    ending,
                    rows,
                })
            })
            .collect::<Result<_, ReportError>>()?;
        let beginning_cash = sum_points(
            cash.iter().map(|line| &line.beginning),
            columns,
            Edge::First,
        )?;
        let ending_cash = sum_points(cash.iter().map(|line| &line.ending), columns, Edge::Last)?;

        // Valued, the exchange line is what the valued cash moved by beyond
        // its postings' costs, each valued at its date (see the module docs).
        let exchange = if valued {
            let mut moved = Vec::with_capacity(columns);
            for column in 0..columns {
                moved.push(
                    ending_cash.values[column]
                        .ma_add(&beginning_cash.values[column].ma_neg()?)?
                        .ma_add(&self.cash_cost[column].ma_neg()?)?,
                );
            }
            flow(moved)?
        } else {
            flow(self.exchange.clone())?
        };
        let from_rest = flow(self.from_rest.clone())?;
        let from_starting = flow(self.from_starting.clone())?;
        let net_change = add_columns(
            &add_columns(
                &sum_columns(sections.iter().map(|section| &section.total), columns)?,
                &exchange,
            )?,
            &add_columns(&from_rest, &from_starting)?,
        )?;

        let max_depth = sections
            .iter()
            .flat_map(|section| &section.lines)
            .flat_map(|line| line.rows.iter().map(|row| row.account.as_str()))
            .chain(
                cash.iter()
                    .flat_map(|line| line.rows.iter().map(|row| row.account.as_str())),
            )
            .map(|account| account.split(':').count())
            .max()
            .unwrap_or(1);

        let mut reconciles = true;
        for column in 0..columns {
            let moved =
                ending_cash.values[column].ma_add(&beginning_cash.values[column].ma_neg()?)?;
            let gap = moved.ma_add(&net_change.values[column].ma_neg()?)?;
            reconciles &= gap.is_zero();
        }

        Ok(CashFlowStatement {
            from: opts.from.to_string(),
            to: opts.to.to_string(),
            buckets: self.buckets.clone(),
            net_income,
            sections,
            exchange,
            from_rest,
            from_starting,
            net_change,
            cash,
            beginning_cash,
            ending_cash,
            reconciles,
            max_depth,
            base: None,
            meta: ReportMeta::default(),
        })
    }
}

/// The column `date` falls in, or `None` before the range (callers have
/// already dropped dates after it). Buckets are contiguous and ascending.
fn bucket_of(buckets: &[BucketSpan], date: &str) -> Option<usize> {
    let index = buckets.partition_point(|bucket| bucket.to.as_str() < date);
    let bucket = buckets.get(index)?;
    (date >= bucket.from.as_str()).then_some(index)
}

/// A line's own label and hover account: a `cfgroup:` name is the user's
/// own words and has no single account; an account line reads as its
/// account's outline label, however many accounts sit beneath it.
fn line_heading(
    name: &str,
    source: CfLineSource,
    names: &BTreeMap<String, String>,
) -> (String, Option<String>) {
    match source {
        CfLineSource::Group => (name.to_string(), None),
        CfLineSource::Account => (label_for(name, names), Some(name.to_string())),
    }
}

/// A line's rows as an outline over its `members`, each
/// member's own figures beside it. No depth clip: the line key already
/// carries the depth, so the line's account is the outline's shared root and
/// the builder absorbs it. Each row's figures are `sum` of the members it
/// shows, with the same arithmetic as the line total.
fn outline_rows<F, R>(
    members: &BTreeMap<String, F>,
    names: &BTreeMap<String, String>,
    sum: impl Fn(Vec<&F>) -> Result<F, ReportError>,
    row: impl Fn(OutlineNode, F) -> R,
) -> Result<Vec<R>, ReportError> {
    let accounts: BTreeSet<String> = members.keys().cloned().collect();
    outline(&accounts, None, names)
        .into_iter()
        .map(|node| {
            let figures = sum(node.members.iter().filter_map(|m| members.get(m)).collect())?;
            Ok(row(node, figures))
        })
        .collect()
}

/// `account` cut to its first `depth` segments (at least one).
fn clamp(account: &str, depth: usize) -> String {
    account
        .split(':')
        .take(depth.max(1))
        .collect::<Vec<_>>()
        .join(":")
}

/// `ma` with zero commodities dropped.
fn tidy(mut ma: MixedAmount) -> MixedAmount {
    ma.drop_zeros();
    ma
}

/// Flow figures: the Total column is the sum of the columns.
fn flow(values: Vec<MixedAmount>) -> Result<Columns, ReportError> {
    let values: Vec<MixedAmount> = values.into_iter().map(tidy).collect();
    let total = values
        .iter()
        .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?;
    Ok(Columns {
        values,
        total: tidy(total),
    })
}

/// Which column a balance's Total takes.
#[derive(Debug, Clone, Copy)]
enum Edge {
    First,
    Last,
}

/// Balance figures: the Total column is the first (or last) column's, never a
/// sum. Adding up month-end balances means nothing.
fn point(values: Vec<MixedAmount>, edge: Edge) -> Columns {
    let total = match edge {
        Edge::First => values.first(),
        Edge::Last => values.last(),
    }
    .cloned()
    .unwrap_or_default();
    Columns { values, total }
}

/// Column-wise sum of flow figures.
fn sum_columns<'a>(
    all: impl Iterator<Item = &'a Columns>,
    columns: usize,
) -> Result<Columns, ReportError> {
    let mut values = vec![MixedAmount::new(); columns];
    for each in all {
        for (into, from) in values.iter_mut().zip(&each.values) {
            into.ma_add_assign(from)?;
        }
    }
    flow(values)
}

/// Column-wise sum of balance figures.
fn sum_points<'a>(
    all: impl Iterator<Item = &'a Columns>,
    columns: usize,
    edge: Edge,
) -> Result<Columns, ReportError> {
    let mut values = vec![MixedAmount::new(); columns];
    for each in all {
        for (into, from) in values.iter_mut().zip(&each.values) {
            into.ma_add_assign(from)?;
        }
    }
    Ok(point(values.into_iter().map(tidy).collect(), edge))
}

/// Two flow figures added column by column.
fn add_columns(left: &Columns, right: &Columns) -> Result<Columns, ReportError> {
    sum_columns([left, right].into_iter(), left.values.len())
}
