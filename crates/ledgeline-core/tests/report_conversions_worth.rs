//! Net worth and the statement of cash flows under the Commodities choices,
//! against hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`
//! and `fixtures/sample.journal`.
//!
//! Every expected figure was read off `hledger` 2.0.99, never off our own
//! output, and the command that produced it is quoted beside it (with
//! `-f fixtures/conversions/multi-currency.journal` unless it says otherwise).
//! hledger's `-e` is exclusive, so its `-e 2026-07-01` is our inclusive
//! `2026-06-30`.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the headline commands and checks the quoted figures are still what
//! hledger prints.

mod common;

use std::collections::BTreeMap;

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    AccountType, CashFlowStatement, CfOpts, CfSectionKind, CfTags, CommodityFilter, Conversion,
    Converted, FromCost, Interval, MixedAmount, NetWorthOpts, PeriodReport, ReportError,
    ReportPrices, ShowIn, account_decls, cash_flow_statement, cash_flow_statement_converted,
    declared_types, net_worth, net_worth_converted,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const FIXTURE: &str = "conversions/multi-currency.journal";

fn load(name: &str) -> Journal {
    let path = common::fixtures_dir().join(name);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn journal() -> Journal {
    load(FIXTURE)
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

fn market() -> Conversion {
    Conversion {
        show_in: ShowIn::Market,
        ..Conversion::default()
    }
}

fn in_(symbol: &str) -> Conversion {
    Conversion {
        show_in: ShowIn::In(c(symbol)),
        ..Conversion::default()
    }
}

// ---------------------------------------------------------------------------
// Net worth
// ---------------------------------------------------------------------------

fn worth_of(
    journal: &Journal,
    conversion: &Conversion,
    interval: Interval,
    count: usize,
) -> Result<Converted<PeriodReport>, ReportError> {
    net_worth_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &NetWorthOpts {
            end: "2026-06-30",
            interval,
            count,
            depth: 3,
            value_in: None,
            declared: &declared(journal),
        },
    )
}

/// Net worth at 2026-06-30, one yearly column, rows at depth 3.
fn worth(conversion: &Conversion) -> Converted<PeriodReport> {
    worth_of(&journal(), conversion, Interval::Yearly, 1).expect("net worth")
}

fn row(report: &PeriodReport, account: &str) -> MixedAmount {
    report
        .rows
        .iter()
        .find(|row| row.account == account)
        .map(|row| row.values.last().cloned().unwrap_or_default())
        .unwrap_or_default()
}

#[test]
fn market_value_reads_each_commodity_in_its_own_price() {
    // hledger bal type:AL -V -e 2026-07-01
    //   ₹943,500.00 hdfc, ₹61,296.90 chase, $2,100.00 + 5 VTI brokerage:us,
    //   €360.00 brokerage:de, $726.00 cash:eur, 500 POINTS rewards.
    // VTI has no P line, so its cost is its price:
    // hledger bal assets:brokerage:us -X $ --infer-market-prices -e 2026-07-01
    //   $3,350.00
    // POINTS has neither, and is left out.
    let Converted {
        report,
        commodities,
    } = worth(&market());
    assert_eq!(row(&report, "assets:bank:hdfc"), ma(&[("₹", "943500")]));
    assert_eq!(row(&report, "assets:bank:chase"), ma(&[("₹", "61296.90")]));
    assert_eq!(row(&report, "assets:brokerage:us"), ma(&[("$", "3350")]));
    assert_eq!(row(&report, "assets:brokerage:de"), ma(&[("€", "360")]));
    assert_eq!(row(&report, "assets:cash:eur"), ma(&[("$", "726")]));
    assert_eq!(row(&report, "assets:rewards"), MixedAmount::new());
    assert_eq!(
        report.totals,
        [ma(&[("₹", "1004796.90"), ("$", "4076"), ("€", "360")])]
    );
    let meta = report.meta.expect("meta");
    assert_eq!(meta.unpriced, [c("POINTS")]);
    assert_eq!(
        meta.from_costs,
        [FromCost {
            commodity: c("VTI"),
            target: c("$"),
            date: "2026-05-01".to_string(),
            price: Dec::parse("250.00", '.').expect("decimal"),
        }]
    );
    assert!(commodities.present.contains(&c("POINTS")));
    for target in ["₹", "$", "€"] {
        assert!(commodities.show_in.contains(&c(target)), "{target}");
    }
}

#[test]
fn shown_in_rupees_matches_hledger_x_and_leaves_points_out() {
    // hledger bal type:AL -M -H --value=end,₹ --infer-market-prices
    //   -b 2026-01-01 -e 2026-07-01
    //   ₹1,065,000.00  ₹1,215,000.00  ₹1,351,996.12
    //   500 POINTS, ₹1,356,875.76  500 POINTS, ₹1,356,875.76
    //   500 POINTS, ₹1,384,916.90
    let Converted { report, .. } =
        worth_of(&journal(), &in_("₹"), Interval::Monthly, 6).expect("net worth");
    let rupees = |text: &str| ma(&[("₹", text)]);
    assert_eq!(
        report.totals,
        [
            rupees("1065000"),
            rupees("1215000"),
            rupees("1351996.12"),
            rupees("1356875.76"),
            rupees("1356875.76"),
            rupees("1384916.90"),
        ]
    );
    // The same column's rows: hledger bal type:AL -X ₹ --infer-market-prices -e 2026-07-01
    assert_eq!(row(&report, "assets:brokerage:us"), rupees("284750"));
    assert_eq!(row(&report, "assets:brokerage:de"), rupees("33660"));
    assert_eq!(row(&report, "assets:cash:eur"), rupees("61710"));
    assert_eq!(report.meta.expect("meta").unpriced, [c("POINTS")]);
}

#[test]
fn a_month_before_a_price_is_valued_from_the_purchase() {
    // At 2026-02-28 the euro's latest price is the 2026-02-10 purchase's:
    // hledger bal assets:cash:eur -X $ --infer-market-prices -e 2026-03-01
    //   $1,090.00
    let Converted { report, .. } =
        worth_of(&journal(), &market(), Interval::Monthly, 6).expect("net worth");
    let eur = report
        .rows
        .iter()
        .find(|row| row.account == "assets:cash:eur")
        .expect("row");
    assert_eq!(eur.values[1], ma(&[("$", "1090")]));
}

#[test]
fn at_cost_matches_hledger_b_and_keeps_each_currency() {
    // hledger bal type:AL -B -e 2026-07-01
    //   ₹943,500.00 hdfc, $721.14 chase, $3,100.00 brokerage:us,
    //   €340.00 brokerage:de, $1,090.00 + €-340.00 cash:eur, 500 POINTS rewards
    //   total $4,911.14, ₹943,500.00 (and 500 POINTS, left out here)
    let Converted { report, .. } = worth(&Conversion {
        at_cost: true,
        ..market()
    });
    assert_eq!(row(&report, "assets:bank:chase"), ma(&[("$", "721.14")]));
    assert_eq!(row(&report, "assets:brokerage:us"), ma(&[("$", "3100")]));
    assert_eq!(row(&report, "assets:brokerage:de"), ma(&[("€", "340")]));
    assert_eq!(
        row(&report, "assets:cash:eur"),
        ma(&[("$", "1090"), ("€", "-340")])
    );
    assert_eq!(report.totals, [ma(&[("$", "4911.14"), ("₹", "943500")])]);
    assert_eq!(report.meta.expect("meta").unpriced, [c("POINTS")]);
}

#[test]
fn at_cost_in_rupees_matches_hledger_b_x() {
    // hledger bal type:AL -B -X ₹ --infer-market-prices -e 2026-07-01
    //   ₹1,360,946.90 (and 500 POINTS, left out here)
    let Converted { report, .. } = worth(&Conversion {
        at_cost: true,
        ..in_("₹")
    });
    assert_eq!(report.totals, [ma(&[("₹", "1360946.90")])]);
}

#[test]
fn the_filter_reads_each_amounts_own_commodity_first() {
    // hledger bal type:AL cur:\$ -V -e 2026-07-01
    //   ₹61,296.90  assets:bank:chase
    let Converted { report, .. } = worth(&Conversion {
        filter: CommodityFilter::Only([c("$")].into()),
        ..market()
    });
    assert_eq!(report.totals, [ma(&[("₹", "61296.90")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    let err = worth_of(&journal(), &in_("GBP"), Interval::Yearly, 1).expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

/// Market value on the sample is what Net worth has always shown there: every
/// commodity in dollars, the gifted GLD and the TSLA short from their costs.
#[test]
fn market_value_on_the_sample_is_the_figure_it_always_was() {
    // hledger -f fixtures/sample.journal bal type:AL -X $ --infer-market-prices -e 2026-07-01
    //   $212,671.22 (the exact figure, to its last digit, is $212,671.2250)
    let sample = load("sample.journal");
    let Converted { report, .. } =
        worth_of(&sample, &market(), Interval::Yearly, 5).expect("net worth");
    assert_eq!(
        report.totals.last().expect("a column"),
        &ma(&[("$", "212671.2250")])
    );
    let before = net_worth(
        &sample.transactions,
        &sample.prices,
        &NetWorthOpts {
            end: "2026-06-30",
            interval: Interval::Yearly,
            count: 5,
            depth: 3,
            value_in: None,
            declared: &declared(&sample),
        },
    )
    .expect("net worth");
    assert_eq!(report.buckets, before.buckets);
    assert_eq!(report.totals, before.totals);
    assert_eq!(report.rows, before.rows);
}

/// A book with no prices at all has nothing to value against, so it reads
/// exactly as written.
#[test]
fn a_book_without_prices_reads_as_recorded() {
    let text = "\
2026-01-05 Opening
    assets:bank      $100.00
    equity:opening

2026-01-06 Run
    assets:km        5 KM
    equity:opening
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { report, .. } =
        worth_of(&book, &market(), Interval::Yearly, 1).expect("net worth");
    assert_eq!(report.totals, [ma(&[("$", "100.00"), ("KM", "5")])]);
    assert!(report.meta.expect("meta").unpriced.is_empty());
}

// ---------------------------------------------------------------------------
// Statement of cash flows
// ---------------------------------------------------------------------------

fn cf_opts(interval: Option<Interval>) -> CfOpts<'static> {
    CfOpts {
        from: "2026-01-01",
        to: "2026-06-30",
        interval,
        depth: 3,
    }
}

fn statement(
    journal: &Journal,
    conversion: &Conversion,
    interval: Option<Interval>,
) -> Converted<CashFlowStatement> {
    cash_flow_statement_converted(
        &journal.transactions,
        &prices(journal),
        conversion,
        &cf_opts(interval),
        &CfTags::from_journal(journal),
    )
    .expect("statement")
}

/// One activity line's Total, by its account.
fn line(report: &CashFlowStatement, kind: CfSectionKind, account: &str) -> MixedAmount {
    report
        .sections
        .iter()
        .filter(|section| section.kind == kind)
        .flat_map(|section| &section.lines)
        .find(|line| line.name == account)
        .map(|line| line.total.total.clone())
        .unwrap_or_default()
}

#[test]
fn as_recorded_is_the_statement_it_always_was() {
    for name in [FIXTURE, "sample.journal"] {
        let journal = load(name);
        for interval in [None, Some(Interval::Monthly)] {
            let before = cash_flow_statement(
                &journal.transactions,
                &cf_opts(interval),
                &CfTags::from_journal(&journal),
            )
            .expect("statement");
            let Converted { report, .. } = statement(&journal, &Conversion::default(), interval);
            assert_eq!(report, before, "{name} {interval:?}");
        }
    }
}

#[test]
fn shown_in_rupees_values_flows_then_and_balances_at_their_dates() {
    let Converted { report, .. } = statement(&journal(), &in_("₹"), None);
    // hledger is --value=then,₹ --infer-market-prices -b 2026-01-01 -e 2026-07-01
    //   Net: 500 POINTS, ₹436,124.12
    assert_eq!(
        report.net_income.total,
        ma(&[("₹", "436124.12"), ("POINTS", "500")])
    );
    // hledger bal assets:brokerage assets:rewards equity liabilities -B
    //   --value=then,₹ --infer-market-prices -e 2026-07-01
    //   ₹258,550.00 brokerage:us, ₹30,759.80 brokerage:de, 500 POINTS rewards,
    //   ₹-915,000.00 equity:opening, ₹88.36 liabilities:card
    // Each line is the negated change.
    let investing = |account| line(&report, CfSectionKind::Investing, account);
    assert_eq!(investing("assets:brokerage:us"), ma(&[("₹", "-258550")]));
    assert_eq!(investing("assets:brokerage:de"), ma(&[("₹", "-30759.80")]));
    assert_eq!(investing("assets:rewards"), ma(&[("POINTS", "-500")]));
    assert_eq!(
        line(&report, CfSectionKind::Financing, "equity:opening"),
        ma(&[("₹", "915000")])
    );
    assert_eq!(
        line(&report, CfSectionKind::Operating, "liabilities:card"),
        ma(&[("₹", "-88.36")])
    );
    // hledger bal type:C -X ₹ --infer-market-prices -e 2026-07-01
    //   ₹1,066,506.90
    assert_eq!(report.ending_cash.total, ma(&[("₹", "1066506.90")]));
    assert!(report.beginning_cash.total.is_zero());
    // The cash postings at cost, valued then:
    // hledger bal type:C -B --value=then,₹ --infer-market-prices -e 2026-07-01
    //   ₹1,061,725.96
    // so rates moved the cash held by ₹1,066,506.90 − ₹1,061,725.96.
    assert_eq!(report.exchange.total, ma(&[("₹", "4780.94")]));
    assert_eq!(report.net_change.total, report.ending_cash.total);
    assert!(report.reconciles);
    assert_eq!(report.base, Some(c("₹")));
    assert!(report.meta.unpriced.contains(&c("POINTS")));
}

#[test]
fn monthly_columns_in_rupees_reconcile_and_chain() {
    let Converted { report, .. } = statement(&journal(), &in_("₹"), Some(Interval::Monthly));
    assert!(report.reconciles);
    // Each month opens on the cash the month before closed on.
    for column in 1..report.buckets.len() {
        assert_eq!(
            report.beginning_cash.values[column],
            report.ending_cash.values[column - 1],
            "column {column}"
        );
    }
    // hledger bal type:C -X ₹ --infer-market-prices -e 2026-07-01
    assert_eq!(
        report.ending_cash.values.last().expect("a column"),
        &ma(&[("₹", "1066506.90")])
    );
}

/// Every line but cash is at cost already, so At cost is offered only when a
/// cash posting has a cost: the fixture's euros bought `@@ $1,090.00` do,
/// and a book whose costs are all on shares and expenses doesn't.
#[test]
fn at_cost_is_offered_only_when_cash_has_a_cost() {
    assert!(
        statement(&journal(), &Conversion::default(), None)
            .commodities
            .has_costs
    );
    let text = "\
account assets:bank        ; type: C
account assets:broker      ; type: A
account liabilities:card   ; type: L
account expenses:travel    ; type: X
account equity:opening     ; type: E

2026-01-02 Opening
    assets:bank      $5,000.00
    equity:opening

2026-01-15 Buy Apple
    assets:broker    10 AAPL @ $185.00
    assets:bank

2026-03-05 Dinner in Paris
    expenses:travel  €80.00 @@ $88.00
    liabilities:card
";
    let book = parse_journal(text, "inline.journal").expect("parses");
    let Converted { commodities, .. } = statement(&book, &Conversion::default(), None);
    assert!(
        commodities.present.contains(&c("€")),
        "{:?}",
        commodities.present
    );
    assert!(!commodities.has_costs);
}

#[test]
fn at_cost_takes_the_cash_at_cost_too() {
    // hledger bal type:C -B -e 2026-07-01
    //   ₹943,500.00 hdfc, $721.14 chase, $1,090.00 + €-340.00 cash:eur
    let Converted { report, .. } = statement(
        &journal(),
        &Conversion {
            at_cost: true,
            ..Conversion::default()
        },
        None,
    );
    assert_eq!(
        report.ending_cash.total,
        ma(&[("₹", "943500"), ("$", "1811.14"), ("€", "-340")])
    );
    assert!(report.exchange.total.is_zero());
    assert!(report.reconciles);
}

#[test]
fn a_filter_that_hides_one_side_says_it_does_not_reconcile() {
    // Euros alone: the dollars that bought them are left out, so the cash
    // balances move by more than the activities explain.
    let Converted { report, .. } = statement(
        &journal(),
        &Conversion {
            filter: CommodityFilter::Only([c("€")].into()),
            ..Conversion::default()
        },
        None,
    );
    assert!(!report.reconciles);
}

#[test]
fn a_target_nothing_on_the_statement_converts_into_is_refused() {
    let journal = journal();
    let err = cash_flow_statement_converted(
        &journal.transactions,
        &prices(&journal),
        &in_("GBP"),
        &cf_opts(None),
        &CfTags::from_journal(&journal),
    )
    .expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

// ---------------------------------------------------------------------------
// hledger still prints what is quoted
// ---------------------------------------------------------------------------

/// The headline hledger commands this file's figures were read from, each
/// with lines its output must still hold (column padding aside).
const HLEDGER_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &["bal", "type:AL", "-V", "-e", "2026-07-01"],
        &[
            "₹943,500.00  assets:bank:hdfc",
            "₹61,296.90  assets:bank:chase",
            "€360.00  assets:brokerage:de",
            "$726.00  assets:cash:eur",
            "500 POINTS  assets:rewards",
        ],
    ),
    (
        &[
            "bal",
            "assets:brokerage:us",
            "-X",
            "$",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["$3,350.00  assets:brokerage:us"],
    ),
    (
        &["bal", "type:AL", "-B", "-e", "2026-07-01"],
        &[
            "$721.14  assets:bank:chase",
            "$3,100.00  assets:brokerage:us",
            "€340.00  assets:brokerage:de",
            "$4,911.14",
        ],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-B",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,360,946.90"],
    ),
    (
        &[
            "bal",
            "type:C",
            "-X",
            "₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,066,506.90"],
    ),
    (
        &[
            "bal",
            "type:C",
            "-B",
            "--value=then,₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &["₹1,061,725.96"],
    ),
    (
        &[
            "bal",
            "assets:brokerage",
            "equity",
            "liabilities",
            "-B",
            "--value=then,₹",
            "--infer-market-prices",
            "-e",
            "2026-07-01",
        ],
        &[
            "₹258,550.00  assets:brokerage:us",
            "₹30,759.80  assets:brokerage:de",
            "₹-915,000.00  equity:opening",
            "₹88.36  liabilities:card",
        ],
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
    let file = common::fixtures_dir().join(FIXTURE);
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (args, figures) in HLEDGER_FIGURES {
        let mut command = std::process::Command::new(&hledger);
        command.arg("-f").arg(&file).args(*args);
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
