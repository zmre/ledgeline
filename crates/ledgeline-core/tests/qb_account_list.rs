//! QuickBooks' Account List report, read from the committed fixtures in
//! `fixtures/import/qb-journal/` (`account-list.xlsx` and `account-list.csv`,
//! the same invented chart in both), and matched against the Journal report
//! fixtures beside them.

mod common;

use ledgeline_core::qb_accounts::{
    self, AccountList, TypeSource, keep_plan, list_match, read_account_list, type_letter,
};
use ledgeline_core::qb_journal;

fn fixture(name: &str) -> Vec<u8> {
    let path = common::fixtures_dir().join("import/qb-journal").join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("fixture {name} should read: {error}"))
}

fn list(name: &str) -> AccountList {
    read_account_list(name, &fixture(name))
        .unwrap_or_else(|error| panic!("{name} should read as an Account List: {error}"))
}

#[test]
fn the_workbook_reads_every_account_and_skips_the_title_total_and_footer() {
    let list = list("account-list.xlsx");
    assert_eq!(list.accounts.len(), 49);
    assert_eq!(
        list.accounts.first().map(|a| a.list_name.as_str()),
        Some("Riverbank BUSINESS CHECKING (0002)")
    );
    assert_eq!(
        list.accounts.last().map(|a| a.export_name.as_str()),
        Some("8000 Interest Paid")
    );
    assert!(
        list.accounts
            .iter()
            .all(|a| !a.list_name.eq_ignore_ascii_case("total") && !a.list_name.contains("2026"))
    );
}

#[test]
fn the_csv_reads_the_same_accounts_as_the_workbook() {
    assert_eq!(list("account-list.csv"), list("account-list.xlsx"));
}

#[test]
fn export_names_are_rebuilt_segment_by_segment() {
    let list = list("account-list.xlsx");
    let export = |list_name: &str| {
        list.accounts
            .iter()
            .find(|a| a.list_name == list_name)
            .map(|a| a.export_name.clone())
            .unwrap_or_else(|| panic!("{list_name} is listed"))
    };
    assert_eq!(
        export("Computer & Office Equipment:Computer & Equipment - Accum Depr"),
        "1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr"
    );
    // A number the workbook stores as a number, not text.
    assert_eq!(
        export("Facilities & Ops:Software and Cloud Services"),
        "6600 Facilities & Ops:6620 Software and Cloud Services"
    );
    assert_eq!(export("Reserve Savings"), "1010 Reserve Savings");
    // Two deep, with an unnumbered middle.
    assert_eq!(
        export("Facilities & Ops:Cleaning:Window Service"),
        "6600 Facilities & Ops:Cleaning:6641 Window Service"
    );
    assert_eq!(export("Opening Balance Equity"), "Opening Balance Equity");
}

#[test]
fn descriptions_and_detail_types_come_through() {
    let list = list("account-list.xlsx");
    let prepaid = list.find("1310 Prepaid Insurance").expect("listed");
    assert_eq!(prepaid.detail_type.as_deref(), Some("Prepaid Expenses"));
    assert_eq!(
        prepaid.description.as_deref(),
        Some("Annual policy; renews each March")
    );
}

#[test]
fn every_account_in_the_list_has_a_known_type() {
    for account in list("account-list.xlsx").accounts {
        assert!(
            qb_accounts::classify(&account.qb_type, account.detail_type.as_deref()).is_some(),
            "{} ({})",
            account.list_name,
            account.qb_type
        );
    }
}

#[test]
fn the_full_report_is_covered_and_the_rest_of_the_list_is_unused() {
    let parsed = qb_journal::parse(&fixture("report.xlsx")).expect("parses");
    let matched = list_match(&parsed, &list("account-list.xlsx"));
    assert!(matched.missing.is_empty(), "{:?}", matched.missing);
    assert!(
        matched
            .unused
            .contains(&"1350 Undeposited Funds".to_string())
    );
    assert!(
        !matched
            .unused
            .contains(&"1520 Computer & Office Equipment".to_string())
    );
    // A parent of an account the export uses is used.
    assert!(!matched.unused.contains(&"6100 G&A".to_string()));
}

#[test]
fn an_export_account_the_list_lacks_is_reported_missing() {
    let parsed = qb_journal::parse(&fixture("uncategorized.xlsx")).expect("parses");
    let matched = list_match(&parsed, &list("account-list.csv"));
    assert_eq!(matched.missing, ["6999 Uncategorized Expense"]);
}

#[test]
fn a_keep_plan_over_the_full_report_takes_every_type_from_the_list() {
    let parsed = qb_journal::parse(&fixture("report.xlsx")).expect("parses");
    let journal = ledgeline_core::parse_journal("", "empty.journal").expect("parses");
    let plan = keep_plan(&parsed, &journal, Some(&list("account-list.xlsx")));
    assert!(plan.sanitized.is_empty());
    let types: Vec<(&str, &str)> = plan
        .pending
        .iter()
        .map(|account| {
            assert_eq!(
                account.suggested.map(|(_, source)| source),
                Some(TypeSource::List),
                "{}",
                account.name
            );
            (
                account.name.as_str(),
                account
                    .suggested
                    .map(|(kind, _)| type_letter(kind))
                    .unwrap_or_default(),
            )
        })
        .collect();
    for (name, letter) in [
        ("Riverbank BUSINESS CHECKING (0002)", "C"),
        ("1520 Computer & Office Equipment", "A"),
        ("2000 Accounts Payable", "L"),
        ("3900 Retained Earnings", "E"),
        ("6300 Professional Fees", "X"),
        ("6300 Professional Fees:6310 Legal Fees", "X"),
    ] {
        assert!(
            types.contains(&(name, letter)),
            "{name} as {letter}: {types:?}"
        );
    }
    let parent = plan
        .pending
        .iter()
        .position(|a| a.name == "6300 Professional Fees")
        .expect("the parent is pending");
    let child = plan
        .pending
        .iter()
        .position(|a| a.name == "6300 Professional Fees:6310 Legal Fees")
        .expect("the child is pending");
    assert!(parent < child, "parents come first");
    assert!(plan.pending[parent].parent_only);
}
