use super::*;
use crate::decimal::Dec;
use crate::parse_journal;
use crate::qb_journal::{ImportSource, ImportStatus, QbPosting, QbTransaction, SourceAccount};
use crate::rules::generate::DateFormatGuess;

fn journal(text: &str) -> Journal {
    parse_journal(text, "t.journal").expect("the fixture parses")
}

/// A Quicken file that posts to each of `names`, with what it is.
fn file(names: &[(&str, SourceRole, SourceAccountKind)]) -> QbJournal {
    let postings = names
        .iter()
        .map(|(name, ..)| QbPosting::new(*name, Dec::zero()))
        .collect();
    let transaction = QbTransaction {
        id: "1".to_string(),
        date: "2026-01-17".to_string(),
        transaction_type: String::new(),
        num: None,
        name: None,
        postings,
        status: ImportStatus::Unmarked,
    };
    let format = DateFormatGuess {
        format: "%m/%d/%Y".to_string(),
        confidence: 1.0,
        ambiguous: false,
    };
    let sources = names
        .iter()
        .map(|(name, role, kind)| ((*name).to_string(), SourceAccount::new(*role, *kind, None)));
    QbJournal {
        sources: sources.collect(),
        ..QbJournal::new(vec![transaction], format, ImportSource::Qif)
    }
}

fn categories(names: &[&str]) -> QbJournal {
    let names: Vec<_> = names
        .iter()
        .map(|name| (*name, SourceRole::Category, SourceAccountKind::Expense))
        .collect();
    file(&names)
}

fn to(mapping: &[(&str, &str)]) -> BTreeMap<String, Choice> {
    mapping
        .iter()
        .map(|(name, account)| {
            let choice = Choice {
                account: (*account).to_string(),
                ..Choice::default()
            };
            ((*name).to_string(), choice)
        })
        .collect()
}

fn resolve(book: &str, name: &str) -> Option<String> {
    let book = journal(book);
    let parsed = categories(&[name]);
    SourceNames::of(&book, &parsed, NameMode::Rename).resolve(name)
}

/// `book` with `mapping` written on its accounts, as text.
fn written_to(book: &str, parsed: &QbJournal, mapping: &[(&str, &str)]) -> String {
    let before = journal(book);
    let plan = plan(&before, parsed, None, NameMode::Rename, &to(mapping));
    assert_eq!(plan.not_remembered, [""; 0]);
    let mut text = book.to_string();
    for change in &plan.changes {
        let decl = before
            .accounts
            .iter()
            .find(|decl| decl.name.0 == change.account)
            .expect("it is declared");
        let line = decl.position.line as usize;
        for edit in crate::accounts::tags::directive_change_edits(&text, line, change) {
            text = text.replacen(&edit.expected, &edit.replacement.unwrap_or_default(), 1);
        }
    }
    let edits = plan
        .declare
        .into_iter()
        .map(|decl| crate::accounts::AccountEdit::Declare {
            name: decl.name,
            tags: decl.tags,
            note: decl.note,
        })
        .collect();
    crate::accounts::AccountDoc::parse(&text)
        .apply(&crate::accounts::AccountPlan { edits })
        .expect("the plan is written")
}

/// [`written_to`], checked to be read back: a second import has nothing to add.
fn remembered(book: &str, parsed: &QbJournal, mapping: &[(&str, &str)]) -> String {
    let text = written_to(book, parsed, mapping);
    let after = journal(&text);
    let names = SourceNames::of(&after, parsed, NameMode::Rename);
    for (name, account) in mapping {
        assert_eq!(names.resolve(name).as_deref(), Some(*account), "{text}");
    }
    assert_eq!(
        plan(&after, parsed, None, NameMode::Rename, &to(mapping)),
        NamePlan::default(),
        "{text}"
    );
    text
}

#[test]
fn a_tag_answers_for_its_name_and_the_ones_below_it() {
    let book = "account expenses:auto  ; type: X, original: Auto\n";
    assert_eq!(resolve(book, "Auto").as_deref(), Some("expenses:auto"));
    assert_eq!(
        resolve(book, "Auto:Fuel").as_deref(),
        Some("expenses:auto:Fuel")
    );
    assert_eq!(resolve(book, "Automatic"), None);
}

#[test]
fn a_tag_is_the_accounts_own_not_its_subaccounts() {
    let book = "account expenses:auto  ; original: Auto\naccount expenses:auto:fuel\n";
    assert_eq!(resolve(book, "Auto").as_deref(), Some("expenses:auto"));
}

#[test]
fn the_nearest_answer_wins_and_a_tag_before_an_alias() {
    let alias = "alias Auto = expenses:car\n";
    let tag = "account expenses:auto  ; original: Auto\n";
    assert_eq!(
        resolve(&format!("{alias}{tag}"), "Auto:Fuel").as_deref(),
        Some("expenses:auto:Fuel")
    );
    let nearer = format!("alias Auto:Fuel = expenses:petrol\n{tag}");
    assert_eq!(
        resolve(&nearer, "Auto:Fuel").as_deref(),
        Some("expenses:petrol")
    );
    assert_eq!(
        resolve(alias, "Auto:Fuel").as_deref(),
        Some("expenses:car:Fuel")
    );
}

#[test]
fn an_account_by_that_very_name_needs_no_tag() {
    assert_eq!(resolve("account Food\n", "Food").as_deref(), Some("Food"));
    assert_eq!(resolve("account Food\n", "Rent"), None);
}

#[test]
fn a_name_two_accounts_claim_has_no_answer() {
    let book =
        journal("account expenses:a  ; original: Fees\naccount expenses:b  ; original: Fees\n");
    let parsed = categories(&["Fees", "Fees:Bank"]);
    let names = SourceNames::of(&book, &parsed, NameMode::Rename);
    assert_eq!(names.resolve("Fees"), None);
    assert_eq!(names.resolve("Fees:Bank"), None);
    assert_eq!(names.contested("Fees"), ["expenses:a", "expenses:b"]);
    // Answering takes it off the other account.
    let text = remembered(
        "account expenses:a  ; original: Fees\naccount expenses:b  ; type: X, original: Fees\n",
        &parsed,
        &[("Fees", "expenses:b"), ("Fees:Bank", "expenses:b:Bank")],
    );
    assert_eq!(
        text,
        "account expenses:a\naccount expenses:b  ; type: X, original: Fees\n\
         account expenses:b:Bank\n"
    );
}

#[test]
fn an_account_is_not_above_a_category_of_the_same_name() {
    let parsed = file(&[
        ("Car", SourceRole::Account, SourceAccountKind::OtherAsset),
        (
            "Car (category)",
            SourceRole::Category,
            SourceAccountKind::Expense,
        ),
        ("Car:Fuel", SourceRole::Category, SourceAccountKind::Expense),
    ]);
    let book = journal("account assets:car  ; original: Car\n");
    let names = SourceNames::of(&book, &parsed, NameMode::Rename);
    assert_eq!(names.resolve("Car").as_deref(), Some("assets:car"));
    assert_eq!(names.resolve("Car:Fuel"), None);

    let text = remembered(
        "",
        &parsed,
        &[
            ("Car", "assets:car"),
            ("Car (category)", "expenses:car"),
            ("Car:Fuel", "expenses:car:Fuel"),
        ],
    );
    assert_eq!(
        text,
        "account assets:car  ; type: A, original: Car\n\
         account expenses:car  ; type: X, original: Car (category)\n\
         account expenses:car:Fuel\n"
    );
}

#[test]
fn only_what_the_journal_would_not_read_is_written() {
    let parsed = categories(&["Auto", "Auto:Fuel", "Auto:Tolls", "Food", "Gifts"]);
    let text = remembered(
        "alias Gifts = expenses:gifts\n",
        &parsed,
        &[
            ("Auto", "expenses:Auto"),
            ("Auto:Fuel", "expenses:Auto:Fuel"),
            ("Auto:Tolls", "expenses:travel:tolls"),
            ("Food", "Food"),
            ("Gifts", "expenses:gifts"),
        ],
    );
    assert_eq!(
        text,
        "alias Gifts = expenses:gifts\n\
         account Food  ; type: X\n\
         account expenses:Auto  ; type: X, original: Auto\n\
         account expenses:Auto:Fuel\n\
         account expenses:gifts  ; type: X\n\
         account expenses:travel:tolls  ; type: X, original: Auto:Tolls\n"
    );
}

#[test]
fn several_names_can_share_an_account() {
    let parsed = categories(&["(null)", "?", "Uncategorized"]);
    let text = remembered(
        "account expenses:Uncategorized  ; type: X\n",
        &parsed,
        &[
            ("(null)", "expenses:Uncategorized"),
            ("?", "expenses:Uncategorized"),
            ("Uncategorized", "expenses:Uncategorized"),
        ],
    );
    assert_eq!(
        text,
        "account expenses:Uncategorized  ; type: X, original: (null), original: ?, original: \
         Uncategorized\n"
    );
}

#[test]
fn a_comma_is_left_out_until_that_makes_two_names_one() {
    let parsed = categories(&["Meals, Travel & More"]);
    assert_eq!(
        remembered(
            "",
            &parsed,
            &[("Meals, Travel & More", "expenses:Meals and Travel")]
        ),
        "account expenses:Meals and Travel  ; type: X, original: Meals Travel & More\n"
    );

    let parsed = categories(&["Meals, Travel", "Meals Travel"]);
    let both = [
        ("Meals, Travel", "expenses:meals"),
        ("Meals Travel", "expenses:trips"),
    ];
    assert_eq!(
        remembered("", &parsed, &both),
        "account expenses:meals  ; type: X, original: Meals%2C Travel\n\
         account expenses:trips  ; type: X, original: Meals Travel\n"
    );
    // The first was imported before there was anything to confuse it with.
    let earlier = "account expenses:meals  ; type: X, original: Meals Travel\n";
    assert_eq!(
        remembered(earlier, &parsed, &both),
        "account expenses:meals  ; type: X, original: Meals%2C Travel\n\
         account expenses:trips  ; type: X, original: Meals Travel\n"
    );
}

#[test]
fn names_a_tag_would_write_the_same_are_told_apart() {
    let names = [
        "A,B", "A B", "A  B", "A;B", "A%2CB", "A%B", "A, B", " A B", "A B ", "100%", "100%25",
    ];
    let parsed = categories(&names);
    let accounts: Vec<String> = (0..names.len())
        .map(|at| format!("expenses:n{at}"))
        .collect();
    let mapping: Vec<(&str, &str)> = names
        .into_iter()
        .zip(accounts.iter().map(String::as_str))
        .collect();
    remembered("", &parsed, &mapping);
}

#[test]
fn a_new_answer_moves_the_name() {
    let parsed = categories(&["Food"]);
    let text = remembered(
        "account expenses:food  ; what we eat, original: Food, type: X\naccount expenses:groceries\n",
        &parsed,
        &[("Food", "expenses:groceries")],
    );
    assert_eq!(
        text,
        "account expenses:food  ; what we eat, type: X\n\
         account expenses:groceries  ; original: Food\n"
    );
}

#[test]
fn what_the_source_says_becomes_the_note_of_an_account_without_one() {
    let mut parsed = categories(&["Gifts", "Books", "Fees"]);
    for (name, note) in [
        ("Gifts", "Birthdays: see list; and more"),
        ("Books", "Reading"),
        ("Fees", "Bank charges"),
    ] {
        let source = parsed.sources.get_mut(name).expect("a source");
        source.description = Some(note.to_string());
    }
    let text = remembered(
        "account expenses:books  ; mine, type: X\naccount expenses:fees  ; type: X\n",
        &parsed,
        &[
            ("Gifts", "expenses:gifts"),
            ("Books", "expenses:books"),
            ("Fees", "expenses:fees"),
        ],
    );
    assert_eq!(
        text,
        "account expenses:books  ; mine, type: X, original: Books\n\
         account expenses:fees  ; Bank charges, type: X, original: Fees\n\
         account expenses:gifts  ; Birthdays - see list, and more, type: X, original: Gifts\n"
    );
}

#[test]
fn a_type_follows_the_kind_unless_the_chosen_place_says_otherwise() {
    use SourceAccountKind as Kind;
    let parsed = file(&[
        ("Checking", SourceRole::Account, Kind::Bank),
        ("Visa", SourceRole::Account, Kind::CreditCard),
        ("House", SourceRole::Account, Kind::OtherAsset),
        ("xfer", SourceRole::Category, Kind::Transfers),
        ("Loan out", SourceRole::Category, Kind::Expense),
        ("Begin", SourceRole::Derived, Kind::OpeningBalance),
    ]);
    let mut mapping = to(&[
        ("Checking", "assets:current:Main"),
        ("Visa", "cards:Visa"),
        ("House", "assets:House"),
        ("xfer", "equity:transfers:xfer"),
        ("Loan out", "assets:loans"),
        ("Begin", "equity:opening balances"),
    ]);
    let book = journal("account assets  ; type: A\n");
    let declared = plan(&book, &parsed, None, NameMode::Rename, &mapping).declare;
    let tags = |declared: &[NewDeclaration], name: &str| -> Vec<String> {
        let decl = declared.iter().find(|decl| decl.name == name);
        let tags = &decl.expect("declared").tags;
        tags.iter()
            .filter(|(tag, _)| tag != ORIGINAL)
            .map(|(tag, value)| format!("{tag}:{value}"))
            .collect()
    };
    assert_eq!(tags(&declared, "assets:current:Main"), ["type:C"]);
    assert_eq!(tags(&declared, "cards:Visa"), ["type:L"]);
    assert_eq!(
        tags(&declared, "assets:House"),
        [""; 0],
        "its parent says A"
    );
    assert_eq!(
        tags(&declared, "equity:transfers:xfer"),
        ["type:E", "clearing:"]
    );
    assert_eq!(tags(&declared, "assets:loans"), [""; 0]);
    assert_eq!(tags(&declared, "equity:opening balances"), ["type:E"]);

    // The user says what it is after all, and how to declare it.
    let choice = mapping.get_mut("xfer").expect("a choice");
    choice.kind = Some(Kind::Adjustment);
    let choice = mapping.get_mut("Visa").expect("a choice");
    choice.account_type = Some(AccountType::Asset);
    let declared = plan(&book, &parsed, None, NameMode::Rename, &mapping).declare;
    assert_eq!(tags(&declared, "equity:transfers:xfer"), ["type:E"]);
    assert_eq!(tags(&declared, "cards:Visa"), ["type:A"]);
}

#[test]
fn a_kept_name_is_its_own_answer_unless_a_tag_has_another() {
    let parsed = categories(&["1010 Checking", "Loan #2", "Loan #2:Interest"]);
    let book = journal("account assets:checking  ; original: 1010 Checking\n");
    let names = SourceNames::of(&book, &parsed, NameMode::Keep);
    assert_eq!(
        names.resolve("1010 Checking").as_deref(),
        Some("assets:checking")
    );
    assert_eq!(names.resolve("Loan #2").as_deref(), Some("Loan No.2"));
    assert_eq!(
        names.resolve("Loan #2:Interest").as_deref(),
        Some("Loan No.2:Interest")
    );
}

#[test]
fn a_long_name_is_cut_the_same_way_every_time() {
    let long = "é".repeat(400);
    let parsed = categories(&[&long]);
    remembered("", &parsed, &[(&long, "expenses:long")]);
}

#[test]
fn what_is_known_of_a_category_is_added_to_an_account_that_says_nothing() {
    let mut parsed = categories(&["Gifts", "Books", "Fees", "New"]);
    for (name, note, schedule) in [
        ("Gifts", "To charity", Some("280")),
        ("Books", "Reading", Some("Schedule C")),
        ("Fees", "Bank charges", None),
        ("New", "Unknown here", None),
    ] {
        let source = parsed.sources.get_mut(name).expect("a source");
        source.description = Some(note.to_string());
        source.tax_related = true;
        source.tax_schedule = schedule.map(str::to_string);
    }
    let book = journal(
        "alias Gifts = expenses:gifts\n\
         account expenses:gifts\n\
         account expenses:books  ; mine, tax: Schedule A, original: Books\n\
         account expenses:fees  ; original: Fees\n",
    );
    let changes = missing_details(&book, &parsed, None, NameMode::Rename);
    let said: Vec<_> = changes
        .iter()
        .map(|change| {
            let tags = change
                .add
                .iter()
                .map(|(name, value)| format!("{name}: {value}"));
            let tags: Vec<String> = tags.collect();
            (
                change.account.as_str(),
                change.note.as_deref(),
                tags.join(", "),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            (
                "expenses:fees",
                Some("Bank charges"),
                "tax: yes".to_string()
            ),
            (
                "expenses:gifts",
                Some("To charity"),
                "tax: Schedule A, tax-line: Cash charity contributions".to_string()
            ),
        ]
    );
}

#[test]
fn a_tax_line_goes_on_a_new_account() {
    let mut parsed = categories(&["Gifts"]);
    let source = parsed.sources.get_mut("Gifts").expect("a source");
    source.tax_schedule = Some("280".to_string());
    assert_eq!(
        remembered("", &parsed, &[("Gifts", "expenses:Gifts")]),
        "account expenses:Gifts  ; type: X, tax: Schedule A, \
         tax-line: Cash charity contributions, original: Gifts\n"
    );
}
