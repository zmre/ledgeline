//! The mapping step's suggested journal accounts (the account tree is
//! derived from the export, then reviewed by the user before any alias is
//! saved), over real importer output.

mod common;

use common::fixtures_dir;
use ledgeline_core::qb_import::suggest_accounts;
use ledgeline_core::qb_journal::{QbJournal, SourceAccountKind};
use ledgeline_core::reports::account_types::{AccountType, AccountTypes};
use std::collections::BTreeMap;

fn read(path: &str) -> Vec<u8> {
    std::fs::read(fixtures_dir().join(path)).expect("fixture exists")
}

fn accounts(parsed: &QbJournal) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for posting in parsed.transactions.iter().flat_map(|txn| &txn.postings) {
        if !seen.contains(&posting.account) {
            seen.push(posting.account.clone());
        }
    }
    seen
}

fn suggestions(parsed: &QbJournal, existing: &[&str]) -> BTreeMap<String, String> {
    let existing: Vec<String> = existing.iter().map(|name| (*name).to_string()).collect();
    suggest_accounts(
        parsed,
        &accounts(parsed),
        &existing,
        &AccountTypes::new(&[]),
    )
}

/// A category that has the name of a bank account isn't that account: what was spent
/// would be in the bank then.
#[test]
fn a_category_is_never_suggested_as_an_account_that_holds_money() {
    let file = b"!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-10.00\nPShop\n\
                 LSavings\n^\nD1/6/26\nT-20.00\nPShop\nLGifts\n^\n";
    let parsed = ledgeline_core::qif_import::parse_and_import("books.qif", file).expect("imports");
    let held = [
        "assets:bank:Savings",
        "liabilities:gifts",
        "expenses:presents:gifts",
        "income:checking",
    ];
    let suggested = suggestions(&parsed, &held);
    assert_eq!(suggested["Savings"], "expenses:Savings");
    assert_eq!(suggested["Gifts"], "expenses:presents:gifts");
    assert_eq!(suggested["Checking"], "assets:bank:Checking");

    // By what the journal says it is, in any language.
    let types = AccountTypes::from_declared(BTreeMap::from([(
        "Aktiva:Savings".to_string(),
        AccountType::Asset,
    )]));
    let held = ["Aktiva:Savings".to_string()];
    let suggested = suggest_accounts(&parsed, &accounts(&parsed), &held, &types);
    assert_eq!(suggested["Savings"], "expenses:Savings");
}

#[test]
fn qif_registers_take_their_declared_kind_and_every_account_gets_a_suggestion() {
    let parsed = ledgeline_core::qif_import::parse_and_import(
        "multi-account.qif",
        &read("import/qif/multi-account.qif"),
    )
    .expect("imports");
    assert_eq!(parsed.sources["Visa"].kind, SourceAccountKind::CreditCard);
    assert_eq!(parsed.sources["Wallet"].kind, SourceAccountKind::Cash);
    assert_eq!(
        parsed.sources["Car Loan"].kind,
        SourceAccountKind::OtherLiability
    );

    let suggested = suggestions(&parsed, &[]);
    assert_eq!(suggested["Checking"], "assets:bank:Checking");
    assert_eq!(suggested["Visa"], "liabilities:credit cards:Visa");
    assert_eq!(suggested["Wallet"], "assets:cash:Wallet");
    assert_eq!(
        suggested["Equity:Opening Balances"],
        "equity:opening balances"
    );
    let unsuggested: Vec<String> = accounts(&parsed)
        .into_iter()
        .filter(|account| !suggested.contains_key(account))
        .collect();
    assert!(unsuggested.is_empty(), "no suggestion for {unsuggested:?}");
}

#[test]
fn an_existing_account_with_the_same_last_segment_is_preferred_when_it_is_the_only_one() {
    let parsed = ledgeline_core::qif_import::parse_and_import(
        "multi-account.qif",
        &read("import/qif/multi-account.qif"),
    )
    .expect("imports");
    let suggested = suggestions(
        &parsed,
        &[
            "assets:bank:chase:checking",
            "assets:wallet",
            "assets:old:wallet",
        ],
    );
    assert_eq!(suggested["Checking"], "assets:bank:chase:checking");
    // Two existing accounts end in `wallet`: neither is guessed.
    assert_eq!(suggested["Wallet"], "assets:cash:Wallet");
}

/// What has no name in the source gets the name hledger books use for it, or
/// the journal's own account for the same thing.
#[test]
fn openings_corrections_no_category_and_transfers_have_usual_accounts() {
    let parsed = ledgeline_core::qif_import::parse_and_import(
        "books.qif",
        b"!Account\nNA\nTBank\n^\n!Type:Bank\n\
          D1/20/26\nT9\nL[A]\n^\nD2/20/26\nT1\nL[A]\n^\nD2/20/26\nT-1\nL?\n^\n\
          D3/20/26\nT-30\nLMoved\n^\nD4/20/26\nT-40\nLMoved\n^\n\
          !Account\nNB\nTBank\n^\n!Type:Bank\nD3/21/26\nT30\nLMoved\n^\nD4/22/26\nT40\nLMoved\n^\n",
    )
    .expect("imports");
    let names = [
        "Equity:Opening Balances",
        "Equity:Balance Adjustments",
        "?",
        "Moved",
    ];
    let suggested = suggestions(&parsed, &[]);
    assert_eq!(
        names.map(|name| suggested[name].as_str()),
        [
            "equity:opening balances",
            "equity:balance adjustments",
            "expenses:Uncategorized",
            "equity:transfers:Moved",
        ]
    );
    let suggested = suggestions(
        &parsed,
        &["Equity:Start:Opening Balances", "costs:uncategorized"],
    );
    assert_eq!(
        (suggested[names[0]].as_str(), suggested[names[2]].as_str()),
        ("Equity:Start:Opening Balances", "costs:uncategorized")
    );
}

#[test]
fn single_entry_tracked_accounts_and_categories_split_by_sign() {
    let parsed = ledgeline_core::single_entry::parse(&read("import/single-entry/monarch.csv"))
        .expect("parses");
    let suggested = suggestions(&parsed, &[]);
    assert_eq!(
        suggested["Chase Checking (...1234)"],
        "assets:Chase Checking (...1234)"
    );
    assert_eq!(
        suggested["Restaurants & Bars"],
        "expenses:Restaurants & Bars"
    );
    assert!(
        suggested
            .values()
            .any(|account| account.starts_with("income:")),
        "a paycheck category reads as income: {suggested:?}"
    );
}

#[test]
fn hierarchical_sources_are_suggested_as_written() {
    let parsed =
        ledgeline_core::grouped_csv::parse(&read("import/grouped-csv/gnucash-multiline.csv"))
            .expect("parses");
    let suggested = suggestions(&parsed, &[]);
    for account in accounts(&parsed) {
        assert_eq!(suggested.get(&account), Some(&account));
    }
}
