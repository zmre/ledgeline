//! The `account-tag` diagnostic — the five closed-vocabulary `account` tags,
//! and what happens when one of them cannot be read.
//!
//! Four of them (`issection:`, `bsterm:`, `holdings:`, `valuation:`) used to
//! REFUSE an unrecognized value: a `ReportError` that became a `400` and took
//! the whole tab down with it. The fifth (`type:`) was always lenient and was
//! therefore always silent. Both halves were wrong in the same way — one was too
//! loud to be survivable, the other too quiet to be actionable — and this suite
//! pins the settlement:
//!
//! 1. an unreadable value reads as UNDECLARED, so the report still computes on
//!    its documented fallback (`leniency`, below);
//! 2. it is never silent: exactly one `account-tag` warning names the account,
//!    the tag, the value as written and the codes that would have worked;
//! 3. an EMPTY value is still not a declaration and still not a finding;
//! 4. every bad tag in the journal is reported, not just the first, in an order
//!    that is a function of the journal alone.
//!
//! The wire shape is asserted here too, because `account-tag` is the first
//! diagnostic anchored to something other than a transaction and the SPA's
//! decoder branches on exactly that.

mod common;

use ledgeline_core::holdings::{
    HoldingsClass, ValuationRole, declared_holdings_classes, declared_valuation_roles,
};
use ledgeline_core::reports::{
    AccountType, IsSectionKind, account_decls, account_sections, bs_terms, declared_types,
    resolve_account_type,
};
use ledgeline_core::{Journal, parse_journal, wire};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn journal(text: &str) -> Journal {
    parse_journal(text, "/tmp/tag-diagnostics.journal").expect("journal parses")
}

/// The `account-tag` half of the payload, as raw JSON objects.
fn tag_diagnostics(journal: &Journal) -> Vec<Value> {
    serde_json::to_value(wire::journal_to_tag_diagnostics(journal))
        .expect("payload serializes")
        .as_array()
        .expect("an array")
        .clone()
}

/// The messages reported for `text`, in report order.
fn messages(text: &str) -> Vec<String> {
    tag_diagnostics(&journal(text))
        .iter()
        .map(|d| d["message"].as_str().expect("a message").to_string())
        .collect()
}

/// The single message reported for `text` — the common case, and an assertion
/// that there is exactly one.
fn only_message(text: &str) -> String {
    let all = messages(text);
    assert_eq!(all.len(), 1, "expected exactly one finding, got {all:#?}");
    all.into_iter().next().expect("one")
}

/// A journal declaring every one of the five tags, with `{}` where the value of
/// the tag under test goes.
fn one_bad(tag: &str, value: &str) -> String {
    format!("account assets:house  ; {tag}: {value}\n")
}

// ---------------------------------------------------------------------------
// One bad value, one finding — for each of the five tags
// ---------------------------------------------------------------------------

/// Every message names the four things that make it actionable: the account, the
/// tag, the value AS WRITTEN, and the way out.
///
/// The "way out" is the part a diagnostic is worthless without. "…is not one of"
/// with nothing after it tells the user only what they already know.
#[test]
fn each_tag_reports_the_account_the_value_and_the_alternatives() {
    for (tag, bad, codes) in [
        ("type", "expenditure", vec!["A", "Expense", "Gain"]),
        (
            "issection",
            "cost-of-goods-sold",
            vec!["revenue", "cogs", "other"],
        ),
        ("bsterm", "long-ish", vec!["current", "noncurrent"]),
        ("holdings", "real-estate", vec!["stocks", "other", "none"]),
        (
            "valuation",
            "unrealised-gain",
            vec!["cost", "unrealized", "adjustment"],
        ),
    ] {
        let message = only_message(&one_bad(tag, bad));
        assert!(
            message.contains("assets:house"),
            "{tag}: names the account — {message}"
        );
        assert!(
            message.contains(&format!("{tag}: {bad}")),
            "{tag}: quotes the directive as written — {message}"
        );
        for code in codes {
            assert!(
                message.contains(code),
                "{tag}: names the alternative {code:?} — {message}"
            );
        }
    }
}

/// The exact sentence, once, so a reword is a deliberate act rather than a side
/// effect.
///
/// Two halves: the sentence the `400` used to carry, kept verbatim so moving the
/// finding into the drawer lost nothing, then what ignoring the tag cost — which
/// the `400` never needed to say, because its own consequence was "no report at
/// all".
#[test]
fn the_message_carries_the_old_sentence_and_then_what_it_cost() {
    assert_eq!(
        only_message(&one_bad("issection", "cost-of-goods-sold")),
        "account 'assets:house' declares `issection: cost-of-goods-sold`, \
         which is not one of revenue, cogs, opex, depreciation, interest, tax, other; \
         the tag is ignored and the account falls to the default section inference"
    );
}

/// EVERY tag names the fallback it actually took, and each names a DIFFERENT
/// one.
///
/// A generic "the tag is ignored" would be reassuring for `bsterm:` and
/// dangerously misleading for `valuation:`, so the clause has to be per-tag.
/// Asserting the five are distinct is what stops a future edit collapsing them
/// back into one sentence.
#[test]
fn every_message_names_the_fallback_that_was_taken() {
    let clauses: Vec<String> = ["type", "issection", "bsterm", "holdings", "valuation"]
        .into_iter()
        .map(|tag| {
            let message = only_message(&one_bad(tag, "nonsense-value"));
            let (_, consequence) = message
                .split_once("; the tag is ignored and ")
                .unwrap_or_else(|| panic!("{tag}: no consequence clause in {message:?}"));
            consequence.to_string()
        })
        .collect();

    assert_eq!(
        clauses,
        vec![
            "the type is inferred from the account name instead",
            "the account falls to the default section inference",
            "the account falls to the adaptive default grouping",
            "the account is classified mechanically (does it hold a non-currency commodity?)",
            "the account is treated as cost basis, so any unrealized gain on this holding will \
             read as zero",
        ]
    );
}

/// **`valuation:` must say the gain will read ZERO.**
///
/// This is the one consequence that names a NUMBER the user will see rather than
/// a box something landed in. The other four cost a misfiling and the totals
/// still add up; this one silently replaces a real gain with zero, because an
/// account meant to carry a mark-to-market adjustment is folded back into its own
/// basis — and a zero gain is indistinguishable from a holding that genuinely has
/// not moved.
///
/// It is the strongest argument the old refusal had, and leniency only answers it
/// if the message closes the gap between the typo and the zero. A user who sees a
/// zero gain and reads "is not one of cost, unrealized" cannot connect the two.
/// This test exists so nobody edits that sentence back to a bare code list.
#[test]
fn the_valuation_message_says_the_gain_will_read_zero() {
    let message = only_message(&one_bad("valuation", "unrealised-gain"));
    for expected in ["unrealized gain", "zero", "cost basis"] {
        assert!(
            message.contains(expected),
            "the valuation warning must say {expected:?} in words — {message}"
        );
    }
    // And the four that do NOT have this consequence must not claim it, or the
    // phrase stops meaning anything.
    for tag in ["type", "issection", "bsterm", "holdings"] {
        let other = only_message(&one_bad(tag, "nonsense-value"));
        assert!(
            !other.contains("zero"),
            "{tag} does not zero a number and must not say it does — {other}"
        );
    }
}

/// Every finding is a WARNING under the one rule id.
///
/// Warning, not error: the journal is internally consistent and hledger itself
/// accepts it. We ignored a directive we could not read, and the report still
/// renders — that is not the same event as a transaction that does not balance.
#[test]
fn every_finding_is_a_warning_under_one_rule() {
    for tag in ["type", "issection", "bsterm", "holdings", "valuation"] {
        let found = tag_diagnostics(&journal(&one_bad(tag, "nonsense-value")));
        assert_eq!(found.len(), 1, "{tag}");
        assert_eq!(found[0]["rule"], "account-tag", "{tag}");
        assert_eq!(found[0]["severity"], "warning", "{tag}");
    }
}

// ---------------------------------------------------------------------------
// Leniency: the tag reads as absent, so the report still computes
// ---------------------------------------------------------------------------

/// Each reader treats an unreadable value exactly as it treats a missing one.
///
/// This is the half that keeps the tab up. Every one of the five degrades to a
/// documented fallback — `type:` to name inference, `issection:` to the default
/// section, `bsterm:` to the group default, `holdings:` to the mechanical rule,
/// `valuation:` to the cost side — so there is always a correct-by-fallback
/// number to show alongside the warning.
#[test]
fn an_unreadable_value_reads_as_no_declaration() {
    let bad = journal(
        "account expenses:rent    ; type: expenditure, issection: cost-of-goods-sold\n\
         account assets:house     ; bsterm: long-ish, holdings: real-estate, valuation: unrealised-gain\n",
    );

    assert!(account_sections(&bad).is_empty(), "issection");
    assert!(bs_terms(&bad).is_empty(), "bsterm");
    assert!(
        declared_holdings_classes(&bad.accounts).is_empty(),
        "holdings"
    );
    assert!(
        declared_valuation_roles(&bad.accounts).is_empty(),
        "valuation"
    );
    assert!(
        declared_types(&account_decls(&bad)).is_empty(),
        "type: an unreadable code declares nothing"
    );

    // ...and `type:` specifically falls through to NAME inference rather than
    // to nothing at all, which is the fallback that makes it survivable.
    assert_eq!(
        resolve_account_type("expenses:rent", &declared_types(&account_decls(&bad))),
        Some(AccountType::Expense),
        "an unreadable `type:` leaves hledger's name inference to answer"
    );
}

/// The GOOD values in the same journal are still read. A typo on one account
/// must not cost the accounts around it their declarations — that would be the
/// original whole-tab failure in miniature.
#[test]
fn a_bad_tag_does_not_disturb_its_neighbours() {
    let text = "account revenue          ; issection: revenue\n\
                account cogs             ; issection: cost-of-goods-sold\n\
                account expenses:rent    ; issection: opex\n";
    let mixed = journal(text);

    assert_eq!(
        account_sections(&mixed),
        [
            ("expenses:rent".to_string(), IsSectionKind::Opex),
            ("revenue".to_string(), IsSectionKind::Revenue),
        ]
        .into_iter()
        .collect(),
        "only the misspelt account loses its section"
    );
    assert_eq!(messages(text).len(), 1, "and only it is reported");
}

/// The documented SYNONYMS are not findings. `bsterm:` names two codes but
/// accepts seven spellings, and `holdings:`/`valuation:` do the same on a
/// smaller scale — a warning built from the message's word list instead of the
/// parser would fire on every journal that used a documented synonym.
#[test]
fn documented_synonyms_are_not_findings() {
    for (tag, value) in [
        ("bsterm", "long-term"),
        ("bsterm", "shortterm"),
        ("bsterm", "NON-CURRENT"),
        ("holdings", "stock"),
        ("valuation", "basis"),
        ("valuation", "unrealised"),
        ("valuation", "mark"),
        ("type", "expenses"),
        ("type", "income"),
        ("type", "C"),
        ("issection", "  OPEX  "),
    ] {
        // `issection:` on `assets:house` is its own finding (a balance-sheet
        // account is never on the P&L), so that one is asked of an expense.
        let text = if tag == "issection" {
            format!("account expenses:office  ; {tag}: {value}\n")
        } else {
            one_bad(tag, value)
        };
        assert!(
            messages(&text).is_empty(),
            "`{tag}: {value}` is accepted by the parser and must not warn"
        );
    }
}

// ---------------------------------------------------------------------------
// An empty value is not a declaration, and not a finding
// ---------------------------------------------------------------------------

/// `; issection:` with nothing after it names no section — the reading every one
/// of the five readers already gave it. Warning about a value the user never
/// wrote would be noise, and it would fire on a shape journals use deliberately.
#[test]
fn an_empty_value_is_not_a_finding() {
    for tag in ["type", "issection", "bsterm", "holdings", "valuation"] {
        assert!(
            messages(&one_bad(tag, "")).is_empty(),
            "`{tag}:` with an empty value"
        );
        assert!(
            messages(&one_bad(tag, "   ")).is_empty(),
            "`{tag}:` with a whitespace-only value"
        );
    }
}

// ---------------------------------------------------------------------------
// Collect and continue
// ---------------------------------------------------------------------------

/// EVERY bad tag is reported, not just the first — `check_balance_assertions`'
/// argument, which applies verbatim: a tool that reports the first break and
/// hides the rest is a worse tool. Under the old design this journal produced
/// ONE message and then a blank tab.
///
/// Order is declaration order, then tag order (`type`, `issection`, `bsterm`,
/// `holdings`, `valuation` — broadest classification first). It is a function of
/// the journal alone, so the golden fixtures and this assertion are stable.
#[test]
fn every_bad_tag_is_reported_in_a_deterministic_order() {
    let text = "\
account zzz:last       ; issection: nope-one
account aaa:first      ; valuation: nope-two, type: nope-three, bsterm: nope-four
account mmm:middle     ; holdings: nope-five
";
    let reported: Vec<(String, String)> = tag_diagnostics(&journal(text))
        .iter()
        .map(|d| {
            (
                d["account"].as_str().expect("an account").to_string(),
                d["message"].as_str().expect("a message").to_string(),
            )
        })
        .map(|(account, message)| {
            // Reduce the message to the tag it is about, so the assertion reads
            // as the ORDER contract rather than as five re-quoted sentences.
            let tag = message
                .split_once('`')
                .and_then(|(_, rest)| rest.split_once(':'))
                .map(|(tag, _)| tag.to_string())
                .expect("the message quotes the directive");
            (account, tag)
        })
        .collect();

    assert_eq!(
        reported,
        vec![
            // Declaration order first: `zzz:last` is declared first.
            ("zzz:last".to_string(), "issection".to_string()),
            // Then tag order WITHIN one account, regardless of the order the
            // tags were written in on the line.
            ("aaa:first".to_string(), "type".to_string()),
            ("aaa:first".to_string(), "bsterm".to_string()),
            ("aaa:first".to_string(), "valuation".to_string()),
            ("mmm:middle".to_string(), "holdings".to_string()),
        ]
    );
}

// ---------------------------------------------------------------------------
// The wire shape
// ---------------------------------------------------------------------------

/// An `account`-anchored finding carries `account` and NO `txnIndex`.
///
/// Both anchors are `skip_serializing_if`, so this is the first diagnostic whose
/// JSON does not have a `txnIndex` key at all. The SPA's `toDiagnostic` drops an
/// entry it cannot anchor, so "absent" rather than "null" is the contract both
/// sides are written against.
#[test]
fn an_account_finding_carries_an_account_and_no_txn_index() {
    let bad = journal(&one_bad("holdings", "real-estate"));
    let found = tag_diagnostics(&bad);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["account"], "assets:house");
    assert!(
        !found[0]
            .as_object()
            .expect("an object")
            .contains_key("txnIndex"),
        "an account finding must OMIT txnIndex, not null it: {:?}",
        found[0]
    );

    // The literal bytes, because "the SPA sees no txnIndex key" is a claim about
    // the JSON and not about a `Value` (whose map sorts its keys).
    assert_eq!(
        serde_json::to_string(&wire::journal_to_tag_diagnostics(&bad)).expect("serializes"),
        r#"[{"account":"assets:house","rule":"account-tag","severity":"warning","message":"account 'assets:house' declares `holdings: real-estate`, which is not one of stocks, other, none; the tag is ignored and the account is classified mechanically (does it hold a non-currency commodity?)"}]"#
    );
}

/// The transaction-anchored rules are UNMOVED by the wider struct: `txnIndex`
/// present, `account` omitted, same four keys as before. This is the half the
/// golden fixtures depend on.
#[test]
fn transaction_findings_keep_their_original_four_keys() {
    let unbalanced =
        journal("2026-01-01 broken\n    assets:bank   $10.00\n    expenses:food  $5.00\n");
    let json =
        serde_json::to_string(&wire::journal_to_diagnostics(&unbalanced)).expect("serializes");

    // The key ORDER and the absence of `account` are both part of the contract
    // the golden fixtures pin, so this compares bytes rather than a `Value`.
    assert!(
        json.starts_with(r#"[{"txnIndex":0,"rule":"unbalanced","severity":"error","message":"#),
        "unchanged from before `account` existed: {json}"
    );
    assert!(
        !json.contains("account"),
        "a transaction finding must not carry an `account` key: {json}"
    );
}

/// `account-tag` is in the wire's rule vocabulary. The SPA drops an
/// unrecognized rule SILENTLY, so a rule missing from this list is a finding
/// that vanishes with no error on either side.
#[test]
fn account_tag_is_in_the_rule_vocabulary() {
    assert!(wire::DIAGNOSTIC_RULES.contains(&"account-tag"));
}

// ---------------------------------------------------------------------------
// The regression this was really about
// ---------------------------------------------------------------------------

/// **The whole point.** A journal with a bad `holdings:` gets its tag warning
/// AND its `stock-*` findings.
///
/// This is the failure that made the old design indefensible. A bad `holdings:`
/// made `compute_holdings` return `Err`, and `journal_to_stock_diagnostics`
/// answers an `Err` with an empty vector — so the one journal most in need of an
/// explanation got both Holdings tabs blank, Insights blank, AND a Problems
/// drawer with nothing in it. One typo silently deleted three unrelated
/// findings.
#[test]
fn a_bad_holdings_tag_no_longer_swallows_the_stock_findings() {
    let text = "\
account assets:broker    ; type: A, holdings: real-estate
account equity:opening   ; type: E

2026-01-01 buy with no cost basis
    assets:broker    10 VTI
    equity:opening
";
    let bad = journal(text);

    // The tag finding is there...
    let tags = tag_diagnostics(&bad);
    assert_eq!(tags.len(), 1, "{tags:#?}");
    assert_eq!(tags[0]["account"], "assets:broker");

    // ...and so are the stock findings, which the refusal used to swallow.
    let stock: Vec<String> = serde_json::to_value(wire::journal_to_stock_diagnostics(&bad))
        .expect("serializes")
        .as_array()
        .expect("an array")
        .iter()
        .map(|d| d["rule"].as_str().expect("a rule").to_string())
        .collect();
    assert!(
        stock.contains(&"stock-missing-basis".to_string()),
        "the cost-less lot must still be reported: {stock:?}"
    );

    // The combined payload carries both, tags before stock.
    let all: Vec<String> = serde_json::to_value(wire::journal_to_all_diagnostics(&bad))
        .expect("serializes")
        .as_array()
        .expect("an array")
        .iter()
        .map(|d| d["rule"].as_str().expect("a rule").to_string())
        .collect();
    assert_eq!(all.first().map(String::as_str), Some("account-tag"));
    assert!(all.iter().any(|rule| rule.starts_with("stock-")), "{all:?}");
}

/// A clean journal reports nothing. The fixtures the endpoint and e2e suites
/// count problems against declare only valid codes, so this rule must not move
/// any existing badge count.
#[test]
fn the_fixtures_declare_no_unreadable_tags() {
    let sample = common::fixture_journal();
    assert!(
        wire::journal_to_tag_diagnostics(&sample).is_empty(),
        "sample.journal must stay clean"
    );
}

/// Unrelated tags are none of this rule's business. `bsgroup:` and `isgroup:`
/// are deliberately FREE TEXT — they name a line inside a box the account is
/// already in, so there is no table for them to fail to match — and a rule that
/// warned about them would be warning about correct journals. (On the WRONG
/// statement's account either one is reported as ignored — see
/// `balance_sheet_tags_on_a_revenue_or_expense_account_are_reported_as_ignored`
/// — so each sits on its own statement here.)
#[test]
fn free_text_tags_are_never_findings() {
    assert!(
        messages(
            "account expenses:rent  ; isgroup: Anything At All, note: hello\n\
             account assets:house  ; bsgroup: Whatever You Like, note: hello\n"
        )
        .is_empty()
    );
}

/// Only the FIRST occurrence of a repeated tag is judged, because that is the
/// one every reader takes — so a finding always describes the value that
/// actually decided something.
#[test]
fn a_repeated_tag_is_judged_where_the_readers_read_it() {
    let text = "account assets:house  ; holdings: real-estate, holdings: stocks\n";
    let found = messages(text);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].contains("real-estate"), "{}", found[0]);

    // And the reader agrees: the first value won, so nothing was declared.
    assert!(declared_holdings_classes(&journal(text).accounts).is_empty());

    // The mirror image: a readable first value is not a finding, even though a
    // later one is junk.
    let reversed = "account assets:house  ; holdings: stocks, holdings: real-estate\n";
    assert!(messages(reversed).is_empty());
    assert_eq!(
        declared_holdings_classes(&journal(reversed).accounts)
            .get("assets:house")
            .copied(),
        Some(HoldingsClass::Stocks)
    );
}

/// The `valuation:` fallback, spelled out: an unreadable role leaves the account
/// on `Cost`. This is the sharpest of the five consequences — it folds a
/// holding's unrealized gain into its own basis and reports the gain as zero —
/// which is exactly why the warning has to be loud, and exactly why it must not
/// be a blank tab instead.
#[test]
fn an_unreadable_valuation_role_falls_back_to_cost() {
    let bad = journal("account assets:home:unrealized  ; type: A, valuation: unrealised-gain\n");
    let roles = declared_valuation_roles(&bad.accounts);
    assert!(roles.is_empty());
    assert_eq!(
        ledgeline_core::holdings::resolve_valuation_role("assets:home:unrealized", &roles),
        ValuationRole::Cost
    );
    assert_eq!(tag_diagnostics(&bad).len(), 1);
}

#[test]
fn issection_on_a_balance_sheet_account_is_reported_as_ignored() {
    // `isgroup:` is just as ignored as `issection:`, and says so separately —
    // one finding per tag, the cash-flow pair's convention.
    let all = messages(
        "account assets:fixed:accum-depreciation  ; type: A, isgroup: Depr & Amort, \
         issection: other, valuation: depreciation\n\
         account expenses:depreciation  ; type: X, issection: other\n",
    );
    assert_eq!(all.len(), 2, "one per tag: {all:#?}");
    assert!(all[0].contains("`issection:`"), "{}", all[0]);
    assert!(all[1].contains("`isgroup:`"), "{}", all[1]);
    for message in &all {
        assert!(
            message.contains("'assets:fixed:accum-depreciation'"),
            "{message}"
        );
        assert!(message.contains("balance-sheet account"), "{message}");
        assert!(
            message.contains("stays off the income statement"),
            "{message}"
        );
    }
}

#[test]
fn issection_on_an_inferred_liability_is_reported_too() {
    // No `type:` at all: `liabilities:` infers Liability, and the P&L skips it
    // just the same, so the warning has to follow the same resolution.
    let message = only_message("account liabilities:deferred  ; issection: revenue\n");
    assert!(message.contains("'liabilities:deferred'"), "{message}");
}

#[test]
fn a_misspelt_cfsection_names_the_four_codes() {
    let message = only_message("account assets:receivable  ; type: A, cfsection: operations\n");
    assert!(message.contains("`cfsection: operations`"), "{message}");
    assert!(
        message.contains("operating, investing, financing, cash"),
        "{message}"
    );
}

#[test]
fn cash_flow_tags_on_a_revenue_or_expense_account_are_reported_as_ignored() {
    let all = messages(
        "account expenses:depreciation  ; type: X, cfsection: investing, cfgroup: Depreciation\n",
    );
    assert_eq!(all.len(), 2, "one per tag: {all:#?}");
    assert!(
        all.iter().all(|m| m.contains("only through net income")),
        "{all:#?}"
    );
}

// ---------------------------------------------------------------------------
// Statement-only tags on the other statement's accounts
// ---------------------------------------------------------------------------

#[test]
fn isgroup_on_a_balance_sheet_account_is_reported_as_ignored() {
    let message = only_message("account assets:fixed:accum  ; type: A, isgroup: Depreciation\n");
    assert!(message.contains("`isgroup:`"), "{message}");
    assert!(message.contains("balance-sheet account"), "{message}");
}

#[test]
fn balance_sheet_tags_on_a_revenue_or_expense_account_are_reported_as_ignored() {
    let all = messages("account expenses:rent  ; type: X, bsgroup: Rent, bsterm: current\n");
    assert_eq!(all.len(), 2, "one per tag: {all:#?}");
    assert!(all[0].contains("`bsgroup:`"), "{}", all[0]);
    assert!(all[1].contains("`bsterm:`"), "{}", all[1]);
    assert!(
        all.iter()
            .all(|m| m.contains("the balance sheet shows only asset, liability and equity")),
        "{all:#?}"
    );
}

#[test]
fn an_unreadable_bsterm_on_an_expense_is_reported_once_not_twice() {
    // The unreadable-value finding already covers it; "ignored because it is an
    // expense" on top would be a second warning about the same five characters.
    let message = only_message("account expenses:rent  ; type: X, bsterm: soon\n");
    assert!(message.contains("`bsterm: soon`"), "{message}");
}

#[test]
fn statement_tags_on_the_right_statement_or_an_untyped_parent_are_quiet() {
    let quiet = [
        // Where they belong.
        "account expenses:rent  ; type: X, issection: opex, isgroup: Rent\n",
        "account assets:house  ; type: A, bsgroup: Property, bsterm: noncurrent\n",
        // Equity is a balance-sheet account; its cash-flow section is meaningful.
        "account equity:draws  ; type: E, cfsection: financing, cfgroup: Draws\n",
        // An untyped parent over mixed children is on neither statement.
        "account business  ; bsgroup: Ops, isgroup: Ops\n\
         account business:bank  ; type: C\n\
         account business:rent  ; type: X\n",
        // Empty values are not declarations.
        "account expenses:rent  ; type: X, bsgroup:\n",
    ];
    for text in quiet {
        assert!(messages(text).is_empty(), "{text}: {:#?}", messages(text));
    }
}

// ---------------------------------------------------------------------------
// A declared type contradicted by the name AND a second signal
// ---------------------------------------------------------------------------

/// The messages that are type-contradiction findings.
fn type_contradictions(text: &str) -> Vec<String> {
    messages(text)
        .into_iter()
        .filter(|m| m.contains("is declared `type:"))
        .collect()
}

#[test]
fn a_type_contradicted_by_name_children_and_tags_is_one_warning() {
    let text = "account expenses:ga  ; type:A, issection:opex, isgroup:G&A\n\
                account expenses:ga:rent  ; type:X\n\
                account expenses:ga:software  ; type:X\n";
    // ONE finding: the `issection:`/`isgroup:` "ignored on a balance-sheet
    // account" warnings are folded into it, because the type is the mistake.
    let message = only_message(text);
    assert!(
        message.contains("'expenses:ga' is declared `type: A` (asset)"),
        "{message}"
    );
    assert!(
        message.contains("its name reads as an expense"),
        "{message}"
    );
    assert!(
        message.contains("its subaccounts are declared `type: X` (expense)"),
        "{message}"
    );
    assert!(
        message.contains("it carries `issection:` and `isgroup:`"),
        "{message}"
    );
    assert!(message.contains("Did you mean `type: X`?"), "{message}");
    assert!(
        message.contains("`issection:` and `isgroup:` are ignored"),
        "{message}"
    );
    assert!(
        message.contains("(declared at tag-diagnostics.journal:1)"),
        "{message}"
    );
}

#[test]
fn a_type_contradicted_by_name_and_children_alone_warns() {
    // Same statement (both balance sheet), so no tag can corroborate; the
    // children do.
    let text = "account assets:bank  ; type: C\n\
                account liabilities:cards  ; type: A\n\
                account liabilities:cards:visa  ; type: L\n\
                account liabilities:cards:amex  ; type: Liability\n";
    let message = only_message(text);
    assert!(message.contains("'liabilities:cards'"), "{message}");
    assert!(message.contains("Did you mean `type: L`?"), "{message}");
    assert!(!message.contains("it carries"), "{message}");
    assert!(
        message.contains("(declared at tag-diagnostics.journal:2)"),
        "{message}"
    );
}

#[test]
fn a_type_contradicted_by_name_and_foreign_tags_alone_warns() {
    let message = only_message("account expenses:ga  ; type: A, isgroup: G&A\n");
    assert!(message.contains("Did you mean `type: X`?"), "{message}");
    assert!(!message.contains("subaccounts"), "{message}");
    assert!(message.contains("`isgroup:` is ignored"), "{message}");

    // And the mirror: a P&L type under a balance-sheet name, with a cash-flow
    // tag. The "cash-flow tags on an expense" warning is folded in.
    let message = only_message("account assets:equipment  ; type: X, cfsection: investing\n");
    assert!(message.contains("(expense)"), "{message}");
    assert!(message.contains("Did you mean `type: A`?"), "{message}");
    assert!(
        message.contains("which only balance-sheet accounts use"),
        "{message}"
    );
}

#[test]
fn legitimate_unusual_types_are_not_contradictions() {
    let quiet = [
        // Name alone disagrees: prepaid expenses ARE assets.
        "account expenses:prepaid  ; type: A\n",
        // No disagreement at all.
        "account assets:receivables  ; type: A\n",
        // Subtypes fold into their root.
        "account assets:bank  ; type: C\n",
        "account assets:bank  ; type: A\n\
         account assets:bank:checking  ; type: C\n",
        "account income:gains  ; type: G\n",
        "account equity:conversion  ; type: V\n",
        // Children agree with the DECLARED type, not the name.
        "account expenses:prepaid  ; type: A\n\
         account expenses:prepaid:insurance  ; type: A\n",
        // Mixed children: no unanimous second opinion.
        "account expenses:odd  ; type: A\n\
         account expenses:odd:rent  ; type: X\n\
         account expenses:odd:deposit  ; type: A\n",
        // A name that infers nothing cannot contradict anything.
        "account business:ga  ; type: A, issection: opex\n\
         account business:ga:rent  ; type: X\n",
        // An untyped parent over mixed children declares nothing to contradict.
        "account expenses\n\
         account expenses:rent  ; type: X\n\
         account expenses:deposit  ; type: A\n",
        // A tag that fits the DECLARED type is not evidence against it.
        "account income:receivable  ; type: A, bsterm: current\n",
        // Children that inherit the type (no `type:` of their own) say nothing.
        "account expenses:prepaid  ; type: A\n\
         account expenses:prepaid:rent\n",
    ];
    for text in quiet {
        assert!(
            type_contradictions(text).is_empty(),
            "{text}: {:#?}",
            messages(text)
        );
    }
}

#[test]
fn the_warning_is_advisory_and_the_declared_type_still_classifies() {
    let journal = journal(
        "account expenses:ga  ; type: A, issection: opex\n\
         account expenses:ga:rent  ; type: X\n",
    );
    let declared = declared_types(&account_decls(&journal));
    assert_eq!(
        resolve_account_type("expenses:ga", &declared),
        Some(AccountType::Asset)
    );
    assert_eq!(
        resolve_account_type("expenses:ga:rent", &declared),
        Some(AccountType::Expense)
    );
}

/// Parse a file under `fixtures/` with its real path, so includes resolve and
/// the declaration's location names the real file.
fn fixture(relative: &str) -> Journal {
    let path = common::fixtures_dir().join(relative);
    let text = std::fs::read_to_string(&path).expect("fixture readable");
    parse_journal(&text, &path.to_string_lossy()).expect("fixture parses")
}

#[test]
fn the_expense_as_asset_typo_fixture_warns_and_its_fix_does_not() {
    let typo = tag_diagnostics(&fixture("projections-expense-as-asset/typo.journal"));
    assert_eq!(typo.len(), 1, "{typo:#?}");
    assert_eq!(typo[0]["account"], "expenses:ga");
    let message = typo[0]["message"].as_str().expect("a message");
    assert!(message.contains("Did you mean `type: X`?"), "{message}");
    assert!(
        message.contains("(declared at typo.journal:11)"),
        "{message}"
    );

    let fixed = tag_diagnostics(&fixture("projections-expense-as-asset/fixed.journal"));
    assert!(fixed.is_empty(), "{fixed:#?}");
}

/// No committed journal other than the typo repro trips the type rule, and
/// `sample.journal` has no `account-tag` finding at all.
#[test]
fn no_other_fixture_reads_as_a_type_contradiction() {
    assert!(tag_diagnostics(&common::fixture_journal()).is_empty());

    let mut pending = vec![common::fixtures_dir()];
    let mut hits = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "journal")
                || path.ends_with("projections-expense-as-asset/typo.journal")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("readable fixture");
            // The error corpus is deliberately unparseable.
            let Ok(parsed) = parse_journal(&text, &path.to_string_lossy()) else {
                continue;
            };
            hits.extend(
                tag_diagnostics(&parsed)
                    .into_iter()
                    .filter(|d| {
                        d["message"]
                            .as_str()
                            .is_some_and(|m| m.contains("is declared `type:"))
                    })
                    .map(|d| format!("{}: {}", path.display(), d["message"])),
            );
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
}

// ---------------------------------------------------------------------------
// `kpi:` — the closed tag, and `kpi-type-mismatch`
// ---------------------------------------------------------------------------

/// The findings for `text`, as `(rule, account, message)`.
fn findings(text: &str) -> Vec<(String, String, String)> {
    tag_diagnostics(&journal(text))
        .iter()
        .map(|d| {
            (
                d["rule"].as_str().expect("a rule").to_string(),
                d["account"].as_str().unwrap_or_default().to_string(),
                d["message"].as_str().expect("a message").to_string(),
            )
        })
        .collect()
}

/// An unknown `kpi:` value is an `account-tag` warning listing every accepted
/// value — exactly `KpiRole::ALL`'s codes, so the list cannot drift from the
/// parser.
#[test]
fn an_unknown_kpi_value_lists_every_role() {
    let message = only_message("account revenue:subs  ; type: R, kpi: recurrent\n");
    assert!(message.contains("revenue:subs"), "{message}");
    assert!(message.contains("kpi: recurrent"), "{message}");
    let codes: Vec<&str> = ledgeline_core::reports::KpiRole::ALL
        .iter()
        .map(|role| role.code())
        .collect();
    assert!(message.contains(&codes.join(", ")), "{message}");
    assert!(
        message.contains("startup"),
        "names the consequence: {message}"
    );
}

/// Accepted values are trimmed and case-insensitive, like `cfsection:`, and an
/// empty one is no declaration at all.
#[test]
fn kpi_values_are_case_insensitive_and_empty_is_silent() {
    assert!(
        messages(
            "account revenue:subs  ; type: R, kpi:  Recurring \n\
             account liabilities:deferred  ; type: L, kpi: DEFERRED-REVENUE\n\
             account expenses:ads  ; kpi:\n"
        )
        .is_empty()
    );
}

/// A declared role on an account of the wrong root type fires once, naming
/// the account, the role, and both types.
#[test]
fn a_kpi_role_on_the_wrong_type_is_a_mismatch() {
    let found = findings(
        "account expenses:hosting  ; type: X, kpi: recurring\n\
         account expenses:hosting:aws\n\
         account revenue:fees  ; kpi: deferred-revenue\n",
    );
    assert_eq!(found.len(), 2, "{found:#?}");
    let (rule, account, message) = &found[0];
    assert_eq!(rule, "kpi-type-mismatch");
    assert_eq!(account, "expenses:hosting");
    for part in ["kpi: recurring", "a revenue account", "an expense account"] {
        assert!(message.contains(part), "{part}: {message}");
    }
    // Inferred from the name, `revenue:fees` is still a revenue account.
    assert_eq!(found[1].1, "revenue:fees");
    assert!(found[1].2.contains("a liability account"), "{}", found[1].2);
    assert!(wire::DIAGNOSTIC_RULES.contains(&"kpi-type-mismatch"));
}

/// Subtypes fold into their root: `kpi: receivable` on a `type: C` account, or
/// `kpi: recurring` on `type: G`, is not a mismatch.
#[test]
fn subtypes_match_their_root_type() {
    assert!(
        findings(
            "account assets:stripe  ; type: C, kpi: receivable\n\
             account revenue:gains  ; type: G, kpi: usage\n"
        )
        .is_empty()
    );
}

/// No `kpi:` never fires; a receivable or payable INFERRED from its name
/// declares nothing, so it never fires the mismatch whatever its type; and an
/// untyped account has nothing to contradict.
#[test]
fn undeclared_and_inferred_roles_never_mismatch() {
    assert!(
        findings(
            "account assets:bank  ; type: C\n\
             account revenue:subs  ; type: R\n\
             account assets:accounts receivable  ; type: A\n\
             account liabilities:accounts payable  ; type: L\n\
             account mystery  ; kpi: recurring\n"
        )
        .is_empty()
    );
}

/// An inherited role is the ancestor's finding, not repeated per child.
#[test]
fn an_inherited_mismatch_is_reported_once() {
    let found = findings(
        "account assets:subs  ; type: A, kpi: recurring\n\
         account assets:subs:smb\n\
         account assets:subs:mid\n",
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].1, "assets:subs");
}

// ---------------------------------------------------------------------------
// `untyped-parent` — postings to an untyped account whose subaccounts are typed
// ---------------------------------------------------------------------------

/// A posting is classified by its own account's type, so postings straight
/// to an untyped parent are left out of the reports even when every declared
/// subaccount agrees on a type. The finding names the account and the type to
/// declare; a parent nothing posts to, or one with mixed subaccounts, is
/// quiet.
#[test]
fn postings_to_an_untyped_parent_with_typed_subaccounts_are_a_finding() {
    let found = findings(
        "account ingresos:consultoria  ; type: R\n\
         account ingresos:cursos  ; type: R\n\
         account activo  ; type: A\n\
         account mixto:a  ; type: R\n\
         account mixto:b  ; type: X\n\
         \n\
         2026-03-01 client\n    activo:banco  $500\n    ingresos  $-500\n\
         \n\
         2026-03-02 other\n    activo:banco  $10\n    mixto  $-10\n\
         \n\
         2026-03-03 course\n    activo:banco  $20\n    ingresos:cursos  $-20\n",
    );
    let untyped: Vec<_> = found
        .iter()
        .filter(|(rule, _, _)| rule == "untyped-parent")
        .collect();
    assert_eq!(untyped.len(), 1, "{found:#?}");
    let (_, account, message) = untyped[0];
    assert_eq!(account, "ingresos");
    for part in [
        "'ingresos' has postings of its own but no type",
        "reports leave them out",
        "revenue accounts",
        "`account ingresos  ; type: R`",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert!(wire::DIAGNOSTIC_RULES.contains(&"untyped-parent"));
}

/// The finding's premise: the account rule leaves the parent untyped, so its
/// own postings are in no section, while the group rule types its report rows.
#[test]
fn an_untyped_parent_is_typed_only_as_a_group() {
    let journal = journal(
        "account ingresos:consultoria  ; type: R\n\
         account activo  ; type: A\n\
         \n\
         2026-03-01 client\n    activo:banco  $500\n    ingresos  $-500\n\
         \n\
         2026-03-02 consulting\n    activo:banco  $200\n    ingresos:consultoria  $-200\n",
    );
    let declared =
        ledgeline_core::reports::declared_types(&ledgeline_core::reports::account_decls(&journal));
    use ledgeline_core::reports::{AccountType, resolve_account_type, resolve_group_type};
    assert_eq!(resolve_account_type("ingresos", &declared), None);
    assert_eq!(
        resolve_group_type("ingresos", &declared),
        Some(AccountType::Revenue)
    );
}

/// `untyped-type-name`: a Spanish book with nothing declared warns once per
/// account its words name (the root, or a cash subaccount), counting the
/// accounts each covers. What a type reaches already, an English root, a
/// tracker, and `(account)` postings are quiet.
#[test]
fn an_untyped_account_named_for_its_type_is_a_finding() {
    let found = findings(
        "account salud  ; track: level\n\
         \n\
         2026-03-01 client\n    Activo:Caja  $500\n    Ingresos:Consultoría  $-300\n    Ingresos:Cursos  $-200\n\
         \n\
         2026-03-02 rent\n    Gastos:Alquiler  $100\n    Activo:Caja  $-100\n\
         \n\
         2026-03-03 interest\n    assets:Girokonto  $5\n    income:interest  $-5\n\
         \n\
         2026-03-04 log\n    (salud:Gastos)  1\n    (Pasivo:nota)  1\n",
    );
    let named: Vec<_> = found
        .iter()
        .filter(|(rule, _, _)| rule == "untyped-type-name")
        .map(|(_, account, message)| (account.as_str(), message.as_str()))
        .collect();
    let accounts: Vec<&str> = named.iter().map(|(account, _)| *account).collect();
    assert_eq!(
        accounts,
        ["Activo:Caja", "Gastos", "Ingresos"],
        "{found:#?}"
    );
    let message = |account: &str| named.iter().find(|(a, _)| *a == account).unwrap().1;
    for part in [
        "account 'Ingresos' has no type",
        "reports leave out 2 accounts' postings",
        "'Ingresos' is the Spanish word for revenue",
        "`account Ingresos  ; type: R`",
    ] {
        assert!(
            message("Ingresos").contains(part),
            "{part}: {}",
            message("Ingresos")
        );
    }
    assert!(message("Gastos").contains("leave out an account's postings"));
    assert!(
        message("Activo:Caja").contains("'Caja' is the Spanish word for a bank or cash account")
            && message("Activo:Caja").contains("`account Activo:Caja  ; type: C`"),
        "{}",
        message("Activo:Caja")
    );
    assert!(wire::DIAGNOSTIC_RULES.contains(&"untyped-type-name"));
}

/// A declared type, here or above, ends the finding; so does `untyped-parent`
/// naming the same account first.
#[test]
fn a_declared_or_already_named_account_is_not_an_untyped_type_name() {
    let found = findings(
        "account Gastos  ; type: X\n\
         account Ingresos:Cursos  ; type: R\n\
         \n\
         2026-03-01 rent\n    Gastos:Alquiler  $100\n    Ingresos  $-100\n\
         \n\
         2026-03-02 course\n    Gastos:Alquiler  $20\n    Ingresos:Cursos  $-20\n",
    );
    let rules: Vec<(&str, &str)> = found
        .iter()
        .filter(|(rule, _, _)| rule.starts_with("untyped"))
        .map(|(rule, account, _)| (rule.as_str(), account.as_str()))
        .collect();
    assert_eq!(rules, [("untyped-parent", "Ingresos")], "{found:#?}");
}
