//! Holdings under a filter that names stocks.
//!
//! A holding is a commodity in an account. A filter of accounts and
//! commodities keeps each one whole or leaves it out, so the row of a stock it
//! keeps in full is the row it has with no filter at all: what its sales
//! brought in, its dividends and its income are postings the filter doesn't
//! pick, and still count.
//!
//! How much of each is kept is compared with `hledger bal QUERY`. The native
//! engine's answer always, and the hledger binary's with
//! `LEDGELINE_HLEDGER_SCOPE_CHECK=1`.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::hledger::json::BalanceReport;
use ledgeline_core::holdings::{
    AccountCommodities, HoldingsReport, HoldingsScope, OtherHoldingsReport, ScopeMode,
    SeriesWindow, compute_holdings, first_holding_date, holdings_series, holdings_series_and_flows,
    other_holdings, other_holdings_series,
};
use ledgeline_core::report_options::{Command, interpret};
use ledgeline_core::reports::Interval;
use ledgeline_core::scope::Filter;
use ledgeline_core::{Dec, Journal, commands, parse_journal};

const FIXTURE: &str = "scope/brokerage.journal";
const TODAY: &str = "2025-06-01";

fn brokerage() -> Journal {
    let path = common::fixtures_dir().join(FIXTURE);
    let text = std::fs::read_to_string(&path).expect("the fixture reads");
    parse_journal(&text, &path.to_string_lossy()).expect("the fixture parses")
}

fn names(of: &[&str]) -> BTreeSet<String> {
    of.iter().map(|name| (*name).to_string()).collect()
}

/// The page with nothing typed: its account chooser and its holdings chooser.
fn chosen(accounts: &[&str], symbols: &[&str]) -> HoldingsScope {
    HoldingsScope {
        accounts: names(accounts),
        mode: ScopeMode::Include,
        as_of: TODAY.to_string(),
        gain_since: None,
        value_in: None,
        selection: names(symbols),
        return_income: Default::default(),
    }
}

/// The holdings `filter` keeps, or `None` when it picks something else.
fn kept(journal: &Journal, filter: &str) -> Option<AccountCommodities> {
    let filter = Filter::parse(filter, TODAY)
        .expect("a filter the engine reads")
        .expect("something typed");
    let picked = filter.apply(journal);
    filter
        .whole_holdings(journal, &picked)
        .map(|whole| whole.holdings)
}

/// The page with `filter` typed and nothing chosen.
fn typed(journal: &Journal, filter: &str) -> HoldingsScope {
    chosen(&[], &[]).narrowed(&kept(journal, filter).unwrap_or_else(|| panic!("{filter}")))
}

fn stocks(journal: &Journal, scope: &HoldingsScope) -> HoldingsReport {
    compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        scope,
    )
    .expect("a report")
}

fn other(journal: &Journal, scope: &HoldingsScope) -> OtherHoldingsReport {
    other_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        scope,
    )
    .expect("a report")
}

/// Every figure the page shows of `scope`: the report over all time and over a
/// window, the chart, what went in and out, and where the chart starts.
fn page(journal: &Journal, scope: &HoldingsScope) -> String {
    let since = |date: &str| HoldingsScope {
        gain_since: Some(date.to_string()),
        ..scope.clone()
    };
    let charted = holdings_series_and_flows(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        scope,
        &SeriesWindow::counted(Interval::Monthly, 6),
    )
    .expect("a series");
    format!(
        "{:#?}",
        (
            stocks(journal, scope),
            stocks(journal, &since("2025-02-28")),
            charted,
            first_holding_date(&journal.transactions, &journal.accounts, scope),
        )
    )
}

/// The symbols held, and those held once: each a filter and a chooser's choice.
const STOCKS: [(&str, &str); 5] = [
    ("cur:OAK", "OAK"),
    ("cur:OAKS", "OAKS"),
    ("cur:FERN[.]B", "FERN.B"),
    ("cur:'HARBOR 4[.]5% 2031'", "HARBOR 4.5% 2031"),
    ("cur:NORD", "NORD"),
];

#[test]
fn a_filter_for_one_stock_is_the_choosers_choice_of_it() {
    let journal = brokerage();
    for (filter, symbol) in STOCKS {
        assert_eq!(
            page(&journal, &typed(&journal, filter)),
            page(&journal, &chosen(&[], &[symbol])),
            "{filter}"
        );
    }
}

/// Its gain, income and realised gain with it, and the totals are its own.
#[test]
fn a_stocks_row_is_the_one_it_has_unfiltered() {
    let journal = brokerage();
    for since in [None, Some("2025-02-28")] {
        let at = |scope: HoldingsScope| HoldingsScope {
            gain_since: since.map(str::to_string),
            ..scope
        };
        let whole = stocks(&journal, &at(chosen(&[], &[])));
        let mut found = 0;
        for (filter, symbol) in STOCKS {
            let alone = stocks(&journal, &at(typed(&journal, filter)));
            let row: Vec<_> = whole
                .holdings
                .iter()
                .filter(|held| held.symbol == symbol)
                .cloned()
                .collect();
            let closed: Vec<_> = whole
                .closed
                .iter()
                .filter(|gone| gone.symbol == symbol)
                .cloned()
                .collect();
            assert_eq!(alone.holdings, row, "{filter} since {since:?}");
            assert_eq!(alone.closed, closed, "{filter} since {since:?}");
            found += row.len() + closed.len();
        }
        assert_eq!(found, 5, "four held and one closed");
    }
}

/// What a sale brought in and what bought shares are on postings the filter
/// doesn't pick: cash, and a dividend that isn't new money.
#[test]
fn the_rest_of_a_stocks_transactions_still_counts() {
    let journal = brokerage();
    let scope = typed(&journal, "cur:OAK");
    let oak = &stocks(&journal, &scope).holdings[0];
    assert!(oak.realised.expect("known").mantissa > 0, "sold at a gain");
    let series = holdings_series(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope,
        &SeriesWindow::counted(Interval::Monthly, 6),
    )
    .expect("a series");
    let flows: Vec<Dec> = series.points.iter().map(|point| point.flow).collect();
    // February's shares came from the dividend. In March 40 were sold for $520
    // and 20 bought for $260.
    assert_eq!(flows[1], Dec::zero(), "a dividend is not new money");
    assert_eq!(flows[2], Dec::new(-260, 0));
}

/// Accounts and stocks together, and the page's two choosers set to the same.
#[test]
fn a_stock_in_some_accounts_is_both_choosers_at_once() {
    let journal = brokerage();
    for (filter, accounts, symbols) in [
        (
            "broker:joint cur:OAK",
            &["assets:broker:joint"][..],
            &["OAK"][..],
        ),
        ("cur:OAK tag:side=work", &["assets:biz:broker"], &["OAK"]),
        (
            "cur:(OAK|FERN[.]B) :biz",
            &["assets:biz"],
            &["OAK", "FERN.B"],
        ),
        ("cur:OAK not::biz", &["assets:broker"], &["OAK"]),
        (
            "cur:OAKS? retirement",
            &["assets:broker:retirement"],
            &["OAK"],
        ),
        ("type:A cur:NORD", &[], &["NORD"]),
        ("tag:sector=bonds", &[], &["HARBOR 4.5% 2031"]),
        ("tag:sector=wood :biz", &["assets:biz"], &["OAK", "FERN.B"]),
        (
            "not:cur:OAK not:cur:NORD",
            &[],
            &["OAKS", "FERN.B", "HARBOR 4.5% 2031"],
        ),
    ] {
        assert_eq!(
            page(&journal, &typed(&journal, filter)),
            page(&journal, &chosen(accounts, symbols)),
            "{filter}"
        );
    }
}

/// `or` can keep different stocks in different accounts, which no two choosers
/// can: the totals are those of the holdings kept.
#[test]
fn or_keeps_different_stocks_in_different_accounts() {
    let journal = brokerage();
    let filter = "\"expr:(cur:OAK and acct:retirement) or (cur:FERN[.]B and acct::biz)\"";
    let either = stocks(&journal, &typed(&journal, filter));
    let units: Vec<(&str, Dec)> = either
        .holdings
        .iter()
        .map(|held| (held.symbol.as_str(), held.shares))
        .collect();
    assert_eq!(
        units,
        [("FERN.B", Dec::new(20, 0)), ("OAK", Dec::new(41, 0))]
    );
    let value = |accounts: &[&str], symbol: &str| {
        stocks(&journal, &chosen(accounts, &[symbol]))
            .totals
            .market_value
    };
    assert_eq!(
        either.totals.market_value,
        value(&["assets:broker:retirement"], "OAK")
            .add(value(&["assets:biz"], "FERN.B"))
            .expect("adds")
    );
}

/// One entry's payee, tag or amount says nothing of a holding.
#[test]
fn a_filter_of_single_entries_picks_no_holdings() {
    let journal = brokerage();
    for filter in [
        "payee:oakhurst",
        "desc:timber",
        "cur:OAK desc:timber",
        "\"expr:cur:OAK or payee:oakhurst\"",
        "cur:OAK amt:>10",
        "cur:OAK status:*",
    ] {
        assert_eq!(kept(&journal, filter), None, "{filter}");
    }
}

/// Every filter compared with hledger: the text typed, and hledger's words.
const QUERIES: [(&str, &[&str]); 19] = [
    ("cur:OAK", &["cur:OAK"]),
    ("cur:oak", &["cur:oak"]),
    ("cur:OAK.*", &["cur:OAK.*"]),
    ("cur:FERN[.]B", &["cur:FERN[.]B"]),
    ("cur:'HARBOR 4[.]5% 2031'", &["cur:HARBOR 4[.]5% 2031"]),
    ("cur:€", &["cur:€"]),
    ("cur:[$]", &["cur:[$]"]),
    ("not:cur:OAK", &["not:cur:OAK"]),
    ("not:cur:[$]", &["not:cur:[$]"]),
    ("cur:(OAK|NORD)", &["cur:(OAK|NORD)"]),
    // Two of them ask one amount to be in both.
    ("cur:OAK cur:NORD", &["cur:OAK", "cur:NORD"]),
    ("cur:OAK joint", &["cur:OAK", "joint"]),
    ("cur:OAK joint trust", &["cur:OAK", "joint", "trust"]),
    ("cur:OAK not::biz", &["cur:OAK", "not::biz"]),
    ("type:A cur:€", &["type:A", "cur:€"]),
    (
        "tag:plan=retirement cur:OAK",
        &["tag:plan=retirement", "cur:OAK"],
    ),
    ("tag:sector=wood", &["tag:sector=wood"]),
    (
        "not:tag:sector=wood broker",
        &["not:tag:sector=wood", "broker"],
    ),
    (
        "\"expr:(cur:OAK and acct:retirement) or (cur:FERN[.]B and acct::biz)\"",
        &["expr:(cur:OAK and acct:retirement) or (cur:FERN[.]B and acct::biz)"],
    ),
];

fn native(journal: &Journal, query: &[&str]) -> BalanceReport {
    let options = interpret(Command::Balance, &[], query, TODAY).expect("options");
    match commands::run(&[journal], &options) {
        Ok(commands::Answer::Balance(report)) => report,
        other => panic!("{query:?}: {other:?}"),
    }
}

fn real(hledger: &std::ffi::OsStr, query: &[&str]) -> BalanceReport {
    let mut run = std::process::Command::new(hledger);
    run.args(["--no-conf", "-f"])
        .arg(common::fixtures_dir().join(FIXTURE))
        .args(["bal", "-O", "json"])
        .args(query);
    if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
        run.env("LC_ALL", "C.UTF-8");
    }
    let output = run.output().expect("hledger runs");
    assert!(
        output.status.success(),
        "{query:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("a balance report")
}

/// What is held of each commodity in the accounts of one tab.
type Held = BTreeMap<String, Dec>;

fn held_of<'a>(amounts: impl Iterator<Item = (&'a str, Dec)>) -> Held {
    let mut held = Held::new();
    for (commodity, quantity) in amounts {
        let sum = held.entry(commodity.to_string()).or_insert_with(Dec::zero);
        *sum = sum.add(quantity).expect("adds");
    }
    held.retain(|_, sum| !sum.is_zero());
    held
}

fn check(balance: impl Fn(&Journal, &[&str]) -> BalanceReport) {
    let journal = brokerage();
    let not_stocks = ["assets:cabin", "assets:drawer"];
    let mut empty = 0;
    for (filter, query) in QUERIES {
        let scope = typed(&journal, filter);
        let theirs = balance(&journal, query);
        let of = |within: &dyn Fn(&str, &str) -> bool| {
            held_of(theirs.rows.iter().flat_map(|row| {
                row.amounts
                    .iter()
                    .filter(|amount| within(&row.name, &amount.commodity))
                    .map(|amount| (amount.commodity.as_str(), amount.quantity))
            }))
        };
        let report = stocks(&journal, &scope);
        let ours = held_of(
            report
                .holdings
                .iter()
                .map(|held| (held.symbol.as_str(), held.shares)),
        );
        let shares = of(&|account, commodity| {
            account.contains(":broker") && !["$", "€"].contains(&commodity)
        });
        assert_eq!(ours, shares, "{filter}: shares");

        let ours = held_of(
            other(&journal, &scope)
                .holdings
                .iter()
                .flat_map(|row| row.commodities.iter())
                .map(|(commodity, quantity)| (commodity.0.as_str(), *quantity)),
        );
        let things = of(&|account, _| not_stocks.contains(&account));
        assert_eq!(ours, things, "{filter}: other");
        empty += usize::from(shares.is_empty() && things.is_empty());
    }
    assert_eq!(empty, 1, "every other query compares something");
}

#[test]
fn what_is_held_is_what_hledger_balances() {
    check(native);
}

#[test]
fn what_is_held_is_what_the_hledger_binary_balances() {
    if std::env::var_os("LEDGELINE_HLEDGER_SCOPE_CHECK").is_none() {
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER")
        .unwrap_or_else(|| std::ffi::OsString::from("hledger"));
    check(|_, query| real(&hledger, query));
}

/// The Other tab counts what a row holds of the commodities kept, at every
/// date and in the totals.
#[test]
fn other_holdings_follow_a_commodity_too() {
    let journal = brokerage();
    let window = SeriesWindow::counted(Interval::Monthly, 6);
    for filter in ["cur:€", "not:cur:€", "cur:[$] drawer"] {
        let scope = typed(&journal, filter);
        let report = other(&journal, &scope);
        let series = other_holdings_series(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &scope,
            &window,
        )
        .expect("a series");
        let last = series.points.last().expect("a point");
        assert_eq!(last.market_value, report.totals.value, "{filter}");
        assert_ne!(last.market_value, Dec::zero(), "{filter}");
    }
    let part = |filter: &str| other(&journal, &typed(&journal, filter)).totals.value;
    assert_eq!(
        part("cur:€").add(part("not:cur:€")).expect("adds"),
        other(&journal, &chosen(&[], &[])).totals.value,
        "a filter and its opposite are all of it"
    );
}
