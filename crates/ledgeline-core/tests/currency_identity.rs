//! Currency identity: which commodities are money, and which ISO-4217 code
//! each one stands for, over the invented books in `fixtures/conversions/`.
//!
//! `multi-currency.journal` keeps rupees, dollars and euros as cash and holds
//! AAPL, SAP and VTI. `dollar-is-cad.journal` writes `$` for the Canadian
//! dollar and says so with a `currency:` tag on its commodity directive.

mod common;

use ledgeline_core::holdings::{CurrencyCodes, HoldingsScope, ScopeMode, compute_holdings};
use ledgeline_core::{Journal, parse_journal, wire};
use std::collections::BTreeSet;

fn fixture(name: &str) -> Journal {
    let path = common::fixtures_dir().join("conversions").join(name);
    let text = std::fs::read_to_string(&path).expect("the fixture reads");
    parse_journal(&text, &path.to_string_lossy()).expect("the fixture parses")
}

fn scope(as_of: &str) -> HoldingsScope {
    HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: as_of.to_string(),
        gain_since: None,
        value_in: None,
        selection: Default::default(),
        return_income: Default::default(),
    }
}

fn held_symbols(journal: &Journal, as_of: &str) -> Vec<String> {
    let report = compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope(as_of),
    )
    .expect("holdings compute");
    let mut symbols: Vec<String> = report
        .holdings
        .into_iter()
        .map(|holding| holding.symbol)
        .collect();
    symbols.sort();
    symbols
}

/// A rupee balance is cash, like the dollars and euros beside it: it is never
/// a security on Holdings, so the price updater never looks up a ticker "₹".
#[test]
fn rupee_cash_is_not_a_security() {
    let journal = fixture("multi-currency.journal");
    let held = held_symbols(&journal, "2026-07-01");
    for cash in ["₹", "$", "€"] {
        assert!(
            !held.iter().any(|symbol| symbol == cash),
            "{cash} is cash, not a holding: {held:?}"
        );
    }
    for stock in ["AAPL", "SAP", "VTI"] {
        assert!(
            held.iter().any(|symbol| symbol == stock),
            "{stock} is held: {held:?}"
        );
    }
}

/// `commodity $1,000.00 ; currency: CAD` makes `$` the Canadian dollar.
#[test]
fn a_currency_tag_says_which_dollar() {
    let journal = fixture("dollar-is-cad.journal");
    let codes = CurrencyCodes::from_tags(&journal.commodity_tags);
    assert_eq!(codes.iso_code("$"), Some("CAD"));
    assert_eq!(codes.iso_code("SHOP"), None);
    let by_iso = codes.commodities_by_iso(&journal);
    assert_eq!(by_iso.get("CAD").map(|c| c.0.as_str()), Some("$"));
    assert!(!by_iso.contains_key("USD"), "these books have no US dollar");
    assert!(
        journal.findings.is_empty(),
        "a readable tag is no problem: {:?}",
        journal.findings
    );
}

/// Without tags each glyph is its own currency, and every currency the books
/// write has the journal's own spelling.
#[test]
fn each_currency_maps_back_to_the_books_own_commodity() {
    let journal = fixture("multi-currency.journal");
    let codes = CurrencyCodes::from_tags(&journal.commodity_tags);
    assert_eq!(codes.iso_code("₹"), Some("INR"));
    let by_iso = codes.commodities_by_iso(&journal);
    let spelled: Vec<(&str, &str)> = by_iso
        .iter()
        .map(|(iso, commodity)| (iso.as_str(), commodity.0.as_str()))
        .collect();
    assert_eq!(spelled, [("EUR", "€"), ("INR", "₹"), ("USD", "$")]);
}

/// The most-written spelling wins when two stand for one code; a commodity
/// only a price is in still counts; nothing stands for a code the books never
/// write.
#[test]
fn the_most_written_spelling_of_a_currency_wins() {
    let journal = parse_journal(
        "\
commodity 1,000.00 USD
P 2026-01-01 SAP 180.00 EUR

2026-01-01 one
    assets:cash      USD 10.00
    equity

2026-01-02 two
    assets:cash      $10.00
    equity           $-10.00

2026-01-03 three
    assets:cash      $10.00
    equity           $-10.00
",
        "spellings.journal",
    )
    .expect("parses");
    let by_iso = CurrencyCodes::default().commodities_by_iso(&journal);
    assert_eq!(by_iso.get("USD").map(|c| c.0.as_str()), Some("$"));
    assert_eq!(by_iso.get("EUR").map(|c| c.0.as_str()), Some("EUR"));
    assert!(!by_iso.contains_key("GBP"));
}

/// A `currency:` value that isn't a code is ignored, and the Problems list
/// says so at the directive, as a warning.
#[test]
fn an_unreadable_currency_tag_is_a_warning_at_its_directive() {
    let journal = parse_journal(
        "\
commodity $1,000.00  ; currency: dollars
commodity 1,000.00 EUR

2026-01-01 opening
    assets:cash      $10.00
    equity
",
        "bad-tag.journal",
    )
    .expect("parses");
    assert_eq!(
        CurrencyCodes::from_tags(&journal.commodity_tags).iso_code("$"),
        Some("USD"),
        "an ignored tag leaves the table's answer"
    );
    let diagnostics =
        serde_json::to_value(wire::journal_to_parse_diagnostics(&journal)).expect("serializes");
    let found: Vec<(&str, &str, &str)> = diagnostics
        .as_array()
        .expect("an array")
        .iter()
        .map(|d| {
            (
                d["rule"].as_str().unwrap_or_default(),
                d["severity"].as_str().unwrap_or_default(),
                d["message"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    let (rule, severity, message) = found[0];
    assert_eq!((rule, severity), ("commodity-tag", "warning"));
    assert!(message.starts_with("bad-tag.journal:1: "), "{message}");
    assert!(message.contains("`currency: dollars`"), "{message}");
    assert!(wire::DIAGNOSTIC_RULES.contains(&"commodity-tag"));
}

/// A code in lower case is read in capitals, and is no problem.
#[test]
fn a_lower_case_currency_tag_is_read_in_capitals() {
    let journal = parse_journal(
        "commodity $1,000.00  ; currency: cad\n\n2026-01-01 opening\n    assets:cash    $10.00\n    equity\n",
        "lower.journal",
    )
    .expect("parses");
    assert_eq!(
        CurrencyCodes::from_tags(&journal.commodity_tags).iso_code("$"),
        Some("CAD")
    );
    assert!(journal.findings.is_empty(), "{:?}", journal.findings);
}

/// A later directive naming another currency wins, as hledger lets a later
/// declaration's tag win, and the Problems list says so at that directive.
#[test]
fn a_later_directive_naming_another_currency_replaces_the_earlier() {
    let journal = parse_journal(
        "\
commodity $1,000.00  ; currency: CAD
commodity $1,000.00  ; currency: USD

2026-01-01 opening
    assets:cash      $10.00
    equity
",
        "twice.journal",
    )
    .expect("parses");
    assert_eq!(
        CurrencyCodes::from_tags(&journal.commodity_tags).iso_code("$"),
        Some("USD")
    );
    let messages: Vec<String> = journal
        .findings
        .iter()
        .map(|finding| finding.message.clone())
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("`currency: USD`, replacing the `currency: CAD`"),
        "{messages:?}"
    );
}

/// An untagged `¥` stands for the yen and the yuan, after any commodity that
/// is one of them outright.
#[test]
fn an_untagged_yen_maps_back_for_yen_and_yuan() {
    let yen_only = parse_journal(
        "2026-01-01 lunch\n    expenses:food    ¥1200\n    assets:cash\n",
        "yen.journal",
    )
    .expect("parses");
    let by_iso = CurrencyCodes::default().commodities_by_iso(&yen_only);
    assert_eq!(by_iso.get("JPY").map(|c| c.0.as_str()), Some("¥"));
    assert_eq!(by_iso.get("CNY").map(|c| c.0.as_str()), Some("¥"));

    let both = parse_journal(
        "\
2026-01-01 lunch
    expenses:food    ¥80
    assets:cash

2026-01-02 lunch
    expenses:food    ¥80
    assets:cash

2026-01-03 trip
    expenses:travel  JPY 5000
    assets:cash
",
        "both.journal",
    )
    .expect("parses");
    let by_iso = CurrencyCodes::default().commodities_by_iso(&both);
    assert_eq!(
        by_iso.get("JPY").map(|c| c.0.as_str()),
        Some("JPY"),
        "the exact code first, though ¥ is written more"
    );
    assert_eq!(by_iso.get("CNY").map(|c| c.0.as_str()), Some("¥"));
}

/// Books in bare numbers can say which currency theirs is, and a tag on the
/// comment line under the directive counts, as hledger reads its tags.
#[test]
fn bare_numbers_and_a_tag_on_the_next_line_can_name_a_currency() {
    let journal = parse_journal(
        "\
commodity 1,000.00  ; currency: USD
commodity €1.000,00
    ; currency: EUR

2026-01-01 opening
    assets:cash      10.00
    equity
",
        "bare.journal",
    )
    .expect("parses");
    let codes = CurrencyCodes::from_tags(&journal.commodity_tags);
    assert_eq!(codes.iso_code(""), Some("USD"));
    assert_eq!(codes.iso_code("€"), Some("EUR"));
    assert_eq!(
        codes
            .commodities_by_iso(&journal)
            .get("USD")
            .map(|c| c.0.as_str()),
        Some("")
    );
}

/// Rupees written `Rs`, a symbol no table knows, kept in an asset account
/// beside a stock. Without the tag `Rs` reads as a security.
const RUPEES_AS_RS: &str = "\
commodity Rs1,000.00  ; currency: INR
commodity 1,000. INFY

account assets:bank       ; type: A
account assets:broker     ; type: A
account equity:opening    ; type: E

P 2026-06-30 INFY Rs1,500.00

2026-01-01 Opening
    assets:bank            Rs100,000.00
    equity:opening

2026-02-01 Buy Infosys
    assets:broker          10 INFY @ Rs1,400.00
    assets:bank
";

/// `commodity Rs ; currency: INR` makes `Rs` money: the rupee balance is cash,
/// not an unpriced holding with no basis, and nothing asks for a price of
/// "Rs". The tag is what decides; untagged, the same books hold `Rs` as a
/// security.
#[test]
fn a_currency_tag_makes_a_plain_symbol_money() {
    let journal = parse_journal(RUPEES_AS_RS, "rs.journal").expect("parses");
    assert_eq!(held_symbols(&journal, "2026-06-30"), ["INFY"]);
    let report = compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope("2026-06-30"),
    )
    .expect("holdings compute");
    assert_eq!(report.base, "Rs");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let last_held = ledgeline_core::holdings::last_held_dates_with(
        &journal.transactions,
        &journal.accounts,
        &journal.commodity_tags,
        &scope("2026-06-30"),
    )
    .expect("last held");
    assert_eq!(last_held.keys().collect::<Vec<_>>(), ["INFY"]);

    let untagged = parse_journal(
        &RUPEES_AS_RS.replace("  ; currency: INR", ""),
        "rs-untagged.journal",
    )
    .expect("parses");
    assert_eq!(held_symbols(&untagged, "2026-06-30"), ["INFY", "Rs"]);
}
