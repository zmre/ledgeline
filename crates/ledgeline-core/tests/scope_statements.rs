//! The balance sheet, the income statement and the statement of cash flows
//! under a filter ([`ledgeline_core::scope`]).
//!
//! hledger is the reference: `bs`, `is` and `cf` with the same query, over
//! `fixtures/scope/two-lives.journal`. Every figure is always compared with the
//! native engine's answer to those commands, itself held to hledger's
//! committed ones, and, with `LEDGELINE_HLEDGER_SCOPE_CHECK=1` (set by `just
//! hledger-checks`), with the hledger binary's (`LEDGELINE_HLEDGER`, else
//! `hledger` on `PATH`).
//!
//! What hledger does not print, the line for the rest of the books, is held to
//! what it is for: the sheet ties, and the two statements agree about it.

mod common;

use std::collections::BTreeMap;

use ledgeline_core::hledger::json;
use ledgeline_core::report_options::{Command, FlagUse, flags, interpret};
use ledgeline_core::reports::outline::OutlineKind;
use ledgeline_core::reports::{
    AccountReport, AccountReportOpts, AccountTypes, BalanceSheetReport, BsSectionKind,
    CashFlowStatement, CfOpts, CfTags, Conversion, FlowGraph, FlowOpts, FlowReport,
    IncomeStatementReport, Interval, IsOpts, MixedAmount, NetWorthOpts, PeriodReport,
    REST_OF_BOOKS_GROUP, RETAINED_EARNINGS_GROUP, RangeGoals, Reading, ReportPrices,
    STARTING_BALANCES_GROUP, ShowIn, StatementShape, VALUATION_ADJUSTMENT_GROUP, Valuation,
    account_report_converted, balance_sheet_converted, cash_flow_statement_converted,
    income_statement_columns_converted, income_statement_converted,
    income_statement_flows_converted, net_worth_converted, range_goals,
};
use ledgeline_core::scope::{Entries, Filter, Scope};
use ledgeline_core::{Dec, Journal, commands, parse_journal};
use proptest::prelude::*;

const FIXTURE: &str = "scope/two-lives.journal";
const TODAY: &str = "2025-07-01";

fn two_lives() -> Journal {
    let path = common::fixtures_dir().join(FIXTURE);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

fn scope(journal: &Journal, query: &str) -> Scope {
    Filter::parse(query, TODAY)
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .expect("a filter")
        .apply(journal)
}

fn sheet(
    journal: &Journal,
    entries: Entries<'_>,
    as_of: &str,
    conversion: &Conversion,
) -> BalanceSheetReport {
    let shape = StatementShape::of(journal);
    balance_sheet_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        as_of,
        None,
        &shape.declared,
        &shape.bs_groups,
        &shape.bs_terms,
    )
    .expect("balance sheet")
    .report
}

fn income(
    journal: &Journal,
    entries: Entries<'_>,
    from: &str,
    to: &str,
    conversion: &Conversion,
) -> IncomeStatementReport {
    let shape = StatementShape::of(journal);
    income_statement_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        &IsOpts {
            from,
            to,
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
    .expect("income statement")
    .report
}

fn flows(
    journal: &Journal,
    entries: Entries<'_>,
    from: &str,
    to: &str,
    interval: Option<Interval>,
    conversion: &Conversion,
) -> CashFlowStatement {
    cash_flow_statement_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        &CfOpts {
            from,
            to,
            interval,
            depth: 9,
        },
        &CfTags::from_journal(journal),
    )
    .expect("cash flow")
    .report
}

/// `a − b`.
fn accounts(
    journal: &Journal,
    entries: Entries<'_>,
    from: &str,
    to: &str,
    conversion: &Conversion,
) -> AccountReport {
    account_report_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        &AccountReportOpts {
            from,
            to,
            interval: None,
            depth: 9,
            known: None,
            types: &AccountTypes::from_declared(StatementShape::of(journal).declared),
        },
    )
    .expect("accounts")
    .report
}

/// Net worth at the ends of the four quarters to `end`.
fn net_worth(
    journal: &Journal,
    entries: Entries<'_>,
    end: &str,
    conversion: &Conversion,
) -> PeriodReport {
    net_worth_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        conversion,
        &NetWorthOpts {
            end,
            interval: Interval::Quarterly,
            count: 4,
            depth: 9,
            value_in: None,
            declared: &StatementShape::of(journal).declared,
        },
    )
    .expect("net worth")
    .report
}

fn less(a: &MixedAmount, b: &MixedAmount) -> MixedAmount {
    a.ma_add(&b.ma_neg().expect("negates")).expect("adds")
}

/// An equity line of `sheet`, zero when it isn't there.
fn equity(sheet: &BalanceSheetReport, name: &str) -> MixedAmount {
    sheet.sections[2]
        .groups
        .iter()
        .find(|group| group.name == name)
        .map(|group| group.total.clone())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// One shape for the three statements, ours and hledger's
// ---------------------------------------------------------------------------

/// Each account's figure, `SECTION account`, signed as the statement shows it.
/// Zero lines are left out: hledger hides them, and ours are display.
type Figures = BTreeMap<String, BTreeMap<String, Dec>>;

fn note(into: &mut Figures, section: &str, account: &str, amount: &MixedAmount) {
    let amounts: BTreeMap<String, Dec> = amount
        .iter()
        // hledger's JSON has at most ten places.
        .map(|(commodity, quantity)| (commodity.0.clone(), quantity.rounded_even(10).normalized()))
        .filter(|(_, quantity)| !quantity.is_zero())
        .collect();
    if !amounts.is_empty() {
        let clash = into.insert(format!("{section} {account}"), amounts);
        assert!(clash.is_none(), "{account} is on two lines");
    }
}

fn sum_of(amounts: &[json::Amount]) -> MixedAmount {
    let mut sum = MixedAmount::new();
    for each in amounts {
        let commodity = ledgeline_core::model::Commodity(each.commodity.clone());
        sum.accumulate(&commodity, each.quantity).expect("adds");
    }
    sum
}

fn hledger_figures(report: &json::CompoundReport) -> Figures {
    let mut out = Figures::new();
    for part in &report.subreports {
        for row in &part.report.rows {
            let account = row.name.as_deref().expect("a row's account");
            note(&mut out, &part.title, account, &sum_of(&row.total));
        }
    }
    out
}

/// Every account with what is in the ones below it, from the rows of a flat
/// `balance` that are `shown`.
fn hledger_balances(report: &json::BalanceReport, shown: impl Fn(&str) -> bool) -> Figures {
    let mut sums: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    for row in report.rows.iter().filter(|row| shown(&row.name)) {
        let ancestors = row.name.match_indices(':').map(|(at, _)| &row.name[..at]);
        for account in ancestors.chain([row.name.as_str()]) {
            let sum = sums.entry(account).or_default();
            *sum = sum.ma_add(&sum_of(&row.amounts)).expect("adds");
        }
    }
    let mut out = Figures::new();
    for (account, sum) in sums {
        note(&mut out, "Accounts", account, &sum);
    }
    out
}

/// Whether the fixture's `account` is an asset or a liability.
fn is_held(account: &str) -> bool {
    ["assets", "liabilities", "budget"].contains(&account.split(':').next().unwrap_or_default())
}

/// One report to compare: hledger's arguments and dates, `to` inclusive.
#[derive(Clone, Copy)]
struct Asked<'a> {
    /// hledger's command, or [`HELD`].
    command: &'a str,
    from: Option<&'a str>,
    to: &'a str,
    basis: Basis,
}

/// `balance --historical`, of the assets and liabilities: what the Accounts
/// report and net worth show of them.
const HELD: &str = "bal -H";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Basis {
    AsRecorded,
    Cost,
    /// In dollars at the end (balances) or on each posting's date (flows).
    Dollars,
}

impl Asked<'_> {
    fn conversion(self) -> Conversion {
        match self.basis {
            Basis::AsRecorded => Conversion::default(),
            Basis::Cost => Conversion {
                at_cost: true,
                ..Conversion::default()
            },
            Basis::Dollars => Conversion {
                show_in: ShowIn::In(ledgeline_core::model::Commodity("$".to_string())),
                ..Conversion::default()
            },
        }
    }

    fn flags(self) -> Vec<String> {
        let end = ledgeline_core::reports::periods::add_days(self.to, 1);
        let mut out: Vec<String> = self
            .from
            .map(|from| format!("--begin={from}"))
            .into_iter()
            .collect();
        out.push(format!("--end={end}"));
        if self.command.starts_with("bal") {
            out.push("--flat".to_string());
        }
        if self.command == HELD {
            out.push("--historical".to_string());
        }
        match (self.basis, self.command) {
            (Basis::AsRecorded, _) => {}
            (Basis::Cost, _) => out.push("--cost".to_string()),
            (Basis::Dollars, "is") => out.extend([
                "--value=then,$".to_string(),
                "--infer-market-prices".to_string(),
            ]),
            (Basis::Dollars, _) => out.extend([
                "--value=end,$".to_string(),
                "--infer-market-prices".to_string(),
            ]),
        }
        out
    }

    fn ours(self, journal: &Journal, entries: Entries<'_>) -> Figures {
        let conversion = self.conversion();
        let from = self.from.unwrap_or("0001-01-01");
        let mut out = Figures::new();
        match self.command {
            "bs" => {
                for section in &sheet(journal, entries, self.to, &conversion).sections {
                    let title = match section.kind {
                        BsSectionKind::Assets => "Assets",
                        BsSectionKind::Liabilities => "Liabilities",
                        // Not on hledger's `bs`.
                        BsSectionKind::Equity => continue,
                    };
                    for (account, amount) in section.groups.iter().flat_map(|g| &g.members) {
                        note(&mut out, title, account, amount);
                    }
                }
            }
            "is" => {
                for section in &income(journal, entries, from, self.to, &conversion).sections {
                    let title = match section.title.as_str() {
                        "Revenue" => "Revenues",
                        other => other,
                    };
                    for row in section.groups.iter().flat_map(|group| &group.rows) {
                        if row.kind != OutlineKind::Heading {
                            note(&mut out, title, &row.account, &row.amounts.current);
                        }
                    }
                }
            }
            "cf" => {
                let report = flows(journal, entries, from, self.to, None, &conversion);
                for row in report.cash.iter().flat_map(|line| &line.rows) {
                    if row.kind != OutlineKind::Heading {
                        note(
                            &mut out,
                            "Cash flows",
                            &row.account,
                            &less(&row.ending.total, &row.beginning.total),
                        );
                    }
                }
            }
            "bal" => {
                for row in accounts(journal, entries, from, self.to, &conversion)
                    .sections
                    .iter()
                    .flat_map(|section| &section.rows)
                {
                    note(&mut out, "Accounts", &row.account, &row.summary);
                }
            }
            HELD => {
                for row in accounts(journal, entries, from, self.to, &conversion)
                    .sections
                    .iter()
                    .filter(|section| section.reading == Reading::Balance)
                    .flat_map(|section| &section.rows)
                {
                    note(&mut out, "Accounts", &row.account, &row.values[0]);
                }
            }
            other => panic!("{other}"),
        }
        out
    }

    /// The command's word, without what [`Self::flags`] adds.
    fn word(self) -> &'static str {
        match self.command {
            "bs" => "balancesheet",
            "is" => "incomestatement",
            "cf" => "cashflow",
            _ => "balance",
        }
    }

    /// Whether hledger's row for `account` is one [`Self::ours`] shows.
    fn shows(self, account: &str) -> bool {
        self.command != HELD || is_held(account)
    }

    /// The native engine's `hledger COMMAND FLAGS QUERY`.
    fn native(self, journal: &Journal, query: &[&str]) -> Figures {
        let command = Command::from_word(self.word()).expect("a command");
        let flags: Vec<FlagUse> = self
            .flags()
            .iter()
            .map(|word| {
                let long = word.trim_start_matches("--");
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (long, None),
                };
                FlagUse {
                    flag: flags::by_long(name).expect("a known flag"),
                    value,
                }
            })
            .collect();
        let options = interpret(command, &flags, query, TODAY).expect("options");
        match commands::run(&[journal], &options) {
            Ok(commands::Answer::Compound(report)) => hledger_figures(&report),
            Ok(commands::Answer::Balance(report)) => {
                hledger_balances(&report, |account| self.shows(account))
            }
            other => panic!("{query:?}: {other:?}"),
        }
    }

    /// The hledger binary's.
    fn real(self, hledger: &std::ffi::OsStr, query: &[&str]) -> Figures {
        let mut run = std::process::Command::new(hledger);
        run.args(["--no-conf", "-f"])
            .arg(common::fixtures_dir().join(FIXTURE))
            .arg(self.word())
            .args(self.flags())
            .args(["-O", "json"])
            .args(query);
        if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
            run.env("LC_ALL", "C.UTF-8");
        }
        let output = run.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {} {query:?}: {}",
            self.command,
            String::from_utf8_lossy(&output.stderr)
        );
        if self.command.starts_with("bal") {
            let report = serde_json::from_slice(&output.stdout).expect("a balance report");
            return hledger_balances(&report, |account| self.shows(account));
        }
        hledger_figures(&serde_json::from_slice(&output.stdout).expect("a compound report"))
    }
}

/// The queries compared: the text typed, and the words a shell passes hledger
/// for it.
const QUERIES: [(&str, &[&str]); 30] = [
    (":biz", &[":biz"]),
    ("not::biz", &["not::biz"]),
    ("biz", &["biz"]),
    (
        "assets:biz liabilities:biz",
        &["assets:biz", "liabilities:biz"],
    ),
    ("checking", &["checking"]),
    ("tag:class=rental", &["tag:class=rental"]),
    ("not:tag:class", &["not:tag:class"]),
    ("tag:trip", &["tag:trip"]),
    ("tag:closing", &["tag:closing"]),
    ("not:tag:closing", &["not:tag:closing"]),
    (":biz not:tag:closing", &[":biz", "not:tag:closing"]),
    ("payee:pine", &["payee:pine"]),
    ("payee:'pine street'", &["payee:pine street"]),
    ("not:payee:pine", &["not:payee:pine"]),
    ("desc:owner", &["desc:owner"]),
    ("note:logo", &["note:logo"]),
    ("code:INV", &["code:INV"]),
    ("type:A", &["type:A"]),
    ("type:C", &["type:C"]),
    ("type:RX", &["type:RX"]),
    ("type:E", &["type:E"]),
    ("status:*", &["status:*"]),
    ("status:!", &["status:!"]),
    ("real:", &["real:"]),
    ("cur:EUR", &["cur:EUR"]),
    ("not:cur:EUR", &["not:cur:EUR"]),
    ("amt:>100", &["amt:>100"]),
    (
        "expr:'(:biz or tag:class=rental) and not payee:pine'",
        &["expr:(:biz or tag:class=rental) and not payee:pine"],
    ),
    ("any:'expenses:food'", &["any:expenses:food"]),
    ("zebra", &["zebra"]),
];

/// The statements each is compared on: before the year is closed, at its
/// close, after it, and across a transfer whose legs are dated apart.
fn statements() -> Vec<Asked<'static>> {
    let spans = [
        (None, "2024-12-30"),
        (None, "2024-12-31"),
        (None, "2025-06-30"),
        (Some("2024-01-01"), "2024-06-30"),
        (Some("2024-07-01"), "2024-12-31"),
        (Some("2025-01-01"), "2025-06-30"),
    ];
    let mut out = Vec::new();
    for command in ["bs", "is", "cf", "bal", HELD] {
        for (from, to) in spans {
            // A balance sheet is of a day, from the beginning.
            if command == "bs" && from.is_some() {
                continue;
            }
            for basis in [Basis::AsRecorded, Basis::Cost, Basis::Dollars] {
                // Valued, the two answer different questions with or without a
                // filter: hledger values the change in each account, the
                // statement values the balances on either side of it.
                if ["cf", "bal"].contains(&command) && basis == Basis::Dollars {
                    continue;
                }
                out.push(Asked {
                    command,
                    from,
                    to,
                    basis,
                });
            }
        }
    }
    out
}

/// `Err` naming every account whose figure differs.
fn same(ours: &Figures, theirs: &Figures) -> Result<(), String> {
    let accounts: std::collections::BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
    let wrong: Vec<String> = accounts
        .into_iter()
        .filter(|account| ours.get(*account) != theirs.get(*account))
        .map(|account| {
            format!(
                "{account}: ours {:?}, hledger {:?}",
                ours.get(account),
                theirs.get(account)
            )
        })
        .collect();
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n    "))
    }
}

/// Every difference between our statements and `theirs`, over every query.
///
/// `theirs` is `None` for a statement it can't be asked for.
fn differences(theirs: impl Fn(Asked<'_>, &[&str]) -> Option<Figures>) -> Vec<String> {
    let journal = two_lives();
    let mut out = Vec::new();
    let mut compared = 0;
    for (text, words) in QUERIES {
        let scope = scope(&journal, text);
        for asked in statements() {
            let Some(theirs) = theirs(asked, words) else {
                continue;
            };
            let ours = asked.ours(&journal, scope.entries(&journal));
            compared += ours.len();
            if let Err(why) = same(&ours, &theirs) {
                out.push(format!(
                    "{} {} {text}\n    {why}",
                    asked.command,
                    asked.flags().join(" ")
                ));
            }
        }
    }
    // Agreeing about nothing would prove nothing.
    assert!(compared > 6000, "only {compared} figures compared");
    out
}

#[test]
fn every_figure_is_the_native_engine_s() {
    let journal = two_lives();
    // It takes prices from `P` directives only.
    let wrong = differences(|asked, query| {
        (asked.basis != Basis::Dollars).then(|| asked.native(&journal, query))
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_figure_is_hledger_s() {
    const CHECK: &str = "LEDGELINE_HLEDGER_SCOPE_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let wrong = differences(|asked, query| Some(asked.real(&hledger, query)));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The comparison notices a posting on the wrong side.
#[test]
fn a_different_filter_is_a_difference() {
    let journal = two_lives();
    let asked = Asked {
        command: "bs",
        from: None,
        to: "2025-06-30",
        basis: Basis::AsRecorded,
    };
    let ours = asked.ours(&journal, scope(&journal, ":biz").entries(&journal));
    assert!(same(&ours, &asked.native(&journal, &["not::biz"])).is_err());
}

// ---------------------------------------------------------------------------
// What hledger doesn't print
// ---------------------------------------------------------------------------

/// The figures of the worked example, by hand.
#[test]
fn the_business_sheet_ties_with_the_line_for_the_rest_of_the_books() {
    let journal = two_lives();
    let business = scope(&journal, ":biz");
    let as_recorded = Conversion::default();
    // Before the close: $2,205.00 and EUR 30.00 of sales, less $67.90 of
    // hosting. It opened with $1,000.00. From the rest: $300.00 in, $450.00
    // out, the $60.00 card paid, $7.90 on the household card, and $500.00 moved
    // in.
    for (as_of, profit) in [
        ("2024-12-30", [("$", 213_710), ("EUR", 3_000)]),
        // Closing the year must not take the profit away.
        ("2024-12-31", [("$", 213_710), ("EUR", 3_000)]),
        // $800.00 more of sales, $40.00 refunded.
        ("2025-06-30", [("$", 289_710), ("EUR", 3_000)]),
    ] {
        let sheet = sheet(&journal, business.entries(&journal), as_of, &as_recorded);
        assert!(sheet.check.is_zero(), "{as_of}: {:?}", sheet.check);
        let expected = |amounts: &[(&str, i128)]| {
            amounts.iter().fold(MixedAmount::new(), |sum, (symbol, n)| {
                let commodity = ledgeline_core::model::Commodity((*symbol).to_string());
                sum.ma_add(&MixedAmount::single(commodity, Dec::new(*n, 2)))
                    .expect("adds")
            })
        };
        assert_eq!(
            equity(&sheet, STARTING_BALANCES_GROUP),
            expected(&[("$", 100_000)]),
            "{as_of}"
        );
        assert_eq!(
            equity(&sheet, REST_OF_BOOKS_GROUP),
            expected(&[("$", 41_790)]),
            "{as_of}"
        );
        assert_eq!(
            equity(&sheet, RETAINED_EARNINGS_GROUP),
            expected(&profit),
            "{as_of}"
        );
    }
}

/// What kind of account one is comes from the whole books: a brokerage stays an
/// investment under a filter that leaves only its dollars.
#[test]
fn a_filter_moves_no_account_to_another_group() {
    let journal = parse_journal(
        "\
P 2024-01-02 FUND $20.00

2024-01-02 Buy the fund
    assets:northlight          10 FUND @ $20.00
    assets:bank:checking

2024-02-01 Northlight | dividend
    assets:northlight          $15.00
    income:dividends

2024-03-01 Northlight | cash moved in
    assets:northlight         $100.00
    assets:bank:checking
",
        "inline.journal",
    )
    .expect("parses");
    let as_recorded = Conversion::default();
    let group_of = |entries: Entries<'_>| {
        sheet(&journal, entries, "2024-12-31", &as_recorded).sections[0]
            .groups
            .iter()
            .find(|group| {
                group
                    .members
                    .iter()
                    .any(|(account, _)| account == "assets:northlight")
            })
            .map(|group| group.name.clone())
    };
    let section_of = |entries: Entries<'_>| {
        flows(
            &journal,
            entries,
            "2024-01-01",
            "2024-12-31",
            None,
            &as_recorded,
        )
        .sections
        .into_iter()
        .find(|section| {
            section.lines.iter().any(|line| {
                line.rows
                    .iter()
                    .any(|row| row.account == "assets:northlight")
            })
        })
        .map(|section| section.kind)
    };
    let whole = || Entries::from(&journal.transactions);
    let dollars = scope(&journal, "payee:northlight");
    let filtered = || dollars.entries(&journal);
    assert!(group_of(whole()).is_some() && section_of(whole()).is_some());
    assert_eq!(group_of(filtered()), group_of(whole()));
    assert_eq!(section_of(filtered()), section_of(whole()));
}

/// Net worth is what the accounts hold, in money: the figures hledger is asked
/// for above.
#[test]
fn net_worth_is_what_the_accounts_hold() {
    let journal = two_lives();
    let mut compared = 0;
    for (text, _) in QUERIES {
        let scope = scope(&journal, text);
        for to in ["2024-12-31", "2025-06-30"] {
            let entries = scope.entries(&journal);
            let held = Asked {
                command: HELD,
                from: None,
                to,
                basis: Basis::Dollars,
            }
            .ours(&journal, entries);
            let mut worth = Figures::new();
            for row in &net_worth(&journal, entries, to, &conversion(Basis::Dollars)).rows {
                let now = row.values.last().expect("a quarter");
                note(&mut worth, "Accounts", &row.account, now);
            }
            compared += worth.len();
            assert_eq!(worth, held, "{text} at {to}");
        }
    }
    assert!(compared > 100, "only {compared} figures compared");
}

/// Books where a line's name depends on what else is in its box, and the
/// expense box's title on what other boxes there are.
const NAMED: &str = "\
account assets:bank               ; type: C
account expenses:tax              ; issection: tax
account expenses:home:groceries   ; type: X

~ monthly
    expenses:car:fuel              $40.00
    expenses:home:groceries       $300.00
    assets:bank

2026-01-05 Salary
    assets:bank                 $1,000.00
    income:work:pay

2026-01-06 Corner Shop
    expenses:home:groceries        $30.00
    expenses:home:repairs          $20.00
    assets:bank

2026-01-07 Harbour Garage
    expenses:car:repairs           $90.00
    assets:bank

2026-01-08 Tax office
    expenses:tax                   $50.00
    assets:bank
";

/// Each account's box and line on an income statement, headings left out.
fn names<A>(report: &IncomeStatementReport<A>) -> BTreeMap<String, (String, String)> {
    report
        .sections
        .iter()
        .flat_map(|section| section.groups.iter().map(move |group| (section, group)))
        .flat_map(|(section, group)| {
            group
                .rows
                .iter()
                .filter(|row| row.kind != OutlineKind::Heading)
                .map(move |row| {
                    (
                        row.account.clone(),
                        (section.title.clone(), group.name.clone()),
                    )
                })
        })
        .collect()
}

#[test]
fn a_filter_renames_no_line_of_an_income_statement() {
    let journal = parse_journal(NAMED, "inline.journal").expect("parses");
    let shape = StatementShape::of(&journal);
    let prices = ReportPrices::of(&journal).expect("prices");
    let goals = range_goals(
        &journal.periodic_transactions,
        Some("2026-01-05"),
        "2026-01-01",
        "2026-01-31",
    )
    .expect("goals");
    let one = |entries: Entries<'_>, budget: Option<&RangeGoals>| {
        let opts = IsOpts {
            from: "2026-01-01",
            to: "2026-01-31",
            value: Valuation::None,
            value_in: None,
            compare: true,
            depth: None,
            names: &shape.names,
            budget,
        };
        let converted = income_statement_converted(
            entries,
            &prices,
            &Conversion::default(),
            &opts,
            &shape.declared,
            &shape.is_sections,
            &shape.is_groups,
        )
        .expect("statement");
        let columns = income_statement_columns_converted(
            entries,
            &prices,
            &Conversion::default(),
            &IsOpts {
                compare: false,
                ..opts
            },
            Interval::Monthly,
            &shape.declared,
            &shape.is_sections,
            &shape.is_groups,
        )
        .expect("columns");
        let of = names(&converted.report);
        assert_eq!(of, names(&columns.report));
        of
    };
    let whole = Entries::from(&journal.transactions);
    let mut seen = 0;
    for text in [
        "home",
        "car",
        "payee:garage",
        "payee:'corner shop'",
        ":groceries",
    ] {
        let filter = Filter::parse(text, TODAY)
            .expect("reads")
            .expect("a filter");
        let scope = filter.apply(&journal);
        let entries = scope.entries(&journal);
        let mut asked = vec![(one(entries, None), one(whole, None))];
        if filter.accounts_only() {
            let kept = goals.clone().only(filter.accounts(&journal));
            asked.push((one(entries, Some(&kept)), one(whole, Some(&goals))));
        }
        for (filtered, whole) in asked {
            seen += filtered.len();
            for (account, name) in filtered {
                assert_eq!(Some(&name), whole.get(&account), "{text}: {account}");
            }
        }
    }
    assert!(seen > 10, "only {seen} lines");
}

fn diagrams(journal: &Journal, entries: Entries<'_>) -> FlowReport {
    let shape = StatementShape::of(journal);
    income_statement_flows_converted(
        entries,
        &ReportPrices::of(journal).expect("prices"),
        &Conversion::default(),
        &FlowOpts {
            from: "2024-01-01",
            to: "2024-12-30",
            value_in: None,
        },
        &shape.declared,
        &shape.is_sections,
        &shape.is_groups,
    )
    .expect("diagrams")
    .report
}

/// A diagram's links, by the names at their ends.
fn links(graph: &FlowGraph) -> BTreeMap<(String, String), Dec> {
    let label = |key: &str| {
        let node = graph.nodes.iter().find(|node| node.key == key);
        node.expect("a node").label.clone()
    };
    graph
        .links
        .iter()
        .map(|link| {
            (
                (label(&link.source), label(&link.target)),
                link.value.normalized(),
            )
        })
        .collect()
}

/// One posting of a purchase is drawn to the account the whole of it was paid
/// from, though the filter doesn't match that account.
#[test]
fn a_filtered_diagram_still_says_where_the_money_came_from() {
    let journal = two_lives();
    let rental = scope(&journal, "tag:class=rental type:X");
    let drawn = diagrams(&journal, rental.entries(&journal)).outflows;
    let dollars = |cents| Dec::new(cents, 2).normalized();
    let expected = [
        // $12.00 of the shop's $62.00, and the groceries tagged on their own.
        (("Card", "Repairs"), 1_200),
        (("Card", "Food"), 2_000),
        (("Rental: Checking", "Repairs"), 15_000),
    ]
    .map(|((from, to), cents)| ((from.to_string(), to.to_string()), dollars(cents)));
    assert_eq!(links(&drawn), BTreeMap::from(expected));
    assert_eq!(drawn.total.normalized(), dollars(18_200));
    assert_eq!(drawn.section_total.normalized(), dollars(18_200));
}

/// Each link is split between a filter and its opposite.
#[test]
fn a_filter_and_its_opposite_draw_the_whole_diagram() {
    let journal = two_lives();
    let whole = diagrams(&journal, Entries::from(&journal.transactions));
    for (query, opposite) in OPPOSITES {
        let [one, other] = [query, opposite]
            .map(|text| diagrams(&journal, scope(&journal, text).entries(&journal)));
        for (one, other, whole) in [
            (&one.inflows, &other.inflows, &whole.inflows),
            (&one.outflows, &other.outflows, &whole.outflows),
        ] {
            let mut sum = links(one);
            for (ends, value) in links(other) {
                let total = sum.entry(ends).or_insert_with(Dec::zero);
                *total = total.add(value).expect("adds").normalized();
            }
            assert_eq!(sum, links(whole), "{query}");
        }
    }
}

/// Everything a filter adds is one query and its opposite, both ways round.
/// Negating `cur:` or `amt:` is not on the list: `cur:EUR` keeps the euros of a
/// posting that also holds dollars, and `not:cur:EUR` leaves that posting out
/// altogether, so in hledger, as here, some of it is in neither.
const OPPOSITES: [(&str, &str); 8] = [
    (":biz", "not::biz"),
    ("payee:pine", "not:payee:pine"),
    ("tag:class=rental", "not:tag:class=rental"),
    ("type:RX", "not:type:RX"),
    ("status:*", "not:status:*"),
    ("desc:owner", "not:desc:owner"),
    (
        ":biz not:payee:pine",
        "expr:'not (:biz and not payee:pine)'",
    ),
    ("any:'expenses:food'", "not:any:'expenses:food'"),
];

const CONVERSIONS: [Basis; 3] = [Basis::AsRecorded, Basis::Cost, Basis::Dollars];

fn conversion(basis: Basis) -> Conversion {
    Asked {
        command: "",
        from: None,
        to: "",
        basis,
    }
    .conversion()
}

/// Every figure of a balance sheet by name: the accounts in the boxes, and
/// equity's computed lines.
///
/// Two of those only add up together:
///
/// - Retained earnings and the valuation adjustment, except at cost. The profit
///   a closing entry moves is taken back as recorded, as the statement recorded
///   it, so where one side of the entry has a cost and the other doesn't, the
///   adjustment holds the difference.
/// - On `untidy` books, all of them and the `check`. With legs dated apart,
///   money can be in transit between two postings of an entry on the sheet's
///   date. The whole books don't tie by it; a filter that splits the entry has
///   it on the line its leftover goes to.
fn sheet_lines(
    sheet: &BalanceSheetReport,
    basis: Basis,
    untidy: bool,
) -> BTreeMap<String, MixedAmount> {
    let mut lines: BTreeMap<String, MixedAmount> = BTreeMap::new();
    let mut add = |name: &str, amount: &MixedAmount| {
        let line = lines.entry(name.to_string()).or_default();
        *line = line.ma_add(amount).expect("adds");
    };
    let computed = [
        RETAINED_EARNINGS_GROUP,
        VALUATION_ADJUSTMENT_GROUP,
        STARTING_BALANCES_GROUP,
        REST_OF_BOOKS_GROUP,
    ];
    for name in computed {
        let crossing = [STARTING_BALANCES_GROUP, REST_OF_BOOKS_GROUP].contains(&name);
        let earnings = !crossing && basis != Basis::Cost;
        let shown = match name {
            _ if untidy => "computed",
            _ if earnings => "earnings and adjustment",
            _ => name,
        };
        add(shown, &equity(sheet, name));
    }
    add(if untidy { "computed" } else { "check" }, &sheet.check);
    for group in sheet.sections.iter().flat_map(|section| &section.groups) {
        for (account, amount) in &group.members {
            add(account, amount);
        }
    }
    lines
}

/// Every figure of an income statement, by account.
fn income_lines(report: &IncomeStatementReport) -> BTreeMap<String, MixedAmount> {
    report
        .sections
        .iter()
        .flat_map(|section| &section.groups)
        .flat_map(|group| &group.rows)
        .filter(|row| row.kind != OutlineKind::Heading)
        .map(|row| (row.account.clone(), row.amounts.current.clone()))
        .chain([("net".to_string(), report.net_income.current.clone())])
        .collect()
}

/// Every figure of a statement of cash flows, over the whole range. On `untidy`
/// books what it is off by counts with the lines for the rest of the books and
/// starting balances, as on [`sheet_lines`].
fn flow_lines(report: &CashFlowStatement, untidy: bool) -> BTreeMap<String, MixedAmount> {
    let lines = report
        .sections
        .iter()
        .flat_map(|section| &section.lines)
        .map(|line| (line.name.clone(), line.total.total.clone()));
    let moved = less(&report.ending_cash.total, &report.beginning_cash.total);
    let gap = less(&moved, &report.net_change.total);
    let cash = report.cash.iter().flat_map(|line| {
        [
            (
                format!("{} before", line.name),
                line.beginning.total.clone(),
            ),
            (format!("{} after", line.name), line.ending.total.clone()),
        ]
    });
    let (starting, rest) = (&report.from_starting.total, &report.from_rest.total);
    let crossings = if untidy {
        let sum = [rest, &gap]
            .into_iter()
            .fold(starting.clone(), |sum, part| {
                sum.ma_add(part).expect("adds")
            });
        vec![("computed".to_string(), sum)]
    } else {
        vec![
            ("starting".to_string(), starting.clone()),
            ("rest".to_string(), rest.clone()),
            ("off by".to_string(), gap),
        ]
    };
    lines
        .chain(cash)
        .chain([
            ("net income".to_string(), report.net_income.total.clone()),
            ("exchange".to_string(), report.exchange.total.clone()),
        ])
        .chain(crossings)
        .collect()
}

/// Every figure of the Accounts report.
fn account_lines(report: &AccountReport) -> BTreeMap<String, MixedAmount> {
    report
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .flat_map(|row| {
            [
                (row.account.clone(), row.values[0].clone()),
                (format!("{} change", row.account), row.summary.clone()),
            ]
        })
        .collect()
}

/// Every figure of net worth, by account and quarter.
fn worth_lines(report: &PeriodReport) -> BTreeMap<String, MixedAmount> {
    let rows = report
        .rows
        .iter()
        .map(|row| (row.account.as_str(), &row.values))
        .chain([("net", &report.totals)]);
    rows.flat_map(|(name, values)| {
        report
            .buckets
            .iter()
            .zip(values)
            .map(move |(bucket, value)| (format!("{name} {bucket}"), value.clone()))
    })
    .collect()
}

/// `a` and `b` add up to `whole`, line by line; a line one lacks is zero.
fn adds_up(
    a: &BTreeMap<String, MixedAmount>,
    b: &BTreeMap<String, MixedAmount>,
    whole: &BTreeMap<String, MixedAmount>,
) -> Result<(), String> {
    let names: std::collections::BTreeSet<&String> =
        a.keys().chain(b.keys()).chain(whole.keys()).collect();
    let of = |lines: &BTreeMap<String, MixedAmount>, name: &String| {
        lines.get(name).cloned().unwrap_or_default()
    };
    for name in names {
        let sum = of(a, name).ma_add(&of(b, name)).expect("adds");
        if !less(&sum, &of(whole, name)).is_zero() {
            return Err(format!(
                "{name}: {:?} and {:?} are not {:?}",
                of(a, name),
                of(b, name),
                of(whole, name)
            ));
        }
    }
    Ok(())
}

/// What must hold of `query` and its `opposite` over `journal`, at `ends` (the
/// first the day before the second's period, and so on) on `basis`.
///
/// `untidy` books have something that keeps the WHOLE of them from tying or
/// reconciling: legs dated apart from their entry, unbalanced virtual postings.
/// Without any, nothing may keep a part of them from it either.
fn check_books(
    journal: &Journal,
    (query, opposite): (&str, &str),
    ends: &[String],
    basis: Basis,
    untidy: bool,
) -> Result<(), String> {
    let conversion = conversion(basis);
    let (one, other) = (scope(journal, query), scope(journal, opposite));
    let whole = Entries::from(&journal.transactions);
    let shown = one.entries(journal);
    let rest = other.entries(journal);
    let at = |what: &str, end: &str| format!("{query}, {basis:?}, {what} at {end}");

    for end in ends {
        let sheets = [shown, rest, whole].map(|entries| sheet(journal, entries, end, &conversion));
        let [a, b, all] = sheets
            .each_ref()
            .map(|sheet| sheet_lines(sheet, basis, untidy));
        adds_up(&a, &b, &all).map_err(|e| format!("{}: {e}", at("sheet", end)))?;
        if !untidy && sheets.iter().any(|sheet| !sheet.check.is_zero()) {
            return Err(format!("{}: doesn't tie", at("sheet", end)));
        }
    }
    for pair in ends.windows(2) {
        let (before, to) = (pair[0].as_str(), pair[1].as_str());
        let from = ledgeline_core::reports::periods::add_days(before, 1);
        let [a, b, all] = [shown, rest, whole]
            .map(|entries| income_lines(&income(journal, entries, &from, to, &conversion)));
        adds_up(&a, &b, &all).map_err(|e| format!("{}: {e}", at("income", to)))?;

        let [a, b, all] = [shown, rest, whole]
            .map(|entries| account_lines(&accounts(journal, entries, &from, to, &conversion)));
        adds_up(&a, &b, &all).map_err(|e| format!("{}: {e}", at("accounts", to)))?;
        let [a, b, all] = [shown, rest, whole]
            .map(|entries| worth_lines(&net_worth(journal, entries, to, &conversion)));
        adds_up(&a, &b, &all).map_err(|e| format!("{}: {e}", at("net worth", to)))?;

        let statements = [shown, rest, whole]
            .map(|entries| flows(journal, entries, &from, to, None, &conversion));
        let [a, b, all] = statements
            .each_ref()
            .map(|statement| flow_lines(statement, untidy));
        adds_up(&a, &b, &all).map_err(|e| format!("{}: {e}", at("cash flow", to)))?;
        if !untidy && statements.iter().any(|statement| !statement.reconciles) {
            return Err(format!("{}: doesn't reconcile", at("cash flow", to)));
        }
        for (statement, entries) in statements.iter().zip([shown, rest, whole]) {
            let [then, now] = [before, to].map(|end| sheet(journal, entries, end, &conversion));
            for (name, moved) in [
                (REST_OF_BOOKS_GROUP, &statement.from_rest),
                (STARTING_BALANCES_GROUP, &statement.from_starting),
            ] {
                let change = less(&equity(&now, name), &equity(&then, name));
                if !less(&change, &moved.total).is_zero() {
                    return Err(format!("{}: the statements disagree", at(name, to)));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_filter_and_its_opposite_are_the_whole_books() {
    let journal = two_lives();
    let ends: Vec<String> = ["2023-12-31", "2024-06-30", "2024-12-31", "2025-06-30"]
        .map(str::to_string)
        .to_vec();
    for pair in OPPOSITES {
        for basis in CONVERSIONS {
            check_books(&journal, pair, &ends, basis, true).unwrap_or_else(|e| panic!("{e}"));
        }
    }
}

/// A filter everything passes is no filter: the same statements, to the last
/// field.
#[test]
fn a_filter_everything_passes_changes_nothing() {
    let journal = two_lives();
    let all = scope(&journal, "expr:':biz or not :biz'");
    assert_eq!(all.transactions(), journal.transactions.len());
    let whole = Entries::from(&journal.transactions);
    for basis in CONVERSIONS {
        let conversion = conversion(basis);
        for (from, to) in [("2024-01-01", "2024-12-31"), ("2024-07-01", "2025-06-30")] {
            let entries = all.entries(&journal);
            assert_eq!(
                sheet(&journal, entries, to, &conversion),
                sheet(&journal, whole, to, &conversion)
            );
            assert_eq!(
                income(&journal, entries, from, to, &conversion),
                income(&journal, whole, from, to, &conversion)
            );
            let monthly = Some(Interval::Monthly);
            assert_eq!(
                flows(&journal, entries, from, to, monthly, &conversion),
                flows(&journal, whole, from, to, monthly, &conversion)
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The same, on books nobody wrote
// ---------------------------------------------------------------------------

/// The accounts invented books use, with each one's declaration.
const ACCOUNTS: [(&str, &str); 10] = [
    ("assets:bank:checking", "type: C"),
    ("assets:biz:checking", "type: C"),
    ("assets:broker", "type: A, class: rental"),
    ("liabilities:card", "type: L"),
    ("liabilities:biz:loan", "type: L"),
    ("equity:opening", "type: E"),
    ("income:salary", "type: R"),
    ("income:biz:sales", "type: R"),
    ("expenses:food", "type: X"),
    ("expenses:biz:hosting", "type: X, class: rental"),
];

/// The accounts a closing entry moves between.
const CLOSING: [usize; 5] = [6, 7, 8, 9, 5];

/// One invented transaction.
#[derive(Debug, Clone)]
struct Invented {
    day: i64,
    payee: &'static str,
    cleared: bool,
    closing: bool,
    legs: Vec<Leg>,
    /// The account of the leg whose amount is left to hledger.
    last: usize,
    /// An unbalanced virtual leg, in cents.
    set_aside: Option<i64>,
}

#[derive(Debug, Clone)]
struct Leg {
    account: usize,
    cents: i64,
    /// In euros, at this many cents each.
    rate: Option<i64>,
    tagged: bool,
    /// Days after the transaction's date.
    later: Option<i64>,
}

impl Invented {
    fn text(&self) -> String {
        let date = |days: i64| ledgeline_core::reports::periods::add_days("2024-01-01", days);
        let account = |at: usize| {
            let at = if self.closing {
                CLOSING[at % 5]
            } else {
                at % 10
            };
            ACCOUNTS[at].0
        };
        let amount = |cents: i64| {
            let sign = if cents < 0 { "-" } else { "" };
            format!("{sign}{}.{:02}", cents.abs() / 100, cents.abs() % 100)
        };
        let mut out = format!(
            "{} {}{}\n",
            date(self.day),
            if self.cleared { "* " } else { "" },
            self.payee
        );
        for leg in &self.legs {
            let money = match leg.rate {
                Some(rate) => format!("EUR {} @ ${}", amount(leg.cents), amount(rate)),
                None => format!("${}", amount(leg.cents)),
            };
            let tags = [
                leg.tagged.then(|| "class: rental".to_string()),
                leg.later
                    .map(|days| format!("date: {}", date(self.day + days))),
            ];
            let tags: Vec<String> = tags.into_iter().flatten().collect();
            let comment = if tags.is_empty() {
                String::new()
            } else {
                format!("  ; {}", tags.join(", "))
            };
            out += &format!("    {}  {money}{comment}\n", account(leg.account));
        }
        out += &format!("    {}\n", account(self.last));
        if let Some(cents) = self.set_aside {
            out += &format!("    (assets:biz:checking)  ${}\n", amount(cents));
        }
        out
    }
}

fn leg(untidy: bool) -> impl Strategy<Value = Leg> {
    (
        0..10usize,
        -90_000..90_000i64,
        prop::option::weighted(0.25, 90..130i64),
        prop::bool::weighted(0.2),
        prop::option::weighted(0.2, 1..90i64),
    )
        .prop_map(move |(account, cents, rate, tagged, later)| Leg {
            account,
            cents,
            rate,
            tagged,
            later: later.filter(|_| untidy),
        })
}

fn invented(untidy: bool) -> impl Strategy<Value = Vec<Invented>> {
    let one = (
        0..360i64,
        prop::sample::select(vec!["Pine Street Studio", "Corner Shop", "Owner's draw"]),
        any::<bool>(),
        prop::bool::weighted(0.2),
        prop::collection::vec(leg(untidy), 1..4),
        0..10usize,
        prop::option::weighted(0.2, 1..9_000i64),
    )
        .prop_map(
            move |(day, payee, cleared, closing, legs, last, set_aside)| Invented {
                day,
                payee,
                cleared,
                closing,
                legs,
                last,
                set_aside: set_aside.filter(|_| untidy),
            },
        );
    prop::collection::vec(one, 1..14)
}

fn books(entries: &[Invented]) -> Journal {
    let declared: String = ACCOUNTS
        .iter()
        .map(|(account, tags)| format!("account {account}  ; {tags}\n"))
        .collect();
    let entries: Vec<String> = entries.iter().map(Invented::text).collect();
    let text = format!(
        "commodity $1000.00\ncommodity EUR 1000.00\n{declared}\n\
         P 2024-03-01 EUR $1.10\nP 2024-08-01 EUR $1.15\n\n{}",
        entries.join("\n")
    );
    parse_journal(&text, "invented.journal").unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn quarters() -> Vec<String> {
    ["2024-03-31", "2024-06-30", "2024-09-30", "2024-12-31"]
        .map(str::to_string)
        .to_vec()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Every entry on one date, every one balancing: a filtered sheet ties and
    /// a filtered cash flow reconciles, always.
    #[test]
    fn any_part_of_sound_books_is_sound(
        entries in invented(false),
        pair in prop::sample::select(OPPOSITES.to_vec()),
        basis in prop::sample::select(CONVERSIONS.to_vec()),
    ) {
        let journal = books(&entries);
        prop_assert_eq!(check_books(&journal, pair, &quarters(), basis, false), Ok(()));
    }

    /// Legs dated apart and unbalanced virtual postings, which part the whole
    /// books too: the parts still add up to them.
    #[test]
    fn any_part_and_the_rest_are_the_whole(
        entries in invented(true),
        pair in prop::sample::select(OPPOSITES.to_vec()),
        basis in prop::sample::select(CONVERSIONS.to_vec()),
    ) {
        let journal = books(&entries);
        prop_assert_eq!(check_books(&journal, pair, &quarters(), basis, true), Ok(()));
    }

    /// The figures are the native engine's `bs`, `is` and `cf`.
    #[test]
    fn any_filter_gives_hledger_s_figures(
        entries in invented(true),
        (text, words) in prop::sample::select(QUERIES.to_vec()),
        command in prop::sample::select(vec!["bs", "is", "cf"]),
        at_cost in any::<bool>(),
    ) {
        // The statement of cash flows leaves unbalanced virtual postings out,
        // filter or no filter; hledger's `cf` counts them.
        let entries: Vec<Invented> = entries
            .into_iter()
            .map(|entry| Invented {
                set_aside: entry.set_aside.filter(|_| command != "cf"),
                ..entry
            })
            .collect();
        let journal = books(&entries);
        let asked = Asked {
            command,
            from: (command != "bs").then_some("2024-04-01"),
            to: "2024-09-30",
            basis: if at_cost { Basis::Cost } else { Basis::AsRecorded },
        };
        let scope = scope(&journal, text);
        prop_assert_eq!(
            same(&asked.ours(&journal, scope.entries(&journal)), &asked.native(&journal, words)),
            Ok(()),
            "{} {}", command, text
        );
    }
}
