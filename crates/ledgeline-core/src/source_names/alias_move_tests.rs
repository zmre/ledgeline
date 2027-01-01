use super::*;
use crate::edit::JournalEditor;
use crate::vault::{MemVault, VaultPath};
use std::sync::Arc;

fn editor(files: &[(&str, &str)]) -> JournalEditor {
    let vault = files.iter().fold(MemVault::new(), |vault, (name, text)| {
        vault.with_file(name, text)
    });
    let main = VaultPath::new("main.journal").expect("a path");
    JournalEditor::open_in(Arc::new(vault), main).expect("the journal opens")
}

fn rules(files: &[(&str, &str)]) -> RulesNames {
    let files: Vec<(String, Option<String>)> = files
        .iter()
        .map(|(id, text)| ((*id).to_string(), Some((*text).to_string())))
        .collect();
    RulesNames::read(&files)
}

/// What moves, what stays and why, and what is written on accounts.
struct Moved {
    moved: Vec<(String, String)>,
    kept: Vec<(String, KeptAlias)>,
    names: NamePlan,
}

fn moved(files: &[(&str, &str)], rules: &RulesNames) -> Moved {
    let mut editor = editor(files);
    let journal = Arc::clone(editor.journal());
    let plan = plan(
        &journal,
        rules,
        |_| true,
        |aliases| editor.reads_same_without(aliases),
    )
    .expect("the plan is made");
    Moved {
        moved: plan
            .moved
            .iter()
            .map(|(alias, account)| (alias.pattern.clone(), account.clone()))
            .collect(),
        kept: plan
            .kept
            .iter()
            .map(|(alias, why)| (alias.pattern.clone(), why.clone()))
            .collect(),
        names: plan.names,
    }
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

fn kept(alias: &str, why: KeptAlias) -> Vec<(String, KeptAlias)> {
    vec![(alias.to_string(), why)]
}

const ENTRY: &str = "2026-01-05 shop\n    expenses:food  $3.00\n    assets:bank:joint\n";

#[test]
fn names_only_an_import_used_move_onto_their_accounts() {
    let main = format!(
        "account expenses:food\n\nalias Checking = assets:bank:joint\nalias Food = expenses:food\n\n{ENTRY}"
    );
    let result = moved(&[("main.journal", &main)], &RulesNames::default());
    assert_eq!(
        result.moved,
        pairs(&[("Checking", "assets:bank:joint"), ("Food", "expenses:food")])
    );
    assert_eq!(result.kept, vec![]);
    assert_eq!(result.names.declare.len(), 1);
    assert_eq!(result.names.declare[0].name, "assets:bank:joint");
    assert!(
        result.names.declare[0]
            .tags
            .contains(&("original".to_string(), "Checking".to_string()))
    );
    assert_eq!(result.names.changes.len(), 1);
    assert_eq!(result.names.changes[0].account, "expenses:food");
    assert_eq!(result.names.changes[0].add, pairs(&[("original", "Food")]));
}

#[test]
fn an_alias_the_journal_is_written_with_stays() {
    for text in [
        "2026-01-05 shop\n    Food  $3.00\n    assets:cash\n",
        "2026-01-05 shop\n    Food:Out  $3.00\n    assets:cash\n",
        "~ monthly\n    Food  $300.00\n    assets:cash\n",
        "= assets:cash\n    Food  $1.00\n    assets:other  $-1.00\n",
        "account Food\n",
    ] {
        let main = format!(
            "alias Food = expenses:food\nalias Checking = assets:bank:joint\n\n{text}\n{ENTRY}"
        );
        let result = moved(&[("main.journal", &main)], &RulesNames::default());
        assert_eq!(result.kept, kept("Food", KeptAlias::Entries), "{text}");
        assert_eq!(
            result.moved,
            pairs(&[("Checking", "assets:bank:joint")]),
            "{text}"
        );
    }
}

#[test]
fn a_pattern_stays() {
    let main = format!("alias /^Food (.*)$/ = expenses:food:\\1\n\n{ENTRY}");
    let result = moved(&[("main.journal", &main)], &RulesNames::default());
    assert_eq!(result.moved, vec![]);
    assert_eq!(result.kept, kept("^Food (.*)$", KeptAlias::Pattern));
    assert_eq!(result.names, NamePlan::default());
}

#[test]
fn an_alias_a_rules_file_may_use_stays() {
    let main = format!("alias Food = expenses:food\n\n{ENTRY}");
    let why = KeptAlias::Rules("bank.csv.rules".to_string());
    for text in [
        "account2 Food\n",
        "account2 Food:Out\n",
        "if harbor\n  account2   Food\n",
        "if,account2,comment\nharbor,Food,lunch\n",
        "if|comment|account2\nharbor|lunch|Food\n",
        "fields date, amount, account2\n",
        "account2 %category\n",
        "account2 Fo%4\n",
        "include elsewhere.rules\n",
    ] {
        let result = moved(
            &[("main.journal", &main)],
            &rules(&[("bank.csv.rules", text)]),
        );
        assert_eq!(result.kept, kept("Food", why.clone()), "{text}");
    }
    for text in [
        "account2 expenses:Food\n",
        "account2 expenses:%4\n",
        "if Food\n  account2 expenses:food\n",
        "# account2 Food\n",
        "if,account2,comment\nharbor,expenses:out,Food\n",
        "include bank.csv.rules\n",
    ] {
        let result = moved(
            &[("main.journal", &main)],
            &rules(&[("bank.csv.rules", text)]),
        );
        assert_eq!(result.kept, vec![], "{text}");
        assert_eq!(result.moved.len(), 1, "{text}");
    }
    // One that can't be read could say anything.
    let unread = RulesNames::read(&[("bank.csv.rules".to_string(), None)]);
    assert_eq!(
        moved(&[("main.journal", &main)], &unread).kept,
        kept("Food", why)
    );
}

#[test]
fn an_alias_another_kept_one_leads_to_stays_too() {
    let main = format!("alias Food = Meals\nalias Meals = expenses:food\n\n{ENTRY}");
    let result = moved(
        &[("main.journal", &main)],
        &rules(&[("bank.csv.rules", "account2 Food\n")]),
    );
    assert_eq!(result.moved, vec![]);
    assert_eq!(result.kept.len(), 2);
}

#[test]
fn every_name_an_alias_answered_is_answered_the_same() {
    // The first alias that fits wins, though a later one says more; a tag for
    // the nearest name would. `No.` is how an alias had to write `#`.
    let main = format!(
        "alias Auto = expenses:car\nalias Auto:Fuel = expenses:fuel\n\
         alias Bank Fees No.2 = expenses:fees\nalias Meals, Travel = expenses:away\n\
         alias Meals Travel = expenses:commute\n\n{ENTRY}"
    );
    let mut editor = editor(&[("main.journal", &main)]);
    let journal = Arc::clone(editor.journal());
    let names = [
        "Auto",
        "Auto:Fuel",
        "Auto:Fuel:Diesel",
        "Auto:Tires",
        "Bank Fees No.2",
        "Bank Fees #2",
        "Meals, Travel",
        "Meals Travel",
        "Something else",
    ];
    let read = |journal: &Journal| -> Vec<Option<String>> {
        let known = without_file(journal, crate::qb_import::plain_aliases(journal));
        names.iter().map(|name| known.resolve(name)).collect()
    };
    let before = read(&journal);
    let result = moved(&[("main.journal", &main)], &RulesNames::default());
    assert_eq!(result.moved.len(), 5, "{:?}", result.kept);

    let plan = plan(
        &journal,
        &RulesNames::default(),
        |_| true,
        |aliases| editor.reads_same_without(aliases),
    )
    .expect("planned");
    let aliases: Vec<&AliasDirective> = plan.moved.iter().map(|(alias, _)| *alias).collect();
    editor.remove_aliases(&aliases).expect("removed");
    let declared: String = plan
        .names
        .declare
        .iter()
        .map(|decl| {
            let tags: Vec<String> = decl
                .tags
                .iter()
                .map(|(name, value)| format!("{name}: {value}"))
                .collect();
            format!("account {}  ; {}\n", decl.name, tags.join(", "))
        })
        .collect();
    let path = VaultPath::new("main.journal").expect("a path");
    let text = editor.source_text(&path).expect("text");
    assert!(!text.contains("alias"), "{text}");
    let after = crate::parse_journal(&format!("{declared}{text}"), "t.journal").expect("parses");
    assert_eq!(read(&after), before, "{declared}");
}

#[test]
fn aliases_that_only_matter_together_stay() {
    // hledger applies the last one first, and the other to what it gives.
    let main = format!(
        "alias Meals = expenses:food\nalias Food = Meals\n\n\
         2026-01-04 snack\n    Food  $1.00\n    assets:bank:joint\n\n{ENTRY}"
    );
    let result = moved(&[("main.journal", &main)], &RulesNames::default());
    assert_eq!(result.moved, vec![]);
    assert_eq!(result.kept.len(), 2);
}

#[test]
fn taking_an_alias_out_that_renames_something_is_refused() {
    let mut editor = editor(&[(
        "main.journal",
        "alias Food = expenses:food\n\n2026-01-05 shop\n    Food  $3.00\n    assets:cash\n",
    )]);
    let journal = Arc::clone(editor.journal());
    let aliases: Vec<&AliasDirective> = journal.aliases.iter().collect();
    assert!(!editor.reads_same_without(&aliases).expect("asked"));
    assert!(editor.remove_aliases(&aliases).is_err());
    let path = VaultPath::new("main.journal").expect("a path");
    assert!(
        editor
            .source_text(&path)
            .expect("text")
            .starts_with("alias")
    );
}

#[test]
fn a_file_that_is_not_to_be_edited_keeps_its_aliases() {
    let main = format!("include names.journal\nalias Food = expenses:food\n\n{ENTRY}");
    let mut editor = editor(&[
        ("main.journal", &main),
        ("names.journal", "alias Checking = assets:bank:joint\n"),
    ]);
    let journal = Arc::clone(editor.journal());
    let plan = plan(
        &journal,
        &RulesNames::default(),
        |file| !file.ends_with("names.journal"),
        |aliases| editor.reads_same_without(aliases),
    )
    .expect("planned");
    assert_eq!(plan.moved.len(), 1);
    assert_eq!(plan.kept.len(), 1);
    assert_eq!(plan.kept[0].0.pattern, "Checking");
    assert_eq!(plan.kept[0].1, KeptAlias::Outside);
}
