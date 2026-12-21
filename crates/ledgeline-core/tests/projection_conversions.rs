//! Commodity filters and conversions on a projection's income statement,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`
//! with the scenario `fixtures/conversions/scenario.journal`.
//!
//! The run is monthly with three actual periods and three projected ones. The
//! last real transaction is on 2026-06-15, so the cutoff is 2026-06-01: March,
//! April and May are actuals, June, July and August are the scenario's.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, with the command `docs/projections/cash.md` documents:
//!
//! ```text
//! hledger -f fixtures/conversions/multi-currency.journal \
//!     -f fixtures/conversions/scenario.journal is -M \
//!     --forecast=2026-06-01..2026-09-01 -b 2026-03-01 -e 2026-09-01 \
//!     'expr:NOT (date:2026-06-01.. AND NOT tag:generated)'
//! ```
//!
//! plus `--value=then,₹ --infer-market-prices` for Show in ₹. One known
//! difference: the books have `P` directives dated 2026-06-30, after the
//! cutoff. hledger values July and August through them; a projection knows
//! only the prices before its cutoff (and the forecast's own), so it keeps
//! valuing at the last price it knew. In real books the cutoff is today and
//! no price is dated after it.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the commands against the hledger binary (`LEDGELINE_HLEDGER`, else
//! `hledger` on `PATH`) and checks the figures quoted from them are still what
//! it prints.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::model::{Commodity, CostKind};
use ledgeline_core::projections::serialize::scenario_from_text;
use ledgeline_core::projections::{
    JournalFacts, Projection, RealSide, Scenario, StatementOpts, compared_income_statement,
    project_backtest, project_cached, projected_income_statement, projected_statements,
    reference_compared_income_statement, reference_income_statement,
};
use ledgeline_core::reports::income_statement::{Columns, IncomeStatementReport};
use ledgeline_core::reports::outline::OutlineKind;
use ledgeline_core::reports::{
    CommodityFilter, Conversion, Converted, Interval, IsOpts, MixedAmount, ReportError,
    ReportPrices, ShowIn, StatementShape, Valuation, income_statement_columns_converted,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const BOOKS: &str = "conversions/multi-currency.journal";
const SCENARIO: &str = "conversions/scenario.journal";
/// The lunch rule with a cost, `€40.00 @ $1.15`.
const SCENARIO_AT_COST: &str = "conversions/scenario-at-cost.journal";
/// Any day after the last real transaction: the cutoff is the start of the
/// period holding the day after it, 2026-06-01.
const TODAY: &str = "2026-07-10";
const LOOKBACK: usize = 3;
const COUNT: usize = 3;

fn read(rel: &str) -> String {
    std::fs::read_to_string(common::fixtures_dir().join(rel)).expect("readable fixture")
}

fn books() -> Journal {
    parse_journal(&read(BOOKS), BOOKS).expect("fixture parses")
}

fn c(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("decimal")
}

/// A mixed amount from `(commodity, "1234.56")` pairs.
fn ma(entries: &[(&str, &str)]) -> MixedAmount {
    entries
        .iter()
        .fold(MixedAmount::new(), |mut acc, (commodity, quantity)| {
            acc.accumulate(&c(commodity), dec(quantity))
                .expect("no overflow");
            acc
        })
}

/// `amount` to cents, as hledger prints it.
fn cents(amount: &MixedAmount) -> MixedAmount {
    amount
        .iter()
        .fold(MixedAmount::new(), |mut acc, (commodity, quantity)| {
            acc.accumulate(commodity, quantity.rounded(2).expect("rounds"))
                .expect("no overflow");
            acc
        })
}

fn in_(symbol: &str) -> Conversion {
    Conversion {
        show_in: ShowIn::In(c(symbol)),
        ..Conversion::default()
    }
}

fn only(symbols: &[&str]) -> Conversion {
    Conversion {
        filter: CommodityFilter::Only(symbols.iter().map(|s| c(s)).collect()),
        ..Conversion::default()
    }
}

fn exact<T: std::fmt::Debug>(value: &T) -> String {
    format!("{value:#?}")
}

/// Every choice the Commodities control can make, and two combinations.
fn conversions() -> Vec<Conversion> {
    vec![
        Conversion::default(),
        Conversion {
            show_in: ShowIn::Market,
            ..Conversion::default()
        },
        in_("₹"),
        in_("$"),
        in_("€"),
        Conversion {
            at_cost: true,
            ..Conversion::default()
        },
        Conversion {
            at_cost: true,
            ..in_("€")
        },
        only(&["₹"]),
        Conversion {
            filter: CommodityFilter::Except(BTreeSet::from([c("TOK")])),
            ..in_("$")
        },
    ]
}

/// The run's real side and its forecast, over `journal` with the fixture
/// scenario.
struct Run {
    journal: Journal,
    facts: JournalFacts,
    real: RealSide,
    scenario: Scenario,
    projection: Projection,
}

impl Run {
    fn new(journal: Journal) -> Self {
        Self::with_scenario(journal, SCENARIO)
    }

    /// The run with the scenario fixture at `scenario` in place of the usual one.
    fn with_scenario(journal: Journal, scenario: &str) -> Self {
        let facts = JournalFacts::new(&journal).expect("facts");
        let key = facts
            .key(TODAY, Interval::Monthly, LOOKBACK, None)
            .expect("key");
        assert_eq!(key.cutoff, "2026-06-01");
        let real = RealSide::build(&journal, &facts, &key).expect("real side");
        let scenario = scenario_from_text(
            &read(scenario),
            "scenario.journal",
            "case",
            &facts.shape().declared,
        )
        .unwrap_or_else(|e| panic!("scenario must read: {e}"));
        let projection = project_cached(&scenario, &real, COUNT, 2).expect("projection");
        Self {
            journal,
            facts,
            real,
            scenario,
            projection,
        }
    }

    fn pnl(
        &self,
        conversion: &Conversion,
    ) -> Result<Converted<IncomeStatementReport<Columns>>, ReportError> {
        projected_income_statement(
            &self.journal,
            &self.real,
            &self.facts,
            &self.projection.forecast,
            conversion,
            None,
        )
    }
}

/// Each account row's figure per column, keyed by account: the outline's
/// leaf rows, which partition the statement's accounts.
fn rows(report: &IncomeStatementReport<Columns>) -> BTreeMap<String, Vec<MixedAmount>> {
    report
        .sections
        .iter()
        .flat_map(|section| &section.groups)
        .flat_map(|group| &group.rows)
        .filter(|row| matches!(row.kind, OutlineKind::Account | OutlineKind::Other))
        .map(|row| {
            (
                row.account.clone(),
                row.amounts.values.iter().map(cents).collect(),
            )
        })
        .collect()
}

/// `rows` narrowed to its first `n` columns.
fn first_columns(
    rows: BTreeMap<String, Vec<MixedAmount>>,
    n: usize,
) -> BTreeMap<String, Vec<MixedAmount>> {
    rows.into_iter()
        .map(|(account, values)| (account, values.into_iter().take(n).collect()))
        .filter(|(_, values): &(String, Vec<MixedAmount>)| values.iter().any(|v| !v.is_zero()))
        .collect()
}

fn zero() -> MixedAmount {
    MixedAmount::new()
}

/// As recorded, the default: every amount in its own commodity, exactly the
/// documented `hledger is -M --forecast` (no valuation flag).
#[test]
fn as_recorded_the_projection_reads_as_hledger_forecast() {
    let run = Run::new(books());
    let report = run.pnl(&Conversion::default()).expect("as recorded").report;
    let salary = ma(&[("₹", "150000.00")]);
    let travel = ma(&[("€", "40.00")]);
    let ai = ma(&[("$", "0.30")]);
    assert_eq!(
        rows(&report),
        BTreeMap::from([
            // income:salary || ₹150,000.00  0  0  ₹150,000.00 ×3
            (
                "income:salary".to_string(),
                vec![
                    salary.clone(),
                    zero(),
                    zero(),
                    salary.clone(),
                    salary.clone(),
                    salary
                ]
            ),
            // income:rewards || 0  500 POINTS  0 …
            (
                "income:rewards".to_string(),
                vec![
                    zero(),
                    ma(&[("POINTS", "500")]),
                    zero(),
                    zero(),
                    zero(),
                    zero()
                ]
            ),
            // expenses:food || ₹6,500.00  0 …
            (
                "expenses:food".to_string(),
                vec![
                    ma(&[("₹", "6500.00")]),
                    zero(),
                    zero(),
                    zero(),
                    zero(),
                    zero()
                ]
            ),
            // expenses:travel || €80.00  0  0  €40.00 ×3
            (
                "expenses:travel".to_string(),
                vec![
                    ma(&[("€", "80.00")]),
                    zero(),
                    zero(),
                    travel.clone(),
                    travel.clone(),
                    travel
                ]
            ),
            // expenses:ai || 120,000 TOK  200,000 TOK  0  $0.30 ×3
            (
                "expenses:ai".to_string(),
                vec![
                    ma(&[("TOK", "120000")]),
                    ma(&[("TOK", "200000")]),
                    zero(),
                    ai.clone(),
                    ai.clone(),
                    ai
                ]
            ),
        ])
    );
    // Net: || -120,000 TOK, €-80.00, ₹143,500.00 …  $-0.30, €-40.00, ₹150,000.00
    assert_eq!(
        cents(&report.net_income.values[0]),
        ma(&[("TOK", "-120000"), ("€", "-80.00"), ("₹", "143500.00")])
    );
    assert_eq!(
        cents(&report.net_income.values[5]),
        ma(&[("$", "-0.30"), ("€", "-40.00"), ("₹", "150000.00")])
    );
    // Several commodities, so no one base; nothing converted, nothing to say.
    assert_eq!(report.base, None);
    assert!(report.meta.unpriced.is_empty() && report.meta.from_costs.is_empty());
}

/// Show in ₹: each posting valued at its own date, actuals and forecast alike
/// (`--value=then,₹ --infer-market-prices`).
#[test]
fn shown_in_rupees_each_posting_is_valued_at_its_date() {
    let run = Run::new(books());
    let Converted {
        report,
        commodities,
    } = run.pnl(&in_("₹")).expect("in ₹");
    let rows = rows(&report);
    // expenses:travel || ₹7,304.00  0  0  ₹3,696.00  ₹3,740.00  ₹3,740.00
    // The forecast's €40 is valued on its own date: €1.10 (the 2026-03-05
    // dinner's cost) × ₹84.00 (2026-04-01) on June 1. hledger's July and
    // August read the 2026-06-30 prices, after the cutoff (module doc).
    assert_eq!(
        rows["expenses:travel"],
        vec![
            ma(&[("₹", "7304.00")]),
            zero(),
            zero(),
            ma(&[("₹", "3696.00")]),
            ma(&[("₹", "3696.00")]),
            ma(&[("₹", "3696.00")]),
        ]
    );
    // expenses:ai || ₹29.88  ₹42.00  0  ₹25.20  ₹25.50  ₹25.50
    assert_eq!(
        rows["expenses:ai"],
        vec![
            ma(&[("₹", "29.88")]),
            ma(&[("₹", "42.00")]),
            zero(),
            ma(&[("₹", "25.20")]),
            ma(&[("₹", "25.20")]),
            ma(&[("₹", "25.20")]),
        ]
    );
    // income:rewards || 0  500 POINTS: no price reaches the points, so they
    // stay as themselves and are named.
    assert_eq!(rows["income:rewards"][1], ma(&[("POINTS", "500")]));
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    // Net: || ₹136,166.12  500 POINTS, ₹-42.00  0  ₹146,278.80
    assert_eq!(
        cents(&report.net_income.values[0]),
        ma(&[("₹", "136166.12")])
    );
    assert_eq!(
        cents(&report.net_income.values[1]),
        ma(&[("POINTS", "500"), ("₹", "-42.00")])
    );
    assert_eq!(
        cents(&report.net_income.values[3]),
        ma(&[("₹", "146278.80")])
    );
    assert_eq!(report.base, Some(c("₹")));
    // The token and euro rates came from costs, and say so.
    let priced: BTreeSet<&str> = report
        .meta
        .from_costs
        .iter()
        .map(|cost| cost.commodity.0.as_str())
        .collect();
    assert_eq!(priced, BTreeSet::from(["TOK", "€"]));
    // The control's offer covers actuals and forecast alike.
    let present: BTreeSet<&str> = commodities.present.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(present, BTreeSet::from(["$", "POINTS", "TOK", "€", "₹"]));
}

/// The actual columns are the Reports tab's P&L over the same periods, under
/// every choice: the projection's P&L and the Reports P&L cannot disagree.
#[test]
fn the_actual_columns_are_the_reports_pnl() {
    let run = Run::new(books());
    let prices = ReportPrices::new(
        &run.journal.transactions,
        &run.journal.prices,
        &run.journal.commodity_aliases,
    )
    .expect("prices");
    let shape = StatementShape::of(&run.journal);
    for conversion in conversions() {
        let projected = run.pnl(&conversion).expect("projection").report;
        let reports = income_statement_columns_converted(
            &run.journal.transactions,
            &prices,
            &conversion,
            &IsOpts {
                from: "2026-03-01",
                to: "2026-05-31",
                value: Valuation::None,
                value_in: None,
                compare: false,
                depth: None,
                names: &shape.names,
                budget: None,
            },
            Interval::Monthly,
            &shape.declared,
            &shape.is_sections,
            &shape.is_groups,
        )
        .expect("reports P&L")
        .report;
        assert_eq!(
            first_columns(rows(&projected), LOOKBACK),
            first_columns(rows(&reports), LOOKBACK),
            "{conversion:?}"
        );
        assert_eq!(
            projected.net_income.values[..LOOKBACK],
            reports.net_income.values[..],
            "{conversion:?}"
        );
    }
}

/// The cached run equals the full scan over the merged transactions, down to
/// each decimal's scale, under every choice.
#[test]
fn the_cached_path_equals_the_full_scan() {
    cached_equals_full_scan(&Run::new(books()));
}

fn cached_equals_full_scan(run: &Run) {
    for conversion in conversions() {
        let got = run.pnl(&conversion).expect("cached");
        let want = reference_income_statement(
            &run.journal,
            &run.facts,
            &run.projection.forecast,
            &conversion,
            None,
        )
        .expect("reference");
        assert_eq!(exact(&got.report), exact(&want.report), "{conversion:?}");
        assert_eq!(exact(&got.commodities), exact(&want.commodities));
    }
}

/// A rule with a cost, `expenses:travel  €40.00 @ $1.15`: every posting it
/// generates keeps the `@`, and the card is paid at it, as
///
/// ```text
/// hledger -f fixtures/conversions/multi-currency.journal \
///     -f fixtures/conversions/scenario-at-cost.journal \
///     print --forecast=2026-06-01..2026-09-01 tag:generated
/// ```
///
/// prints (`liabilities:card` balances at `$-46.00`). The module's `is`
/// command over that scenario, with `--value=then,$ --infer-market-prices`,
/// reads the lunch as $46.00 a month: the forecast's own `@` is the price it
/// is valued at.
#[test]
fn a_rules_cost_rides_on_the_postings_it_generates() {
    let run = Run::with_scenario(books(), SCENARIO_AT_COST);
    let txns = &run.projection.forecast.txns;
    assert_eq!(txns.len(), 3, "one lunch a month");
    for txn in txns {
        let [lunch, card] = txn.postings.as_slice() else {
            panic!("two postings: {txn:?}");
        };
        let cost = lunch.amounts[0].cost.as_deref().expect("the rule's cost");
        assert_eq!(
            (cost.kind, &cost.amount.commodity, cost.amount.quantity),
            (CostKind::Unit, &c("$"), dec("1.15"))
        );
        assert_eq!(card.account.0, "liabilities:card");
        assert_eq!(
            exact(
                &card
                    .amounts
                    .iter()
                    .map(|a| (&a.commodity, a.quantity))
                    .collect::<Vec<_>>()
            ),
            exact(&vec![(&c("$"), dec("-46.00"))])
        );
    }

    let travel = |conversion: &Conversion| {
        rows(&run.pnl(conversion).expect("statement").report)
            .remove("expenses:travel")
            .expect("a travel row")
    };
    // expenses:travel || €80.00  0  0  €40.00  €40.00  €40.00
    let euros = ma(&[("€", "40.00")]);
    assert_eq!(
        travel(&Conversion::default()),
        vec![
            ma(&[("€", "80.00")]),
            zero(),
            zero(),
            euros.clone(),
            euros.clone(),
            euros
        ]
    );
    // expenses:travel || $88.00  0  0  $46.00  $46.00  $46.00
    let dollars = ma(&[("$", "46.00")]);
    assert_eq!(
        travel(&in_("$")),
        vec![
            ma(&[("$", "88.00")]),
            zero(),
            zero(),
            dollars.clone(),
            dollars.clone(),
            dollars
        ]
    );
    cached_equals_full_scan(&run);

    // The card, as recorded, is paid in dollars. June to August, shown
    // positive as the balance sheet signs a liability:
    //
    //   hledger -f fixtures/conversions/multi-currency.journal \
    //       -f fixtures/conversions/scenario-at-cost.journal \
    //       bal liabilities:card -M -H --forecast=2026-06-01..2026-09-01 \
    //       -b 2026-03-01 -e 2026-09-01 \
    //       'expr:NOT (date:2026-06-01.. AND NOT tag:generated)'
    //   liabilities:card || ... $-134.86  $-180.86  $-226.86
    let statements = projected_statements(
        &run.real,
        &run.facts,
        &run.projection.forecast,
        &StatementOpts {
            valuation: Valuation::None,
            bs_depth: None,
            is_depth: None,
            cf_depth: 2,
            income_statement: false,
        },
    )
    .expect("statements");
    let card: Vec<MixedAmount> = statements
        .balance_sheet
        .iter()
        .skip(LOOKBACK)
        .map(|sheet| {
            sheet
                .sections
                .iter()
                .flat_map(|section| &section.groups)
                .find_map(|group| group.members.get("liabilities:card"))
                .map(cents)
                .expect("the card on the sheet")
        })
        .collect();
    assert_eq!(
        card,
        vec![
            ma(&[("$", "134.86")]),
            ma(&[("$", "180.86")]),
            ma(&[("$", "226.86")]),
        ]
    );
}

/// Compare vs actuals: the joined statement equals its full scan, its actual
/// block is the forward run's actual columns, and its as-projected block is
/// the backtest's own projection.
#[test]
fn the_comparison_joins_the_forward_actuals_and_the_backtest() {
    let run = Run::new(books());
    let backtest_key = run
        .real
        .key()
        .backtest()
        .expect("key math")
        .expect("a backtest");
    assert_eq!(backtest_key.cutoff, "2026-03-01");
    let backtest = RealSide::build(&run.journal, &run.facts, &backtest_key).expect("backtest");
    let as_projected =
        project_backtest(&run.scenario, &run.real, &backtest, 2).expect("as projected");
    for conversion in conversions() {
        let compared = compared_income_statement(
            &run.journal,
            &run.real,
            &backtest,
            &run.facts,
            &as_projected.forecast,
            &conversion,
            None,
        )
        .expect("compared")
        .report;
        let reference = reference_compared_income_statement(
            &run.journal,
            &run.facts,
            run.real.key(),
            &as_projected.forecast,
            &conversion,
            None,
        )
        .expect("reference compared")
        .report;
        assert_eq!(exact(&compared), exact(&reference), "{conversion:?}");
        assert_eq!(compared.buckets.len(), 2 * LOOKBACK);

        let forward = run.pnl(&conversion).expect("forward").report;
        assert_eq!(
            compared.net_income.values[..LOOKBACK],
            forward.net_income.values[..LOOKBACK],
            "{conversion:?}"
        );
        let alone = projected_income_statement(
            &run.journal,
            &backtest,
            &run.facts,
            &as_projected.forecast,
            &conversion,
            None,
        )
        .expect("the backtest alone")
        .report;
        assert_eq!(
            compared.net_income.values[LOOKBACK..],
            alone.net_income.values[..],
            "{conversion:?}"
        );
    }
}

/// The as-projected block of a comparison never refuses: what the prices
/// known on its first day cannot convert stays as itself and is named.
#[test]
fn the_as_projected_block_names_what_it_could_not_convert() {
    let run = Run::new(books());
    let backtest_key = run.real.key().backtest().unwrap().unwrap();
    let backtest = RealSide::build(&run.journal, &run.facts, &backtest_key).unwrap();
    let as_projected = project_backtest(&run.scenario, &run.real, &backtest, 2).unwrap();
    // Shown in $: the scenario's salary is in rupees, which convert through
    // the `P $ ₹` directives known on 2026-03-01; the rewards' points never do.
    let compared = compared_income_statement(
        &run.journal,
        &run.real,
        &backtest,
        &run.facts,
        &as_projected.forecast,
        &in_("$"),
        None,
    )
    .expect("compared in $")
    .report;
    assert_eq!(compared.base, Some(c("$")));
    assert_eq!(compared.meta.unpriced, vec![c("POINTS")]);
}

/// A target nothing on the statement converts into is refused, as on the
/// Reports tab.
#[test]
fn a_target_nothing_reaches_is_refused() {
    let run = Run::new(books());
    assert!(matches!(
        run.pnl(&in_("USDD")),
        Err(ReportError::Unconvertible(_))
    ));
}

/// Only ₹ (`cur:₹`): the other commodities' amounts never reach the
/// statement, actuals or forecast.
#[test]
fn only_one_commodity_keeps_the_others_out() {
    let run = Run::new(books());
    let report = run.pnl(&only(&["₹"])).expect("only ₹").report;
    let accounts: BTreeSet<String> = rows(&report).into_keys().collect();
    assert_eq!(
        accounts,
        BTreeSet::from(["expenses:food".to_string(), "income:salary".to_string()])
    );
    assert_eq!(report.base, Some(c("₹")));
}

/// A book in one commodity reads exactly as the valued statement did before:
/// the same rows and net income, in the same base.
#[test]
fn a_one_commodity_book_reads_as_before() {
    const MAIN: &str = "\
commodity $1,000.00

account assets:checking    ; type: C
account equity:opening     ; type: E
account revenues:salary    ; type: R
account expenses:food      ; type: X

2026-01-01 opening
    assets:checking    $10,000.00
    equity:opening

2026-03-05 food
    expenses:food          $50.00
    assets:checking

2026-04-25 salary
    revenues:salary    $-4,000.00
    assets:checking
";
    const PLAN: &str = "\
~ monthly  salary
    revenues:salary    $-4,000.00
    assets:checking

~ monthly  food
    expenses:food         $100.00
    assets:checking
";
    let journal = parse_journal(MAIN, "main.journal").expect("parses");
    let facts = JournalFacts::new(&journal).expect("facts");
    let key = facts
        .key("2026-05-10", Interval::Monthly, 3, None)
        .expect("key");
    let real = RealSide::build(&journal, &facts, &key).expect("real side");
    let scenario =
        scenario_from_text(PLAN, "s.journal", "case", &facts.shape().declared).expect("scenario");
    let projection = project_cached(&scenario, &real, 3, 2).expect("projection");
    let valued = projected_statements(
        &real,
        &facts,
        &projection.forecast,
        &StatementOpts {
            valuation: Valuation::Market,
            bs_depth: None,
            is_depth: None,
            cf_depth: 2,
            income_statement: true,
        },
    )
    .expect("valued statements")
    .income_statement
    .expect("asked for");
    let Converted {
        report,
        commodities,
    } = projected_income_statement(
        &journal,
        &real,
        &facts,
        &projection.forecast,
        &Conversion::default(),
        None,
    )
    .expect("as recorded");
    assert_eq!(rows(&report), rows(&valued));
    assert_eq!(report.net_income, valued.net_income);
    assert_eq!(report.base, Some(c("$")));
    // The valued statement named no base (the book has no prices); the one
    // commodity everything is recorded in is now the base, as on Reports.
    assert_eq!(commodities.present, vec![c("$")]);
}

/// The figures quoted from hledger above, and the commands that print them:
/// the scenario, the flags added to the module's `is` command, and the lines.
const HLEDGER_FIGURES: &[(&str, &[&str], &[&str])] = &[
    (
        SCENARIO,
        &[],
        &[
            "income:salary || ₹150,000.00 0 0 ₹150,000.00 ₹150,000.00 ₹150,000.00",
            "income:rewards || 0 500 POINTS 0 0 0 0",
            "expenses:food || ₹6,500.00 0 0 0 0 0",
            "expenses:travel || €80.00 0 0 €40.00 €40.00 €40.00",
            "expenses:ai || 120,000 TOK 200,000 TOK 0 $0.30 $0.30 $0.30",
            "Net: || -120,000 TOK, €-80.00, ₹143,500.00 500 POINTS, -200,000 TOK 0 \
             $-0.30, €-40.00, ₹150,000.00",
        ],
    ),
    (
        SCENARIO,
        &["--value=then,₹", "--infer-market-prices"],
        &[
            "expenses:travel || ₹7,304.00 0 0 ₹3,696.00 ₹3,740.00 ₹3,740.00",
            "expenses:ai || ₹29.88 ₹42.00 0 ₹25.20 ₹25.50 ₹25.50",
            "Net: || ₹136,166.12 500 POINTS, ₹-42.00 0 ₹146,278.80",
        ],
    ),
    (
        SCENARIO_AT_COST,
        &[],
        &["expenses:travel || €80.00 0 0 €40.00 €40.00 €40.00"],
    ),
    (
        SCENARIO_AT_COST,
        &["--value=then,$", "--infer-market-prices"],
        &["expenses:travel || $88.00 0 0 $46.00 $46.00 $46.00"],
    ),
];

/// Every figure quoted from [`HLEDGER_FIGURES`] is still what hledger prints.
#[test]
fn the_quoted_figures_are_still_what_hledger_prints() {
    const CHECK: &str = "LEDGELINE_HLEDGER_CONVERSION_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (scenario, extra, figures) in HLEDGER_FIGURES {
        let mut command = std::process::Command::new(&hledger);
        command
            .arg("-f")
            .arg(common::fixtures_dir().join(BOOKS))
            .arg("-f")
            .arg(common::fixtures_dir().join(scenario))
            .args([
                "is",
                "-M",
                "--forecast=2026-06-01..2026-09-01",
                "-b",
                "2026-03-01",
                "-e",
                "2026-09-01",
                "expr:NOT (date:2026-06-01.. AND NOT tag:generated)",
            ])
            .args(*extra);
        if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
            command.env("LC_ALL", "C.UTF-8");
        }
        let output = command.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {}: {}",
            extra.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = String::from_utf8(output.stdout).expect("UTF-8 output");
        let lines: Vec<String> = printed.lines().map(squeeze).collect();
        for figure in *figures {
            let figure = squeeze(figure);
            assert!(
                lines.iter().any(|line| line.contains(&figure)),
                "hledger {} no longer prints {figure:?}:\n{printed}",
                extra.join(" ")
            );
        }
    }
}
