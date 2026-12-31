//! The journal a filtered report opens, against hledger's `register`.
//!
//! [`JournalFilter::within`] takes the report's filter. It picks postings, so
//! the rows are the transactions `hledger reg QUERY` has a line for, and every
//! total, chart and running balance is of those lines. With an account selected
//! too, both must pick the same posting: hledger says that with `expr:`.
//!
//! As in `scope_statements.rs`, the native engine's answer is always compared,
//! and the hledger binary's with `LEDGELINE_HLEDGER_SCOPE_CHECK=1`.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::hledger::json::RegisterRow;
use ledgeline_core::report_options::{Command, interpret};
use ledgeline_core::reports::{Interval, Money};
use ledgeline_core::scope::Filter;
use ledgeline_core::view::Classes;
use ledgeline_core::view::filter::{JournalFilter, display_order, filter_positions, kept_mask};
use ledgeline_core::view::rows::haystack;
use ledgeline_core::view::running::{RunningBalance, posting_order};
use ledgeline_core::view::series::{
    ChartSpec, JournalView, line_data, pie_data, ranked_accounts, sign_table, summary,
};
use ledgeline_core::view::wire::DeclaredStyles;
use ledgeline_core::{Dec, Journal, commands, parse_journal};

const FIXTURE: &str = "scope/two-lives.journal";
const TODAY: &str = "2025-07-01";

/// A selected account (or none), the report's filter, and both as one hledger
/// query.
const CASES: [(&str, &str, &str); 16] = [
    ("", ":biz", ":biz"),
    ("", "not::biz", "not::biz"),
    ("", "tag:class=rental", "tag:class=rental"),
    ("", "tag:trip", "tag:trip"),
    ("", "payee:pine", "payee:pine"),
    ("", "cur:EUR", "cur:EUR"),
    ("", "not:cur:EUR", "not:cur:EUR"),
    ("", "zebra", "zebra"),
    (
        "assets:biz",
        "payee:pine",
        "expr:acct:'^assets:biz(:|$)' and payee:pine",
    ),
    (
        "income:biz:sales",
        "cur:EUR",
        "expr:acct:'^income:biz:sales(:|$)' and cur:EUR",
    ),
    (
        "expenses",
        "tag:class=rental",
        "expr:acct:'^expenses(:|$)' and tag:class=rental",
    ),
    (
        "expenses:food",
        "tag:class=rental",
        "expr:acct:'^expenses:food(:|$)' and tag:class=rental",
    ),
    (
        "expenses",
        "not::biz",
        "expr:acct:'^expenses(:|$)' and not :biz",
    ),
    // The card pays for the business too, on a posting that isn't its own.
    (
        "liabilities:card",
        ":biz",
        "expr:acct:'^liabilities:card(:|$)' and :biz",
    ),
    (
        "assets",
        "amt:>100",
        "expr:acct:'^assets(:|$)' and amt:>100",
    ),
    (
        "assets:bank",
        "real:",
        "expr:acct:'^assets:bank(:|$)' and real:",
    ),
];

struct Books {
    journal: Journal,
    haystacks: Vec<Box<str>>,
}

impl Books {
    fn two_lives() -> Self {
        let path = common::fixtures_dir().join(FIXTURE);
        let text = std::fs::read_to_string(&path).expect("fixture readable");
        let journal = parse_journal(&text, &path.to_string_lossy()).expect("fixture parses");
        let declared = DeclaredStyles::of(&journal);
        let haystacks = journal
            .transactions
            .iter()
            .map(|txn| haystack(txn, &declared).into_boxed_str())
            .collect();
        Self { journal, haystacks }
    }

    fn rows(&self, filter: &JournalFilter) -> Vec<u32> {
        let order = display_order(&self.journal);
        filter_positions(&self.journal, &order, Some(&self.haystacks), filter)
    }

    fn descriptions(&self, filter: &JournalFilter) -> Vec<String> {
        let mut out: Vec<String> = self
            .rows(filter)
            .into_iter()
            .map(|at| self.journal.transactions[at as usize].description.clone())
            .collect();
        out.sort();
        out
    }
}

fn filter(account: &str, search: &str, within: &str) -> JournalFilter {
    let accounts = Some(account.to_string()).filter(|account| !account.is_empty());
    JournalFilter::new(None, None, accounts, search, TODAY)
        .expect("a search the filter reads")
        .within(Filter::parse(within, TODAY).expect("a filter the engine reads"))
}

fn native(journal: &Journal, query: &str) -> Vec<RegisterRow> {
    let options = interpret(Command::Register, &[], &[query], TODAY).expect("options");
    match commands::run(&[journal], &options) {
        Ok(commands::Answer::Register(rows)) => rows,
        other => panic!("{query}: {other:?}"),
    }
}

fn real(hledger: &std::ffi::OsStr, query: &str) -> Vec<RegisterRow> {
    let mut run = std::process::Command::new(hledger);
    run.args(["--no-conf", "-f"])
        .arg(common::fixtures_dir().join(FIXTURE))
        .args(["reg", "-O", "json", query]);
    if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
        run.env("LC_ALL", "C.UTF-8");
    }
    let output = run.output().expect("hledger runs");
    assert!(
        output.status.success(),
        "{query}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("a register")
}

/// The transactions a register has lines for, by description. One whose
/// postings are dated apart is named again when another comes between them.
fn listed(register: &[RegisterRow]) -> Vec<String> {
    const DATED_APART: &str = "Transfer that takes a while";
    let mut out: Vec<String> = register
        .iter()
        .filter_map(|row| row.description.clone())
        .collect();
    out.sort();
    out.dedup_by(|a, b| a == b && a == DATED_APART);
    out
}

/// What a register's lines come to, by account.
fn posted(register: &[RegisterRow], commodity: &str) -> BTreeMap<String, f64> {
    let mut sums: BTreeMap<&str, Dec> = BTreeMap::new();
    for row in register {
        for amount in &row.posting.amount {
            if amount.commodity == commodity {
                let sum = sums.entry(&row.posting.account).or_insert_with(Dec::zero);
                *sum = sum.add(amount.quantity).expect("adds");
            }
        }
    }
    sums.into_iter()
        .filter(|(_, sum)| !sum.is_zero())
        .map(|(account, sum)| (account.to_string(), sum.floating_point()))
        .collect()
}

/// `figures`, whatever way round the charts draw them.
fn unsigned(figures: BTreeMap<String, f64>) -> BTreeMap<String, String> {
    figures
        .into_iter()
        .map(|(account, figure)| (account, format!("{:.4}", figure.abs())))
        .collect()
}

fn check(register: impl Fn(&Journal, &str) -> Vec<RegisterRow>) {
    let books = Books::two_lives();
    let journal = &books.journal;
    let classes = Classes::of(journal);
    let signs = sign_table(journal, &classes);
    let declared = DeclaredStyles::of(journal);
    let money = Money::with_rates(journal);
    let view = JournalView {
        journal,
        classes: &classes,
        signs: &signs,
        declared: &declared,
        money: &money,
        shown: None,
    };
    for (account, within, query) in CASES {
        let label = format!("{account} within {within}");
        let filter = filter(account, "", within);
        let theirs = register(journal, query);
        assert_eq!(books.descriptions(&filter), listed(&theirs), "{label}");

        let rows = books.rows(&filter);
        let summary = serde_json::to_value(summary(view, &rows, &filter)).expect("serializes");
        let used: BTreeSet<&str> = summary["commodities"]
            .as_array()
            .expect("commodities")
            .iter()
            .map(|commodity| commodity.as_str().expect("a symbol"))
            .collect();
        let theirs_used: BTreeSet<&str> = theirs
            .iter()
            .flat_map(|row| &row.posting.amount)
            .map(|amount| amount.commodity.as_str())
            .collect();
        assert_eq!(used, theirs_used, "{label}: commodities");

        for commodity in ["$", "EUR", "FUND"] {
            let want = unsigned(posted(&theirs, commodity));
            let spec = ChartSpec {
                depth: 99,
                commodity: commodity.to_string(),
                category: None,
                max: 99,
            };
            let ranked = ranked_accounts(view, &rows, &filter, &spec);
            let pie = serde_json::to_value(pie_data(view, &rows, &filter, &spec, &ranked))
                .expect("serializes");
            let pie = pie
                .as_array()
                .expect("slices")
                .iter()
                .map(|slice| {
                    (
                        slice["account"].as_str().expect("account").to_string(),
                        slice["value"].as_f64().expect("a number"),
                    )
                })
                .collect();
            assert_eq!(unsigned(pie), want, "{label}: {commodity} pie");
            let line = serde_json::to_value(line_data(
                view,
                &rows,
                &filter,
                &spec,
                Interval::Monthly,
                &ranked,
            ))
            .expect("serializes");
            let line = line
                .as_array()
                .expect("series")
                .iter()
                .map(|series| {
                    let points = series["points"].as_array().expect("points");
                    (
                        series["account"].as_str().expect("account").to_string(),
                        points
                            .iter()
                            .map(|point| point["value"].as_f64().expect("a number"))
                            .sum::<f64>(),
                    )
                })
                .filter(|(_, sum)| sum.abs() > 0.000_05)
                .collect();
            assert_eq!(unsigned(line), want, "{label}: {commodity} line");
        }
    }
}

#[test]
fn a_filtered_report_opens_the_native_engine_s_register() {
    check(native);
}

#[test]
fn a_filtered_report_opens_hledger_s_register() {
    const CHECK: &str = "LEDGELINE_HLEDGER_SCOPE_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    check(|_, query| real(&hledger, query));
}

/// A pinned balance sums the postings the filter picks, as `reg -H ACCT` with
/// the query does, not all of a transaction it picks one of.
#[test]
fn a_pinned_balance_sums_only_what_the_filter_picks() {
    let books = Books::two_lives();
    let journal = &books.journal;
    for (account, within, query) in CASES
        .into_iter()
        .filter(|(account, ..)| !account.is_empty())
    {
        let filter = filter(account, "", within).undated();
        let keep = kept_mask(journal, None, &filter);
        let running =
            RunningBalance::build_matching(journal, &posting_order(journal), account, |at| {
                keep[at.position as usize]
                    .then(|| filter.balance_posting(journal, at))
                    .flatten()
            })
            .expect("no overflow");
        let register = native(journal, query);
        for commodity in ["$", "EUR", "FUND"] {
            let ours: Vec<Dec> = running
                .entries(commodity)
                .iter()
                .map(|entry| entry.after)
                .collect();
            let theirs: Vec<Dec> = register
                .iter()
                .filter(|row| {
                    let amounts = &row.posting.amount;
                    amounts.iter().any(|amount| amount.commodity == commodity)
                })
                .map(|row| {
                    let amounts = &row.running;
                    amounts
                        .iter()
                        .find(|amount| amount.commodity == commodity)
                        .map_or_else(Dec::zero, |amount| amount.quantity)
                })
                .collect();
            assert_eq!(ours, theirs, "{account} within {within}: {commodity}");
        }
    }
}

/// The search finds transactions among the ones the report's filter picks: it
/// is not one more term of that query, which would have to match the same
/// posting.
#[test]
fn a_search_is_applied_after_the_report_s_filter() {
    let books = Books::two_lives();
    // Plain text, found in the other postings of a transaction `:biz` picks.
    assert_eq!(
        books.descriptions(&filter("", "expenses:food", ":biz")),
        ["Close the year", "Corner Shop"]
    );
    // An hledger query too.
    assert_eq!(
        books.descriptions(&filter("", "acct:expenses:food", ":biz")),
        ["Close the year", "Corner Shop"]
    );
    assert!(books.descriptions(&filter("", "salary", ":biz")).is_empty());
}

#[test]
fn an_empty_filter_is_none() {
    let plain = filter("assets", "pine", "");
    assert_eq!(
        plain,
        JournalFilter::new(None, None, ["assets".to_string()], "pine", TODAY).expect("reads")
    );
    assert_ne!(plain, filter("assets", "pine", ":biz"));
    assert_eq!(filter("", "", ":biz").undated(), filter("", "", ":biz"));
    assert!(filter("", "", ":biz").is_selective());
    assert!(!filter("assets", "", "").is_selective());
}
