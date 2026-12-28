//! The REAL side of a projection, computed once and reused by every run over
//! the same journal.
//!
//! An edit in the what-if table changes only the forecast — a hundred or so
//! generated transactions. Everything else a run reads comes from the real
//! journal, and the full-scan path ([`super::project`],
//! [`reference_statements`]) re-reads it on every run. Here it is read once
//! into plain values:
//!
//! - [`JournalFacts`]: what depends on the journal alone;
//! - [`RealSide`]: what depends on the journal and a [`RealKey`] — the cutoff,
//!   the interval, the lookback and the valuation commodity.
//!
//! A run is then the forecast plus a seed: [`project_cached`],
//! [`projected_statements`] and [`projected_accounts`]. They return EXACTLY
//! what the full scan over `real ++ forecast` returns, down to each decimal's
//! scale, because the seeds are the same accumulators the full-scan builders
//! use, stopped at the cutoff:
//!
//! - The cutoff and the first lookback day are period starts, so every
//!   lookback column ends before the cutoff and every forecast column starts
//!   on or after it. A real posting dated before the cutoff ("early") lands
//!   only in a lookback column or before them; the forecast lands only in
//!   forecast columns. So the lookback columns are cached whole and the
//!   forecast columns are seeded with the running state at the cutoff.
//! - A real transaction dated before the cutoff can carry a POSTING dated on
//!   or after it. Those postings ("late") are kept, beside their
//!   transaction's closing-entry verdict, and replayed with the forecast.
//! - Every sum is exact (`Dec::add` keeps `max(places)`) into ordered maps,
//!   with no pruning until a snapshot is taken, so regrouping the addends by
//!   seed and tail cannot move a value or a scale.
//!
//! Nothing here reads a clock or holds a lock. The values are owned, `Send`
//! and `Sync`, so a host (the server, the FFI crate) keeps them however it
//! likes and invalidates them when its journal changes.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::model::{
    AccountDeclaration, Commodity, CommodityAlias, Journal, PriceDirective, Transaction,
};
use crate::price_table::PriceTable;
use crate::reports::account_report::{
    AccountReport, AccountReportOpts, account_report, account_report_from,
};
use crate::reports::account_types::{AccountType, AccountTypes};
use crate::reports::aggregate::add_posting;
use crate::reports::balance_sheet::{
    BalanceSheetReport, BsOpts, RunningTotals, SheetState, Valuation, balance_sheet_columns_seeded,
};
use crate::reports::cash_flow::bucket_totals;
use crate::reports::cash_flow_statement::{
    CashFlowStatement, CfAccumulator, CfClassifier, CfOpts, CfTags,
};
use crate::reports::conversion::{Conversion, Converted, ReportPrices};
use crate::reports::income_statement::{
    Columns, DateRange, IncomeStatementReport, IsOpts, Totals, income_statement_columns_converted,
    income_statement_columns_from, window_direct,
};
use crate::reports::periods::{BucketSpan, Interval, add_days, range_buckets};
use crate::reports::prices::{PriceDb, PriceLayer, PriceStack, infer_cost_prices};
use crate::reports::{Money, ReportError};
use crate::reports::{
    StatementShape, balance_sheet_columns, cash_flow_statement, income_statement_columns,
};
use crate::reports::{account_decls, declared_types};

use super::forecast::{self, RealInputs};
use super::unusual::{RecentFlows, line_rates, unusual_amounts};
use super::{
    AccountBalances, CounterDefaults, Forecast, ForecastWindow, Openings, Projection, RealRead,
    Scenario, account_balances_at, forecast_cutoff, latest_real_date, merged_prices,
    merged_transactions, roll_forward,
};

// ===========================================================================
// Journal facts and the key
// ===========================================================================

/// What every projection over one journal reads that depends on the journal
/// alone. Build it once per journal (a server: once per snapshot).
#[derive(Debug, Clone)]
pub struct JournalFacts {
    latest_real: Option<String>,
    first_index: u32,
    /// `infer_market_prices` over every real transaction, undated-filtered:
    /// each [`RealSide`] keeps those before its cutoff.
    inferred: Arc<[PriceDirective]>,
    /// `infer_cost_prices` over every real transaction, the cost-implied
    /// layer of the converted income statement's [`ReportPrices`]: each run
    /// keeps those before its cutoff.
    cost_inferred: Arc<[PriceDirective]>,
    /// `cost_inferred` as a table, built once: a run whose forecast implies
    /// no price of its own cuts it at the cutoff instead of rebuilding it.
    cost_inferred_table: PriceTable,
    /// Every declared account and every account a real transaction posts to.
    known: BTreeSet<String>,
    /// [`Self::named_accounts`].
    named: BTreeSet<String>,
    /// The scenario's `account` directives these facts were read with, beside
    /// the journal's ([`Self::beside`]). Empty for the journal alone.
    declares: Arc<[AccountDeclaration]>,
    shape: StatementShape,
    cf_tags: CfTags,
    /// Which commodities the journal uses as money, for each run's
    /// [`ReportPrices`].
    money: Money,
}

impl JournalFacts {
    /// Read the facts off `journal`.
    ///
    /// # Errors
    /// [`ReportError`] on decimal overflow while inferring cost prices.
    pub fn new(journal: &Journal) -> Result<Self, ReportError> {
        let cost_inferred = infer_cost_prices(&journal.transactions)?;
        Ok(Self {
            latest_real: latest_real_date(&journal.transactions).map(str::to_string),
            first_index: forecast::next_index(&journal.transactions),
            inferred: crate::reports::infer_market_prices(&journal.transactions)?.into(),
            cost_inferred_table: PriceTable::from(cost_inferred.as_slice()),
            cost_inferred: cost_inferred.into(),
            known: journal
                .accounts
                .iter()
                .map(|decl| decl.name.0.clone())
                .chain(
                    journal.transactions.iter().flat_map(|txn| {
                        txn.postings.iter().map(|posting| posting.account.0.clone())
                    }),
                )
                .collect(),
            named: crate::auto::known_accounts(journal)
                .into_iter()
                .map(str::to_string)
                .collect(),
            declares: Arc::default(),
            shape: StatementShape::of(journal),
            cf_tags: CfTags::from_journal(journal),
            money: Money::of(journal),
        })
    }

    /// These facts of `journal` for a scenario whose file declares `accounts`
    /// itself: each one's type and tags apply to the journal's postings too, as
    /// they do for `hledger -f main -f scenario`, and win over the journal's
    /// own. Borrowed when there are none, so the common run pays nothing.
    #[must_use]
    pub fn beside(&self, journal: &Journal, accounts: &[AccountDeclaration]) -> Cow<'_, Self> {
        if accounts.is_empty() {
            return Cow::Borrowed(self);
        }
        let every: Vec<AccountDeclaration> =
            journal.accounts.iter().chain(accounts).cloned().collect();
        let mut facts = self.clone();
        facts
            .known
            .extend(accounts.iter().map(|account| account.name.0.clone()));
        facts.shape = StatementShape::from_declarations(&every);
        facts.cf_tags = CfTags {
            base: facts.cf_tags.base.take(),
            ..CfTags::from_declarations(&every)
        };
        // One with no tags types nothing, so it needs no real side of its own.
        facts.declares = accounts
            .iter()
            .filter(|account| !account.tags.is_empty())
            .cloned()
            .collect();
        Cow::Owned(facts)
    }

    /// Which commodities the journal uses as money.
    #[must_use]
    pub fn money(&self) -> &Money {
        &self.money
    }

    /// Every account the journal declares or uses outside its `=` rules: what
    /// a scenario rule's accounts are checked against. Never one only an `=`
    /// rule posted to, which would vouch for its own typo.
    #[must_use]
    pub fn named_accounts(&self) -> &BTreeSet<String> {
        &self.named
    }

    /// Every declared account and every account a real transaction posts to,
    /// for the Accounts reading's empty rows.
    #[must_use]
    pub fn known_accounts(&self) -> &BTreeSet<String> {
        &self.known
    }

    /// The journal's statement declarations ([`StatementShape::of`]).
    #[must_use]
    pub fn shape(&self) -> &StatementShape {
        &self.shape
    }

    /// The journal's cash flow tags ([`CfTags::from_journal`]).
    #[must_use]
    pub fn cf_tags(&self) -> &CfTags {
        &self.cf_tags
    }

    /// The key a run for `today` reads its real side under: the cutoff is
    /// computed exactly as [`ForecastWindow::resolve`] computes it, so a new
    /// day that stays inside the same period keeps the same key, and one that
    /// crosses into the next does not.
    ///
    /// # Errors
    /// [`ReportError::InvalidBucketKey`] from the bucket math.
    pub fn key(
        &self,
        today: &str,
        interval: Interval,
        lookback: usize,
        value_in: Option<Commodity>,
    ) -> Result<RealKey, ReportError> {
        Ok(RealKey {
            cutoff: forecast_cutoff(today, self.latest_real.as_deref(), interval)?,
            interval,
            lookback,
            value_in,
            declares: Arc::clone(&self.declares),
        })
    }
}

/// Everything a [`RealSide`] depends on besides the journal. `today` is not
/// here: it reaches the real side only through the cutoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealKey {
    /// The first projected day ([`forecast_cutoff`]).
    pub cutoff: String,
    /// The projection interval.
    pub interval: Interval,
    /// How many full actual periods precede the cutoff.
    pub lookback: usize,
    /// The requested valuation commodity, if any.
    pub value_in: Option<Commodity>,
    /// The scenario's own `account` directives, which type the real accounts
    /// too ([`JournalFacts::beside`]).
    pub declares: Arc<[AccountDeclaration]>,
}

// ===========================================================================
// The real side
// ===========================================================================

/// A real transaction dated before the cutoff, holding only its postings
/// dated on or after it — replayed beside the forecast.
#[derive(Debug, Clone)]
struct LateTxn {
    txn: Transaction,
    /// [`crate::reports::is_closing_entry`] of the WHOLE transaction.
    closing: bool,
}

/// Everything a projection run reads from the real journal, for one
/// [`RealKey`]. See the module docs.
#[derive(Debug, Clone)]
pub struct RealSide {
    pub(super) key: RealKey,
    pub(super) declared: BTreeMap<String, AccountType>,
    first_index: u32,

    // --- The expansion and the series (`project`). ---
    /// Every real price before the cutoff: inferred, then explicit.
    prices: PriceStack,
    db: PriceDb,
    pub(super) target: Option<Commodity>,
    balances: AccountBalances,
    /// Built with no `; cash:` header; each run applies its scenario's.
    pub(super) defaults: CounterDefaults,
    openings: Openings,
    /// The whole months before the cutoff, for the unusual-amount check, and
    /// the journal's display places, for every line's rate.
    recent: RecentFlows,

    // --- The statements (`merged_transactions`, `merged_prices`). ---
    /// The real EXPLICIT directives before the cutoff, and their table.
    explicit: PriceStack,
    pub(super) explicit_db: PriceDb,
    /// The commodities `explicit` prices: a forecast price for any other is
    /// left out of the statements.
    priced: BTreeSet<Commodity>,
    /// The lookback columns, oldest first; empty with no lookback.
    pub(super) lookback: Vec<BucketSpan>,
    late: Vec<LateTxn>,
    /// The balance sheet at each lookback end, and the running totals after
    /// every early posting.
    sheets: Vec<(String, SheetState)>,
    sheet_running: RunningTotals,
    /// Each lookback window's direct totals, as written and at cost.
    pub(super) written: Vec<Totals>,
    pub(super) at_cost: Vec<Totals>,
    /// The cash flow pass over every early posting, on the lookback columns.
    pub(super) cash_flow: CfAccumulator,
    /// Every account's balance before the first lookback day (Balance mode).
    pub(super) before_from: Totals,
}

impl RealSide {
    /// Read the real side for `key` off `journal`. `facts` must be
    /// [`JournalFacts::new`] of the same journal.
    ///
    /// # Errors
    /// [`ReportError`] on decimal overflow or bucket math.
    pub fn build(
        journal: &Journal,
        facts: &JournalFacts,
        key: &RealKey,
    ) -> Result<Self, ReportError> {
        let txns = &journal.transactions;
        let declared = facts.shape.declared.clone();
        let types = AccountTypes::from_declared(declared.clone());
        let cutoff = key.cutoff.as_str();
        let window =
            ForecastWindow::from_cutoff(key.cutoff.clone(), key.interval, key.lookback, 0)?;
        let as_of = window.actuals_as_of();

        // Exactly `real_prices`: inferred then explicit, before the cutoff.
        let prices = PriceStack::new(vec![
            PriceLayer::before(PriceTable::from(&*facts.inferred), cutoff),
            PriceLayer::before(journal.prices.clone(), cutoff),
        ]);
        let db = prices.db();
        let target = key
            .value_in
            .clone()
            .or_else(|| db.base_commodity().cloned());
        let balances = account_balances_at(txns, &as_of)?;
        let defaults = CounterDefaults::from_parts(
            txns,
            &types,
            cutoff,
            None,
            &balances,
            target.as_ref(),
            &db,
        )?;
        let openings = Openings::scan(
            txns,
            &db,
            &balances,
            &window,
            target.as_ref(),
            &types,
            &declared,
        )?;
        let recent = RecentFlows::scan(txns, cutoff, &types, &journal.commodity_styles)?;

        let explicit = PriceStack::new(vec![PriceLayer::before(journal.prices.clone(), cutoff)]);
        let explicit_db = explicit.db();
        let priced = explicit_db.priced();
        let lookback = if key.lookback == 0 {
            Vec::new()
        } else {
            range_buckets(&window.from, &as_of, Some(key.interval))?
        };
        let seeds = Seeds::scan(txns, cutoff, &window.from, &as_of, &lookback, facts)?;

        Ok(Self {
            key: key.clone(),
            declared,
            first_index: facts.first_index,
            prices,
            db,
            target,
            balances,
            defaults,
            openings,
            recent,
            explicit,
            explicit_db,
            priced,
            lookback,
            late: seeds.late,
            sheets: seeds.sheets,
            sheet_running: seeds.sheet_running,
            written: seeds.written,
            at_cost: seeds.at_cost,
            cash_flow: seeds.cash_flow,
            before_from: seeds.before_from,
        })
    }

    /// The key this real side was built for.
    #[must_use]
    pub fn key(&self) -> &RealKey {
        &self.key
    }

    /// `forecast`'s statement columns, after checking it was expanded against
    /// this real side: the same cutoff, interval and lookback columns.
    pub(super) fn columns(&self, forecast: &Forecast) -> Result<Vec<BucketSpan>, ReportError> {
        let window = &forecast.window;
        let spans = range_buckets(&window.from, &window.end, Some(window.interval))?;
        let matches = window.cutoff == self.key.cutoff
            && window.interval == self.key.interval
            && spans.len() >= self.lookback.len()
            && spans[..self.lookback.len()] == self.lookback[..];
        if !matches {
            return Err(ReportError::InvalidBucketKey(format!(
                "the forecast window from {} is not the real side's (cutoff {})",
                window.from, self.key.cutoff
            )));
        }
        Ok(spans)
    }

    /// The late real postings, then the forecast: everything after the seed.
    pub(super) fn tail<'f>(&self, forecast: &'f Forecast) -> Cow<'f, [Transaction]> {
        if self.late.is_empty() {
            Cow::Borrowed(&forecast.txns)
        } else {
            Cow::Owned(
                self.late
                    .iter()
                    .map(|late| late.txn.clone())
                    .chain(forecast.txns.iter().cloned())
                    .collect(),
            )
        }
    }

    /// `merged_prices`' table: the real explicit directives, plus the
    /// forecast's for commodities they price. Without any of the latter it is
    /// the real table as it stands, which is what building it again would give.
    pub(super) fn statement_prices(&self, forecast: &Forecast) -> Cow<'_, PriceDb> {
        let extra = self.grown(forecast);
        if extra.is_empty() {
            Cow::Borrowed(&self.explicit_db)
        } else {
            Cow::Owned(self.explicit.with_directives(&extra).db())
        }
    }

    /// The forecast's grown prices `merged_prices` keeps: those for a
    /// commodity a real explicit directive prices.
    fn grown(&self, forecast: &Forecast) -> Vec<PriceDirective> {
        forecast
            .prices
            .iter()
            .filter(|price| self.priced.contains(&price.commodity))
            .cloned()
            .collect()
    }

    /// [`ReportPrices`] over `real ++ forecast`, as the Reports tab builds
    /// them over a journal: the real cost-implied prices before the cutoff
    /// and the forecast's own, under `merged_prices`. With no forecast, the
    /// real prices before the cutoff alone. `facts` and `aliases` are the
    /// journal's this side was built from.
    ///
    /// # Errors
    /// [`ReportError`] on decimal overflow while inferring a price.
    pub(super) fn report_prices(
        &self,
        facts: &JournalFacts,
        aliases: &[CommodityAlias],
        forecast: Option<&Forecast>,
    ) -> Result<ReportPrices, ReportError> {
        let cutoff = self.key.cutoff.as_str();
        let generated = match forecast {
            Some(forecast) => infer_cost_prices(&forecast.txns)?,
            None => Vec::new(),
        };
        // The real prices before the cutoff, then the forecast's, in ONE layer
        // (a same-day forecast price wins, as the later declaration). With no
        // forecast price, that is the journal's table cut at the cutoff.
        let inferred = if generated.is_empty() {
            PriceLayer::before(facts.cost_inferred_table.clone(), cutoff)
        } else {
            PriceLayer::all(
                facts
                    .cost_inferred
                    .iter()
                    .filter(|price| price.date.as_str() < cutoff)
                    .cloned()
                    .chain(generated)
                    .collect(),
            )
        };
        let explicit = match forecast {
            Some(forecast) => Cow::Owned(self.explicit.with_directives(&self.grown(forecast))),
            None => Cow::Borrowed(&self.explicit),
        };
        Ok(
            ReportPrices::with_inferred_layer(inferred, &*explicit, aliases)
                .with_money(facts.money.clone()),
        )
    }

    /// The real transactions this side reads, `journal`'s dated before the
    /// cutoff, whole: [`merged_transactions`]' real half, not cloned.
    pub(super) fn real_transactions<'j>(
        &self,
        journal: &'j Journal,
    ) -> impl Iterator<Item = &'j Transaction> + Clone {
        let cutoff = self.key.cutoff.clone();
        journal
            .transactions
            .iter()
            .filter(move |txn| txn.date < cutoff)
    }
}

/// The statement seeds, gathered in one pass over the real transactions
/// `merged_transactions` keeps.
struct Seeds {
    late: Vec<LateTxn>,
    sheets: Vec<(String, SheetState)>,
    sheet_running: RunningTotals,
    written: Vec<Totals>,
    at_cost: Vec<Totals>,
    cash_flow: CfAccumulator,
    before_from: Totals,
}

impl Seeds {
    /// Every real transaction dated before `cutoff`, split by posting date
    /// into the seeds (early) and [`LateTxn`]s (late).
    ///
    /// Each seed sums exactly as its builder's own pass does: the balance
    /// sheet's `RunningTotals::add`, the income statement's and accounts'
    /// `account_totals`/`bucket_totals` (one `add_posting` per posting, pruned
    /// once at the end), the cash flow statement's `CfAccumulator::add`
    /// (whose `to` of the day before the cutoff leaves every late posting for
    /// the tail), and Balance mode's `account_totals(to: from − 1)`.
    fn scan(
        txns: &[Transaction],
        cutoff: &str,
        from: &str,
        as_of: &str,
        lookback: &[BucketSpan],
        facts: &JournalFacts,
    ) -> Result<Self, ReportError> {
        let classify = CfClassifier::new(&facts.cf_tags);
        let mut cash_flow =
            CfAccumulator::new(lookback.to_vec(), as_of, facts.cf_tags.base.clone());
        let ends: Vec<&str> = lookback.iter().map(|span| span.to.as_str()).collect();
        // One slot per lookback end, and one past the last for postings after
        // it (only when there is no lookback: every early posting is on or
        // before the day before the cutoff, the last lookback end).
        let mut slots: Vec<RunningTotals> = vec![RunningTotals::default(); ends.len() + 1];
        let mut written: Vec<Totals> = vec![Totals::new(); lookback.len()];
        let mut at_cost: Vec<Totals> = vec![Totals::new(); lookback.len()];
        let mut before_from = Totals::new();
        let before_day = add_days(from, -1);
        let mut late = Vec::new();

        for txn in txns.iter().filter(|txn| txn.date.as_str() < cutoff) {
            let closing = classify.is_closing(txn);
            let mut tail = Vec::new();
            for posting in &txn.postings {
                let date = posting.date.as_deref().unwrap_or(&txn.date);
                if date >= cutoff {
                    tail.push(posting.clone());
                    continue;
                }
                slots[ends.partition_point(|end| *end < date)].add(posting)?;
                let window = lookback.partition_point(|span| span.to.as_str() < date);
                if lookback
                    .get(window)
                    .is_some_and(|span| date >= span.from.as_str())
                {
                    add_posting(&mut written[window], posting, false)?;
                    add_posting(&mut at_cost[window], posting, true)?;
                }
                if date <= before_day.as_str() {
                    add_posting(&mut before_from, posting, false)?;
                }
            }
            cash_flow.add(txn, closing, &classify)?;
            if !tail.is_empty() {
                late.push(LateTxn {
                    txn: Transaction {
                        postings: tail,
                        ..txn.clone()
                    },
                    closing,
                });
            }
        }

        let mut sheet_running = RunningTotals::default();
        let mut sheets = Vec::with_capacity(lookback.len());
        for (end, slot) in ends.iter().zip(&slots) {
            sheet_running.absorb(slot)?;
            sheets.push(((*end).to_string(), sheet_running.state()));
        }
        if let Some(rest) = slots.last() {
            sheet_running.absorb(rest)?;
        }
        Ok(Self {
            late,
            sheets,
            sheet_running,
            written: written.into_iter().map(pruned).collect(),
            at_cost: at_cost.into_iter().map(pruned).collect(),
            cash_flow,
            before_from: pruned(before_from),
        })
    }
}

/// `account_totals`' final sweep: zero commodities dropped.
fn pruned(mut totals: Totals) -> Totals {
    for ma in totals.values_mut() {
        ma.drop_zeros();
    }
    totals
}

// ===========================================================================
// A run
// ===========================================================================

/// [`super::project`] against a cached real side: the same [`Projection`] it
/// returns for the same scenario, `count` and `depth`, with `today`,
/// `interval`, `lookback`, `value_in` and the declared types those `real` was
/// built for.
///
/// # Errors
/// [`ReportError`] on decimal overflow or bucket math.
pub fn project_cached(
    scenario: &Scenario,
    real: &RealSide,
    count: usize,
    depth: usize,
) -> Result<Projection, ReportError> {
    run_with(scenario, real, &real.defaults, count, depth, false)
}

/// The one expansion and roll-forward behind [`project_cached`] and
/// [`super::project_backtest`]: `scenario` against `real`, with `defaults` as
/// the counter defaults (a backtest takes the forward run's) and
/// [`RealInputs::backtest`] as given. A backtest checks no amounts
/// ([`Projection::unusual`]): its history would be the periods it projects.
/// It still has every line's rate ([`Projection::rates`]), which reads none.
pub(super) fn run_with(
    scenario: &Scenario,
    real: &RealSide,
    defaults: &CounterDefaults,
    count: usize,
    depth: usize,
    backtest: bool,
) -> Result<Projection, ReportError> {
    let types = AccountTypes::from_declared(real.declared.clone());
    let unusual = if backtest {
        Vec::new()
    } else {
        unusual_amounts(scenario, &real.recent, &types, &real.key.cutoff)?
    };
    let rates = line_rates(scenario, &real.recent, &real.key.cutoff)?;
    let window = ForecastWindow::from_cutoff(
        real.key.cutoff.clone(),
        real.key.interval,
        real.key.lookback,
        count,
    )?;
    let forecast = forecast::expand_from(
        scenario,
        &types,
        RealInputs {
            window,
            prices: &real.prices,
            db: &real.db,
            target: real.target.clone(),
            balances: &real.balances,
            defaults,
            first_index: real.first_index,
            backtest,
        },
    )?;
    Ok(Projection {
        unusual,
        rates,
        ..roll_forward(
            forecast,
            &RealRead {
                openings: &real.openings,
                balances: &real.balances,
                prices: &real.prices,
                db: &real.db,
            },
            &types,
            depth,
        )?
    })
}

/// How the projected statements are presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementOpts {
    /// The basis of the balance sheet and the income statement. The run
    /// endpoint uses [`Valuation::Market`] for the balance sheet.
    pub valuation: Valuation,
    /// The balance sheet's row depth (`None`: unclamped).
    pub bs_depth: Option<usize>,
    /// The income statement's row depth, as `hledger is --depth` (`None`:
    /// every account).
    pub is_depth: Option<usize>,
    /// The cash flow statement's line depth.
    pub cf_depth: usize,
    /// Also build the income statement under `valuation`. The run endpoint
    /// asks for none: it shows [`projected_income_statement`], the Reports
    /// P&L's converted path, instead.
    pub income_statement: bool,
}

/// The three statements over `lookback ++ buckets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedStatements {
    /// The statement columns ([`range_buckets`] of the window).
    pub spans: Vec<BucketSpan>,
    /// One balance sheet per column end.
    pub balance_sheet: Vec<BalanceSheetReport>,
    /// Built only when [`StatementOpts::income_statement`] asks for it.
    pub income_statement: Option<IncomeStatementReport<Columns>>,
    pub cash_flow: CashFlowStatement,
}

/// The Accounts reading's options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountsOpts {
    pub depth: usize,
    /// List every known account, zero or not ([`super::known_accounts`]).
    pub empty: bool,
}

/// The three statements over `real ++ forecast`, from a cached real side:
/// exactly [`reference_statements`] over the same journal and forecast.
/// `forecast` must have been expanded against `real` ([`project_cached`]).
///
/// # Errors
/// [`ReportError::InvalidBucketKey`] for a forecast of another window;
/// [`ReportError`] on decimal overflow.
pub fn projected_statements(
    real: &RealSide,
    facts: &JournalFacts,
    forecast: &Forecast,
    opts: &StatementOpts,
) -> Result<ProjectedStatements, ReportError> {
    let window = &forecast.window;
    let spans = real.columns(forecast)?;
    let tail = real.tail(forecast);
    let db = real.statement_prices(forecast);
    let shape = &facts.shape;

    let balance_sheet = seeded_sheets(
        real,
        facts,
        &tail,
        &db,
        &spans,
        forecast.target.clone(),
        opts,
    )?;
    let income_statement = opts
        .income_statement
        .then(|| {
            income_statement_columns_from(
                seeded_direct(real, &spans, &tail, opts.valuation)?,
                &db,
                &IsOpts {
                    from: &window.from,
                    to: &window.end,
                    value: opts.valuation,
                    value_in: forecast.target.clone(),
                    compare: false,
                    depth: opts.is_depth,
                    names: &shape.names,
                    budget: None,
                },
                window.interval,
                &shape.declared,
                &shape.is_sections,
                &shape.is_groups,
            )
        })
        .transpose()?;

    let cash_flow = cash_flow_pass(real, facts, spans.clone(), forecast)?.finish(
        &facts.cf_tags,
        &CfOpts {
            from: &window.from,
            to: &window.end,
            interval: Some(window.interval),
            depth: opts.cf_depth,
        },
    )?;

    Ok(ProjectedStatements {
        spans,
        balance_sheet,
        income_statement,
        cash_flow,
    })
}

/// The projection's income statement under `conversion`: the Reports tab's
/// converted P&L ([`income_statement_columns_converted`]) over the real
/// transactions dated before the cutoff and the forecast's, through
/// [`RealSide::report_prices`]. Exactly [`reference_income_statement`], so an
/// actual column reads as the Reports P&L over the same period under the same
/// choice: as recorded by default, each posting valued at its own date when
/// shown in a commodity.
///
/// A full pass over the real transactions, not a seed: a posting's value
/// depends on its date and the choice, which no cached total holds.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing on
/// the statement converts into; [`ReportError::InvalidBucketKey`] for a
/// forecast of another window; [`ReportError`] on decimal overflow.
pub fn projected_income_statement(
    journal: &Journal,
    real: &RealSide,
    facts: &JournalFacts,
    forecast: &Forecast,
    conversion: &Conversion,
    is_depth: Option<usize>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    real.columns(forecast)?;
    converted_projection(
        real.real_transactions(journal).chain(&forecast.txns),
        &real.report_prices(facts, &journal.commodity_aliases, Some(forecast))?,
        facts,
        forecast,
        conversion,
        is_depth,
    )
}

/// The definition [`projected_income_statement`] must equal: the Reports
/// tab's converted P&L over [`merged_transactions`], with [`ReportPrices`]
/// built over them and [`merged_prices`] as the Reports tab builds them over
/// a journal. For tests.
///
/// # Errors
/// As [`projected_income_statement`].
pub fn reference_income_statement(
    journal: &Journal,
    facts: &JournalFacts,
    forecast: &Forecast,
    conversion: &Conversion,
    is_depth: Option<usize>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    let txns = merged_transactions(&journal.transactions, forecast);
    let prices = ReportPrices::new(
        &txns,
        &merged_prices(&journal.prices, forecast),
        &journal.commodity_aliases,
    )?
    .with_money(facts.money.clone());
    converted_projection(&txns, &prices, facts, forecast, conversion, is_depth)
}

/// The converted P&L over `forecast`'s window.
fn converted_projection<'t>(
    txns: impl IntoIterator<Item = &'t Transaction>,
    prices: &ReportPrices,
    facts: &JournalFacts,
    forecast: &Forecast,
    conversion: &Conversion,
    is_depth: Option<usize>,
) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
    let window = &forecast.window;
    let shape = &facts.shape;
    income_statement_columns_converted(
        txns,
        prices,
        conversion,
        &IsOpts {
            from: &window.from,
            to: &window.end,
            value: Valuation::None,
            value_in: None,
            compare: false,
            depth: is_depth,
            names: &shape.names,
            budget: None,
        },
        window.interval,
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
}

/// The balance sheet at each of `spans`' ends: `real`'s seeds, then `tail`,
/// valued through `db` into `target`.
///
/// # Errors
/// As [`projected_statements`].
pub(super) fn seeded_sheets(
    real: &RealSide,
    facts: &JournalFacts,
    tail: &[Transaction],
    db: &PriceDb,
    spans: &[BucketSpan],
    target: Option<Commodity>,
    opts: &StatementOpts,
) -> Result<Vec<BalanceSheetReport>, ReportError> {
    let ends: Vec<String> = spans.iter().map(|span| span.to.clone()).collect();
    let shape = &facts.shape;
    balance_sheet_columns_seeded(
        &real.sheets,
        &real.sheet_running,
        tail,
        db,
        &BsOpts {
            // Ignored by the seeded builder: every column has its own end.
            as_of: ends.last().map_or(real.key.cutoff.as_str(), String::as_str),
            depth: opts.bs_depth,
            value: opts.valuation,
            value_in: target,
        },
        &ends,
        &shape.declared,
        &shape.bs_groups,
        &shape.bs_terms,
    )
}

/// Each of `spans`' direct income statement totals: a lookback column's from
/// `real`'s seed, any later one from `tail`. At cost exactly when `valuation`
/// is [`Valuation::Cost`].
///
/// # Errors
/// [`ReportError`] on decimal overflow.
pub(super) fn seeded_direct(
    real: &RealSide,
    spans: &[BucketSpan],
    tail: &[Transaction],
    valuation: Valuation,
) -> Result<Vec<Totals>, ReportError> {
    let cost = valuation == Valuation::Cost;
    let seeded = if cost { &real.at_cost } else { &real.written };
    spans
        .iter()
        .enumerate()
        .map(|(index, span)| match seeded.get(index) {
            Some(totals) => Ok(totals.clone()),
            None => window_direct(tail, &DateRange::from(span), cost),
        })
        .collect()
}

/// The cash flow pass over `spans`: `real`'s seed, then its late postings and
/// `forecast`'s transactions. Unfinished, so a backtest can set two passes
/// side by side before finishing them.
///
/// # Errors
/// [`ReportError`] on decimal overflow.
pub(super) fn cash_flow_pass(
    real: &RealSide,
    facts: &JournalFacts,
    spans: Vec<BucketSpan>,
    forecast: &Forecast,
) -> Result<CfAccumulator, ReportError> {
    let classify = CfClassifier::new(&facts.cf_tags);
    let mut cash_flow = real.cash_flow.clone();
    cash_flow.extend(spans, &forecast.window.end);
    for late in &real.late {
        cash_flow.add(&late.txn, late.closing, &classify)?;
    }
    for txn in &forecast.txns {
        cash_flow.add(txn, classify.is_closing(txn), &classify)?;
    }
    Ok(cash_flow)
}

/// The Accounts reading over `real ++ forecast`, from a cached real side:
/// exactly [`reference_accounts`].
///
/// # Errors
/// As [`projected_statements`].
pub fn projected_accounts(
    real: &RealSide,
    facts: &JournalFacts,
    forecast: &Forecast,
    opts: &AccountsOpts,
) -> Result<AccountReport, ReportError> {
    let window = &forecast.window;
    let spans = real.columns(forecast)?;
    let tail = real.tail(forecast);
    let ranges: Vec<(String, String)> = spans
        .iter()
        .map(|span| (span.from.clone(), span.to.clone()))
        .collect();
    let direct = bucket_totals(&tail, &ranges, &|_| true)?
        .into_iter()
        .enumerate()
        .map(|(index, tail)| real.written.get(index).cloned().unwrap_or(tail))
        .collect();
    let known = opts.empty.then(|| known_with(&facts.known, forecast));
    let types = AccountTypes::from_declared(facts.shape.declared.clone());
    account_report_from(
        direct,
        || Ok(real.before_from.clone()),
        &AccountReportOpts {
            from: &window.from,
            to: &window.end,
            interval: Some(window.interval),
            depth: opts.depth,
            known: known.as_deref(),
            types: &types,
        },
    )
}

/// [`super::known_accounts`] from the journal's half, already gathered.
pub(super) fn known_with(journal: &BTreeSet<String>, forecast: &Forecast) -> Vec<String> {
    let generated: BTreeSet<&str> = forecast
        .txns
        .iter()
        .flat_map(|txn| {
            txn.postings
                .iter()
                .map(|posting| posting.account.0.as_str())
        })
        .collect();
    journal
        .iter()
        .map(String::as_str)
        .chain(generated)
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .map(str::to_string)
        .collect()
}

// ===========================================================================
// The reference: the full scan over the merged lists
// ===========================================================================

/// The three statements as the run endpoint built them before the real-side cache: every
/// builder over [`merged_transactions`] and [`merged_prices`]. The definition
/// of what [`projected_statements`] must return, kept for tests and benches.
///
/// # Errors
/// [`ReportError`] on decimal overflow or bucket math.
pub fn reference_statements(
    journal: &Journal,
    facts: &JournalFacts,
    forecast: &Forecast,
    opts: &StatementOpts,
) -> Result<ProjectedStatements, ReportError> {
    let window = &forecast.window;
    let txns = merged_transactions(&journal.transactions, forecast);
    let prices = merged_prices(&journal.prices, forecast);
    let spans = range_buckets(&window.from, &window.end, Some(window.interval))?;
    let ends: Vec<String> = spans.iter().map(|span| span.to.clone()).collect();
    let shape = &facts.shape;
    let balance_sheet = balance_sheet_columns(
        &txns,
        &prices,
        &BsOpts {
            as_of: &window.end,
            depth: opts.bs_depth,
            value: opts.valuation,
            value_in: forecast.target.clone(),
        },
        &ends,
        &shape.declared,
        &shape.bs_groups,
        &shape.bs_terms,
    )?;
    let income_statement = opts
        .income_statement
        .then(|| {
            income_statement_columns(
                &txns,
                &prices,
                &IsOpts {
                    from: &window.from,
                    to: &window.end,
                    value: opts.valuation,
                    value_in: forecast.target.clone(),
                    compare: false,
                    depth: opts.is_depth,
                    budget: None,
                    names: &shape.names,
                },
                window.interval,
                &shape.declared,
                &shape.is_sections,
                &shape.is_groups,
            )
        })
        .transpose()?;
    let cash_flow = cash_flow_statement(
        &txns,
        &CfOpts {
            from: &window.from,
            to: &window.end,
            interval: Some(window.interval),
            depth: opts.cf_depth,
        },
        &CfTags::from_journal(journal),
    )?;
    Ok(ProjectedStatements {
        spans,
        balance_sheet,
        income_statement,
        cash_flow,
    })
}

/// The Accounts reading as the run endpoint built it before the real-side cache:
/// [`account_report`] over [`merged_transactions`], with
/// [`super::known_accounts`]. The definition of what [`projected_accounts`]
/// must return.
///
/// # Errors
/// [`ReportError`] on decimal overflow or bucket math.
pub fn reference_accounts(
    journal: &Journal,
    forecast: &Forecast,
    opts: &AccountsOpts,
) -> Result<AccountReport, ReportError> {
    let window = &forecast.window;
    let txns = merged_transactions(&journal.transactions, forecast);
    let known = opts.empty.then(|| super::known_accounts(journal, forecast));
    let types = AccountTypes::from_declared(declared_types(&account_decls(journal)));
    account_report(
        &txns,
        &AccountReportOpts {
            from: &window.from,
            to: &window.end,
            interval: Some(window.interval),
            depth: opts.depth,
            known: known.as_deref(),
            types: &types,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `Debug` of a value: prints every `Dec`'s mantissa AND scale, so two
    /// values that are equal by value but written at different scales differ.
    fn exact<T: std::fmt::Debug>(value: &T) -> String {
        format!("{value:?}")
    }

    fn journal(text: &str) -> Journal {
        crate::parse_journal(text, "test.journal").expect("journal parses")
    }

    const MAIN: &str = "\
account assets:checking  ; type: C
account assets:broker    ; type: A
account liabilities:card ; type: L
account equity:opening   ; type: E
account income:salary    ; type: R
account expenses:food    ; type: X
account expenses:rent    ; type: X

P 2026-01-01 AAPL $100
P 2026-08-01 AAPL $120

2026-01-01 opening
    assets:checking   $5,000.00
    equity:opening

2026-02-01 buy
    assets:broker     10 AAPL @ $100
    assets:checking

2026-07-15 salary
    income:salary     $-3,000.00
    assets:checking

2026-08-20 dinner, paid in september
    expenses:food     $40.125
    liabilities:card  ; date: 2026-10-02

2026-09-10 rent
    expenses:rent     $1,200
    assets:checking

2026-10-05 after the cutoff
    expenses:food     $7
    assets:checking
";

    #[test]
    fn real_prices_are_the_expansions_own() {
        let journal = journal(MAIN);
        let facts = JournalFacts::new(&journal).unwrap();
        let key = facts.key("2026-10-20", Interval::Monthly, 2, None).unwrap();
        let real = RealSide::build(&journal, &facts, &key).unwrap();
        assert_eq!(
            exact(&real.prices),
            exact(
                &forecast::real_prices(
                    &super::super::History {
                        txns: &journal.transactions,
                        prices: &journal.prices,
                    },
                    &key.cutoff
                )
                .unwrap()
            )
        );
    }

    #[test]
    fn a_posting_dated_after_the_cutoff_is_kept_for_the_tail() {
        let journal = journal(MAIN);
        let facts = JournalFacts::new(&journal).unwrap();
        let key = facts.key("2026-10-20", Interval::Monthly, 2, None).unwrap();
        assert_eq!(key.cutoff, "2026-10-01");
        let real = RealSide::build(&journal, &facts, &key).unwrap();
        assert_eq!(real.late.len(), 1);
        assert_eq!(real.late[0].txn.postings.len(), 1);
        assert_eq!(real.late[0].txn.postings[0].account.0, "liabilities:card");
    }

    #[test]
    fn the_key_moves_with_the_period_not_the_day() {
        let journal = journal(MAIN);
        let facts = JournalFacts::new(&journal).unwrap();
        let day = |today| facts.key(today, Interval::Monthly, 2, None).unwrap();
        // The latest real transaction is 2026-10-05, so October is incomplete
        // until November is reached; the cutoff stays October 1st.
        assert_eq!(day("2026-10-20"), day("2026-10-21"));
        assert_eq!(day("2026-10-20"), day("2026-11-03"));
        // A journal whose last transaction is the 5th answers by today.
        let earlier = facts.key("2026-09-30", Interval::Monthly, 2, None).unwrap();
        assert_eq!(earlier.cutoff, "2026-09-01");
        assert_ne!(earlier, day("2026-10-20"));
    }
}
