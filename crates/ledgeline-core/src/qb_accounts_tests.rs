use super::*;
use crate::decimal::Dec;
use crate::parse_journal;
use crate::qb_journal::{ImportStatus, QbPosting, QbTransaction};
use crate::rules::generate::DateFormatGuess;

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|cell| (*cell).to_string()).collect()
}

/// The report's shape: a title band, the header, accounts, `TOTAL`, a footer.
fn sample_rows() -> Vec<Vec<String>> {
    vec![
        row(&["Harbor Lantern Supply Co."]),
        row(&["Account List"]),
        row(&[]),
        row(&[
            "Account #",
            "Account Name",
            "Type",
            "Detail type",
            "Description",
            "Total balance",
        ]),
        row(&[
            "1010",
            "Operating Checking",
            "Bank",
            "Checking",
            "",
            "12,000.00",
        ]),
        row(&["", "Petty Cash", "Bank", "Cash on hand", "", ""]),
        row(&[
            "1520",
            "Shop Equipment",
            "Fixed Assets",
            "Machinery & Equipment",
            "",
            "",
        ]),
        row(&[
            "1521",
            "Shop Equipment:Accumulated Depreciation",
            "Fixed Assets",
            "Accumulated Depreciation",
            "Straight line; 5 years",
            "",
        ]),
        row(&[
            "",
            "Shop Equipment:Hand Tools",
            "Fixed Assets",
            "Machinery & Equipment",
            "",
            "",
        ]),
        row(&[
            "6100",
            "Shop Supplies",
            "Expenses",
            "Supplies & Materials",
            "",
            "",
        ]),
        row(&["TOTAL", "", "", "", "", "12,000.00"]),
        row(&[" Saturday, December 12, 2026 10:43 PM GMT-07:00"]),
    ]
}

#[test]
fn the_header_is_found_by_its_labels_and_total_and_footer_are_skipped() {
    let list = parse_account_list(&sample_rows()).expect("parses");
    let names: Vec<&str> = list.accounts.iter().map(|a| a.list_name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Operating Checking",
            "Petty Cash",
            "Shop Equipment",
            "Shop Equipment:Accumulated Depreciation",
            "Shop Equipment:Hand Tools",
            "Shop Supplies",
        ]
    );
}

#[test]
fn each_segment_gets_its_own_number_and_an_unnumbered_one_none() {
    let list = parse_account_list(&sample_rows()).expect("parses");
    let exports: Vec<&str> = list
        .accounts
        .iter()
        .map(|a| a.export_name.as_str())
        .collect();
    assert_eq!(
        exports,
        [
            "1010 Operating Checking",
            "Petty Cash",
            "1520 Shop Equipment",
            "1520 Shop Equipment:1521 Accumulated Depreciation",
            "1520 Shop Equipment:Hand Tools",
            "6100 Shop Supplies",
        ]
    );
}

#[test]
fn deeper_nesting_numbers_every_level_and_skips_unnumbered_middles() {
    let rows = vec![
        row(&["Account #", "Account Name", "Type"]),
        row(&["7000", "Vehicles", "Expenses"]),
        row(&["", "Vehicles:Van", "Expenses"]),
        row(&["7012", "Vehicles:Van:Fuel", "Expenses"]),
    ];
    let list = parse_account_list(&rows).expect("parses");
    assert_eq!(list.accounts[2].export_name, "7000 Vehicles:Van:7012 Fuel");
}

#[test]
fn optional_columns_may_be_missing() {
    let rows = vec![
        row(&["Account", "Type"]),
        row(&["Checking", "Bank"]),
        row(&["Rent", "Expenses"]),
    ];
    let list = parse_account_list(&rows).expect("parses");
    assert_eq!(list.accounts.len(), 2);
    assert_eq!(list.accounts[0].number, None);
    assert_eq!(list.accounts[0].detail_type, None);
    assert_eq!(list.accounts[1].export_name, "Rent");
}

#[test]
fn a_number_stored_as_a_float_loses_its_point_zero() {
    let rows = vec![
        row(&["Account #", "Account Name", "Type"]),
        row(&["1010.0", "Checking", "Bank"]),
    ];
    let list = parse_account_list(&rows).expect("parses");
    assert_eq!(list.accounts[0].export_name, "1010 Checking");
}

#[test]
fn a_name_already_carrying_its_number_is_not_numbered_twice() {
    let rows = vec![
        row(&["Account #", "Account Name", "Type"]),
        row(&["1010", "1010 Checking", "Bank"]),
    ];
    let list = parse_account_list(&rows).expect("parses");
    assert_eq!(list.accounts[0].export_name, "1010 Checking");
}

#[test]
fn no_header_and_no_accounts_are_refused() {
    assert_eq!(
        parse_account_list(&[row(&["Date", "Amount"]), row(&["1", "2"])]),
        Err(AccountListError::NoHeader)
    );
    assert_eq!(
        parse_account_list(&[row(&["Account Name", "Type"]), row(&["TOTAL", ""])]),
        Err(AccountListError::NoAccounts)
    );
}

#[test]
fn find_matches_the_rebuilt_name_and_tolerates_spacing() {
    let list = parse_account_list(&sample_rows()).expect("parses");
    assert_eq!(
        list.find("1520 Shop Equipment:1521 Accumulated Depreciation")
            .map(|a| a.qb_type.as_str()),
        Some("Fixed Assets")
    );
    assert!(list.find("1520  Shop Equipment").is_some());
    assert!(list.find("Nonexistent").is_none());
}

// ---------------------------------------------------------------------------
// The type and tag table: one test per row
// ---------------------------------------------------------------------------

fn tags(qb_type: &str, detail: Option<&str>) -> (String, Vec<(&'static str, &'static str)>) {
    let class = classify(qb_type, detail).expect("a known type");
    (type_letter(class.account_type).to_string(), class.tags)
}

#[test]
fn bank_is_cash_with_no_tags() {
    assert_eq!(tags("Bank", Some("Checking")), ("C".into(), vec![]));
    assert_eq!(tags("Bank", Some("Cash on hand")), ("C".into(), vec![]));
}

#[test]
fn receivable_is_an_asset_on_the_receivables_line() {
    assert_eq!(
        tags(
            "Accounts receivable (A/R)",
            Some("Accounts Receivable (A/R)")
        ),
        (
            "A".into(),
            vec![("bsgroup", "Accounts receivable"), ("kpi", "receivable")]
        )
    );
}

#[test]
fn other_current_assets_and_their_details() {
    assert_eq!(
        tags("Other Current Assets", Some("Employee Cash Advances")),
        ("A".into(), vec![("bsgroup", "Other current assets")])
    );
    assert_eq!(
        tags("Other Current Assets", Some("Undeposited Funds")),
        ("C".into(), vec![])
    );
    assert_eq!(
        tags("Other Current Assets", Some("Inventory")),
        ("A".into(), vec![("bsgroup", "Inventory")])
    );
    assert_eq!(
        tags("Other Current Assets", Some("Prepaid Expenses")),
        (
            "A".into(),
            vec![("bsgroup", "Other current assets"), ("kpi", "prepaid")]
        )
    );
}

#[test]
fn fixed_assets_are_noncurrent_and_accumulated_depreciation_is_a_valuation_adjustment() {
    assert_eq!(
        tags("Fixed Assets", Some("Vehicles")),
        (
            "A".into(),
            vec![("bsterm", "noncurrent"), ("bsgroup", "Fixed assets")]
        )
    );
    assert_eq!(
        tags("Fixed Assets", Some("Accumulated Depreciation")),
        (
            "A".into(),
            vec![
                ("bsterm", "noncurrent"),
                ("bsgroup", "Fixed assets"),
                ("valuation", "depreciation")
            ]
        )
    );
}

#[test]
fn other_assets_are_noncurrent_and_accumulated_amortization_adjusts_value() {
    assert_eq!(
        tags("Other Assets", Some("Other Long-term Assets")),
        (
            "A".into(),
            vec![("bsterm", "noncurrent"), ("bsgroup", "Other assets")]
        )
    );
    assert_eq!(
        tags(
            "Other Assets",
            Some("Accumulated Amortization of Other Assets")
        ),
        (
            "A".into(),
            vec![
                ("bsterm", "noncurrent"),
                ("bsgroup", "Other assets"),
                ("valuation", "depreciation")
            ]
        )
    );
}

#[test]
fn payable_is_a_liability_on_the_payables_line() {
    assert_eq!(
        tags("Accounts payable (A/P)", None),
        (
            "L".into(),
            vec![("bsgroup", "Accounts payable"), ("kpi", "payable")]
        )
    );
}

#[test]
fn credit_cards_and_other_current_liabilities() {
    assert_eq!(
        tags("Credit Card", None),
        ("L".into(), vec![("bsgroup", "Credit cards")])
    );
    assert_eq!(
        tags("Other Current Liabilities", Some("Sales Tax Payable")),
        ("L".into(), vec![("bsgroup", "Other current liabilities")])
    );
    assert_eq!(
        tags("Other Current Liabilities", Some("Payroll Clearing")),
        ("L".into(), vec![("bsgroup", "Other current liabilities")])
    );
    assert_eq!(
        tags("Other Current Liabilities", Some("Deferred Revenue")),
        (
            "L".into(),
            vec![
                ("bsgroup", "Other current liabilities"),
                ("kpi", "deferred-revenue")
            ]
        )
    );
}

#[test]
fn long_term_liabilities_are_noncurrent_debt() {
    assert_eq!(
        tags("Long Term Liabilities", Some("Shareholder Notes Payable")),
        (
            "L".into(),
            vec![("bsterm", "noncurrent"), ("bsgroup", "Long-term debt")]
        )
    );
}

#[test]
fn equity_and_income() {
    assert_eq!(
        tags("Equity", Some("Retained Earnings")),
        ("E".into(), vec![])
    );
    assert_eq!(
        tags("Income", Some("Sales of Product Income")),
        ("R".into(), vec![])
    );
    assert_eq!(
        tags("Other Income", Some("Interest Earned")),
        ("R".into(), vec![("issection", "other")])
    );
}

#[test]
fn cost_of_goods_sold_is_the_cogs_box() {
    assert_eq!(
        tags("Cost of Goods Sold", Some("Supplies & Materials - COGS")),
        ("X".into(), vec![("issection", "cogs")])
    );
}

#[test]
fn expenses_and_their_roles() {
    assert_eq!(
        tags("Expenses", Some("Rent or Lease of Buildings")),
        ("X".into(), vec![])
    );
    assert_eq!(
        tags("Expenses", Some("Advertising/Promotional")),
        ("X".into(), vec![("kpi", "sales-marketing")])
    );
    assert_eq!(
        tags("Expenses", Some("Legal & Professional Fees")),
        ("X".into(), vec![("kpi", "ga")])
    );
    assert_eq!(
        tags("Expenses", Some("Office/General Administrative Expenses")),
        ("X".into(), vec![("kpi", "ga")])
    );
    assert_eq!(
        tags("Expenses", Some("Interest Paid")),
        ("X".into(), vec![("issection", "interest")])
    );
    assert_eq!(
        tags("Expenses", Some("Income Tax Expense")),
        ("X".into(), vec![("issection", "tax")])
    );
}

#[test]
fn other_expense_and_depreciation() {
    assert_eq!(
        tags("Other Expense", Some("Penalties & Settlements")),
        ("X".into(), vec![("issection", "other")])
    );
    assert_eq!(
        tags("Other Expense", Some("Depreciation")),
        ("X".into(), vec![("issection", "depreciation")])
    );
    assert_eq!(
        tags("Other Expense", Some("Amortization")),
        ("X".into(), vec![("issection", "depreciation")])
    );
}

#[test]
fn an_unknown_type_is_left_to_a_person() {
    assert_eq!(classify("Something New", None), None);
}

#[test]
fn every_tag_the_table_writes_is_one_ledgeline_reads() {
    use crate::holdings::classify::parse_valuation_tag;
    use crate::reports::{parse_bs_term_tag, parse_is_section_tag, parse_kpi_tag};
    let types = [
        ("Bank", None),
        ("Accounts receivable (A/R)", None),
        ("Other Current Assets", Some("Prepaid Expenses")),
        ("Other Current Assets", Some("Inventory")),
        ("Fixed Assets", Some("Accumulated Depreciation")),
        (
            "Other Assets",
            Some("Accumulated Amortization of Other Assets"),
        ),
        ("Accounts payable (A/P)", None),
        ("Credit Card", None),
        ("Other Current Liabilities", Some("Deferred Revenue")),
        ("Long Term Liabilities", None),
        ("Equity", None),
        ("Income", None),
        ("Other Income", None),
        ("Cost of Goods Sold", None),
        ("Expenses", Some("Advertising/Promotional")),
        ("Expenses", Some("Legal & Professional Fees")),
        ("Expenses", Some("Interest Paid")),
        ("Expenses", Some("Income Tax Expense")),
        ("Other Expense", Some("Depreciation")),
        ("Other Expense", None),
    ];
    for (kind, detail) in types {
        let class = classify(kind, detail).expect("known");
        for (tag, value) in class.tags {
            let read = match tag {
                "bsgroup" => !value.is_empty(),
                "bsterm" => parse_bs_term_tag(value).is_some(),
                "issection" => parse_is_section_tag(value).is_some(),
                "kpi" => parse_kpi_tag(value).is_some_and(|role| {
                    crate::reports::expected_type(role)
                        == crate::reports::account_types::root_type(class.account_type)
                }),
                "valuation" => parse_valuation_tag(value).is_some(),
                other => panic!("{kind}: unexpected tag {other}"),
            };
            assert!(
                read,
                "{kind} / {detail:?}: {tag}: {value} is not read as meant"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Sanitizing
// ---------------------------------------------------------------------------

#[test]
fn ordinary_names_pass_through_untouched() {
    for name in [
        "1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr",
        "Rent (Old)",
        "Meals/Entertainment",
    ] {
        assert_eq!(sanitize_name(name), name);
    }
}

#[test]
fn whitespace_hledger_would_misread_is_collapsed() {
    assert_eq!(sanitize_name("Office  Supplies"), "Office Supplies");
    assert_eq!(sanitize_name("Office\tSupplies"), "Office Supplies");
    assert_eq!(sanitize_name(" Office Supplies "), "Office Supplies");
    assert_eq!(sanitize_name("Parent : Child"), "Parent:Child");
    assert_eq!(sanitize_name("Line\nBreak"), "Line Break");
}

#[test]
fn comment_characters_are_replaced() {
    assert_eq!(sanitize_name("Smith; Jones"), "Smith, Jones");
    assert_eq!(sanitize_name("Loan #2"), "Loan No.2");
}

#[test]
fn empty_segments_are_dropped_and_a_leading_bracket_pair_removed() {
    assert_eq!(sanitize_name("A::B:"), "A:B");
    assert_eq!(sanitize_name("(Old) Checking"), "Old Checking");
    assert_eq!(sanitize_name("[Draft] Sales:Web"), "Draft Sales:Web");
    assert_eq!(sanitize_name("   "), "Unnamed");
}

#[test]
fn every_sanitized_name_is_one_the_accounts_editor_writes() {
    for raw in [
        "Office  Supplies",
        "Loan #2; old",
        "(Old) Checking",
        " : x : ",
        &"long ".repeat(100),
    ] {
        let name = sanitize_name(raw);
        let doc = crate::accounts::AccountDoc::parse("");
        let plan = crate::accounts::AccountPlan {
            edits: vec![crate::accounts::AccountEdit::Declare {
                name: name.clone(),
                tags: vec![("type".into(), "A".into())],
                note: String::new(),
            }],
        };
        let text = doc.apply(&plan).unwrap_or_else(|e| panic!("{name:?}: {e}"));
        doc.verify(&plan, &text).expect("round-trips");
        assert_eq!(sanitize_name(&name), name, "sanitizing is idempotent");
    }
}

#[test]
fn a_description_becomes_a_note_that_reads_back_as_text() {
    assert_eq!(
        declaration_note("Straight line; 5 years"),
        "Straight line, 5 years"
    );
    assert_eq!(declaration_note("Note: see binder"), "Note - see binder");
    assert_eq!(declaration_note("two\nlines"), "two lines");
    let long = declaration_note(&"word ".repeat(200));
    assert!(long.len() <= crate::accounts::MAX_NOTE_BYTES && long.ends_with('…'));
}

// ---------------------------------------------------------------------------
// Fallbacks
// ---------------------------------------------------------------------------

#[test]
fn numbers_suggest_a_type_by_their_leading_digit() {
    let cases = [
        ("1010 Checking", Some("A")),
        ("2000 Accounts Payable", Some("L")),
        ("3900 Retained Earnings", Some("E")),
        ("4000 Sales", Some("R")),
        ("5000 Cost of Goods Sold", Some("X")),
        ("8003 Misc", Some("X")),
        ("9100 Other", Some("X")),
        ("1520 Equipment:1521 Accum Depr", Some("A")),
        ("Checking", None),
        ("12 Short", None),
        ("0100 Odd", None),
    ];
    for (name, expected) in cases {
        assert_eq!(
            suggest_type_from_number(name).map(type_letter),
            expected,
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------
// Keep plans
// ---------------------------------------------------------------------------

fn posting(account: &str, cents: i128) -> QbPosting {
    QbPosting::new(account, Dec::new(cents, 2))
}

fn export(postings: &[(&str, i128)]) -> QbJournal {
    QbJournal::new(
        vec![QbTransaction {
            id: "1".into(),
            date: "2026-01-02".into(),
            transaction_type: "Journal Entry".into(),
            num: None,
            name: None,
            postings: postings.iter().map(|(a, c)| posting(a, *c)).collect(),
            status: ImportStatus::Unmarked,
        }],
        DateFormatGuess {
            format: "%m/%d/%Y".into(),
            confidence: 1.0,
            ambiguous: false,
        },
        ImportSource::QuickBooks,
    )
}

fn journal(text: &str) -> Journal {
    parse_journal(text, "t.journal").expect("parses")
}

#[test]
fn a_plan_lists_parents_first_with_the_lists_types() {
    let list = parse_account_list(&sample_rows()).expect("parses");
    let parsed = export(&[
        ("1520 Shop Equipment:1521 Accumulated Depreciation", -10000),
        ("1010 Operating Checking", 10000),
    ]);
    let plan = keep_plan(&parsed, &journal(""), Some(&list));
    let rows: Vec<(&str, bool, Option<&str>)> = plan
        .pending
        .iter()
        .map(|a| {
            (
                a.name.as_str(),
                a.parent_only,
                a.suggested.map(|(k, _)| type_letter(k)),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("1520 Shop Equipment", true, Some("A")),
            (
                "1520 Shop Equipment:1521 Accumulated Depreciation",
                false,
                Some("A")
            ),
            ("1010 Operating Checking", false, Some("C")),
        ]
    );
    assert_eq!(plan.pending[1].note, "Straight line, 5 years");
}

#[test]
fn without_a_list_the_number_then_the_sign_suggest() {
    let parsed = export(&[("4000 Sales", -500), ("Mystery", 500)]);
    let plan = keep_plan(&parsed, &journal(""), None);
    let sources: Vec<_> = plan
        .pending
        .iter()
        .map(|a| a.suggested.map(|(k, s)| (type_letter(k), s)))
        .collect();
    assert_eq!(
        sources,
        [
            Some(("R", TypeSource::Number)),
            Some(("X", TypeSource::Sign))
        ]
    );
}

#[test]
fn a_parent_takes_the_type_its_children_agree_on() {
    let parsed = export(&[("Vehicles:6010 Fuel", 500), ("Vehicles:6020 Repairs", -500)]);
    let plan = keep_plan(&parsed, &journal(""), None);
    assert_eq!(plan.pending[0].name, "Vehicles");
    assert_eq!(
        plan.pending[0].suggested,
        Some((AccountType::Expense, TypeSource::Children))
    );
}

#[test]
fn declared_and_aliased_accounts_are_not_pending() {
    let parsed = export(&[
        ("1010 Operating Checking", 100),
        ("6100 Shop Supplies", -50),
        ("Old Name", -50),
    ]);
    let book =
        journal("alias Old Name = expenses:old\naccount 1010 Operating Checking  ; type: C\n");
    let plan = keep_plan(&parsed, &book, None);
    let pending: Vec<&str> = plan.pending.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(pending, ["6100 Shop Supplies"]);
    assert_eq!(plan.aliased, 1);
}

#[test]
fn a_declared_account_is_offered_only_the_tags_it_lacks() {
    let list = parse_account_list(&[
        row(&["Account #", "Account Name", "Type"]),
        row(&["2000", "Accounts Payable", "Accounts payable (A/P)"]),
        row(&["1010", "Checking", "Bank"]),
    ])
    .expect("parses");
    let parsed = export(&[("2000 Accounts Payable", -100), ("1010 Checking", 100)]);
    let book = journal(
        "account 2000 Accounts Payable  ; type: L, kpi: payable\naccount 1010 Checking  ; type: L\n",
    );
    let plan = keep_plan(&parsed, &book, Some(&list));
    assert_eq!(plan.declared.len(), 2);
    assert_eq!(
        plan.declared[0].add_tags,
        vec![("bsgroup".to_string(), "Accounts payable".to_string())]
    );
    assert_eq!(plan.declared[0].differs, None);
    assert_eq!(
        plan.declared[1].differs.as_deref(),
        Some("declared L, the Account List says C")
    );
    assert!(plan.declared[1].add_tags.is_empty());
}

#[test]
fn sanitized_names_are_listed() {
    let parsed = export(&[("Office  Supplies", 100), ("Loan #2", -100)]);
    let plan = keep_plan(&parsed, &journal(""), None);
    assert_eq!(
        plan.sanitized,
        vec![
            (
                "Office  Supplies".to_string(),
                "Office Supplies".to_string()
            ),
            ("Loan #2".to_string(), "Loan No.2".to_string())
        ]
    );
}

#[test]
fn list_match_reports_unused_and_missing_accounts() {
    let list = parse_account_list(&sample_rows()).expect("parses");
    let parsed = export(&[
        ("1520 Shop Equipment:Hand Tools", 100),
        ("9999 Not Listed", -100),
    ]);
    let matched = list_match(&parsed, &list);
    assert_eq!(matched.missing, ["9999 Not Listed"]);
    assert_eq!(
        matched.unused,
        [
            "1010 Operating Checking",
            "Petty Cash",
            "1520 Shop Equipment:1521 Accumulated Depreciation",
            "6100 Shop Supplies"
        ]
    );
}

#[test]
fn children_drop_the_tags_their_parent_gives() {
    let batch = vec![
        NewDeclaration {
            name: "1520 Shop Equipment".into(),
            tags: vec![
                ("type".into(), "A".into()),
                ("bsterm".into(), "noncurrent".into()),
                ("bsgroup".into(), "Fixed assets".into()),
            ],
            note: String::new(),
        },
        NewDeclaration {
            name: "1520 Shop Equipment:1521 Accumulated Depreciation".into(),
            tags: vec![
                ("type".into(), "A".into()),
                ("bsterm".into(), "noncurrent".into()),
                ("bsgroup".into(), "Fixed assets".into()),
                ("valuation".into(), "depreciation".into()),
            ],
            note: String::new(),
        },
    ];
    let pruned = without_inherited(&journal(""), batch);
    assert_eq!(pruned[0].tags.len(), 3);
    assert_eq!(
        pruned[1].tags,
        vec![("valuation".to_string(), "depreciation".to_string())]
    );
}

#[test]
fn an_existing_parent_declaration_is_inherited_from_too() {
    let book = journal("account Vehicles  ; type: Expense\n");
    let pruned = without_inherited(
        &book,
        vec![NewDeclaration {
            name: "Vehicles:Fuel".into(),
            tags: vec![("type".into(), "X".into())],
            note: String::new(),
        }],
    );
    assert!(pruned[0].tags.is_empty());
}

#[test]
fn keep_declarations_carry_list_tags_only_for_the_lists_type() {
    let account = KeepAccount {
        source: "2000 AP".into(),
        name: "2000 AP".into(),
        parent_only: false,
        suggested: Some((AccountType::Liability, TypeSource::List)),
        qb_type: Some("Accounts payable (A/P)".into()),
        detail_type: None,
        tags: vec![("kpi".into(), "payable".into())],
        note: "Trade".into(),
    };
    let same = keep_declaration(&account, AccountType::Liability);
    assert_eq!(same.tags.len(), 2);
    let changed = keep_declaration(&account, AccountType::Asset);
    assert_eq!(changed.tags, vec![("type".to_string(), "A".to_string())]);
    assert_eq!(changed.note, "Trade");
}

// ---------------------------------------------------------------------------
// The default mode
// ---------------------------------------------------------------------------

#[test]
fn a_new_ledger_keeps_names_and_an_existing_one_renames() {
    let parsed = export(&[("1010 Checking", 100), ("4000 Sales", -100)]);
    assert_eq!(default_mode(&parsed, &journal("")), NameMode::Keep);
    let books = journal("2026-01-01 x\n    assets:a  $1\n    income:b\n");
    assert_eq!(default_mode(&parsed, &books), NameMode::Rename);
}

#[test]
fn the_journal_remembers_which_mode_it_was_imported_with() {
    let parsed = export(&[("1010 Checking", 100), ("4000 Sales", -100)]);
    let kept = journal("2026-01-01 x\n    1010 Checking  $1\n    4000 Sales\n");
    assert_eq!(default_mode(&parsed, &kept), NameMode::Keep);
    let renamed =
        journal("alias 1010 Checking = assets:checking\nalias 4000 Sales = income:sales\n");
    assert_eq!(default_mode(&parsed, &renamed), NameMode::Rename);
}

#[test]
fn only_quickbooks_offers_keep() {
    let mut parsed = export(&[("Checking", 100), ("Food", -100)]);
    parsed.source = ImportSource::Qif;
    assert_eq!(default_mode(&parsed, &journal("")), NameMode::Rename);
}

#[test]
fn a_kept_name_that_had_to_change_is_remembered() {
    let parsed = export(&[("Loan #2", -100), ("1010 Checking", 100)]);
    let plan = keep_plan(&parsed, &journal(""), None);
    let tags = |at: usize| keep_declaration(&plan.pending[at], AccountType::Liability).tags;
    assert_eq!(
        tags(0),
        [
            ("type".to_string(), "L".to_string()),
            ("original".to_string(), "Loan #2".to_string())
        ]
    );
    assert_eq!(tags(1), [("type".to_string(), "L".to_string())]);

    let kept = journal("account Loan No.2  ; type: L, original: Loan #2\n");
    let plan = keep_plan(&parsed, &kept, None);
    let pending: Vec<&str> = plan.pending.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(pending, ["1010 Checking"]);
    assert_eq!(plan.aliased, 0);
}
