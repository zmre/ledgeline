//! Money-flow graphs for the income statement: the two Sankey diagrams that sit
//! above the Revenue box and above the first cost box.
//!
//! **Money in** puts the revenue lines on the left and the accounts the money
//! landed in on the right. **Money out** puts the accounts that funded the
//! spending on the left and the cost lines on the right. Each graph is a
//! DECOMPOSITION of one side of the statement below it: `total` is what its links
//! carry and `section_total` is the figure they decompose, so a reader can see at
//! a glance whether the picture is the whole story.
//!
//! # How a posting is attributed
//!
//! A statement line is one side of a transaction; the other side is where the
//! money came from or went to. With two postings that is unambiguous. With more,
//! this allocates each statement posting across the postings on the OPPOSITE side
//! of the ledger, in proportion to their size. A paycheck
//!
//! ```journal
//! 2026-01-27 * Acme Corp | January salary
//!     income:salary             $-5,660.00
//!     expenses:taxes:federal     $1,150.00
//!     expenses:taxes:state         $310.00
//!     assets:bank:checking       $4,200.00
//! ```
//!
//! therefore draws Salary to Taxes: Federal at `$1,150.00`, to Taxes: State at
//! `$310.00` and to Bank: Checking at `$4,200.00` in **Money in**, and Salary to
//! Taxes at `$1,460.00` in **Money out**. The withheld tax was funded by gross
//! pay and not by the cash account, and both graphs say so.
//!
//! Two properties fall out of allocating the STATEMENT side rather than the
//! account side, and both are the reason it is done that way round:
//!
//!   1. **Each statement posting is split exactly.** The shares are integer
//!      mantissa arithmetic with the last one taking the remainder, so no rounding
//!      escapes; the account side carries whatever proportion follows and is not
//!      independently exact.
//!   2. **Market valuation cannot unbalance it.** A transaction balances at COST,
//!      not at market, so a valued transaction's debits and credits may differ.
//!      Allocating a known statement amount across proportions is indifferent to
//!      that; pairing debit totals against credit totals would not be.
//!
//! # What the widths are denominated in
//!
//! A Sankey is geometry, and a link's width is one number. There is no
//! `value=cost|none` here for that reason: the widths would have no defined
//! meaning across a multi-commodity journal. Everything is market-valued into
//! ONE commodity, resolved in three steps, first hit wins:
//!
//!   1. `value_in`, when the request named a commodity. It is honored so the
//!      diagram and the table above it agree on their basis, and it defaults
//!      exactly as the statement's does.
//!   2. [`PriceDb::base_commodity`], the journal's own answer to what everything
//!      is worth in. This is the normal path for a book carrying `P` directives.
//!   3. [`sole_commodity`] over the window: the single commodity every figure in
//!      range is already written in, when there is exactly one.
//!
//! Step 3 is not a nicety, it is what makes the commonest book there is draw at
//! all. A single-currency journal with no `P` directive has no price table, so
//! the first two steps are both `None` and without the third there would be no
//! diagram whatsoever. It invents no rate: it converts nothing, because there is
//! nothing to convert.
//!
//! Only when all three miss (several commodities, and nothing pricing them
//! against each other) is there no honest width to draw, and both graphs come
//! back empty. A commodity no price reaches is left out of the widths and named
//! in [`ReportMeta::unpriced`], the same as on the statement.
//!
//! # What is NOT drawn
//!
//! Links whose window net is zero or negative. A category refunded more than it
//! was charged has no width to draw, and a Sankey cannot render a negative one.
//! Whatever that removes shows up as the gap between `total` and `section_total`,
//! which is the only place it could be seen.
//!
//! `other` is in neither graph. It is the one box the statement lets print
//! negative because a grant and a lawsuit settlement can share it, so it has no
//! single direction to flow in.

use super::ReportError;
use super::account_groups::humanized_path;
use super::account_types::{AccountType, AccountTypes};
use super::aggregate::{PostingFilter, account_totals, effective_date, slot_mut};
use super::conversion::{
    CommodityTally, Conversion, Converted, Converter, ReportPrices, ShowIn, admit,
};
use super::income_statement::{
    DateRange, IsSectionKind, prior_window, section_groups, section_resolver,
};
use super::mixed_amount::MixedAmount;
use super::prices::{PriceDb, ValuationMeta, value_at};
use super::types::ReportMeta;
use crate::decimal::{Dec, allocate};
use crate::model::{Commodity, Posting, Transaction};
use crate::price_table::PriceSet;
use crate::scope::Entries;
use std::collections::{BTreeMap, BTreeSet};

/// Which end of a link a node sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowSide {
    /// The left column: revenue lines in **Money in**, funding accounts in
    /// **Money out**.
    Source,
    /// The right column: receiving accounts in **Money in**, cost lines in
    /// **Money out**.
    Target,
}

/// One end of a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowNode {
    /// Unique within its graph. Accounts and statement lines are namespaced
    /// apart (`a:`/`g:`) because a group may be named after the account it holds.
    pub key: String,
    /// What to print on it.
    pub label: String,
    /// Which column it belongs to.
    pub side: FlowSide,
    /// The account this node stands for, or `None` for a statement line. Carries
    /// the drill-down target, and is what lets one account keep one colour across
    /// both graphs.
    pub account: Option<String>,
    /// Summed over this node's drawn links.
    pub total: Dec,
}

/// One link, keyed by [`FlowNode::key`] at each end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowLink {
    /// The left node's key.
    pub source: String,
    /// The right node's key.
    pub target: String,
    /// Always positive: a non-positive net is not drawn (see the module doc).
    pub value: Dec,
}

/// One diagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowGraph {
    /// Both columns, ordered by `total` descending.
    pub nodes: Vec<FlowNode>,
    /// Ordered by `value` descending.
    pub links: Vec<FlowLink>,
    /// Summed over `links`.
    pub total: Dec,
    /// The statement figure `links` decompose: the base-commodity total of the
    /// boxes this graph reads, displayed with the statement's sign. Equal to
    /// `total` on any journal whose every statement posting has a counterparty
    /// and nets positive over the window.
    pub section_total: Dec,
}

impl FlowGraph {
    /// The empty graph for a report with no valuation target.
    fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            links: Vec::new(),
            total: Dec::zero(),
            section_total: Dec::zero(),
        }
    }
}

/// Both diagrams over one window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowReport {
    /// Inclusive range start.
    pub from: String,
    /// Inclusive range end.
    pub to: String,
    /// The commodity every width is in. `None` when the journal prices nothing,
    /// in which case both graphs are empty.
    pub base: Option<Commodity>,
    /// Revenue lines to the accounts that received them.
    pub inflows: FlowGraph,
    /// The accounts that funded the cost boxes, to those boxes' lines.
    pub outflows: FlowGraph,
    /// Commodities the valuation could not reach (sorted, deduped).
    pub meta: ReportMeta,
    /// As recorded only: the commodities a drawn transaction holds besides
    /// `base`, which the widths leave out because a width is one number
    /// (sorted). Under a valuation they are [`ReportMeta::unpriced`] instead,
    /// so this is empty there.
    pub not_drawn: Vec<Commodity>,
}

/// Inputs to [`income_statement_flows`].
#[derive(Debug, Clone)]
pub struct FlowOpts<'a> {
    /// Inclusive range start.
    pub from: &'a str,
    /// Inclusive range end.
    pub to: &'a str,
    /// Override the valuation target; defaults to `prices.base_commodity()`.
    pub value_in: Option<Commodity>,
}

/// Which way one graph reads, and which boxes it decomposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// Revenue on the left.
    In,
    /// Costs on the right.
    Out,
}

impl Direction {
    /// Whether this graph decomposes `kind`.
    fn claims(self, kind: IsSectionKind) -> bool {
        match self {
            Self::In => kind == IsSectionKind::Revenue,
            Self::Out => matches!(
                kind,
                IsSectionKind::Cogs
                    | IsSectionKind::Opex
                    | IsSectionKind::Depreciation
                    | IsSectionKind::Interest
                    | IsSectionKind::Tax
            ),
        }
    }

    /// Whether the boxes this graph reads are displayed sign-flipped. Revenue is
    /// negative internally, so its widths come from `-net`.
    fn flip(self) -> bool {
        self == Self::In
    }

    /// Which column the statement lines occupy.
    fn statement_side(self) -> FlowSide {
        match self {
            Self::In => FlowSide::Source,
            Self::Out => FlowSide::Target,
        }
    }
}

/// One graph's links while they are still keyed by account at both ends.
///
/// The statement end cannot be resolved to a LINE until the whole window has been
/// read, because the untagged group name depends on the prefix its whole box
/// shares (`income_statement::section_groups`). So this accumulates by account and
/// [`Edges::build`] renames afterwards.
struct Edges {
    direction: Direction,
    /// `(statement account, counterparty account)` to signed base-commodity value.
    totals: BTreeMap<(String, String), Dec>,
}

impl Edges {
    fn new(direction: Direction) -> Self {
        Self {
            direction,
            totals: BTreeMap::new(),
        }
    }

    /// Attribute one transaction's statement postings across their counterparties.
    ///
    /// `nets` is the transaction's per-account signed base-commodity net, and
    /// `claims` says which of those accounts this graph decomposes. Accounts on
    /// the statement side are excluded from the counterparty set: a node that was
    /// both a source and a target would be a cycle, which a Sankey layout has no
    /// reading for. What that excludes is left undrawn and surfaces as the gap
    /// between `total` and `section_total`.
    ///
    /// `counted` is the part of the statement side to draw, when a filter
    /// leaves some of it out. The counterparties stay the whole transaction's:
    /// where the money came from doesn't depend on what is shown.
    fn absorb(
        &mut self,
        nets: &[(&str, Dec)],
        counted: Option<&[(&str, Dec)]>,
        claims: &impl Fn(&str) -> bool,
    ) -> Result<(), ReportError> {
        let mut statement: Vec<(&str, Dec)> = Vec::new();
        let mut debits: Vec<(&str, Dec)> = Vec::new();
        let mut credits: Vec<(&str, Dec)> = Vec::new();
        for &(account, value) in nets {
            if value.is_zero() {
                continue;
            }
            if claims(account) {
                statement.push((account, value));
            } else if value.mantissa > 0 {
                debits.push((account, value));
            } else {
                credits.push((account, value.neg()?));
            }
        }

        if let Some(counted) = counted {
            statement = counted
                .iter()
                .copied()
                .filter(|(account, value)| !value.is_zero() && claims(account))
                .collect();
        }

        for (account, value) in statement {
            // A credit was funded by the debits and a debit was funded by the
            // credits, so which list is the counterparty set is this posting's own
            // sign. Reading it per posting rather than per graph is what makes a
            // refund net against the charge it reverses instead of drawing a
            // second link the wrong way.
            let counterparties = if value.mantissa < 0 {
                &debits
            } else {
                &credits
            };
            if counterparties.is_empty() {
                continue;
            }
            let displayed = if self.direction.flip() {
                value.neg()?
            } else {
                value
            };
            let weights: Vec<Dec> = counterparties.iter().map(|&(_, w)| w).collect();
            for (&(other, _), share) in counterparties.iter().zip(allocate(displayed, &weights)?) {
                let slot = self
                    .totals
                    .entry((account.to_string(), other.to_string()))
                    .or_insert_with(Dec::zero);
                *slot = slot.add(share)?;
            }
        }
        Ok(())
    }

    /// Rename the statement end to its box's LINE, drop what cannot be drawn, and
    /// emit the nodes the surviving links need.
    fn build(
        self,
        members: &BTreeMap<IsSectionKind, BTreeSet<String>>,
        groups: &BTreeMap<String, String>,
        section_total: Dec,
    ) -> Result<FlowGraph, ReportError> {
        let lines: BTreeMap<String, String> = members
            .iter()
            .filter(|(kind, _)| self.direction.claims(**kind))
            .flat_map(|(_, accounts)| section_groups(accounts, accounts, groups))
            .map(|(account, (name, _))| (account, name))
            .collect();

        // An account with edges but no line is one whose window total nets to
        // exactly zero: the statement omits it, so `section_groups` never saw it,
        // while its gross flows in either direction are real. Its own path is the
        // honest name for it, and its links net to zero so nothing it adds is
        // drawn unless the two directions had different counterparties.
        let mut merged: BTreeMap<(String, String), Dec> = BTreeMap::new();
        for ((account, other), value) in self.totals {
            let line = lines
                .get(&account)
                .cloned()
                .unwrap_or_else(|| humanized_path(&account));
            let slot = merged.entry((line, other)).or_insert_with(Dec::zero);
            *slot = slot.add(value)?;
        }

        let statement_side = self.direction.statement_side();
        let mut totals: BTreeMap<String, Dec> = BTreeMap::new();
        let mut labels: BTreeMap<String, (String, Option<String>, FlowSide)> = BTreeMap::new();
        let mut links: Vec<FlowLink> = Vec::new();
        let mut total = Dec::zero();
        for ((line, other), value) in merged {
            if value.mantissa <= 0 {
                continue;
            }
            let line_key = format!("g:{line}");
            let account_key = format!("a:{other}");
            labels
                .entry(line_key.clone())
                .or_insert((line, None, statement_side));
            labels.entry(account_key.clone()).or_insert_with(|| {
                (
                    humanized_path(&other),
                    Some(other.clone()),
                    match statement_side {
                        FlowSide::Source => FlowSide::Target,
                        FlowSide::Target => FlowSide::Source,
                    },
                )
            });
            for key in [&line_key, &account_key] {
                let slot = totals.entry(key.clone()).or_insert_with(Dec::zero);
                *slot = slot.add(value)?;
            }
            total = total.add(value)?;
            let (source, target) = match statement_side {
                FlowSide::Source => (line_key, account_key),
                FlowSide::Target => (account_key, line_key),
            };
            links.push(FlowLink {
                source,
                target,
                value,
            });
        }

        let mut nodes: Vec<FlowNode> = labels
            .into_iter()
            .map(|(key, (label, account, side))| FlowNode {
                total: totals.get(&key).copied().unwrap_or_else(Dec::zero),
                key,
                label,
                side,
                account,
            })
            .collect();
        // Biggest first, which is the order a Sankey is read in. The key breaks
        // ties so the wire is deterministic for the byte golden.
        nodes.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.key.cmp(&b.key)));
        links.sort_by(|a, b| {
            b.value
                .cmp(&a.value)
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.target.cmp(&b.target))
        });

        Ok(FlowGraph {
            nodes,
            links,
            total,
            section_total,
        })
    }
}

/// One window's per-account net, as written.
type WindowTotals = BTreeMap<String, MixedAmount>;

fn window_totals(txns: &[Transaction], window: &DateRange) -> Result<WindowTotals, ReportError> {
    Ok(account_totals(
        txns,
        &PostingFilter {
            from: Some(&window.from),
            to: Some(&window.to),
            ..PostingFilter::default()
        },
    )?)
}

/// The one commodity everything in the window is written in, when there is
/// exactly one.
///
/// The last resort for the widths' commodity, and the one that matters most in
/// practice: a single-currency journal with no `P` directive at all has no price
/// table and therefore no base commodity, which is the majority of personal
/// books. Falling back to the commodity in play makes those journals draw,
/// without inventing a rate for anything.
fn sole_commodity(totals: &WindowTotals) -> Option<Commodity> {
    let mut found: Option<&Commodity> = None;
    for (commodity, _) in totals.values().flat_map(MixedAmount::iter) {
        match found {
            Some(seen) if seen == commodity => {}
            Some(_) => return None,
            None => found = Some(commodity),
        }
    }
    found.cloned()
}

/// Every on-statement account in the reported window and in the equal-length
/// window before it, per box.
///
/// Unioned with the prior window because that is what the statement beside these
/// diagrams does, and membership decides the untagged group NAME: the shared
/// prefix and the shallowest member are both read off the whole box
/// (`income_statement::section_groups`). One direct posting to `expenses` in the
/// comparison period renames every line of that box, and a diagram that took
/// membership from the drawn window alone would keep the old names while the table
/// under it changed.
fn box_members(
    txns: &[Transaction],
    window: &DateRange,
    current: &WindowTotals,
    section: &impl Fn(&str) -> Option<IsSectionKind>,
) -> Result<BTreeMap<IsSectionKind, BTreeSet<String>>, ReportError> {
    let prior = window_totals(txns, &prior_window(window))?;
    Ok(members_by_box(current.keys().chain(prior.keys()), section))
}

/// `accounts`, the ones on the statement, by the box each prints in.
fn members_by_box<'a>(
    accounts: impl Iterator<Item = &'a String>,
    section: &impl Fn(&str) -> Option<IsSectionKind>,
) -> BTreeMap<IsSectionKind, BTreeSet<String>> {
    let mut members: BTreeMap<IsSectionKind, BTreeSet<String>> = BTreeMap::new();
    for account in accounts {
        if let Some(kind) = section(account) {
            members.entry(kind).or_default().insert(account.clone());
        }
    }
    members
}

/// One transaction's per-account signed net, as written, or `None` when nothing
/// it posts to is drawn by either graph.
///
/// Postings are selected on the effective date (`posting.date` else the
/// transaction's) and nothing else, matching
/// [`account_totals`](super::aggregate::account_totals) posting for posting so
/// the graph reads the same journal the statement does.
///
/// The `drawn` test is what keeps [`ValuationMeta`] honest. Valuing every
/// transaction's every account would report NVDA and TSLA as unpriced on
/// `fixtures/sample.journal` because a stock sale holds them, and the P&L tab
/// would raise its "some holdings are not valued" banner over a statement that
/// shows no holdings at all. A transaction with no statement leg contributes no
/// link, so its commodities are not this report's business.
fn transaction_nets<'a>(
    txn: &'a Transaction,
    window: &DateRange,
    drawn: &impl Fn(&str) -> bool,
) -> Result<Option<BTreeMap<&'a str, MixedAmount>>, ReportError> {
    let mut nets: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    for posting in &txn.postings {
        let date = posting.date.as_deref().unwrap_or(&txn.date);
        if date < window.from.as_str() || date > window.to.as_str() {
            continue;
        }
        let entry = nets.entry(posting.account.0.as_str()).or_default();
        for amount in &posting.amounts {
            entry.accumulate(&amount.commodity, amount.quantity)?;
        }
    }
    Ok(nets.keys().any(|account| drawn(account)).then_some(nets))
}

/// The displayed base-commodity total of the boxes `direction` reads, measured
/// over window totals exactly as the statement measures its own.
fn section_total(
    totals: &WindowTotals,
    window: &DateRange,
    prices: &PriceDb,
    base: &Commodity,
    section: &impl Fn(&str) -> Option<IsSectionKind>,
    direction: Direction,
) -> Result<Dec, ReportError> {
    let mut sum = Dec::zero();
    for (account, ma) in totals {
        if section(account).is_some_and(|kind| direction.claims(kind)) {
            sum = sum.add(value_at(ma, base, prices, &window.to, None)?)?;
        }
    }
    if direction.flip() {
        Ok(sum.neg()?)
    } else {
        Ok(sum)
    }
}

/// Both flow graphs over `[from, to]` (INCLUSIVE).
///
/// See the module doc for the attribution rule and for what the two graphs mean.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow.
pub fn income_statement_flows(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &FlowOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<FlowReport, ReportError> {
    let types = AccountTypes::from_declared(declared.clone());
    let resolve_section = section_resolver(sections, &types);
    let window = DateRange {
        from: opts.from.to_string(),
        to: opts.to.to_string(),
    };

    let prices = PriceDb::from_source(explicit_prices);
    let totals = window_totals(txns, &window)?;
    // `value_in`, else the statement's own target, else the commodity in play.
    // The last clause is not a nicety: a single-currency journal with no `P`
    // directive has no price table, so the first two are `None` and there would
    // be no diagram at all for the commonest book there is.
    let Some(base) = opts
        .value_in
        .clone()
        .or_else(|| prices.base_commodity().cloned())
        .or_else(|| sole_commodity(&totals))
    else {
        // Several commodities and nothing connecting them. A link's width is one
        // number, and there is no honest one to give it.
        return Ok(FlowReport {
            from: window.from,
            to: window.to,
            base: None,
            inflows: FlowGraph::empty(),
            outflows: FlowGraph::empty(),
            meta: ReportMeta::default(),
            not_drawn: Vec::new(),
        });
    };

    // "On the statement, excluding `other`": the union of what the two graphs
    // draw, and the test that decides whether a transaction is read at all.
    let drawn = |account: &str| {
        resolve_section(account)
            .is_some_and(|kind| Direction::In.claims(kind) || Direction::Out.claims(kind))
    };

    let mut meta = ValuationMeta::default();
    let mut inflows = Edges::new(Direction::In);
    let mut outflows = Edges::new(Direction::Out);
    for txn in txns {
        let Some(raw) = transaction_nets(txn, &window, &drawn)? else {
            continue;
        };
        let nets: Vec<(&str, Dec)> = raw
            .into_iter()
            .map(|(account, ma)| {
                Ok((
                    account,
                    value_at(&ma, &base, &prices, &window.to, Some(&mut meta))?,
                ))
            })
            .collect::<Result<_, ReportError>>()?;
        for edges in [&mut inflows, &mut outflows] {
            let direction = edges.direction;
            edges.absorb(&nets, None, &|account: &str| {
                resolve_section(account).is_some_and(|kind| direction.claims(kind))
            })?;
        }
    }

    let members = box_members(txns, &window, &totals, &resolve_section)?;
    let inflow_total = section_total(
        &totals,
        &window,
        &prices,
        &base,
        &resolve_section,
        Direction::In,
    )?;
    let outflow_total = section_total(
        &totals,
        &window,
        &prices,
        &base,
        &resolve_section,
        Direction::Out,
    )?;

    meta.unpriced.sort();
    meta.unpriced.dedup();
    Ok(FlowReport {
        from: window.from.clone(),
        to: window.to.clone(),
        base: Some(base),
        inflows: inflows.build(&members, groups, inflow_total)?,
        outflows: outflows.build(&members, groups, outflow_total)?,
        meta: ReportMeta {
            unpriced: meta.unpriced,
            from_costs: Vec::new(),
        },
        not_drawn: Vec::new(),
    })
}

/// [`income_statement_flows`] with its amounts filtered and shown as
/// `conversion` says, through `prices`, and the commodities block over the
/// statement's postings in the window and the equal-length one before it (the
/// statement's comparison column). `opts.value_in` is not read: the
/// conversion decides.
///
/// Every kept posting is valued at its own date, as the statement beside the
/// diagrams values it. Under a filter ([`crate::scope`]) the lines hold the
/// matching postings, and each is still split across everything its transaction
/// was paid from or into. A link's width is one number, so the widths are in the
/// conversion's target, or, as recorded and under `-V`, in the commodity most
/// of the window's statement postings come out in (ties to the lexically
/// first). Whatever else a transaction holds is left out of the widths. Under
/// a valuation those commodities are named in [`ReportMeta::unpriced`]; as
/// recorded nothing was converted, so nothing is unpriced, and they are named
/// in [`FlowReport::not_drawn`] instead (`only` draws one).
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the statement converts into; [`ReportError`] on decimal overflow.
pub fn income_statement_flows_converted<'t>(
    txns: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &FlowOpts,
    declared: &BTreeMap<String, AccountType>,
    sections: &BTreeMap<String, IsSectionKind>,
    groups: &BTreeMap<String, String>,
) -> Result<Converted<FlowReport>, ReportError> {
    let types = AccountTypes::from_declared(declared.clone());
    let resolve_section = section_resolver(sections, &types);
    let drawn = |account: &str| {
        resolve_section(account)
            .is_some_and(|kind| Direction::In.claims(kind) || Direction::Out.claims(kind))
    };
    let window = DateRange {
        from: opts.from.to_string(),
        to: opts.to.to_string(),
    };
    let prior = prior_window(&window);
    let within =
        |range: &DateRange, date: &str| range.from.as_str() <= date && date <= range.to.as_str();

    // Pass 1: the statement's own postings in this window and the one before
    // it — the commodities block, each account's figure for the section totals,
    // the membership the line names are read from, and how often each
    // commodity comes out of the conversion.
    let mut tally = CommodityTally::default();
    let mut converter = Converter::new(conversion, prices);
    let mut totals: WindowTotals = BTreeMap::new();
    let mut members_seen: BTreeSet<String> = BTreeSet::new();
    let mut shown_in: BTreeMap<Commodity, usize> = BTreeMap::new();
    let entries = txns.into();
    for entry in entries {
        for posting in entry.postings() {
            let date = effective_date(entry.txn, posting);
            let account = posting.account.0.as_str();
            if resolve_section(account).is_none() {
                continue;
            }
            let current = within(&window, date);
            if !current && !within(&prior, date) {
                continue;
            }
            tally.note(posting, conversion)?;
            if !converter.keeps(posting) {
                continue;
            }
            if !members_seen.contains(account) {
                members_seen.insert(account.to_string());
            }
            if current {
                let mut figure = MixedAmount::new();
                converter.flow(posting, date, &mut figure)?;
                for (commodity, _) in figure.iter() {
                    match shown_in.get_mut(commodity) {
                        Some(count) => *count += 1,
                        None => {
                            shown_in.insert(commodity.clone(), 1);
                        }
                    }
                }
                slot_mut(&mut totals, account, MixedAmount::new).ma_add_assign(&figure)?;
            }
        }
    }
    // A filter doesn't rename a line: the statement names its lines over the
    // whole books.
    if entries.is_filtered() {
        for txn in entries.books() {
            for posting in txn.postings.iter().filter(|p| converter.keeps(p)) {
                let account = posting.account.0.as_str();
                let date = effective_date(txn, posting);
                if !members_seen.contains(account)
                    && (within(&window, date) || within(&prior, date))
                    && resolve_section(account).is_some()
                {
                    members_seen.insert(account.to_string());
                }
            }
        }
    }
    // Over the prior window too, as the statement beside the diagrams reads
    // it: a target the table accepts is never refused here.
    let dates = [prior.to.as_str(), window.to.as_str()];
    admit(&tally, conversion, prices, &dates)?;
    let commodities = tally.commodities(prices, &dates)?;

    let valued = conversion.show_in != ShowIn::AsRecorded;
    let base = conversion.target().cloned().or_else(|| {
        shown_in
            .iter()
            .max_by_key(|&(commodity, count)| (*count, std::cmp::Reverse(commodity)))
            .map(|(commodity, _)| commodity.clone())
    });
    let Some(base) = base else {
        return Ok(Converted {
            report: FlowReport {
                from: window.from,
                to: window.to,
                base: None,
                inflows: FlowGraph::empty(),
                outflows: FlowGraph::empty(),
                meta: converter.meta(),
                not_drawn: Vec::new(),
            },
            commodities,
        });
    };

    // Pass 2: every transaction that posts to a drawn line, split across its
    // counterparties in the width commodity.
    let mut inflows = Edges::new(Direction::In);
    let mut outflows = Edges::new(Direction::Out);
    let mut not_drawn: BTreeSet<Commodity> = BTreeSet::new();
    for entry in entries {
        let txn = entry.txn;
        let in_window = |posting: &&Posting| within(&window, effective_date(txn, posting));
        if !entry
            .postings()
            .filter(in_window)
            .any(|posting| drawn(&posting.account.0))
        {
            continue;
        }
        let mut raw: BTreeMap<&str, MixedAmount> = BTreeMap::new();
        for posting in txn.postings.iter().filter(in_window) {
            if converter.keeps(posting) {
                let net = raw.entry(posting.account.0.as_str()).or_default();
                converter.flow(posting, effective_date(txn, posting), net)?;
            }
        }
        let mut nets: Vec<(&str, Dec)> = Vec::with_capacity(raw.len());
        for (account, net) in &raw {
            for (commodity, quantity) in net.iter() {
                if commodity == &base || quantity.is_zero() {
                    continue;
                }
                if valued {
                    converter.note_left_out(commodity);
                } else if !not_drawn.contains(commodity) {
                    not_drawn.insert(commodity.clone());
                }
            }
            nets.push((account, net.get(&base).unwrap_or_else(Dec::zero)));
        }
        // Under a filter, only the matching postings' part of each line.
        let counted = if entries.is_filtered() {
            let mut raw: BTreeMap<&str, MixedAmount> = BTreeMap::new();
            for posting in entry.postings().filter(in_window) {
                if converter.keeps(posting) && drawn(&posting.account.0) {
                    let net = raw.entry(posting.account.0.as_str()).or_default();
                    converter.flow(posting, effective_date(txn, posting), net)?;
                }
            }
            Some(
                raw.into_iter()
                    .map(|(account, net)| (account, net.get(&base).unwrap_or_else(Dec::zero)))
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        for edges in [&mut inflows, &mut outflows] {
            let direction = edges.direction;
            edges.absorb(&nets, counted.as_deref(), &|account: &str| {
                resolve_section(account).is_some_and(|kind| direction.claims(kind))
            })?;
        }
    }

    let members = members_by_box(members_seen.iter(), &resolve_section);
    let section_total = |direction: Direction| -> Result<Dec, ReportError> {
        let mut sum = Dec::zero();
        for (account, figure) in &totals {
            if resolve_section(account).is_some_and(|kind| direction.claims(kind)) {
                sum = sum.add(figure.get(&base).unwrap_or_else(Dec::zero))?;
            }
        }
        Ok(if direction.flip() { sum.neg()? } else { sum })
    };
    let report = FlowReport {
        inflows: inflows.build(&members, groups, section_total(Direction::In)?)?,
        outflows: outflows.build(&members, groups, section_total(Direction::Out)?)?,
        from: window.from,
        to: window.to,
        base: Some(base),
        meta: converter.meta(),
        not_drawn: not_drawn.into_iter().collect(),
    };
    Ok(Converted {
        report,
        commodities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_revenue_is_claimed_going_in_and_only_costs_going_out() {
        assert!(Direction::In.claims(IsSectionKind::Revenue));
        assert!(!Direction::In.claims(IsSectionKind::Opex));
        for kind in [
            IsSectionKind::Cogs,
            IsSectionKind::Opex,
            IsSectionKind::Depreciation,
            IsSectionKind::Interest,
            IsSectionKind::Tax,
        ] {
            assert!(Direction::Out.claims(kind), "{kind:?}");
        }
        // The mixed box is in neither: it has no single direction to flow in.
        assert!(!Direction::In.claims(IsSectionKind::Other));
        assert!(!Direction::Out.claims(IsSectionKind::Other));
    }

    #[test]
    fn a_deep_account_keeps_every_segment_below_its_root() {
        assert_eq!(humanized_path("assets:bank:checking"), "Bank: Checking");
        assert_eq!(humanized_path("liabilities:cc:visa"), "Credit cards: Visa");
        assert_eq!(humanized_path("equity"), "Equity");
    }
}
