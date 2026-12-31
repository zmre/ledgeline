//! Insights, Subscriptions and the startup metrics over part of the books.
//!
//! The figures are the statements' ([`scope_statements`] holds those to
//! hledger's); what these reports add is what they take a transaction to BE: a
//! purchase, a paycheck, a move to deferred revenue. That is read off the whole
//! transaction, however little of it a filter picks.
//!
//! [`scope_statements`]: ../scope_statements/index.html

mod common;

use ledgeline_core::model::Commodity;
use ledgeline_core::reports::{
    COVERAGE_MIN_DEFAULT, Conversion, InsightsOpts, InsightsReport, IsOpts, MixedAmount,
    ReportPrices, SaasOpts, SaasReport, ShowIn, StatementShape, SubscriptionOpts,
    SubscriptionsReport, TopTxn, Valuation, detect_subscriptions_converted,
    income_statement_converted, insights_converted, saas_metrics_of,
};
use ledgeline_core::scope::{Entries, Filter, Scope};
use ledgeline_core::{Dec, Journal, parse_journal};

const TODAY: &str = "2026-12-31";

fn journal(text: &str) -> Journal {
    parse_journal(text, "inline.journal").unwrap_or_else(|e| panic!("{e}"))
}

fn scope(journal: &Journal, query: &str) -> Scope {
    Filter::parse(query, TODAY)
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .expect("a filter")
        .apply(journal)
}

fn cents(amount: Dec) -> i128 {
    let amount = amount.normalized();
    assert!(amount.places <= 2, "{amount:?}");
    amount.mantissa * 10_i128.pow(2 - amount.places)
}

fn dollars(amount: &MixedAmount) -> i128 {
    amount.get(&Commodity("$".to_string())).map_or(0, cents)
}

/// Insights over `start`…`end`, as recorded.
fn insights(journal: &Journal, entries: Entries<'_>, start: &str, end: &str) -> InsightsReport {
    insights_in(journal, entries, start, end, &Conversion::default())
}

fn insights_in(
    journal: &Journal,
    entries: Entries<'_>,
    start: &str,
    end: &str,
    conversion: &Conversion,
) -> InsightsReport {
    insights_converted(
        journal,
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        &InsightsOpts {
            start,
            end,
            cost_exclude: &[],
            change_min: Dec::zero(),
        },
    )
    .expect("insights")
    .report
}

const OPPOSITES: [(&str, &str); 6] = [
    (":biz", "not::biz"),
    ("payee:pine", "not:payee:pine"),
    ("tag:class=rental", "not:tag:class=rental"),
    ("type:RX", "not:type:RX"),
    ("status:*", "not:status:*"),
    ("any:'expenses:food'", "not:any:'expenses:food'"),
];

fn two_lives() -> Journal {
    let path = common::fixtures_dir().join("scope/two-lives.journal");
    let text = std::fs::read_to_string(&path).expect("the fixture");
    parse_journal(&text, "two-lives.journal").expect("parses")
}

/// Each figure is split between a filter and its opposite, and revenue and
/// expenses are the filtered income statement's.
#[test]
fn a_filter_and_its_opposite_share_every_total() {
    let journal = two_lives();
    let whole = Entries::from(&journal.transactions);
    let in_dollars = Conversion {
        show_in: ShowIn::In(Commodity("$".to_string())),
        ..Conversion::default()
    };
    let (start, end) = ("2024-02-01", "2024-12-30");
    let figures = |report: &InsightsReport| {
        [
            ("revenue", &report.revenue),
            ("expenses", &report.expenses),
            ("net worth", &report.net_worth),
            ("cash", &report.cash_balance),
        ]
        .map(|(name, delta)| (name, dollars(&delta.current), dollars(&delta.previous)))
    };
    let shape = StatementShape::of(&journal);
    for (query, opposite) in OPPOSITES {
        let (one, other) = (scope(&journal, query), scope(&journal, opposite));
        let [a, b, all] = [one.entries(&journal), other.entries(&journal), whole]
            .map(|entries| insights_in(&journal, entries, start, end, &in_dollars));
        for ((a, b), all) in figures(&a).iter().zip(figures(&b)).zip(figures(&all)) {
            assert_eq!((a.1 + b.1, a.2 + b.2), (all.1, all.2), "{query}: {}", a.0);
        }

        let statement = income_statement_converted(
            one.entries(&journal),
            &ReportPrices::of(&journal).expect("prices"),
            &in_dollars,
            &IsOpts {
                from: &a.period.curr_start,
                to: end,
                value: Valuation::None,
                value_in: None,
                compare: false,
                depth: None,
                names: &shape.names,
                budget: None,
            },
            &shape.declared,
            &shape.is_sections,
            &shape.is_groups,
        )
        .expect("a statement")
        .report;
        assert_eq!(
            dollars(&a.revenue.current) - dollars(&a.expenses.current),
            dollars(&statement.net_income.current),
            "{query}"
        );
    }
}

#[test]
fn a_filter_everything_passes_changes_no_figure() {
    let journal = two_lives();
    let all = scope(&journal, "expr:':biz or not :biz'");
    let [filtered, whole] = [all.entries(&journal), Entries::from(&journal.transactions)]
        .map(|entries| insights(&journal, entries, "2024-02-01", "2024-12-30"));
    // All but the investments, which no filter reaches.
    assert!(whole.has_holdings && !whole.holdings_left_out);
    assert!(!filtered.has_holdings && filtered.holdings_left_out);
    assert_eq!(
        filtered,
        InsightsReport {
            has_holdings: false,
            holdings_left_out: true,
            investment: filtered.investment.clone(),
            movers: Vec::new(),
            ..whole
        }
    );
}

/// One of each kind of entry the lists tell apart.
const KINDS: &str = "\
account assets:bank           ; type: C
account assets:tools          ; type: A
account liabilities:card      ; type: L
account liabilities:deferred  ; type: L, kpi: deferred-revenue
account equity:retained       ; type: E

2026-01-02 An early lunch
    expenses:food              $1.00
    assets:bank

2026-07-01 Corner Shop
    expenses:food             $60.00
    expenses:home             $40.00
    liabilities:card

2026-07-15 Acme Payroll
    income:salary         $-3,000.00
    expenses:withholding     $700.00
    assets:bank

2026-07-31 Wear and tear
    expenses:home            $500.00
    assets:tools

2026-08-01 Move next year's fees
    income:fees              $900.00
    liabilities:deferred

2026-08-02 Recognise and move
    income:fees              $200.00
    income:fees             $-150.00
    liabilities:deferred

2026-12-30 Close the year  ; closing:
    income:salary          $3,000.00
    equity:retained
";

fn listed(rows: &[TopTxn]) -> Vec<(&str, i128)> {
    rows.iter()
        .map(|row| (row.description.as_str(), cents(row.amount)))
        .collect()
}

#[test]
fn what_a_transaction_is_comes_from_the_whole_of_it() {
    let books = journal(KINDS);
    let seen = |query: &str| {
        let scope = scope(&books, query);
        insights(&books, scope.entries(&books), "2026-01-01", TODAY)
    };
    let payees = |report: &InsightsReport| -> Vec<(String, i128)> {
        report
            .top_payees
            .iter()
            .map(|row| (row.payee.clone(), cents(row.current)))
            .collect()
    };

    // A purchase is one though the card isn't shown, and only what the filter
    // picks of it counts. Neither list takes the paycheck's withholding or
    // the depreciation for one.
    let food = seen("food");
    assert_eq!(listed(&food.top_txns), [("Corner Shop", 6_000)]);
    assert_eq!(payees(&food), [("Corner Shop".to_string(), 6_000)]);
    let home = seen("home withholding");
    assert_eq!(payees(&home), [("Corner Shop".to_string(), 4_000)]);

    // Moving income to deferred revenue isn't a large refund because the
    // deferred side is filtered out, and closing the year isn't one either.
    assert_eq!(
        listed(&seen("income").top_txns),
        [("Acme Payroll", 300_000), ("Recognise and move", 15_000),]
    );
}

/// The currency drawn is the one most of what is shown is in, and what a
/// filter leaves out isn't named as missing.
#[test]
fn the_dashboard_is_in_the_money_a_filter_picks() {
    let books = journal(
        "\
2026-07-01 Shop
    expenses:food              $10.00
    assets:bank

2026-07-02 Shop
    expenses:food              $10.00
    assets:bank

2026-07-03 Laden
    expenses:reise             EUR 20.00
    income:bonus               GBP -1.00
    assets:bank               EUR -20.00
    assets:bank                 GBP 1.00
",
    );
    let whole = insights(&books, (&books.transactions).into(), "2026-01-01", TODAY);
    assert_eq!(whole.base, "$");
    let reise = scope(&books, "reise");
    let filtered = insights(&books, reise.entries(&books), "2026-01-01", TODAY);
    assert_eq!(filtered.base, "EUR");
    assert_eq!(filtered.not_shown, Vec::<Commodity>::new());
}

// ---------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------

fn subscriptions(journal: &Journal, query: Option<&str>) -> SubscriptionsReport {
    let scope = query.map(|query| scope(journal, query));
    let entries = scope
        .as_ref()
        .map_or_else(|| (&journal.transactions).into(), |s| s.entries(journal));
    detect_subscriptions_converted(
        journal,
        entries,
        &ReportPrices::of(journal).expect("prices"),
        &Conversion::default(),
        &SubscriptionOpts {
            as_of: TODAY,
            ..SubscriptionOpts::default()
        },
    )
    .expect("subscriptions")
    .report
}

/// Twelve months of `entry`, with the month in place of `MM`.
fn monthly(entry: &str) -> String {
    (1..=12)
        .map(|month| entry.replace("MM", &format!("{month:02}")))
        .collect()
}

#[test]
fn a_subscription_is_told_by_the_whole_transaction() {
    let books = journal(
        &[
            // Part of each bill is the filter's.
            "2026-MM-05 Hearthside Hosting\n    expenses:biz  $20.00\n    expenses:home  $5.00\n    liabilities:card\n\n",
            // Taken off the list by a tag on the side the filter leaves out.
            "2026-MM-06 Gym\n    expenses:biz  $30.00\n    liabilities:card  ; subscription: false\n\n",
            // A paycheck, and what it withholds.
            "2026-MM-07 Acme Payroll\n    income:salary  $-100.00\n    expenses:biz  $10.00\n    assets:bank\n\n",
        ]
        .map(monthly)
        .concat(),
    );
    let found = subscriptions(&books, Some("expenses:biz"));
    let rows: Vec<_> = found
        .monthly
        .iter()
        .map(|row| (row.payee.as_str(), cents(row.typical_amount)))
        .collect();
    assert_eq!(rows, [("Hearthside Hosting", 2_000)]);
    // Paid from the card, though the card isn't shown.
    assert_eq!(found.monthly[0].funding, ["liabilities:card"]);
    assert_eq!(found.monthly[0].accounts, ["expenses:biz"]);
    let whole = subscriptions(&books, None);
    assert_eq!(cents(whole.monthly[0].typical_amount), 2_500);
    // Nothing is spent on an account that only pays.
    assert!(subscriptions(&books, Some("card")).monthly.is_empty());
}

/// Two purchases a year apart, at a shop used every week, are no yearly
/// subscription, even where a filter leaves only those two.
#[test]
fn a_filter_makes_no_yearly_subscription_of_a_coincidence() {
    let weekly: String = (1..=12)
        .map(|month| format!("2026-{month:02}-11 Corner Shop\n    expenses:food  ${month}7.00\n    assets:bank\n\n"))
        .collect();
    let books = journal(&format!(
        "{weekly}2025-03-01 Corner Shop\n    expenses:garden  $80.00\n    assets:bank\n\n\
         2026-03-01 Corner Shop\n    expenses:garden  $80.00\n    assets:bank\n\n\
         2025-04-01 Seed Club\n    expenses:garden  $40.00\n    assets:bank\n\n\
         2026-04-01 Seed Club\n    expenses:garden  $40.00\n    assets:bank\n"
    ));
    let payees = |report: SubscriptionsReport| -> Vec<String> {
        report.annual.into_iter().map(|row| row.payee).collect()
    };
    assert_eq!(payees(subscriptions(&books, None)), ["Seed Club"]);
    assert_eq!(payees(subscriptions(&books, Some("garden"))), ["Seed Club"]);
}

// ---------------------------------------------------------------------------
// Startup metrics
// ---------------------------------------------------------------------------

fn metrics(journal: &Journal, query: Option<&str>) -> SaasReport {
    let scope = query.map(|query| scope(journal, query));
    let entries = scope
        .as_ref()
        .map_or_else(|| (&journal.transactions).into(), |s| s.entries(journal));
    saas_metrics_of(
        journal,
        entries,
        &SaasOpts {
            start: "2026-01-01",
            end: TODAY,
            dims: &["segment".to_string()],
            coverage_min: COVERAGE_MIN_DEFAULT,
            top_n: 5,
            with_customer_matrix: true,
            as_of: Some(TODAY),
        },
    )
    .expect("startup metrics")
}

const STARTUP: &str = "\
account assets:bank                 ; type: C
account assets:receivable           ; type: A, kpi: receivable
account income:plan                 ; type: R, kpi: recurring
account liabilities:deferred        ; type: L, kpi: deferred-revenue
account expenses:team               ; type: X
account equity:owner                ; type: E

2025-12-01 Opening
    assets:bank                 $10,000.00
    equity:owner

";

/// Pine pays by the month, Oak has a customer tag, and the team is paid.
fn startup() -> Journal {
    let months = monthly(
        "2026-MM-01 Pine Street Studio\n    assets:receivable  $100.00\n    income:plan\n\n\
         2026-MM-02 Bill\n    assets:bank  $250.00\n    income:plan  ; customer: Oak\n\n\
         2026-MM-03 Pine Street Studio\n    assets:bank  $100.00\n    assets:receivable\n\n\
         2026-MM-20 Payday\n    expenses:team  $900.00\n    assets:bank\n\n",
    );
    journal(&format!("{STARTUP}{months}"))
}

#[test]
fn metrics_count_the_matching_postings_of_whole_transactions() {
    let books = startup();
    let whole = metrics(&books, None);
    // Income alone: the receivable that makes Pine a customer by its payee is
    // filtered out, and Pine is one still.
    let income = metrics(&books, Some("income"));
    assert_eq!(income.current.mrr, whole.current.mrr);
    assert_eq!(income.current.customers, whole.current.customers);
    assert_eq!(income.current.customers, Some(2));
    assert_eq!(income.top_customers, whole.top_customers);

    let oak = metrics(&books, Some("tag:customer=oak"));
    assert_eq!(oak.current.mrr.map(cents), Some(25_000));
    assert_eq!(oak.current.customers, Some(1));

    // Each month's money is split between a filter and its opposite.
    for (query, opposite) in [
        ("income", "not:income"),
        ("payee:pine", "not:payee:pine"),
        ("assets", "not:assets"),
    ] {
        let (a, b) = (
            metrics(&books, Some(query)),
            metrics(&books, Some(opposite)),
        );
        for ((a, b), all) in a.months.iter().zip(&b.months).zip(&whole.months) {
            let sums = |pick: fn(&ledgeline_core::reports::SaasMonth) -> Dec| {
                assert_eq!(cents(pick(a)) + cents(pick(b)), cents(pick(all)), "{query}");
            };
            sums(|m| m.mrr);
            sums(|m| m.revenue);
            sums(|m| m.cash_end);
            sums(|m| m.net_burn);
        }
    }
}

/// Money an owner moves in from the rest of the books is no less burn.
#[test]
fn moving_money_in_hides_no_burn() {
    let books = journal(
        &(monthly("2026-MM-20 Payday\n    expenses:team  $900.00\n    assets:biz:bank\n\n")
            + &monthly("2026-MM-25 Top up\n    assets:biz:bank  $900.00\n    assets:bank\n\n")),
    );
    let whole = metrics(&books, None);
    assert_eq!(cents(whole.current.net_burn), 540_000);
    let business = metrics(&books, Some(":biz: team"));
    assert_eq!(cents(business.current.net_burn), 540_000);
}

/// An account that clears billings is one by its moves to deferred revenue,
/// which a filter on income doesn't show.
#[test]
fn a_clearing_account_is_one_under_a_filter() {
    let books = journal(&format!(
        "{STARTUP}{}",
        monthly(
            "2026-MM-01 Pine Street Studio\n    assets:receivable  $1,200.00\n    income:plan  ; customer: Pine\n\n\
             2026-MM-01 Move to deferred\n    income:plan  $1,200.00\n    liabilities:deferred\n\n\
             2026-MM-28 Recognise\n    liabilities:deferred  $100.00\n    income:plan  $-100.00\n\n",
        )
    ));
    let whole = metrics(&books, None);
    let income = metrics(&books, Some("income"));
    assert_eq!(income.available, whole.available);
    assert_eq!(income.current.mrr, whole.current.mrr);
    assert_eq!(income.current.customers, whole.current.customers);
}
