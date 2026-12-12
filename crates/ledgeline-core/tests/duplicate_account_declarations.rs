//! An account declared more than once: in two included files (each year's
//! file declaring the same accounts), twice in one file, or by a file
//! included twice. hledger accepts all three without a word; Ledgeline reads
//! them as hledger does and warns (`duplicate-account-declaration`).
//!
//! The hledger facts, checked with hledger 2.0 and 1.52 on these texts
//! (2026-12-12): `check --strict` passes; `accounts --declared` lists the
//! account once, at its FIRST declaration's position and order; every
//! declaration's tags match (`tag:note=first` and `tag:note=second`); an
//! alias that rewrites a later `account` directive to the same name is a
//! repeat too. The type is NOT the first declaration's: hledger keeps declared
//! types in a map keyed by type, so the highest of `A L E R X C V G U M`
//! wins whichever declaration writes it (`C` then `A` is `C`, but `L` then
//! `E` is `E`). Within one directive the first `type:` tag counts.

use ledgeline_core::accounts::rename::redeclare;
use ledgeline_core::export::journal::{JournalExport, hledger_journal};
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::reports::account_types::{AccountType, account_decls, declared_types};
use ledgeline_core::vault::{MemVault, VaultPath};
use ledgeline_core::view::Classes;
use ledgeline_core::view::checks::{Diagnostics, engine_checks_with, local_findings};
use ledgeline_core::view::suppress::Suppression;
use ledgeline_core::{Journal, parse_journal, wire};
use std::collections::{BTreeSet, HashMap};

fn books(files: &[(&str, &str)]) -> Journal {
    let vault = MemVault::with_root("/books");
    for (path, text) in files {
        vault.insert_file(path, text);
    }
    parse_journal_in(
        &vault,
        &VaultPath::new("main.journal").expect("path"),
        &HashMap::new(),
    )
    .expect("parses")
    .journal
}

/// Each year's file declares its accounts at the top; main includes both.
fn two_years() -> Journal {
    books(&[
        (
            "main.journal",
            "include 2025.journal\ninclude 2026.journal\n",
        ),
        (
            "2025.journal",
            "account assets:bank:checking  ; type: C, note: first\n\
             account expenses:food\n\
             \n\
             2025-06-01 Lunch\n    expenses:food   12.00 USD\n    assets:bank:checking\n",
        ),
        (
            "2026.journal",
            "account expenses:rent\n\
             account assets:bank:checking  ; type: A, note: second, extra:\n\
             \n\
             2026-01-05 Lunch\n    expenses:food   15.00 USD\n    assets:bank:checking\n",
        ),
    ])
}

fn type_of(journal: &Journal, account: &str) -> Option<AccountType> {
    declared_types(&account_decls(journal))
        .get(account)
        .copied()
}

fn one_file(text: &str) -> Journal {
    parse_journal(text, "/tmp/dup-accounts.journal").expect("parses")
}

#[test]
fn two_included_files_declare_the_account_once() {
    let journal = two_years();
    let names: Vec<&str> = journal.accounts.iter().map(|d| d.name.0.as_str()).collect();
    // First-declaration order, each account once.
    assert_eq!(
        names,
        ["assets:bank:checking", "expenses:food", "expenses:rent"]
    );
    let checking = &journal.accounts[0];
    assert!(checking.source_file.ends_with("2025.journal"));
    assert_eq!(checking.position.line, 1);
    // Every declaration's position is kept.
    assert_eq!(checking.repeats.len(), 1);
    assert!(checking.repeats[0].source_file.ends_with("2026.journal"));
    assert_eq!(checking.repeats[0].position.line, 2);
    let lines: Vec<u32> = checking.directives().map(|d| d.position.line).collect();
    assert_eq!(lines, [1, 2]);
}

#[test]
fn tags_accumulate_across_declarations() {
    let journal = two_years();
    let tags = journal
        .account_tags("assets:bank:checking")
        .expect("declared");
    for (name, value) in [("note", "first"), ("note", "second"), ("extra", "")] {
        assert!(
            tags.iter().any(|(n, v)| n == name && v == value),
            "{name}: {value} in {tags:?}"
        );
    }
    // The repeat keeps its own tags, as written.
    let repeat = &journal.accounts[0].repeats[0];
    assert!(
        repeat
            .tags
            .iter()
            .any(|(n, v)| n == "note" && v == "second")
    );
    assert!(!repeat.tags.iter().any(|(_, v)| v == "first"));
}

#[test]
fn the_type_is_the_one_hledger_takes() {
    // `C` then `A`: Cash (the first, and the higher).
    assert_eq!(
        type_of(&two_years(), "assets:bank:checking"),
        Some(AccountType::Cash)
    );
    // `L` then `E`: Equity, from the SECOND declaration.
    let journal = one_file("account x  ; type: L\naccount x  ; type: E\n");
    assert_eq!(type_of(&journal, "x"), Some(AccountType::Equity));
    // `X` then `A`: Expense.
    let journal = one_file("account x  ; type: X\naccount x  ; type: A\n");
    assert_eq!(type_of(&journal, "x"), Some(AccountType::Expense));
    // Untyped first: the later one's.
    let journal = one_file("account x\naccount x  ; type: L\n");
    assert_eq!(type_of(&journal, "x"), Some(AccountType::Liability));
    // Within one directive the first `type:` counts: `A, L` is Asset, which
    // then loses to the other directive's Revenue.
    let journal = one_file("account x  ; type: A, type: L\naccount x  ; type: R\n");
    assert_eq!(type_of(&journal, "x"), Some(AccountType::Revenue));
    let journal = one_file("account x  ; type: R\naccount x  ; type: A, type: X\n");
    assert_eq!(type_of(&journal, "x"), Some(AccountType::Revenue));
}

#[test]
fn twice_in_one_file_and_through_an_alias() {
    let journal = one_file(
        "account assets:x  ; note: one\n\
         account assets:y\n\
         alias assets:old = assets:x\n\
         account assets:old  ; note: aliased\n\
         account assets:x  ; note: three\n",
    );
    let names: Vec<&str> = journal.accounts.iter().map(|d| d.name.0.as_str()).collect();
    assert_eq!(names, ["assets:x", "assets:y"]);
    let lines: Vec<u32> = journal.accounts[0]
        .directives()
        .map(|d| d.position.line)
        .collect();
    assert_eq!(lines, [1, 4, 5]);
}

#[test]
fn a_file_included_twice_declares_its_accounts_twice_at_one_line() {
    let journal = books(&[
        ("main.journal", "include a.journal\ninclude b.journal\n"),
        ("a.journal", "include accounts.journal\n"),
        ("b.journal", "include accounts.journal\n"),
        ("accounts.journal", "account assets:cash  ; type: C\n"),
    ]);
    assert_eq!(journal.accounts.len(), 1);
    let warning = duplicate_warnings(&journal);
    assert_eq!(warning.len(), 1);
    assert!(
        warning[0]
            .contains("accounts.journal:1 (read 2 times: its file is included more than once)"),
        "{}",
        warning[0]
    );
}

fn duplicate_warnings(journal: &Journal) -> Vec<String> {
    let value = serde_json::to_value(wire::journal_to_tag_diagnostics(journal)).expect("json");
    value
        .as_array()
        .expect("array")
        .iter()
        .filter(|d| d["rule"] == "duplicate-account-declaration")
        .map(|d| {
            assert_eq!(d["severity"], "warning");
            assert!(d.get("txnIndex").is_none());
            d["message"].as_str().expect("message").to_string()
        })
        .collect()
}

#[test]
fn the_warning_names_the_account_and_every_place() {
    let journal = two_years();
    let value = serde_json::to_value(wire::journal_to_tag_diagnostics(&journal)).expect("json");
    let found: Vec<&serde_json::Value> = value
        .as_array()
        .expect("array")
        .iter()
        .filter(|d| d["rule"] == "duplicate-account-declaration")
        .collect();
    assert_eq!(found.len(), 1, "{value:#}");
    assert_eq!(found[0]["account"], "assets:bank:checking");
    let message = found[0]["message"].as_str().expect("message");
    assert!(
        message.contains("'assets:bank:checking' is declared 2 times"),
        "{message}"
    );
    assert!(
        message.contains("2025.journal:1 and 2026.journal:2"),
        "{message}"
    );
    // The two declarations disagree on the type; the message says which counts.
    assert!(message.contains("hledger uses `type: C`"), "{message}");
    // No absolute path.
    assert!(!message.contains("/books"), "{message}");
    assert!(wire::DIAGNOSTIC_RULES.contains(&"duplicate-account-declaration"));
}

#[test]
fn agreeing_types_say_nothing_about_types() {
    let journal = one_file("account x  ; type: L\naccount x  ; type: l\n");
    let warning = duplicate_warnings(&journal);
    assert_eq!(warning.len(), 1);
    assert!(!warning[0].contains("disagree"), "{}", warning[0]);
}

#[test]
fn an_account_declared_once_is_not_warned_about() {
    let journal = one_file("account a\naccount b\naccount a:c\n");
    assert!(duplicate_warnings(&journal).is_empty());
    assert!(journal.accounts.iter().all(|d| d.repeats.is_empty()));
}

#[test]
fn the_problems_tag_on_any_declaration_hides_it() {
    const TODAY: &str = "2026-06-30";
    let shown = |journal: &Journal| {
        let suppression = Suppression::of(journal, Some("2099-12-31"));
        let classes = Classes::of(journal);
        let engine = engine_checks_with(journal, &suppression);
        Diagnostics::new(&engine.findings, local_findings(journal, &classes, TODAY))
            .filtered(journal, &suppression)
            .findings
            .iter()
            .filter(|f| f.rule == "duplicate-account-declaration")
            .count()
    };
    // The cutoff alone hides nothing: a declaration has no date.
    assert_eq!(shown(&one_file("account x\naccount x\n")), 1);
    // The tag on the second declaration counts, as hledger merges tags.
    assert_eq!(
        shown(&one_file(
            "account x\naccount x  ; problems: duplicate-account-declaration\n"
        )),
        0
    );
    assert_eq!(
        shown(&one_file("account x  ; problems: ignore\naccount x\n")),
        0
    );
}

#[test]
fn the_wire_lists_the_account_once_at_its_first_declaration() {
    let journal = two_years();
    let accounts = wire::journal_to_accounts_value(&journal).expect("json");
    let checking: Vec<&serde_json::Value> = accounts
        .as_array()
        .expect("array")
        .iter()
        .filter(|a| a["aname"] == "assets:bank:checking")
        .collect();
    assert_eq!(checking.len(), 1);
    let info = &checking[0]["adeclarationinfo"];
    assert_eq!(info["adisourcepos"]["sourceLine"], 1);
    assert!(
        info["adisourcepos"]["sourceName"]
            .as_str()
            .is_some_and(|name| name.ends_with("2025.journal")),
        "{info}"
    );
    assert_eq!(
        wire::journal_to_accountnames(&journal)
            .iter()
            .filter(|n| *n == "assets:bank:checking")
            .count(),
        1
    );
}

#[test]
fn a_rename_rewrites_every_declaration() {
    let journal = one_file("account a  ; type: A\naccount b\naccount a  ; note: again\n");
    let declared: BTreeSet<String> = journal.accounts.iter().map(|d| d.name.0.clone()).collect();
    let out = redeclare(&journal, &declared, ("a", "z"), &[]);
    let lines: Vec<String> = out.changes.iter().map(|c| format!("{c:?}")).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
}

#[test]
fn an_export_declares_it_once_with_every_tag() {
    let journal = two_years();
    let positions: Vec<u32> = (0..journal.transactions.len())
        .map(|p| u32::try_from(p).expect("small"))
        .collect();
    let text = hledger_journal(&journal, &positions, &JournalExport::default());
    assert_eq!(
        text.matches("account assets:bank:checking").count(),
        1,
        "{text}"
    );
    assert!(
        text.contains(
            "account assets:bank:checking  ; type: C, note: first, type: A, note: second, extra:\n"
        ),
        "{text}"
    );
}
