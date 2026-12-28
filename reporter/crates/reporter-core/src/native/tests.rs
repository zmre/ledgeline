//! The native engine over in-memory books: which flags each command takes,
//! its errors, pivot and several journals; and, as a property over random
//! books, the invariants every report must keep (aging adds up to the
//! receivable balance under every matching; balances agree with aging; the
//! trial balance balances; the ledger closes at the balance).

use ledgeline_core::Dec;
use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::vault::{MemVault, VaultPath};
use proptest::prelude::*;

use super::*;
use crate::root::ReportRoot;

const TODAY: &str = "2026-12-07";

fn engine() -> NativeEngine {
    NativeEngine::fixed(TODAY)
}

fn inputs(files: &[(&str, &str)], journals: &[&str]) -> Inputs {
    let vault = files.iter().fold(MemVault::new(), |vault, (path, text)| {
        vault.with_file(path, text)
    });
    let paths: Vec<VaultPath> = journals
        .iter()
        .map(|p| VaultPath::new(p).expect("path"))
        .collect();
    ReportRoot::new(Box::new(vault))
        .preflight(&paths)
        .expect("pre-flight")
}

fn run(inputs: &Inputs, source: &str) -> Result<DataTable, EngineError> {
    let words = shlex::split(source).expect("splits");
    let spec = DataSpec::from_words(&words).expect("valid");
    engine().run(&spec, inputs)
}

fn dollars(cents: i128) -> Mixed {
    single("$", Dec::new(cents, 2))
}

const BOOKS: &str = "\
account assets:bank                 ; type: C
account assets:accounts receivable  ; type: A
account revenue                     ; type: R

2026-10-01 Acme  ; invoice:1, customer:Acme, region:west
    assets:accounts receivable  $100.00
    revenue
2026-10-02 Beta  ; invoice:2, customer:Beta, region:east
    assets:accounts receivable  $50.00
    revenue
2026-10-10 Acme  ; customer:Acme, region:west
    assets:bank  $40.00
    assets:accounts receivable
";

fn books() -> Inputs {
    inputs(&[("books.journal", BOOKS)], &["books.journal"])
}

#[test]
fn flags_a_command_does_not_take_are_refused_with_the_reason() {
    let books = books();
    for (source, needle) in [
        ("aging receivable -M", "no report interval"),
        ("insights revenue", "no query terms"),
        ("holdings -C", "no query terms"),
        ("saas --pivot customer", "no --pivot"),
        ("trial-balance --date2", "secondary dates"),
    ] {
        let error = run(&books, source).expect_err(source).to_string();
        assert!(error.contains(needle), "{source}: {error}");
    }
}

#[test]
fn books_with_no_receivable_account_say_how_to_declare_one() {
    let books = inputs(
        &[(
            "b.journal",
            "2026-01-01 x\n    assets:bank  $1\n    revenue\n",
        )],
        &["b.journal"],
    );
    let error = run(&books, "aging receivable")
        .expect_err("none")
        .to_string();
    assert!(error.contains("kpi: receivable"), "{error}");
    let error = run(&books, "balances payable")
        .expect_err("none")
        .to_string();
    assert!(error.contains("kpi: payable"), "{error}");
}

#[test]
fn hledger_reports_need_hledger() {
    let error = run(&books(), "reg inacct:a").expect_err("hledger");
    assert!(
        matches!(error, EngineError::NeedsHledger { .. }),
        "{error:?}"
    );
}

#[test]
fn core_computes_register_blocks() {
    let table = run(&books(), "reg").expect("computed by core");
    assert!(!table.rows.is_empty());
    let table = run(&books(), "areg bank").expect("computed by core");
    assert!(!table.rows.is_empty());
}

#[test]
fn core_computes_balance_blocks() {
    let table = run(&books(), "bal -t").expect("computed by core");
    assert!(!table.rows.is_empty());
    let table = run(&books(), "bal --budget").expect("computed by core");
    assert!(table.totals.is_some());
    let error = run(&books(), "bal inacct:a").expect_err("hledger");
    assert!(
        matches!(error, EngineError::NeedsHledger { .. }),
        "{error:?}"
    );
}

#[test]
fn query_terms_pick_open_items_but_not_the_matching() {
    // A bare word is an account regex, as in hledger: no account is
    // called `customer:Acme`, so nothing shows.
    let table = run(&books(), "balances receivable customer:Acme -e 2026-11-01").expect("runs");
    assert!(table.rows.is_empty());
    // Only Acme's invoice shows, and it still carries Acme's payment.
    let table = run(&books(), "balances receivable desc:Acme -e 2026-11-01").expect("runs");
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].cells[0].value, dollars(6_000));
    let detail = run(
        &books(),
        "aging receivable --detail tag:region=west -e 2026-11-01",
    )
    .expect("runs");
    assert_eq!(detail.rows.len(), 1);
    assert_eq!(detail.rows[0].cells[1].value, dollars(6_000));
}

/// A query that picks an invoice but not its payment still owes only what is
/// left, and what can't be itemised is only what the query picks of it.
#[test]
fn a_query_that_leaves_out_a_payment_adds_nothing_unitemised() {
    let text = format!(
        "{BOOKS}\n\
         2026-10-12 Beta  ; customer:Beta\n    assets:bank  $50.00\n    \
         assets:accounts receivable\n\
         2026-10-15 Swap\n    assets:accounts receivable  10 EUR @ $1.10\n    \
         assets:bank\n"
    );
    let books = inputs(&[("b.journal", text.as_str())], &["b.journal"]);
    let shown = |source: &str| -> Vec<(String, Mixed)> {
        let table = run(&books, &format!("{source} -e 2026-11-01")).expect("runs");
        table
            .rows
            .iter()
            .chain(&table.totals)
            .map(|row| {
                let value = row.total.as_ref().unwrap_or(&row.cells[0]).value.clone();
                (row.name.clone(), value)
            })
            .collect()
    };
    let euros = single("EUR", Dec::new(10, 0));
    for command in ["balances receivable", "aging receivable"] {
        assert_eq!(
            shown(&format!("{command} tag:invoice")),
            [
                ("Acme".to_string(), dollars(6_000)),
                ("Total".to_string(), dollars(6_000))
            ],
            "{command}"
        );
        assert_eq!(
            shown(&format!("{command} desc:Swap")),
            [
                ("(not itemised)".to_string(), euros.clone()),
                ("Total".to_string(), euros.clone())
            ],
            "{command}"
        );
        assert_eq!(
            shown(command).last().expect("a total").1,
            add(&euros, &dollars(6_000)),
            "{command}"
        );
    }
}

#[test]
fn pivot_groups_aging_and_names_trial_balance_rows() {
    let table = run(&books(), "aging receivable --pivot region -e 2026-11-01").expect("runs");
    assert_eq!(table.row_header, "region");
    let names: Vec<&str> = table.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["east", "west"]);
    let table = run(&books(), "trial-balance --pivot region -e 2026-11-01").expect("runs");
    let totals = table.totals.expect("totals");
    assert_eq!(totals.cells[0].value, totals.cells[1].value);
}

#[test]
fn several_journals_are_read_as_one() {
    let books = inputs(
        &[
            ("a.journal", BOOKS),
            (
                "b.journal",
                "2026-10-20 Beta  ; customer:Beta\n    assets:bank  $50.00\n    assets:accounts \
                 receivable\n",
            ),
        ],
        &["a.journal", "b.journal"],
    );
    let table = run(&books, "balances receivable -e 2026-11-01").expect("runs");
    let balances: Vec<(&str, Mixed)> = table
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.cells[0].value.clone()))
        .collect();
    assert_eq!(balances, [("Acme", dollars(6_000))]);
}

/// An account declared in two of the journals has both declarations' tags.
#[test]
fn an_account_declared_in_several_journals_keeps_every_tag() {
    let books = inputs(
        &[
            (
                "a.journal",
                "account pantry  ; type: X, need: yes\n\n\
                 2026-10-01 x\n    pantry  $3\n    assets:cash\n",
            ),
            ("b.journal", "account pantry  ; shop: local\n"),
        ],
        &["a.journal", "b.journal"],
    );
    for query in ["tag:need", "tag:shop", "type:X"] {
        let table = run(&books, &format!("ledger {query} -e 2026-11-01")).expect("runs");
        assert_eq!(table.rows.len(), 1, "{query}");
    }
}

#[test]
fn a_bad_aging_match_setting_is_an_error_not_the_default() {
    let books = inputs(
        &[
            ("books.journal", BOOKS),
            ("ledgeline.toml", "[reporter]\naging-match = \"fifo-ish\"\n"),
        ],
        &["books.journal"],
    );
    let error = run(&books, "aging receivable")
        .expect_err("bad")
        .to_string();
    assert!(
        error.contains("one of `links`, `invoice-tag`, `fifo`"),
        "{error}"
    );
    // Commands that don't match payments don't care.
    run(&books, "trial-balance").expect("runs");
}

/// Without `[reporter] aging-match`, the books' pinned `[ui]
/// receivableMatching` (shared with Ledgeline and Ledgeline Invoicer)
/// decides; `aging-match` still wins over it.
#[test]
fn the_shared_receivable_matching_pin_is_read_and_aging_match_wins() {
    let pinned = |toml: &str| {
        inputs(
            &[("books.journal", BOOKS), ("ledgeline.toml", toml)],
            &["books.journal"],
        )
    };
    let links = pinned("[ui]\nreceivableMatching = \"links\"\n");
    assert_eq!(links.aging_match(), Ok(Matching::Links));
    let both = pinned("[reporter]\naging-match = \"fifo\"\n[ui]\nreceivableMatching = \"links\"\n");
    assert_eq!(both.aging_match(), Ok(Matching::Fifo));
    let bad = pinned("[ui]\nreceivableMatching = \"oldest\"\n");
    assert!(bad.aging_match().is_err());
}

#[test]
fn the_ledger_opens_with_the_balance_before_the_window() {
    let table = run(&books(), "ledger receivable -b 2026-10-02").expect("runs");
    assert_eq!(table.sections.len(), 1);
    let opening = &table.rows[0];
    assert!(opening.detail.is_none());
    assert_eq!(opening.cells[1].value, dollars(10_000));
    let section = &table.sections[0];
    assert_eq!(section.totals.cells[0].value, dollars(1_000));
    assert_eq!(section.totals.cells[1].value, dollars(11_000));
}

// ---------------------------------------------------------------------------
// Invariants over random books
// ---------------------------------------------------------------------------

/// One generated event: an invoice or a payment.
#[derive(Debug, Clone)]
struct Event {
    day: u32,
    customer: usize,
    cents: i64,
    /// An invoice; else a payment (or, without cash, a credit memo).
    invoice: bool,
    /// The payment names an invoice number (maybe one that doesn't exist).
    names: Option<usize>,
    cash: bool,
    /// The invoice has a due tag this many days after its date.
    due: Option<u32>,
}

fn event() -> impl Strategy<Value = Event> {
    (
        0u32..120,
        0usize..3,
        1i64..100_000,
        any::<bool>(),
        proptest::option::of(0usize..8),
        any::<bool>(),
        proptest::option::of(0u32..90),
    )
        .prop_map(|(day, customer, cents, invoice, names, cash, due)| Event {
            day,
            customer,
            cents,
            invoice,
            names,
            cash,
            due,
        })
}

fn journal_of(events: &[Event]) -> String {
    let date = |day: u32| ledgeline_core::reports::periods::add_days("2026-08-01", i64::from(day));
    let customers = ["Acme", "Beta", "Gamma"];
    let mut text = String::from(
        "account assets:bank  ; type: C\naccount assets:receivable  ; type: A\naccount \
         revenue  ; type: R\n\n",
    );
    let mut number = 0;
    for e in events {
        let amount = format!("${}.{:02}", e.cents / 100, e.cents % 100);
        let who = customers[e.customer];
        if e.invoice {
            number += 1;
            let due = e
                .due
                .map(|d| format!(", due:{}", date(e.day + d)))
                .unwrap_or_default();
            text.push_str(&format!(
                "{} {who}  ; invoice:{number}, customer:{who}{due}\n    assets:receivable  \
                 {amount}\n    revenue\n\n",
                date(e.day)
            ));
        } else {
            let names = e
                .names
                .map(|n| format!(", invoice:{n}"))
                .unwrap_or_default();
            let other = if e.cash { "assets:bank" } else { "revenue" };
            text.push_str(&format!(
                "{} {who}  ; customer:{who}{names}\n    {other}  {amount}\n    \
                 assets:receivable\n\n",
                date(e.day)
            ));
        }
    }
    text
}

fn grand(table: &DataTable, column: usize) -> Mixed {
    table
        .totals
        .as_ref()
        .map(|t| match column {
            usize::MAX => t.total.clone().map(|c| c.value).unwrap_or_default(),
            i => t.cells[i].value.clone(),
        })
        .unwrap_or_default()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn every_report_reconciles(events in proptest::collection::vec(event(), 0..24), fifo in any::<bool>(), end_day in 0u32..150) {
        let toml = if fifo { "[reporter]\naging-match = \"fifo\"\n" } else { "" };
        let text = journal_of(&events);
        let books = inputs(&[("b.journal", text.as_str()), ("ledgeline.toml", toml)], &["b.journal"]);
        let end = ledgeline_core::reports::periods::add_days("2026-08-01", i64::from(end_day));
        let as_of = ledgeline_core::reports::periods::add_days(&end, -1);
        // The receivable balance through the last day, by hand.
        let balance = events
            .iter()
            .filter(|e| ledgeline_core::reports::periods::add_days("2026-08-01", i64::from(e.day)) <= as_of)
            .map(|e| if e.invoice { i128::from(e.cents) } else { -i128::from(e.cents) })
            .sum::<i128>();
        let expected = dollars(balance);

        let aging = run(&books, &format!("aging receivable -e {end}")).expect("aging");
        prop_assert_eq!(nonzero(grand(&aging, usize::MAX)), expected.clone());
        for row in &aging.rows {
            let cells = row.cells.iter().fold(Mixed::default(), |s, c| add(&s, &c.value));
            prop_assert_eq!(nonzero(cells), nonzero(row.total.clone().expect("total").value));
        }
        let detail = run(&books, &format!("aging receivable --detail -e {end}")).expect("detail");
        prop_assert_eq!(nonzero(grand(&detail, 1)), expected.clone());
        let balances = run(&books, &format!("balances receivable -e {end}")).expect("balances");
        prop_assert_eq!(nonzero(grand(&balances, 0)), expected.clone());
        for row in &balances.rows {
            let aged = aging.rows.iter().find(|r| r.name == row.name).expect("same parties");
            prop_assert_eq!(nonzero(row.cells[0].value.clone()), nonzero(aged.total.clone().expect("total").value));
        }

        // Picking the invoices changes no invoice, and adds nothing.
        let picked = run(&books, &format!("balances receivable tag:invoice -e {end}")).expect("picked");
        prop_assert!(picked.rows.iter().all(|r| r.name != "(not itemised)"));

        let trial = run(&books, &format!("trial-balance -e {end}")).expect("trial balance");
        prop_assert_eq!(grand(&trial, 0), grand(&trial, 1));
        let receivable = trial.rows.iter().find(|r| r.name == "assets:receivable");
        let (debit, credit) = split(&expected);
        prop_assert_eq!(
            receivable.map(|r| (r.cells[0].value.clone(), r.cells[1].value.clone())).unwrap_or_default(),
            (debit, credit)
        );

        let ledger = run(&books, &format!("ledger receivable -e {end}")).expect("ledger");
        prop_assert_eq!(nonzero(grand(&ledger, 1)), expected);
    }
}

/// A balance as (debits, credits), as the trial balance splits it.
fn split(balance: &Mixed) -> (Mixed, Mixed) {
    let side = |debit: bool| {
        Mixed::new(
            balance
                .quantities()
                .iter()
                .filter(|q| !q.value.is_zero() && (q.value.mantissa > 0) == debit)
                .map(|q| Quantity {
                    commodity: q.commodity.clone(),
                    value: q.value.abs().unwrap_or(q.value),
                }),
        )
    };
    (side(true), side(false))
}
