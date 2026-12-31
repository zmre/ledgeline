//! Commodity filters and conversions on the Insights dashboard, against
//! hledger 2 ground truth on `fixtures/conversions/multi-currency.journal`.
//!
//! The span is 2026-01-01 … 2026-06-30, which the dashboard splits into two
//! quarters: previous = 2026Q1, current = 2026Q2. Every expected figure was
//! read off `hledger` 2.0.99, never off our own output, and the command that
//! produced it is quoted beside it (always with
//! `-f fixtures/conversions/multi-currency.journal`). hledger's `-e` is
//! exclusive, so its `-e 2026-04-01` is our inclusive `2026-03-31`.
//!
//! Flows are valued at each posting's date (`--value=then,X`); balances at the
//! period's end (`-X X`, which with `-e` values at the report's last day). Net
//! worth is always valued: as recorded, in the drawn commodity.
//!
//! `LEDGELINE_HLEDGER_CONVERSION_CHECK=1` (set by `just hledger-checks`)
//! re-runs the commands against the hledger binary (`LEDGELINE_HLEDGER`, else
//! `hledger` on `PATH`) and checks the figures quoted from them are still what
//! it prints.

mod common;

use std::collections::BTreeSet;

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    ChangeKind, CommodityFilter, Conversion, Converted, InsightsOpts, InsightsReport, MixedAmount,
    ReportError, ReportPrices, ShowIn, insights, insights_converted,
};
use ledgeline_core::{Dec, Journal, parse_journal};

const BOOKS: &str = "conversions/multi-currency.journal";

fn journal_at(rel: &str) -> Journal {
    let text = std::fs::read_to_string(common::fixtures_dir().join(rel)).expect("readable");
    parse_journal(&text, rel).expect("fixture parses")
}

fn prices(journal: &Journal) -> ReportPrices {
    ReportPrices::new(
        &journal.transactions,
        &journal.prices,
        &journal.commodity_aliases,
    )
    .expect("prices")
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

const SPAN: InsightsOpts<'static> = InsightsOpts {
    start: "2026-01-01",
    end: "2026-06-30",
    cost_exclude: &[],
    change_min: Dec::zero(),
};

fn try_dashboard(conversion: &Conversion) -> Result<Converted<InsightsReport>, ReportError> {
    let journal = journal_at(BOOKS);
    insights_converted(
        &journal,
        &journal.transactions,
        &prices(&journal),
        conversion,
        &SPAN,
    )
}

fn dashboard(conversion: &Conversion) -> InsightsReport {
    try_dashboard(conversion).expect("insights").report
}

#[test]
fn as_recorded_the_figures_keep_their_commodities_and_draw_the_most_used() {
    let report = dashboard(&Conversion::default());
    // Dollars come out of the span's postings most often (cash, the card,
    // the brokerage purchases), but no income or expense is in dollars. The
    // dashboard draws the money most income and expense accounts hold:
    // rupees (salary and food), ahead of euros (travel).
    assert_eq!(report.base, "₹");
    // hledger is -b 2026-01-01 -e 2026-04-01:
    //   Revenues ₹450,000.00; Expenses 120,000 TOK, €80.00, ₹6,500.00
    assert_eq!(report.revenue.previous, ma(&[("₹", "450000.00")]));
    assert_eq!(
        report.expenses.previous,
        ma(&[("₹", "6500.00"), ("€", "80.00"), ("TOK", "120000")])
    );
    // hledger is -b 2026-04-01 -e 2026-07-01:
    //   Revenues 500 POINTS; Expenses 200,000 TOK
    assert_eq!(report.revenue.current, ma(&[("POINTS", "500")]));
    assert_eq!(report.expenses.current, ma(&[("TOK", "200000")]));
    // hledger bal type:C -e 2026-07-01:
    //   $721.14, €660.00, ₹943,500.00
    assert_eq!(
        report.cash_balance.current,
        ma(&[("$", "721.14"), ("€", "660.00"), ("₹", "943500.00")])
    );
}

#[test]
fn as_recorded_what_the_lists_leave_out_is_named() {
    let report = dashboard(&Conversion::default());
    // The lists are drawn in rupees. The current half spends none (only
    // tokens), so its payees and transactions are empty, and every other
    // commodity the lists leave out is named. POINTS is named once, as
    // unpriced: net worth cannot value the reward points.
    assert!(report.top_payees.is_empty());
    assert!(report.top_txns.is_empty());
    assert_eq!(report.not_shown, [c("TOK"), c("€")]);
    assert_eq!(report.meta.unpriced, [c("POINTS")]);
}

#[test]
fn net_worth_is_always_valued_and_keeps_what_it_cannot_value() {
    // Valued at each quarter's end in what the dashboard draws: rupees as
    // recorded, dollars when shown in them. The reward points stay as
    // themselves rather than dropping out. hledger reads the same figures
    // in rupees (bal type:AL -X ₹ --infer-market-prices):
    //   -e 2026-07-01: 500 POINTS, ₹1,384,916.90
    //   -e 2026-04-01: ₹1,351,996.12
    // and in dollars (-X $):
    //   -e 2026-07-01: 500 POINTS, $16,293.14
    //   -e 2026-04-01: $16,289.11
    for (conversion, current, previous) in [
        (
            Conversion::default(),
            ("₹", "1384916.90"),
            ("₹", "1351996.12"),
        ),
        (in_("$"), ("$", "16293.14"), ("$", "16289.11")),
    ] {
        let report = dashboard(&conversion);
        assert_eq!(
            cents(&report.net_worth.current),
            ma(&[current, ("POINTS", "500")]),
            "{conversion:?}"
        );
        assert_eq!(
            cents(&report.net_worth.previous),
            ma(&[previous]),
            "{conversion:?}"
        );
    }
}

#[test]
fn shown_in_rupees_every_flow_is_valued_at_its_date() {
    let report = dashboard(&in_("₹"));
    assert_eq!(report.base, "₹");
    // hledger is -b 2026-01-01 -e 2026-04-01 --value=then,₹ --infer-market-prices:
    //   Revenues ₹450,000.00; Expenses ₹13,833.88
    assert_eq!(cents(&report.revenue.previous), ma(&[("₹", "450000.00")]));
    assert_eq!(cents(&report.expenses.previous), ma(&[("₹", "13833.88")]));
    // ... -b 2026-04-01 -e 2026-07-01: Revenues 500 POINTS; Expenses ₹42.00
    assert_eq!(report.revenue.current, ma(&[("POINTS", "500")]));
    assert_eq!(cents(&report.expenses.current), ma(&[("₹", "42.00")]));
    // hledger bal type:C -e 2026-07-01 -X ₹ --infer-market-prices: ₹1,066,506.90
    assert_eq!(
        cents(&report.cash_balance.current),
        ma(&[("₹", "1066506.90")])
    );
    // hledger bal type:AL -e 2026-07-01 -X ₹ --infer-market-prices:
    //   500 POINTS, ₹1,384,916.90
    assert_eq!(
        cents(&report.net_worth.current),
        ma(&[("₹", "1384916.90"), ("POINTS", "500")])
    );
    // Only the unconvertible is named, and as unpriced: the reward points.
    // SAP reaches rupees through euros and dollars (SAP → € → $ → ₹), the
    // route the Holdings page's Show in takes, so Investment Performance
    // counts it.
    assert!(report.not_shown.is_empty());
    assert_eq!(report.meta.unpriced, [c("POINTS")]);
}

#[test]
fn shown_in_rupees_the_lists_count_every_commodity() {
    let report = dashboard(&in_("₹"));
    // hledger reg expenses:ai --value=then,₹ --infer-market-prices:
    //   2026-03-10 AI usage ₹29.88; 2026-04-10 AI usage ₹42.00
    let ai = &report.top_payees;
    assert_eq!(ai.len(), 1);
    assert_eq!(ai[0].payee, "AI usage");
    assert_eq!(ai[0].current.rounded(2).unwrap(), dec("42.00"));
    assert_eq!(ai[0].previous.unwrap().rounded(2).unwrap(), dec("29.88"));
    let top: Vec<(&str, Dec)> = report
        .top_txns
        .iter()
        .map(|row| (row.description.as_str(), row.amount.rounded(2).unwrap()))
        .collect();
    assert_eq!(top, [("AI usage", dec("42.00"))]);
    // hledger is -b 2026-01-01 -e 2026-04-01 --value=then,₹: travel ₹7,304.00,
    // food ₹6,500.00, ai ₹29.88; nothing in 2026Q2 but ai ₹42.00.
    let changes: Vec<(&str, Dec, ChangeKind)> = report
        .expense_changes
        .iter()
        .map(|row| {
            (
                row.account.as_str(),
                row.previous.rounded(2).unwrap(),
                row.kind,
            )
        })
        .collect();
    assert_eq!(
        changes,
        [
            ("expenses:travel", dec("7304.00"), ChangeKind::Ended),
            ("expenses:food", dec("6500.00"), ChangeKind::Ended),
            ("expenses:ai", dec("29.88"), ChangeKind::Changed),
        ]
    );
}

#[test]
fn a_filter_keeps_only_its_commodities() {
    let report = dashboard(&Conversion {
        filter: CommodityFilter::Only(BTreeSet::from([c("₹")])),
        ..Conversion::default()
    });
    assert_eq!(report.base, "₹");
    // hledger is cur:₹ -b 2026-01-01 -e 2026-04-01: Net ₹443,500.00
    assert_eq!(report.revenue.previous, ma(&[("₹", "450000.00")]));
    assert_eq!(report.expenses.previous, ma(&[("₹", "6500.00")]));
    // hledger bal type:AL cur:₹ -e 2026-07-01: ₹943,500.00
    assert_eq!(report.net_worth.current, ma(&[("₹", "943500.00")]));
    assert!(report.not_shown.is_empty());
    assert!(report.meta.unpriced.is_empty());
    // A holding is one commodity: the filter drops every position.
    assert!(!report.has_holdings);
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    // Nothing at all is priced in USDD; and with only the reward points kept,
    // nothing converts them into rupees.
    let only_points = Conversion {
        filter: CommodityFilter::Only(BTreeSet::from([c("POINTS")])),
        show_in: ShowIn::In(c("₹")),
        ..Conversion::default()
    };
    for (conversion, target) in [(in_("USDD"), "USDD"), (only_points, "₹")] {
        match try_dashboard(&conversion) {
            Err(ReportError::Unconvertible(refused)) => assert_eq!(refused, c(target)),
            other => panic!("{target}: expected a refusal, got {other:?}"),
        }
    }
}

#[test]
fn the_commodities_block_offers_every_commodity_up_to_the_end() {
    let commodities = try_dashboard(&Conversion::default())
        .expect("insights")
        .commodities;
    let present: BTreeSet<Commodity> = commodities.present.iter().cloned().collect();
    let expected: BTreeSet<Commodity> = ["$", "₹", "€", "AAPL", "SAP", "VTI", "POINTS", "TOK"]
        .into_iter()
        .map(c)
        .collect();
    assert_eq!(present, expected);
    for target in ["$", "₹", "€"] {
        assert!(commodities.show_in.contains(&c(target)), "{target}");
    }
}

#[test]
fn a_book_in_one_commodity_sees_no_choice_and_no_change() {
    let journal = journal_at("insights/top-payees.journal");
    let opts = InsightsOpts {
        start: "2025-01-01",
        end: "2025-12-31",
        cost_exclude: &[],
        change_min: Dec::zero(),
    };
    let recorded = insights_converted(
        &journal,
        &journal.transactions,
        &prices(&journal),
        &Conversion::default(),
        &opts,
    )
    .expect("insights");
    assert_eq!(recorded.commodities.present, [c("$")]);
    assert_eq!(recorded.report.base, "$");
    assert!(recorded.report.not_shown.is_empty());
    assert!(recorded.report.meta.unpriced.is_empty());
    // As recorded is `insights` itself, and dollars shown in dollars are
    // the same figures.
    assert_eq!(
        recorded.report,
        insights(&journal, &opts).expect("insights")
    );
    let in_dollars = insights_converted(
        &journal,
        &journal.transactions,
        &prices(&journal),
        &in_("$"),
        &opts,
    )
    .expect("insights");
    assert_eq!(in_dollars.report, recorded.report);
}

/// `(arguments after -f BOOKS, figures it prints)`.
const HLEDGER_FIGURES: &[(&[&str], &[&str])] = &[
    (
        &["is", "-b", "2026-01-01", "-e", "2026-04-01"],
        &["|| ₹450,000.00", "|| 120,000 TOK, €80.00, ₹6,500.00"],
    ),
    (
        &["is", "-b", "2026-04-01", "-e", "2026-07-01"],
        &["|| 500 POINTS", "|| 200,000 TOK"],
    ),
    (
        &[
            "is",
            "-b",
            "2026-01-01",
            "-e",
            "2026-04-01",
            "--value=then,₹",
            "--infer-market-prices",
        ],
        &[
            "expenses:food || ₹6,500.00",
            "expenses:travel || ₹7,304.00",
            "expenses:ai || ₹29.88",
            "|| ₹13,833.88",
        ],
    ),
    (
        &[
            "is",
            "-b",
            "2026-04-01",
            "-e",
            "2026-07-01",
            "--value=then,₹",
            "--infer-market-prices",
        ],
        &["expenses:ai || ₹42.00"],
    ),
    (
        &["is", "cur:₹", "-b", "2026-01-01", "-e", "2026-04-01"],
        &["Net: || ₹443,500.00"],
    ),
    (
        &["bal", "type:C", "-e", "2026-07-01"],
        &["$721.14", "€660.00", "₹943,500.00"],
    ),
    (
        &[
            "bal",
            "type:C",
            "-e",
            "2026-07-01",
            "-X",
            "₹",
            "--infer-market-prices",
        ],
        &["₹1,066,506.90"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-e",
            "2026-07-01",
            "-X",
            "₹",
            "--infer-market-prices",
        ],
        &["500 POINTS", "₹1,384,916.90"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-e",
            "2026-04-01",
            "-X",
            "₹",
            "--infer-market-prices",
        ],
        &["₹1,351,996.12"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-e",
            "2026-07-01",
            "-X",
            "$",
            "--infer-market-prices",
        ],
        &["$16,293.14"],
    ),
    (
        &[
            "bal",
            "type:AL",
            "-e",
            "2026-04-01",
            "-X",
            "$",
            "--infer-market-prices",
        ],
        &["$16,289.11"],
    ),
    (
        &["bal", "type:AL", "cur:₹", "-e", "2026-07-01"],
        &["₹943,500.00"],
    ),
    (
        &[
            "reg",
            "expenses:ai",
            "--value=then,₹",
            "--infer-market-prices",
        ],
        &["2026-03-10 AI usage", "₹29.88", "₹42.00"],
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
        command
            .arg("-f")
            .arg(common::fixtures_dir().join(BOOKS))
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
