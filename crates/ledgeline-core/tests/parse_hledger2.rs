//! What the parser KEEPS from hledger 2.0's new grammar: the
//! model-level facts the `print -O json` corpus cannot see — assert rules,
//! alias tags, the lot notation, `apply` scoping, findings. Every expected value
//! was checked against `hledger2 -f FILE print -O json` on the same text
//! (2026-12-04) where hledger reports it.

use ledgeline_core::model::{
    AssertMode, CostKind, FindingKind, LotNotation, PeriodKind, Transaction,
};
use ledgeline_core::{Dec, Journal, parse_journal, wire};

fn parse(text: &str) -> Journal {
    parse_journal(text, "t.journal").unwrap_or_else(|e| panic!("{text:?} should parse: {e}"))
}

fn txn(journal: &Journal, at: usize) -> &Transaction {
    &journal.transactions[at]
}

/// `(mantissa, places, display precision)` of a transaction's posting amount.
fn quantity(journal: &Journal, txn_at: usize, posting: usize) -> (i128, u32, u32) {
    let amount = &txn(journal, txn_at).postings[posting].amounts[0];
    (
        amount.quantity.mantissa,
        amount.quantity.places,
        amount.style.precision,
    )
}

#[test]
fn hledger_lot_syntax_keeps_date_label_and_cost() {
    let journal = parse(
        "2026-01-17 buy\n    assets:broker  10 AAPL {2026-01-10, \"L1\", $50.00}\n    assets:cash  $-500.00\n",
    );
    let amount = &txn(&journal, 0).postings[0].amounts[0];
    assert!(amount.cost.is_none(), "a lot is never a cost");
    let lot = amount.lot.as_deref().expect("a lot");
    assert_eq!(lot.date.as_deref(), Some("2026-01-10"));
    assert_eq!(lot.label.as_deref(), Some("L1"));
    assert_eq!(lot.notation, LotNotation::Hledger);
    let cost = lot.cost.as_ref().expect("a cost basis");
    assert_eq!((cost.kind, cost.fixed), (CostKind::Unit, false));
    assert_eq!(cost.basis.quantity, Dec::new(5000, 2));
}

#[test]
fn ledger_lot_syntax_in_any_order() {
    let journal = parse(
        "2026-01-19 a\n    b  10 AAPL (n1) {$50} [2026-01-10]\n    c  $-500\n\n\
         2026-01-20 b\n    b  10 AAPL {=$50}\n    c  $-500\n\n\
         2026-01-21 c\n    b  10 AAPL {{=$500}}\n    c  $-500\n",
    );
    let lot = txn(&journal, 0).postings[0].amounts[0]
        .lot
        .as_deref()
        .unwrap();
    assert_eq!(lot.notation, LotNotation::Ledger);
    assert_eq!(lot.date.as_deref(), Some("2026-01-10"));
    assert_eq!(lot.label.as_deref(), Some("n1"));
    let fixed = txn(&journal, 1).postings[0].amounts[0].lot_cost().unwrap();
    assert!(fixed.fixed);
    let total = txn(&journal, 2).postings[0].amounts[0].lot_cost().unwrap();
    assert_eq!((total.kind, total.fixed), (CostKind::Total, true));
    assert_eq!(total.basis.quantity, Dec::new(50, 0));
}

#[test]
fn a_non_terminating_total_lot_cost_shows_eight_places() {
    // hledger 2 prints `3 AAPL {{$100}}` as `{$33.33333333}` and infers the
    // cash leg as exactly $-100 (at ten places).
    let journal = parse("2026-01-15 t\n    b  3 AAPL {{$100}}\n    c\n");
    let basis = &txn(&journal, 0).postings[0].amounts[0]
        .lot_cost()
        .unwrap()
        .basis;
    assert_eq!(basis.quantity, Dec::new(333_333_333_333, 10));
    assert_eq!(basis.style.precision, 8);
    assert_eq!(quantity(&journal, 0, 1), (-1_000_000_000_000, 10, 8));
}

#[test]
fn a_lot_subaccount_becomes_the_parent_and_a_lot() {
    let journal = parse(
        "2026-01-15 buy\n    assets:stocks:{2026-01-15, $50}  10 AAPL\n    assets:cash  $-500\n",
    );
    let posting = &txn(&journal, 0).postings[0];
    assert_eq!(posting.account.0, "assets:stocks");
    let lot = posting.amounts[0].lot.as_deref().unwrap();
    assert_eq!(lot.notation, LotNotation::Subaccount);
    assert_eq!(lot.date.as_deref(), Some("2026-01-15"));
    // Incomplete (no date): kept as an account name, with a finding.
    let journal =
        parse("2026-01-15 buy\n    assets:stocks:{$50}  10 AAPL\n    assets:cash  $-500\n");
    assert_eq!(
        txn(&journal, 0).postings[0].account.0,
        "assets:stocks:{$50}"
    );
    assert_eq!(journal.findings.len(), 1);
}

#[test]
fn a_sale_balanced_at_its_basis_is_not_unbalanced() {
    // hledger 2 accepts both: the gain written out (balanced at the basis), or
    // left for hledger to infer (balanced at the price).
    for gain in ["    revenues:gain  $-100\n", ""] {
        let text = format!(
            "2026-01-15 buy\n    a:broker  10 AAPL {{$50}}\n    a:cash  $-500\n\n\
             2026-03-01 sell\n    a:broker  -5 AAPL {{$50}} @ $70\n    a:cash  $350\n{gain}"
        );
        let journal = parse(&text);
        assert!(wire::journal_to_diagnostics(&journal).is_empty(), "{text}");
    }
    // A sale that balances neither way is still reported.
    let journal = parse(
        "2026-03-01 sell\n    a:broker  -5 AAPL {$50} @ $70\n    a:cash  $350\n    revenues:gain  $-90\n",
    );
    assert_eq!(wire::journal_to_diagnostics(&journal).len(), 1);
}

#[test]
fn expressions_round_to_the_entrys_places() {
    let journal = parse(
        "2026-03-09 split\n    liabilities:card  $-107.00\n    a  ($92.00 + $15.00) / 3\n    b  ($92.00 + $15.00) / 3\n    c\n\n\
         2026-03-10 own places\n    a  $10 * 0.15\n    b\n\n\
         2026-03-11 sum of thirds\n    a  $1.00/3 + $1.00/3 + $1.00/3\n    b\n\n\
         2026-03-12 exact sum\n    a  $10 - $2.5\n    b\n",
    );
    assert_eq!(quantity(&journal, 0, 1), (3567, 2, 2));
    // The elided leg takes the remainder.
    assert_eq!(quantity(&journal, 0, 3), (3566, 2, 2));
    // $1.5 rounds half to even.
    assert_eq!(quantity(&journal, 1, 0), (2, 0, 0));
    // Rounded once, at the end.
    assert_eq!(quantity(&journal, 2, 0), (100, 2, 2));
    assert_eq!(quantity(&journal, 3, 0), (75, 1, 1));
}

#[test]
fn a_plain_number_expression_takes_the_d_commodity() {
    let journal = parse("D $1,000.00\n\n2026-01-20 t\n    a  5 / 2\n    b\n");
    let amount = &txn(&journal, 0).postings[0].amounts[0];
    assert_eq!(amount.commodity.0, "$");
    assert_eq!(
        (amount.quantity, amount.style.precision),
        (Dec::new(25, 1), 2)
    );
}

#[test]
fn a_bare_number_expression_rounds_to_its_left_operands_places() {
    // Checked on hledger 2: 33.33, 3.3, 0, and 0.333 beside a 0.000.
    let journal = parse(
        "2026-01-15\n    x  100.00 / 3\n    y\n\n\
         2026-01-15\n    x  1.0 * 3.333\n    y\n\n\
         2026-01-15\n    x  1 / 3.00\n    y\n\n\
         2026-01-15\n    x  1 / 3\n    z  0.000\n    y\n",
    );
    assert_eq!(quantity(&journal, 0, 0), (3333, 2, 2));
    assert_eq!(quantity(&journal, 1, 0), (33, 1, 1));
    assert_eq!(quantity(&journal, 2, 0), (0, 0, 0));
    assert_eq!(quantity(&journal, 3, 0), (333, 3, 3));
}

#[test]
fn a_cost_expression_stays_exact() {
    let journal = parse("2026-03-11 fx\n    a  10 GBP @ ($1 / 3)\n    b\n");
    let cost = txn(&journal, 0).postings[0].amounts[0]
        .cost
        .as_deref()
        .unwrap();
    assert_eq!(cost.amount.quantity, Dec::new(3_333_333_333, 10));
    assert_eq!(cost.amount.style.precision, 8);
}

#[test]
fn assert_rules_are_stored_with_their_skips() {
    let journal = parse(
        "assert none daily  type:A balance:<0   ; never negative\n  skip 2026-03-04..2026-03-08  ; holiday\n  skip 2026-05\n\
         assert some  desc:'opening; balances'\nassert some\n",
    );
    let rules = &journal.assert_rules;
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0].mode, AssertMode::None);
    assert_eq!(
        rules[0].period.as_ref().map(|p| p.raw.as_str()),
        Some("daily")
    );
    assert!(matches!(
        rules[0].period.as_ref().map(|p| p.kind),
        Some(PeriodKind::Every { .. })
    ));
    assert_eq!(rules[0].query, "type:A balance:<0");
    assert_eq!(rules[0].comment, "never negative");
    assert_eq!(rules[0].skips.len(), 2);
    assert_eq!(rules[0].skips[0].comment, "holiday");
    assert_eq!(rules[1].query, "desc:'opening; balances'");
    assert!(rules[1].period.is_none());
    assert_eq!(
        (rules[2].mode, rules[2].query.as_str()),
        (AssertMode::Some, "")
    );
    // Ledger's `assert EXPR` is an error in hledger 2 too.
    assert!(parse_journal("assert balance > 0\n", "t.journal").is_err());
}

#[test]
fn apply_year_and_account_are_scoped() {
    let journal = parse(
        "Y 2011\napply year 2010\n1/31 in\n    a  1\n    b\nend apply year\n2/28 out\n    a  1\n    b\n\
         apply account home:\napply account sub\naccount food\n2/28 nested\n    food  1\n    [bv]  1\n    [bv2]  -1\n    cash\n\
         end apply account\nend apply account\n2/28 after\n    food  1\n    cash\n",
    );
    let dates: Vec<&str> = journal
        .transactions
        .iter()
        .map(|t| t.date.as_str())
        .collect();
    assert_eq!(dates[..2], ["2010-01-31", "2011-02-28"]);
    let accounts: Vec<&str> = txn(&journal, 2)
        .postings
        .iter()
        .map(|p| p.account.0.as_str())
        .collect();
    assert_eq!(
        accounts,
        [
            "home:sub:food",
            "home:sub:bv",
            "home:sub:bv2",
            "home:sub:cash"
        ]
    );
    assert_eq!(journal.accounts[0].name.0, "home:sub:food");
    assert_eq!(txn(&journal, 3).postings[0].account.0, "food");
}

#[test]
fn an_apply_block_ends_with_its_file() {
    // An unmatched `end` is a hledger 2 error, read as a finding.
    let journal = parse("end apply account\nend apply year\n2026-01-01\n    a  1\n    b\n");
    let strict = journal
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Strict)
        .count();
    assert_eq!(strict, 2);
}

#[test]
fn account_and_commodity_aliases_are_recorded() {
    let journal = parse(
        "account assets:bank:checking  ; alias: checking, type: C\n  alias ck\n  note ledger subdirective\n\
         commodity USD 1.00  ; alias: $, alias: \"us dollars\"\ncommodity 1.00 hrs  ; alias: 60 min\n",
    );
    assert_eq!(journal.accounts[0].aliases, ["checking", "ck"]);
    let aliases: Vec<(&str, &str, Option<Dec>)> = journal
        .commodity_aliases
        .iter()
        .map(|a| (a.commodity.0.as_str(), a.symbol.as_str(), a.quantity))
        .collect();
    assert_eq!(
        aliases,
        [
            ("USD", "$", None),
            ("USD", "us dollars", None),
            ("hrs", "min", Some(Dec::new(60, 0))),
        ]
    );
}

#[test]
fn a_csv_include_that_is_not_there_is_a_finding_not_a_failure() {
    let journal =
        parse("include data.csv\ninclude rules:bank.rules\n2026-01-01\n    a  1\n    b\n");
    assert_eq!(journal.transactions.len(), 1);
    let kinds: Vec<FindingKind> = journal.findings.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, [FindingKind::CsvInclude, FindingKind::CsvInclude]);
    let diagnostics = serde_json::to_value(wire::journal_to_all_diagnostics(&journal)).unwrap();
    assert!(
        diagnostics
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule"] == "csv-include" && d["severity"] == "error")
    );
}

#[test]
fn preceding_comments_attach_as_written() {
    let journal = parse(
        "; header\n\n; one\n# two\n2026-01-01 a\n    a  1\n    b\n;   after   \n2026-01-02 b\n    a  1\n    b\n\n2026-01-03 c\n    a  1\n    b\n",
    );
    assert_eq!(txn(&journal, 0).preceding_comment, "; one\n# two\n");
    assert_eq!(txn(&journal, 1).preceding_comment, ";   after   \n");
    assert_eq!(txn(&journal, 2).preceding_comment, "");
    // The transaction still starts at its date line.
    assert_eq!(txn(&journal, 0).source_span.0.line, 5);
}

#[test]
fn ignored_ledger_directives_are_read() {
    let journal = parse(
        "apply fixed CAD $0.90\napply tag hastag\nbucket Assets:Checking\nA Assets:Checking\n\
         capture X Y\ncheck account =~ /^A/\ndefine v=$1\neval 2\nexpr 2\npython\n  import os\nvalue market\n\
         --strict\nend apply tag\nend apply fixed\nend tag\n2026-01-01\n    a  1\n    b\n",
    );
    assert_eq!(journal.transactions.len(), 1);
}

#[test]
fn strict_syntax_is_read_the_hledger_1_way() {
    // The value is what this parser always read (12.34; hledger 1.52 read
    // 1234). Only the finding is new.
    let journal = parse("decimal-mark .\n\n2026-01-01 a\n    a  1.2.34 EUR\n    b\n");
    assert_eq!(
        txn(&journal, 0).postings[0].amounts[0].quantity,
        Dec::new(1234, 2)
    );
    assert_eq!(journal.findings[0].transaction, Some(0));
    assert_eq!(journal.findings[0].line, 4);

    let journal = parse("2026-01-01 a\n    a  (A) 10\n    b\n");
    assert_eq!(txn(&journal, 0).postings[0].amounts[0].commodity.0, "(A)");
    assert_eq!(journal.findings.len(), 1);
}

#[test]
fn the_wire_carries_preal_and_the_lot_basis() {
    let journal = parse("2026-01-15 buy\n    b  10 AAPL {2026-01-10, $50.00}\n    c  $-500.00\n");
    // The `@` is hledger 2's lot tracking's, which the served journal has.
    let journal = ledgeline_core::lots::apply_journal(&journal);
    let value = wire::journal_to_value(&journal).unwrap();
    let posting = &value[0]["tpostings"][0];
    assert_eq!(posting["preal"], "RealPosting");
    assert_eq!(posting["ptype"], "RegularPosting");
    let amount = &posting["pamount"][0];
    assert_eq!(amount["acostbasis"]["cbDate"], "2026-01-10");
    assert_eq!(
        amount["acostbasis"]["cbCost"]["aquantity"]["decimalMantissa"],
        5000
    );
    assert_eq!(amount["acost"]["tag"], "UnitCost");
}

#[test]
fn a_commodity_format_hledger_refuses_is_a_finding() {
    let journal = parse(
        "commodity 1.00 TOK\n  format 1,000.0 TOK\ncommodity MIN\n  format 1.0 EUR\n\
         commodity hrs\n  ; alias: 60 min\n  format 1,000.0 hrs\n\n2026-01-01\n    (a)  90 min\n",
    );
    let strict: Vec<u32> = journal
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Strict)
        .map(|f| f.line)
        .collect();
    assert_eq!(strict, [2, 4]);
    // The directive line's style stands, and the alias above `format` applies.
    let style = |name: &str| {
        journal
            .commodity_styles
            .iter()
            .find(|(c, _)| c.0 == name)
            .map(|(_, s)| s.precision)
    };
    assert_eq!(style("TOK"), Some(2));
    assert_eq!(style("MIN"), None);
    assert_eq!(style("hrs"), Some(1));
    assert_eq!(quantity(&journal, 0, 0), (15, 1, 1));
}
