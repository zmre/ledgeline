//! Commodity filters and conversions on the budget report and its gap list,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`
//! with the goals in `fixtures/conversions/budget-goals.journal` beside it.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, and the command that produced it is quoted beside it (always with
//! `-f fixtures/conversions/multi-currency.journal -f
//! fixtures/conversions/budget-goals.journal -b 2026-03-01 -e 2026-05-01`, two
//! monthly columns, March and April). hledger's `-e` is exclusive, so its
//! `-e 2026-05-01` is our inclusive `2026-04-30`.
//!
//! Both sides are valued as hledger's `bal --budget --value=then,X` values
//! them: an actual at its posting's date, and a goal on the day its rule
//! fires, the first of each month for these `~ monthly` goals. March's travel
//! goal of €50.00 is ₹4,523.50 at the 03-01 rate, where `--value=end,X` would
//! read it at 03-31, ₹4,565.00.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the commands against the hledger binary (`LEDGELINE_HLEDGER`, else
//! `hledger` on `PATH`) and checks the figures quoted from them are still what
//! it prints.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    AccountType, BudgetGaps, BudgetOpts, BudgetReport, CommodityFilter, Conversion, Converted,
    Interval, IsOpts, MixedAmount, ReportError, ReportPrices, ShowIn, Valuation, account_decls,
    budget_gaps_converted, budget_report_converted, declared_types, income_statement_converted,
    range_goals,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const BOOKS: &str = "conversions/multi-currency.journal";
const GOALS: &str = "conversions/budget-goals.journal";

/// The books and their goals read as one journal, as `-f BOOKS -f GOALS`
/// reads them.
fn journal() -> Journal {
    let text: String = [BOOKS, GOALS]
        .iter()
        .map(|rel| std::fs::read_to_string(common::fixtures_dir().join(rel)).expect("readable"))
        .collect::<Vec<_>>()
        .join("\n");
    parse_journal(&text, BOOKS).expect("fixture parses")
}

fn prices(journal: &Journal) -> ReportPrices {
    ReportPrices::new(
        &journal.transactions,
        &journal.prices,
        &journal.commodity_aliases,
    )
    .expect("prices")
}

fn declared(journal: &Journal) -> BTreeMap<String, AccountType> {
    declared_types(&account_decls(journal))
}

fn c(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

/// A mixed amount from `(commodity, "1234.56")` pairs.
fn ma(entries: &[(&str, &str)]) -> MixedAmount {
    entries
        .iter()
        .fold(MixedAmount::new(), |mut acc, (commodity, quantity)| {
            acc.accumulate(&c(commodity), Dec::parse(quantity, '.').expect("decimal"))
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

/// March and April, monthly.
fn opts() -> BudgetOpts<'static> {
    BudgetOpts {
        end: "2026-04-30",
        interval: Interval::Monthly,
        count: 2,
        depth: 99,
        budget_desc: None,
    }
}

fn try_budget(conversion: &Conversion) -> Result<Converted<BudgetReport>, ReportError> {
    let journal = journal();
    budget_report_converted(
        &journal.transactions,
        &journal.periodic_transactions,
        &prices(&journal),
        conversion,
        &opts(),
    )
}

fn budget(conversion: &Conversion) -> Converted<BudgetReport> {
    try_budget(conversion).expect("budget")
}

/// One row's `(actual, goal)` per month, March first.
fn row(report: &BudgetReport, account: &str) -> Vec<(MixedAmount, MixedAmount)> {
    report
        .rows
        .iter()
        .find(|row| row.account == account)
        .unwrap_or_else(|| panic!("a row for {account}"))
        .cells
        .iter()
        .map(|cell| (cell.actual.clone(), cell.goal.clone().unwrap_or_default()))
        .collect()
}

fn gaps(conversion: &Conversion) -> BudgetGaps {
    let journal = journal();
    budget_gaps_converted(
        &journal.transactions,
        &journal.periodic_transactions,
        &declared(&journal),
        &prices(&journal),
        conversion,
        &opts(),
    )
    .expect("gaps")
}

#[test]
fn as_recorded_every_cell_is_in_its_own_commodity() {
    // `bal --budget -M`:
    //   expenses:travel || €80.00 [160% of €50.00]  0 [0% of €50.00]
    //   expenses:ai     || 120,000 TOK [$0.50]      200,000 TOK [$0.50]
    //   income          || ₹-150,000.00 [100% of ₹-150,000.00]  -500 POINTS [₹-150,000.00]
    let converted = budget(&Conversion::default());
    let report = &converted.report;
    assert_eq!(
        row(report, "expenses:travel"),
        vec![
            (ma(&[("€", "80")]), ma(&[("€", "50")])),
            (MixedAmount::new(), ma(&[("€", "50")])),
        ]
    );
    assert_eq!(
        row(report, "expenses:ai"),
        vec![
            (ma(&[("TOK", "120000")]), ma(&[("$", "0.50")])),
            (ma(&[("TOK", "200000")]), ma(&[("$", "0.50")])),
        ]
    );
    assert_eq!(row(report, "income")[1].0, ma(&[("POINTS", "-500")]));
    assert!(report.meta.unpriced.is_empty());
    assert!(report.meta.from_costs.is_empty());
}

#[test]
fn as_recorded_matches_the_plain_report() {
    let journal = journal();
    let plain = ledgeline_core::reports::budget_report(
        &journal.transactions,
        &journal.periodic_transactions,
        &opts(),
    )
    .expect("plain");
    assert_eq!(budget(&Conversion::default()).report, plain);
}

#[test]
fn shown_in_rupees_actuals_and_goals_are_valued_at_their_dates() {
    // `bal --budget -M --value=then,₹ --infer-market-prices`:
    //   expenses:food   || ₹6,500.00 [93% of ₹7,000.00]   0 [0% of ₹7,000.00]
    //   expenses:travel || ₹7,304.00 [161% of ₹4,523.50]  0 [0% of ₹4,620.00]
    //   expenses:ai     || ₹29.88 [72% of ₹41.50]          ₹42.00 [100% of ₹42.00]
    // The travel goals are €50.00 valued on the day each fires, 03-01 and
    // 04-01, not at the month's end (`--value=end,₹` reads March ₹4,565.00).
    let converted = budget(&in_("₹"));
    let report = &converted.report;
    assert_eq!(
        row(report, "expenses:food"),
        vec![
            (ma(&[("₹", "6500")]), ma(&[("₹", "7000")])),
            (MixedAmount::new(), ma(&[("₹", "7000")])),
        ]
    );
    assert_eq!(
        row(report, "expenses:travel"),
        vec![
            (ma(&[("₹", "7304")]), ma(&[("₹", "4523.50")])),
            (MixedAmount::new(), ma(&[("₹", "4620")])),
        ]
    );
    assert_eq!(
        row(report, "expenses:ai"),
        vec![
            (ma(&[("₹", "29.88")]), ma(&[("₹", "41.50")])),
            (ma(&[("₹", "42")]), ma(&[("₹", "42")])),
        ]
    );
}

#[test]
fn shown_in_rupees_what_has_no_price_stays_and_is_named() {
    // `bal --budget -M --value=then,₹ --infer-market-prices`:
    //   income || ₹-150,000.00 [100% of ₹-150,000.00]  -500 POINTS [₹-150,000.00]
    let converted = budget(&in_("₹"));
    let report = &converted.report;
    assert_eq!(
        row(report, "income"),
        vec![
            (ma(&[("₹", "-150000")]), ma(&[("₹", "-150000")])),
            (ma(&[("POINTS", "-500")]), ma(&[("₹", "-150000")])),
        ]
    );
    assert_eq!(report.meta.unpriced, vec![c("POINTS")]);
    // The tokens and the Paris dinner were valued through their own costs.
    assert!(!report.meta.from_costs.is_empty());
}

#[test]
fn shown_in_dollars_a_goal_is_valued_on_the_day_it_fires() {
    // `bal --budget -M --value=then,$ --infer-market-prices`:
    //   expenses:food   || $78.31 [93% of $84.34]   0 [0% of $83.33]
    //   expenses:travel || $88.00 [161% of $54.50]  0 [0% of $55.00]
    // The ₹7,000.00 food goal is $84.34 on 03-01 (₹83.00) and $83.33 on 04-01
    // (₹84.00, the price dated that day); food ₹6,500.00 on 03-15 is $78.31.
    let converted = budget(&in_("$"));
    let cents_row = |account: &str| -> Vec<(MixedAmount, MixedAmount)> {
        row(&converted.report, account)
            .iter()
            .map(|(actual, goal)| (cents(actual), cents(goal)))
            .collect()
    };
    assert_eq!(
        cents_row("expenses:food"),
        vec![
            (ma(&[("$", "78.31")]), ma(&[("$", "84.34")])),
            (MixedAmount::new(), ma(&[("$", "83.33")])),
        ]
    );
    assert_eq!(
        cents_row("expenses:travel"),
        vec![
            (ma(&[("$", "88")]), ma(&[("$", "54.50")])),
            (MixedAmount::new(), ma(&[("$", "55")])),
        ]
    );
}

#[test]
fn at_cost_actuals_turn_into_their_costs_and_goals_stay_as_written() {
    // `bal --budget -M -B`:
    //   expenses:travel || $88.00 [€50.00]           0 [0% of €50.00]
    //   expenses:ai     || $0.36 [72% of $0.50]      $0.50 [100% of $0.50]
    let converted = budget(&Conversion {
        at_cost: true,
        ..Conversion::default()
    });
    let report = &converted.report;
    assert_eq!(
        row(report, "expenses:travel"),
        vec![
            (ma(&[("$", "88")]), ma(&[("€", "50")])),
            (MixedAmount::new(), ma(&[("€", "50")])),
        ]
    );
    assert_eq!(
        row(report, "expenses:ai"),
        vec![
            (ma(&[("$", "0.36")]), ma(&[("$", "0.50")])),
            (ma(&[("$", "0.50")]), ma(&[("$", "0.50")])),
        ]
    );
}

#[test]
fn a_filter_keeps_its_commodities_in_actuals_and_goals_alike() {
    // `bal --budget -M cur:₹`: only the rupee rows are left.
    //   expenses:food || ₹6,500.00 [93% of ₹7,000.00]  0 [0% of ₹7,000.00]
    //   income:salary || ₹-150,000.00 [100% of ₹-150,000.00]  0 [...]
    let converted = budget(&Conversion {
        filter: CommodityFilter::Only(BTreeSet::from([c("₹")])),
        ..Conversion::default()
    });
    let report = &converted.report;
    let accounts: Vec<&str> = report.rows.iter().map(|row| row.account.as_str()).collect();
    assert!(!accounts.contains(&"expenses:travel"), "{accounts:?}");
    assert!(!accounts.contains(&"expenses:ai"), "{accounts:?}");
    assert_eq!(
        row(report, "expenses:food"),
        vec![
            (ma(&[("₹", "6500")]), ma(&[("₹", "7000")])),
            (MixedAmount::new(), ma(&[("₹", "7000")])),
        ]
    );
    // `bal --budget -M cur:€ --value=then,₹ --infer-market-prices`:
    //   expenses:travel || ₹7,304.00 [161% of ₹4,523.50]  0 [0% of ₹4,620.00]
    let euros = budget(&Conversion {
        filter: CommodityFilter::Only(BTreeSet::from([c("€")])),
        show_in: ShowIn::In(c("₹")),
        at_cost: false,
    });
    assert_eq!(
        row(&euros.report, "expenses:travel"),
        vec![
            (ma(&[("₹", "7304")]), ma(&[("₹", "4523.50")])),
            (MixedAmount::new(), ma(&[("₹", "4620")])),
        ]
    );
}

#[test]
fn the_commodities_block_offers_what_the_budget_can_be_shown_in() {
    let converted = budget(&Conversion::default());
    let present = &converted.commodities.present;
    for symbol in ["₹", "$", "€", "TOK", "POINTS"] {
        assert!(present.contains(&c(symbol)), "{symbol} in {present:?}");
    }
    assert!(converted.commodities.show_in.contains(&c("₹")));
    assert!(converted.commodities.has_costs);
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    assert_eq!(
        try_budget(&in_("USDD")).map(|_| ()),
        Err(ReportError::Unconvertible(c("USDD")))
    );
    // Points are priced in nothing, so they reach nothing.
    let refused = try_budget(&Conversion {
        filter: CommodityFilter::Only(BTreeSet::from([c("POINTS")])),
        show_in: ShowIn::In(c("₹")),
        at_cost: false,
    });
    assert_eq!(refused.map(|_| ()), Err(ReportError::Unconvertible(c("₹"))));
}

/// The P&L's Budget column over the same two months, shown in a commodity:
/// each goal valued on the day its rule fires, as hledger's one-column
/// `bal --budget --value=then,X --infer-market-prices` reads the span.
#[test]
fn the_pnl_budget_column_values_each_goal_on_the_day_it_fires() {
    // `bal --budget --value=then,₹ --infer-market-prices`:
    //   expenses:travel || ₹7,304.00 [80% of ₹9,143.50]
    //   expenses:ai     || ₹71.88 [86% of ₹83.50]
    // `bal --budget --value=then,$ --infer-market-prices`:
    //   expenses:food   || $78.31 [47% of $167.67]
    //   expenses:travel || $88.00 [80% of $109.50]
    // The food goal is ₹7,000.00 on 03-01 at ₹83.00 plus ₹7,000.00 on 04-01
    // at ₹84.00, where valuing ₹14,000.00 at the span's end read $166.67.
    let journal = journal();
    let first = journal
        .transactions
        .iter()
        .map(|txn| txn.date.as_str())
        .min();
    let goals = range_goals(
        &journal.periodic_transactions,
        first,
        "2026-03-01",
        "2026-04-30",
    )
    .expect("goals");
    let names = BTreeMap::new();
    let budget_column = |conversion: &Conversion| -> BTreeMap<String, MixedAmount> {
        let report = income_statement_converted(
            &journal.transactions,
            &prices(&journal),
            conversion,
            &IsOpts {
                from: "2026-03-01",
                to: "2026-04-30",
                value: Valuation::None,
                value_in: None,
                compare: false,
                depth: None,
                names: &names,
                budget: Some(&goals),
            },
            &declared(&journal),
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .expect("the P&L")
        .report;
        report
            .sections
            .iter()
            .flat_map(|section| &section.groups)
            .flat_map(|group| &group.rows)
            .filter_map(|row| Some((row.account.clone(), cents(row.budget.as_ref()?))))
            .collect()
    };
    let rupees = budget_column(&in_("₹"));
    assert_eq!(rupees["expenses:travel"], ma(&[("₹", "9143.50")]));
    assert_eq!(rupees["expenses:ai"], ma(&[("₹", "83.50")]));
    let dollars = budget_column(&in_("$"));
    assert_eq!(dollars["expenses:food"], ma(&[("$", "167.67")]));
    assert_eq!(dollars["expenses:travel"], ma(&[("$", "109.50")]));
}

#[test]
fn the_gap_list_converts_as_the_bars_do() {
    // Reward points are the one unbudgeted category; nothing prices them.
    let as_recorded = gaps(&Conversion::default());
    assert_eq!(as_recorded.revenue.len(), 1);
    assert_eq!(as_recorded.revenue[0].account, "income:rewards");
    assert_eq!(as_recorded.revenue[0].total, ma(&[("POINTS", "-500")]));
    assert!(as_recorded.meta.unpriced.is_empty());
    let in_rupees = gaps(&in_("₹"));
    assert_eq!(in_rupees.revenue[0].total, ma(&[("POINTS", "-500")]));
    assert_eq!(in_rupees.meta.unpriced, vec![c("POINTS")]);
}

/// hledger commands and figures their output must still contain, each a line
/// of the printed table with runs of spaces squeezed to one.
const HLEDGER_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &["bal", "--budget", "-M"],
        &[
            "expenses:travel || €80.00 [160% of €50.00] 0 [0% of €50.00]",
            "expenses:ai || 120,000 TOK [ $0.50] 200,000 TOK [ $0.50]",
        ],
    ),
    (
        &[
            "bal",
            "--budget",
            "-M",
            "--value=then,₹",
            "--infer-market-prices",
        ],
        &[
            "expenses:food || ₹6,500.00 [ 93% of ₹7,000.00] 0 [ 0% of ₹7,000.00]",
            "expenses:travel || ₹7,304.00 [161% of ₹4,523.50] 0 [ 0% of ₹4,620.00]",
            "expenses:ai || ₹29.88 [ 72% of ₹41.50] ₹42.00 [100% of ₹42.00]",
            "income || ₹-150,000.00 [100% of ₹-150,000.00] -500 POINTS [ ₹-150,000.00]",
        ],
    ),
    (
        &[
            "bal",
            "--budget",
            "-M",
            "--value=then,$",
            "--infer-market-prices",
        ],
        &[
            "expenses:food || $78.31 [ 93% of $84.34] 0 [ 0% of $83.33]",
            "expenses:travel || $88.00 [161% of $54.50] 0 [ 0% of $55.00]",
        ],
    ),
    (
        &[
            "bal",
            "--budget",
            "-M",
            "cur:€",
            "--value=then,₹",
            "--infer-market-prices",
        ],
        &["expenses:travel || ₹7,304.00 [ 161% of ₹4,523.50] 0 [0% of ₹4,620.00]"],
    ),
    (
        &["bal", "--budget", "--value=then,₹", "--infer-market-prices"],
        &[
            "expenses:travel || ₹7,304.00 [80% of ₹9,143.50]",
            "expenses:ai || ₹71.88 [86% of ₹83.50]",
        ],
    ),
    (
        &["bal", "--budget", "--value=then,$", "--infer-market-prices"],
        &[
            "expenses:food || $78.31 [47% of $167.67]",
            "expenses:travel || $88.00 [80% of $109.50]",
        ],
    ),
    (
        &["bal", "--budget", "-M", "-B"],
        &[
            "expenses:travel || $88.00 [ €50.00] 0 [ 0% of €50.00]",
            "expenses:ai || $0.36 [ 72% of $0.50] $0.50 [100% of $0.50]",
        ],
    ),
    (
        &["bal", "--budget", "-M", "cur:₹"],
        &["expenses:food || ₹6,500.00 [ 93% of ₹7,000.00] 0 [0% of ₹7,000.00]"],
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
    for (args, figures) in HLEDGER_FIGURES {
        let mut command = std::process::Command::new(&hledger);
        for rel in [BOOKS, GOALS] {
            command.arg("-f").arg(common::fixtures_dir().join(rel));
        }
        command
            .args(["-b", "2026-03-01", "-e", "2026-05-01"])
            .args(*args);
        if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
            command.env("LC_ALL", "C.UTF-8");
        }
        let output = command.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = String::from_utf8(output.stdout).expect("UTF-8 output");
        let lines: Vec<String> = printed.lines().map(squeeze).collect();
        for figure in *figures {
            let figure = squeeze(figure);
            assert!(
                lines.iter().any(|line| line.contains(&figure)),
                "hledger {} no longer prints {figure:?}:\n{printed}",
                args.join(" ")
            );
        }
    }
}
