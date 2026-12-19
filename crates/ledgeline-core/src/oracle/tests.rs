use super::*;
use crate::Dec;
use crate::hledger::json::{PostingKind, Status};

fn amount(commodity: &str, mantissa: i128, places: u32, precision: u32) -> CanonAmount {
    CanonAmount {
        commodity: commodity.to_string(),
        quantity: Dec::new(mantissa, places),
        precision,
        cost: None,
    }
}

fn posting(account: &str, amounts: Vec<CanonAmount>) -> CanonPosting {
    CanonPosting {
        account: account.to_string(),
        kind: PostingKind::Real,
        status: Status::Unmarked,
        amounts,
        assertion: None,
        comment: String::new(),
        tags: Vec::new(),
    }
}

fn txn(date: &str, description: &str, cents: i128) -> CanonTransaction {
    CanonTransaction {
        date: date.to_string(),
        date2: None,
        status: Status::Unmarked,
        code: String::new(),
        description: description.to_string(),
        comment: String::new(),
        tags: Vec::new(),
        postings: vec![
            posting("expenses:food", vec![amount("$", cents, 2, 2)]),
            posting("assets:checking", vec![amount("$", -cents, 2, 2)]),
        ],
    }
}

fn books() -> Vec<CanonTransaction> {
    vec![
        txn("2026-01-02", "Coffee", 345),
        txn("2026-01-03", "Grocer", 4_210),
        txn("2026-01-04", "Rent", 185_000),
    ]
}

fn fields(diffs: &[Difference]) -> Vec<Field> {
    diffs.iter().map(|d| d.field).collect()
}

#[test]
fn identical_books_pass() {
    assert_eq!(compare(&books(), &books()), Vec::new());
}

#[test]
fn rounding_within_half_a_display_unit_passes() {
    // hledger has 10.555 at display precision 2; 10.56 and 10.55 are both
    // within 0.005.
    let expected = vec![CanonTransaction {
        postings: vec![
            posting("expenses:food", vec![amount("$", 10_555, 3, 2)]),
            posting("assets:checking", vec![amount("$", -10_555, 3, 2)]),
        ],
        ..txn("2026-01-02", "Coffee", 0)
    }];
    for ours in [1_056, 1_055] {
        let actual = vec![CanonTransaction {
            postings: vec![
                posting("expenses:food", vec![amount("$", ours, 2, 2)]),
                posting("assets:checking", vec![amount("$", -ours, 2, 2)]),
            ],
            ..expected[0].clone()
        }];
        assert_eq!(compare(&expected, &actual), Vec::new(), "{ours}");
    }
}

#[test]
fn just_over_half_a_unit_fails() {
    let expected = vec![CanonTransaction {
        postings: vec![
            posting("expenses:food", vec![amount("$", 10_555, 3, 2)]),
            posting("assets:checking", vec![amount("$", -10_555, 3, 2)]),
        ],
        ..txn("2026-01-02", "Coffee", 0)
    }];
    let mut actual = expected.clone();
    actual[0].postings[0].amounts[0].quantity = Dec::new(10_561, 3);
    let diffs = compare(&expected, &actual);
    assert_eq!(fields(&diffs), vec![Field::Quantity]);
    let shown = diffs[0].to_string();
    assert!(shown.contains("txn #1 2026-01-02 \"Coffee\""), "{shown}");
    assert!(shown.contains("posting 1 (expenses:food)"), "{shown}");
    assert!(shown.contains("hledger 10.555 $"), "{shown}");
    assert!(shown.contains("ours 10.561 $ (beyond ±0.005)"), "{shown}");
}

#[test]
fn a_sign_flip_of_one_cent_fails() {
    // 0.01 against -0.01: 0.02 apart, which half a unit at precision 0
    // would allow, but opposite signs fail whatever the size.
    let cent = |m: i128| {
        let mut books = books();
        books[0].postings[0].amounts[0] = amount("$", m, 2, 0);
        books[0].postings[1].amounts[0] = amount("$", -m, 2, 0);
        books
    };
    let diffs = compare(&cent(1), &cent(-1));
    assert_eq!(fields(&diffs), vec![Field::Sign, Field::Sign]);
    assert!(
        diffs[0]
            .to_string()
            .contains("sign: hledger 0.01 $ | ours -0.01 $")
    );
}

#[test]
fn an_account_swap_fails() {
    let expected = books();
    let mut actual = books();
    actual[1].postings[0].account = "expenses:dining".to_string();
    let diffs = compare(&expected, &actual);
    assert_eq!(fields(&diffs), vec![Field::Account]);
    assert_eq!(diffs[0].expected, "expenses:food");
    assert_eq!(diffs[0].actual, "expenses:dining");
}

#[test]
fn a_missing_transaction_is_named() {
    let expected = books();
    let actual = vec![books()[0].clone(), books()[2].clone()];
    let diffs = compare(&expected, &actual);
    assert_eq!(
        fields(&diffs),
        vec![Field::TransactionCount, Field::MissingTransaction]
    );
    assert_eq!(
        diffs[1]
            .transaction
            .as_ref()
            .map(|t| t.description.as_str()),
        Some("Grocer")
    );
}

#[test]
fn an_extra_transaction_is_named() {
    let expected = books();
    let mut actual = books();
    actual.insert(1, txn("2026-01-02", "Bakery", 500));
    let diffs = compare(&expected, &actual);
    assert_eq!(
        fields(&diffs),
        vec![Field::TransactionCount, Field::ExtraTransaction]
    );
    assert!(diffs[1].to_string().contains("Bakery"));
}

#[test]
fn a_tag_difference_fails() {
    let expected = books();
    let mut actual = books();
    actual[2].tags = vec![("month".to_string(), "jan".to_string())];
    actual[2].postings[1].tags = vec![("bank".to_string(), String::new())];
    assert_eq!(
        fields(&compare(&expected, &actual)),
        vec![Field::Tags, Field::PostingTags]
    );
}

#[test]
fn posting_order_alone_is_reported_distinctly() {
    let expected = books();
    let mut actual = books();
    actual[0].postings.reverse();
    let diffs = compare(&expected, &actual);
    assert_eq!(fields(&diffs), vec![Field::PostingOrder]);
    assert!(diffs[0].field.is_order_only());
    // A reordered AND changed posting is a real difference, field by field.
    actual[0].postings[0].amounts[0].quantity = Dec::new(-999, 2);
    let diffs = compare(&expected, &actual);
    assert!(diffs.iter().all(|d| !d.field.is_order_only()), "{diffs:?}");
}

#[test]
fn transaction_order_alone_is_reported_distinctly() {
    let expected = books();
    let mut actual = books();
    actual.swap(0, 2);
    let diffs = compare(&expected, &actual);
    assert_eq!(fields(&diffs), vec![Field::TransactionOrder]);
    assert!(
        diffs[0].actual.contains("#3, #2, #1"),
        "{}",
        diffs[0].actual
    );
}

#[test]
fn commodity_and_cost_differences_fail() {
    let expected = books();
    let mut actual = books();
    actual[0].postings[0].amounts[0].commodity = "EUR".to_string();
    actual[0].postings[1].amounts[0].commodity = "EUR".to_string();
    assert_eq!(
        fields(&compare(&expected, &actual)),
        vec![Field::Commodities, Field::Commodities]
    );

    let with_cost = |kind, mantissa| {
        let mut books = books();
        books[0].postings[0].amounts[0].cost = Some(CanonCost {
            kind,
            commodity: "EUR".to_string(),
            quantity: Dec::new(mantissa, 2),
            precision: 2,
        });
        books
    };
    use crate::model::CostKind;
    assert_eq!(
        compare(
            &with_cost(CostKind::Unit, 90),
            &with_cost(CostKind::Unit, 90)
        ),
        Vec::new()
    );
    assert_eq!(
        fields(&compare(
            &with_cost(CostKind::Unit, 90),
            &with_cost(CostKind::Unit, 91)
        )),
        vec![Field::Cost]
    );
    assert_eq!(
        fields(&compare(
            &with_cost(CostKind::Unit, 90),
            &with_cost(CostKind::Total, 90)
        )),
        vec![Field::Commodities]
    );
}

#[test]
fn quantity_verdicts() {
    let d = Dec::new;
    let half = Tolerance::HalfDisplayUnit;
    assert_eq!(
        check_quantity(d(100, 2), d(1, 0), 2, half),
        QuantityVerdict::Equal
    );
    assert_eq!(
        check_quantity(d(10_555, 3), d(1_056, 2), 2, half),
        QuantityVerdict::Rounded
    );
    assert_eq!(
        check_quantity(d(10_555, 3), d(10_5501, 4), 2, half),
        QuantityVerdict::Rounded
    );
    assert_eq!(
        check_quantity(d(10_555, 3), d(10_5499, 4), 2, half),
        QuantityVerdict::TooFar
    );
    // 1.004 against 1.00 at precision 2: within half a unit.
    assert_eq!(
        check_quantity(d(1_004, 3), d(100, 2), 2, half),
        QuantityVerdict::Rounded
    );
    // Zero against 0.001: within half a unit, but its own failure.
    assert_eq!(
        check_quantity(d(0, 0), d(1, 3), 2, half),
        QuantityVerdict::ZeroVsNonZero
    );
    assert_eq!(
        check_quantity(d(1, 3), d(0, 2), 2, half),
        QuantityVerdict::ZeroVsNonZero
    );
    // -0.01 against 0.01: opposite non-zero signs.
    assert_eq!(
        check_quantity(d(-1, 2), d(1, 2), 0, half),
        QuantityVerdict::SignFlip
    );
}

#[test]
fn exact_tolerance_allows_no_rounding() {
    let d = Dec::new;
    let exact = Tolerance::Exact;
    assert_eq!(
        check_quantity(d(100, 2), d(1, 0), 2, exact),
        QuantityVerdict::Equal
    );
    assert_eq!(
        check_quantity(d(1_004, 3), d(100, 2), 2, exact),
        QuantityVerdict::TooFar
    );
    assert_eq!(
        check_quantity(d(0, 0), d(1, 3), 2, exact),
        QuantityVerdict::ZeroVsNonZero
    );

    let mut actual = books();
    actual[0].postings[0].amounts[0].quantity = Dec::new(3_451, 3);
    assert_eq!(compare(&books(), &actual), Vec::new());
    let diffs = compare_with(&books(), &actual, exact);
    assert_eq!(fields(&diffs), vec![Field::Quantity]);
    assert!(
        diffs[0]
            .to_string()
            .contains("quantity: hledger 3.45 $ | ours 3.451 $ (exact)"),
        "{}",
        diffs[0]
    );
}

#[test]
fn zero_against_a_fraction_fails_as_its_own_kind() {
    // 0 against 0.001 at precision 2 is within half a unit, and still fails.
    let mut expected = books();
    expected[0].postings[0].amounts[0] = amount("$", 0, 0, 2);
    let mut actual = expected.clone();
    actual[0].postings[0].amounts[0] = amount("$", 1, 3, 2);
    let diffs = compare(&expected, &actual);
    assert_eq!(fields(&diffs), vec![Field::ZeroVsNonZero]);
    assert!(
        diffs[0]
            .to_string()
            .contains("zero vs non-zero: hledger 0 $ | ours 0.001 $"),
        "{}",
        diffs[0]
    );
    assert!(!diffs[0].field.is_order_only());
}

#[test]
fn plain_writes_decimals() {
    let d = Dec::new;
    assert_eq!(plain(d(-645, 2)), "-6.45");
    assert_eq!(plain(d(5, 3)), "0.005");
    assert_eq!(plain(d(12, 0)), "12");
}

#[test]
fn own_tags_drop_hidden_and_inherited_ones() {
    let tags = vec![
        ("own".to_string(), "o".to_string()),
        ("acct".to_string(), "yes".to_string()),
        ("_generated-posting".to_string(), "= x".to_string()),
    ];
    assert_eq!(
        own_tags(&tags, "own: o\n"),
        vec![("own".to_string(), "o".to_string())]
    );
    assert_eq!(normalize_comment("  a: 1\n\n  b  \n"), "a: 1\nb");
}

/// hledger's JSON and core's parse of the same journal canonicalise alike:
/// inherited account/commodity tags and hidden ones are gone from both.
#[test]
fn hledger_json_and_the_parsed_journal_agree() {
    let journal = "account expenses:food  ; acct:yes\n\
                   2026-01-01 * (42) Shop  ; ttag: t\n    \
                   expenses:food   $10.555  ; own: o\n    \
                   assets:cash  = $-10.555\n";
    let parsed = crate::parse_journal(journal, "t.journal").expect("parses");
    let ours = from_journal(&parsed);
    let amount = |m: i64| {
        serde_json::json!({"acommodity": "$", "aquantity": {"decimalMantissa": m, "decimalPlaces": 3},
                           "astyle": {"ascommodityside": "L", "ascommodityspaced": false,
                                      "asprecision": 3}})
    };
    let json = serde_json::json!([{
        "tdate": "2026-01-01", "tstatus": "Cleared", "tcode": "42", "tdescription": "Shop",
        "tcomment": "ttag: t\n", "ttags": [["ttag", "t"]],
        "tpostings": [
            {"paccount": "expenses:food", "pamount": [amount(10_555)], "pcomment": "own: o\n",
             "ptags": [["own", "o"], ["acct", "yes"]]},
            {"paccount": "assets:cash", "pamount": [amount(-10_555)], "pcomment": "",
             "ptags": [],
             "pbalanceassertion": {"baamount": amount(-10_555), "bainclusive": false, "batotal": false}}
        ]
    }]);
    let theirs = from_hledger_print(&json.to_string()).expect("decodes");
    assert_eq!(compare(&theirs, &ours), Vec::new());
    assert_eq!(
        theirs[0].postings[0].tags,
        vec![("own".to_string(), "o".to_string())]
    );
}
