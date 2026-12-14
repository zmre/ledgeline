//! Hiding problems: the `problems:` tag, the `ignore-problems-through`
//! cutoff, the grouped rules that skip hidden transactions before grouping,
//! the wire body's `hidden` block, and the review queue that agrees with the
//! drawer.

use ledgeline_core::review::{QueueKind, QueueOpts, ReviewIndex};
use ledgeline_core::view::Classes;
use ledgeline_core::view::checks::{
    BodyDates, Diagnostics, Severity, diagnostics_body, engine_checks, engine_checks_with,
    local_findings,
};
use ledgeline_core::view::suppress::{HiddenWhy, Suppression};
use ledgeline_core::{Journal, parse_journal};
use serde_json::Value;

const TODAY: &str = "2026-06-30";

fn journal(text: &str) -> Journal {
    parse_journal(text, "/tmp/problems-suppress.journal").expect("journal parses")
}

/// Every finding for `journal`, filtered by `suppression`.
fn diagnostics(journal: &Journal, suppression: &Suppression) -> Diagnostics {
    let classes = Classes::of(journal);
    let engine = engine_checks_with(journal, suppression);
    Diagnostics::new(&engine.findings, local_findings(journal, &classes, TODAY))
        .filtered(journal, suppression)
}

fn rules_at(diagnostics: &Diagnostics, position: usize) -> Vec<&'static str> {
    diagnostics
        .for_position(position)
        .map(|finding| finding.rule)
        .collect()
}

const BOOK: &str = "\
account assets:bank          ; type: C
account assets:bank:old      ; type: C, problems: negative-cash
account expenses             ; type: X
account equity               ; type: E

2025-03-01 ! Pending one  ; problems: pending
    expenses:food     $5
    assets:bank

2025-04-01 ! Everything  ; problems: ignore
    expenses:unknown   $5
    assets:bank

2025-05-01 ! Late pending
    expenses:food     $5
    assets:bank

2025-05-02 Unbalanced  ; problems: ignore
    expenses:food     $5
    assets:bank  $-4

2025-05-03 Overdrawn
    expenses:food     $50
    assets:bank:old
";

#[test]
fn the_tag_hides_what_it_names_and_errors_stay() {
    let j = journal(BOOK);
    let shown = diagnostics(&j, &Suppression::none());
    let hidden = diagnostics(&j, &Suppression::of(&j, None));
    assert!(rules_at(&shown, 0).contains(&"pending"));
    assert!(
        rules_at(&hidden, 0).is_empty(),
        "{:?}",
        rules_at(&hidden, 0)
    );
    // `problems: ignore` hides every rule on its transaction…
    assert!(rules_at(&shown, 1).contains(&"uncategorized"));
    assert!(rules_at(&hidden, 1).is_empty());
    // …but never an error.
    assert_eq!(rules_at(&hidden, 3), ["unbalanced"]);
    // The account tag hides the overdrawn subaccount's negative cash, and
    // only that: its untagged parent is still reported.
    let negative = |d: &Diagnostics| -> Vec<String> {
        d.findings
            .iter()
            .filter(|f| f.rule == "negative-cash")
            .filter_map(|f| f.account.clone())
            .collect()
    };
    assert_eq!(negative(&shown), ["assets:bank", "assets:bank:old"]);
    assert_eq!(negative(&hidden), ["assets:bank"]);
    assert_eq!(
        hidden.findings.len() + hidden.hidden.count(),
        shown.findings.len()
    );
    assert_eq!(hidden.hidden.by_tag, hidden.hidden.count());
    assert_eq!(hidden.hidden.by_date, 0);
    assert!(hidden.max_severity() == Some(Severity::Error));
}

#[test]
fn the_cutoff_hides_transactions_through_its_date() {
    let j = journal(BOOK);
    let cut = diagnostics(&j, &Suppression::of(&j, Some("2025-05-01")));
    assert!(rules_at(&cut, 2).is_empty(), "{:?}", rules_at(&cut, 2));
    assert_eq!(rules_at(&cut, 3), ["unbalanced"]);
    assert!(cut.hidden.by_date >= 1);
    let why: Vec<HiddenWhy> = cut.hidden.list.iter().map(|h| h.why).collect();
    assert!(why.contains(&HiddenWhy::Date) && why.contains(&HiddenWhy::Tag));
}

#[test]
fn the_body_counts_hidden_ones_and_lists_them_in_place_on_request() {
    let j = journal(BOOK);
    let all = diagnostics(&j, &Suppression::none());
    let cut = diagnostics(&j, &Suppression::of(&j, Some("2025-05-01")));
    let dates = BodyDates {
        through: Some("2025-05-01"),
        closed_through: Some("2025-12-31"),
    };
    let body: Value =
        serde_json::to_value(diagnostics_body(&j, &cut, None, false, dates)).expect("json");
    assert_eq!(body["count"], cut.findings.len());
    assert_eq!(body["hidden"]["count"], cut.hidden.count());
    assert_eq!(body["hidden"]["byDate"], cut.hidden.by_date);
    assert_eq!(body["hidden"]["byTag"], cut.hidden.by_tag);
    assert_eq!(body["hidden"]["through"], "2025-05-01");
    assert_eq!(body["hidden"]["closedThrough"], "2025-12-31");
    let listed = body["diagnostics"].as_array().expect("array");
    assert!(listed.iter().all(|d| d.get("hidden").is_none()));

    let with: Value =
        serde_json::to_value(diagnostics_body(&j, &cut, None, true, dates)).expect("json");
    assert_eq!(
        with["count"],
        cut.findings.len(),
        "the count stays the visible one"
    );
    let listed = with["diagnostics"].as_array().expect("array");
    assert_eq!(listed.len(), all.findings.len());
    // Same order as the unfiltered list.
    let key = |d: &Value| (d["rule"].clone(), d["message"].clone(), d["tindex"].clone());
    let unfiltered: Value = serde_json::to_value(diagnostics_body(
        &j,
        &all,
        None,
        false,
        BodyDates::default(),
    ))
    .expect("json");
    let expected: Vec<_> = unfiltered["diagnostics"]
        .as_array()
        .expect("array")
        .iter()
        .map(key)
        .collect();
    assert_eq!(listed.iter().map(key).collect::<Vec<_>>(), expected);
    let marks: Vec<&str> = listed
        .iter()
        .filter_map(|d| d.get("hidden").and_then(Value::as_str))
        .collect();
    assert_eq!(marks.len(), cut.hidden.count());
    assert!(marks.contains(&"date") && marks.contains(&"tag"));
    // A limit caps the merged list.
    let capped: Value =
        serde_json::to_value(diagnostics_body(&j, &cut, Some(2), true, dates)).expect("json");
    assert_eq!(capped["diagnostics"].as_array().expect("array").len(), 2);
}

const SAAS: &str = "\
account assets:receivable        ; type: A, kpi: receivable
account liabilities:deferred     ; type: L, kpi: deferred-revenue
account revenue:sales            ; type: R, kpi: recurring
account revenue:legacy           ; type: R, kpi: recurring, problems: recurring-billing-clearing

2025-01-31 Move to deferred  ; customer: Contoso Ltd
    revenue:sales          $100
    revenue:legacy          $50
    liabilities:deferred  $-150

2025-07-31 Move to deferred  ; customer: Contoso Ltd.
    revenue:sales          $100
    liabilities:deferred  $-100
";

fn grouped(j: &Journal, suppression: &Suppression) -> Vec<(&'static str, Option<usize>, String)> {
    engine_checks_with(j, suppression)
        .findings
        .into_iter()
        .filter(|f| f.rule == "recurring-billing-clearing" || f.rule == "customer-name-variants")
        .map(|f| (f.rule, f.position, f.message))
        .collect()
}

#[test]
fn grouped_rules_skip_hidden_transactions_before_grouping() {
    let j = journal(SAAS);
    let none = grouped(&j, &Suppression::none());
    // Unsuppressed: the unchanged engine pass.
    assert_eq!(
        none.len(),
        engine_checks(&j)
            .findings
            .iter()
            .filter(|f| f.rule == "recurring-billing-clearing"
                || f.rule == "customer-name-variants")
            .count()
    );
    assert!(none.iter().any(|(_, _, m)| m.contains("revenue:legacy")));
    assert!(none.iter().any(|(r, _, _)| *r == "customer-name-variants"));

    // The account tag drops revenue:legacy's group; revenue:sales still counts 2.
    let tagged = grouped(&j, &Suppression::of(&j, None));
    assert!(!tagged.iter().any(|(_, _, m)| m.contains("revenue:legacy")));
    let sales = tagged
        .iter()
        .find(|(_, _, m)| m.contains("revenue:sales"))
        .expect("sales group");
    assert!(sales.2.contains("2 transactions"), "{}", sales.2);

    // The cutoff drops the January transaction before grouping: sales counts
    // one, anchored to July, and one spelling is left, so no variants finding.
    let cut = grouped(&j, &Suppression::of(&j, Some("2025-06-30")));
    let sales = cut
        .iter()
        .find(|(_, _, m)| m.contains("revenue:sales"))
        .expect("sales group");
    assert_eq!(sales.1, Some(1));
    assert!(sales.2.contains("1 transaction "), "{}", sales.2);
    assert!(!cut.iter().any(|(r, _, _)| *r == "customer-name-variants"));
}

const UNKNOWNS: &str = "\
account assets:bank   ; type: C
account expenses      ; type: X

2026-01-10 Old unknown
    expenses:unknown   $5
    assets:bank

2026-03-10 Tagged unknown  ; problems: uncategorized
    expenses:unknown   $5
    assets:bank

2026-05-10 Ignored unknown  ; reviewed: ignore
    expenses:unknown   $5
    assets:bank

2026-06-10 New unknown
    expenses:unknown   $5
    assets:bank
";

#[test]
fn unknowns_and_the_drawer_count_the_same_transactions() {
    let j = journal(UNKNOWNS);
    let classes = Classes::of(&j);
    let queue = |suppression: &Suppression| {
        let index = ReviewIndex::build_with(&j, &classes, |_| true, suppression);
        let opts = QueueOpts {
            limit: usize::MAX,
            ..QueueOpts::new(QueueKind::Unknowns, TODAY)
        };
        index.queue(&j, &opts).total
    };
    let drawer = |suppression: &Suppression| {
        diagnostics(&j, suppression)
            .findings
            .iter()
            .filter(|f| f.rule == "uncategorized")
            .count()
    };
    let tags = Suppression::of(&j, None);
    assert_eq!((queue(&tags), drawer(&tags)), (2, 2));
    let cut = Suppression::of(&j, Some("2026-02-01"));
    assert_eq!((queue(&cut), drawer(&cut)), (1, 1));
    // Unsuppressed, the drawer still shows the reviewed:ignore one the queue
    // never asked about: what hiding it fixed.
    assert_eq!(
        (queue(&Suppression::none()), drawer(&Suppression::none())),
        (3, 4)
    );
}
