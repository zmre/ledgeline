use super::*;
use crate::parse_journal;
use proptest::prelude::*;

const BOOKS: &str = "\
account assets:biz:checking      ; type: C
account expenses:rental:repairs  ; type: X, class: rental, original: Old Repairs

2026-01-01 Corner Market
    expenses:food               $10.00
    assets:bank

2026-01-02 CORNER MARKET #12
    expenses:food:snacks        $10.00
    assets:bank

2026-01-03 Corner Mkt
    expenses:food               $10.00
    assets:bank

2026-01-04 O'Brien (Boulder) Garage | tyres
    expenses:car                $10.00  ; project: corner-lot
    assets:bank

2026-01-05 Blue Bottle  ; trip: coast, reviewed: 2026-01-06
    expenses:food:coffee        10 EUR
    assets:bank

2026-01-06 Hearthside Hosting
    expenses:biz:hosting        $10.00
    assets:biz:checking

2026-01-07 Fix the roof
    expenses:rental:repairs     $10.00
    assets:bank

2026-01-08 Tax office  ; tax: 2026
    expenses:tax                $10.00
    assets:bank
";

fn books() -> (Journal, Vocabulary) {
    let journal = parse_journal(BOOKS, "books.journal").expect("parses");
    let vocabulary = Vocabulary::of(&journal);
    (journal, vocabulary)
}

#[test]
fn the_tags_to_group_spending_by_are_a_persons() {
    let journal = parse_journal(
        "commodity $1.00  ; purse: joint\n\
         account expenses        ; type: X, class: home\n\
         account expenses:trips  ; original: Travel\n\n\
         2026-01-01 Inn  ; trip: coast, reconciled: 2026-01-31, statement: 90.00\n    \
             expenses:trips  $10.00  ; todo:\n    \
             expenses:food   $10.00  ; trip: hills\n    \
             assets:bank    $-20.00  ; outstanding:, only-tagged:, cheque: 12\n\n\
         2026-01-02 Shop\n    expenses:food  $10.00\n    assets:bank\n",
        "books.journal",
    )
    .expect("parses");
    let tags = tags_to_group_by(&journal, |account| account.starts_with("expenses"));
    let named: Vec<(&str, usize)> = tags.iter().map(|(n, uses)| (n.as_str(), *uses)).collect();
    assert_eq!(named, [("class", 3), ("purse", 3), ("trip", 2)]);
    assert!(tags_to_group_by(&journal, |_| false).is_empty());
}

#[test]
fn a_statement_s_record_is_no_payee_and_its_tags_are_no_one_s() {
    let statement = |day: &str| {
        format!(
            "{day} * Statement balance  ; assert:, reconciled:{day}, statement:20.00, \
             from-import:, only-tagged:\n    assets:bank  $0.00 = $-20.00\n\n"
        )
    };
    let journal = parse_journal(
        &format!(
            "2026-01-01 State Parks  ; trip: coast\n    expenses:fun  $20.00\n    \
             assets:bank  ; outstanding:2026-01-31\n\n{}{}{}",
            statement("2026-01-31"),
            statement("2026-02-28"),
            statement("2026-03-31"),
        ),
        "books.journal",
    )
    .expect("parses");
    let vocabulary = Vocabulary::of(&journal);
    for place in [Place::Reports, Place::Journal] {
        let offered = chosen(&vocabulary, "state", "", place);
        // `payee:state` would pick the statements too.
        assert_eq!(offered[0], "State Parks (1) -> payee:'state parks' |");
        assert!(!offered.concat().contains("Statement"), "{offered:?}");
    }
    let examples = vocabulary.examples();
    assert!(
        examples.iter().all(|one| !one.text.contains("statement")),
        "{examples:?}"
    );
    assert!(
        examples.iter().any(|one| one.text == "payee:'state parks'"),
        "{examples:?}"
    );
    for name in ["assert", "from-import", "Reconciled", "original"] {
        assert!(is_app_tag(name), "{name}");
    }
    let tags = tags_to_group_by(&journal, |_| true);
    assert_eq!(tags, [("trip".to_string(), 2)]);
}

/// The whole field once each suggestion is chosen, with what it says of itself.
fn chosen(vocabulary: &Vocabulary, before: &str, after: &str, place: Place) -> Vec<String> {
    vocabulary
        .suggest(before, after, place)
        .into_iter()
        .map(|suggestion| {
            let Rewrite { before, after } = suggestion.text;
            let count = suggestion
                .count
                .map_or_else(String::new, |count| format!(" ({count})"));
            format!("{}{count} -> {before}|{after}", suggestion.label)
        })
        .collect()
}

fn on_reports(typed: &str) -> Vec<String> {
    chosen(&books().1, typed, "", Place::Reports)
}

#[test]
fn plain_words_find_accounts_payees_and_tags() {
    assert_eq!(
        on_reports("corner"),
        [
            "Corner Market (2) -> payee:'corner market' |",
            "Corner Mkt (1) -> payee:'corner mkt' |",
            "project: corner-lot (1) -> tag:project=corner-lot |",
            "corner -> find:corner |",
        ]
    );
    assert_eq!(
        on_reports("food"),
        ["expenses:food (4) -> acct:food |", "food -> find:food |"]
    );
    // An account is named by its own part: `:biz` is two of them.
    assert_eq!(
        on_reports(":biz"),
        [
            ":biz (2) -> acct::biz |",
            "assets:biz (1) -> acct:assets:biz |",
            "expenses:biz (1) -> acct:expenses:biz |",
            ":biz -> find::biz |",
        ]
    );
    // Words that are a name together are read together.
    assert_eq!(
        on_reports("blue bot"),
        [
            "Blue Bottle (1) -> payee:'blue bottle' |",
            "blue bot -> find:'blue bot' |"
        ]
    );
    assert_eq!(on_reports(""), [""; 0]);
}

#[test]
fn a_prefix_asks_for_its_own_kind() {
    assert_eq!(
        on_reports("payee:cor"),
        [
            "Corner Market (2) -> payee:'corner market' |",
            "Corner Mkt (1) -> payee:'corner mkt' |",
        ]
    );
    assert_eq!(
        on_reports("tag:class=")[0],
        "class: rental (1) -> tag:class=rental |"
    );
    assert_eq!(on_reports("cur:e"), ["EUR (1) -> cur:EUR |"]);
    assert_eq!(on_reports("cur:$"), ["$ (7) -> cur:'[$]' |"]);
    assert_eq!(on_reports("type:")[0], "Assets -> type:A |");
    assert_eq!(on_reports("status:")[0], "Cleared -> status:'*' |");
    assert_eq!(
        on_reports("not:payee:blue"),
        ["Blue Bottle (1) -> not:payee:'blue bottle' |"]
    );
    // A quote still open runs to the end.
    assert_eq!(
        on_reports("payee:'corner ma"),
        ["Corner Market (2) -> payee:'corner market' |"]
    );
    // What is there already is not suggested again.
    assert_eq!(on_reports("payee:'corner market'"), [""; 0]);
    assert_eq!(on_reports("acct:food "), [""; 0]);
}

#[test]
fn the_app_s_own_tags_are_not_suggested() {
    for tag in ["reviewed", "original", "type"] {
        assert_eq!(on_reports(&format!("tag:{tag}")), [""; 0], "{tag}");
    }
    assert_eq!(on_reports("tag:ta")[0], "tax (1) -> tag:tax |");
}

#[test]
fn a_payee_can_be_chosen_by_one_spelling() {
    let suggestions = books().1.suggest("corner", "", Place::Reports);
    let spelled: Vec<(&str, Option<usize>, &str)> = suggestions[0]
        .spellings
        .iter()
        .map(|spelling| {
            (
                spelling.label.as_str(),
                spelling.count,
                spelling.text.before.as_str(),
            )
        })
        .collect();
    assert_eq!(
        spelled,
        [
            ("Corner Market", Some(1), "payee:'^Corner Market$' "),
            ("CORNER MARKET #12", Some(1), "payee:'corner market #12' "),
        ]
    );
    assert!(suggestions[1].spellings.is_empty());
}

#[test]
fn a_second_payee_is_another_not_both() {
    assert_eq!(
        on_reports("payee:'corner market' payee:blue")[0],
        "Blue Bottle (1) -> payee:'corner market|blue bottle' |"
    );
    assert_eq!(
        on_reports("tag:trip=coast project")[0],
        "project (1) -> tag:trip=coast tag:project |"
    );
    assert_eq!(on_reports("type:A type:c")[0], "Cash -> type:AC |");
    // Leaving two payees out is leaving out both.
    assert_eq!(
        on_reports("not:payee:hearth not:payee:blue")[0],
        "Blue Bottle (1) -> not:payee:hearth not:payee:'blue bottle' |"
    );
    // The word at the cursor is replaced, and what follows it stays.
    assert_eq!(
        chosen(&books().1, "blu", "x acct:food", Place::Reports)[0],
        "Blue Bottle (1) -> payee:'blue bottle' |acct:food"
    );
    assert_eq!(
        on_reports("payee:hearth or blue")[0],
        "Blue Bottle (1) -> payee:'hearth|blue bottle' |"
    );
    assert_eq!(
        on_reports("food or blue")[0],
        "Blue Bottle (1) -> expr:\"acct:food or payee:'blue bottle'\" |"
    );
}

/// The journal's plain words are text. Beside a suggestion they still are.
#[test]
fn the_journal_s_words_stay_text() {
    let vocabulary = books().1;
    assert_eq!(
        chosen(&vocabulary, "roof (new) blue", "", Place::Journal),
        ["Blue Bottle (1) -> find:'roof .new.' payee:'blue bottle' |"]
    );
    assert_eq!(
        chosen(&vocabulary, "acct:food blue", "", Place::Journal),
        ["Blue Bottle (1) -> acct:food payee:'blue bottle' |"]
    );
}

fn offered(text: &str, place: Place) -> Vec<String> {
    let (journal, vocabulary) = books();
    vocabulary
        .instead(text, place, &journal, "2026-02-01")
        .into_iter()
        .map(|offer| format!("{} -> {} ({})", offer.label, offer.text, offer.transactions))
        .collect()
}

#[test]
fn an_or_is_written_so_that_it_means_it() {
    for (typed, expected) in [
        ("hearth or blue", "Match either -> payee:'hearth|blue' (2)"),
        ("hearth|blue", "Match either -> payee:'hearth|blue' (2)"),
        (
            "payee:hearth payee:blue",
            "Match either -> payee:'hearth|blue' (2)",
        ),
        (
            "payee:hearth OR payee:blue",
            "Match either -> payee:'hearth|blue' (2)",
        ),
        (
            "expr:payee:hearth or acct:car",
            "Match either -> expr:\"payee:hearth or acct:car\" (2)",
        ),
        (
            "blue bottle or snacks",
            "Match either -> expr:\"payee:'blue bottle' or acct:snacks\" (2)",
        ),
        (
            "cur:EUR cur:[$] coffee",
            "Match either -> cur:'(EUR|[$])' coffee (1)",
        ),
        (
            "payee:'blue bottle",
            "Close the quote -> payee:'blue bottle' (1)",
        ),
    ] {
        assert_eq!(offered(typed, Place::Reports)[0], expected, "{typed}");
    }
    assert_eq!(
        offered("hearthside or roof", Place::Journal),
        ["Match either -> find:'hearthside|roof' (2)"]
    );
    assert_eq!(offered("zebra or giraffe", Place::Reports), [""; 0]);
}

#[test]
fn a_word_that_names_no_account_can_name_something_else() {
    assert_eq!(
        offered("bottle", Place::Reports),
        [
            "Show the payee Blue Bottle instead -> payee:'blue bottle' (1)",
            "Look for “bottle” anywhere -> find:bottle (1)",
        ]
    );
    let (journal, vocabulary) = books();
    let offers = vocabulary.instead("bottle", Place::Reports, &journal, "2026-02-01");
    assert_eq!(
        offers[0].reason.as_deref(),
        Some("No account is named “bottle”.")
    );
    assert_eq!(
        offered("coast", Place::Reports)[0],
        "Show the tag trip: coast instead -> tag:trip=coast (1)"
    );
    // `food` is an account, so the payee is not what is missing.
    assert_eq!(offered("food payee:zebra", Place::Reports), [""; 0]);
    assert_eq!(offered("zebra", Place::Reports), [""; 0]);
}

#[test]
fn every_example_finds_something() {
    let (journal, vocabulary) = books();
    let examples = vocabulary.examples();
    assert_eq!(examples.len(), 7);
    for example in examples
        .iter()
        .filter(|example| !example.text.starts_with("amt:"))
    {
        let filter = Filter::parse(&example.text, "2026-02-01")
            .unwrap_or_else(|why| panic!("{}: {why}", example.text))
            .expect("a filter");
        assert!(
            filter.apply(&journal).transactions() > 0,
            "{}",
            example.text
        );
    }
    assert!(
        Vocabulary::of(&parse_journal("", "empty.journal").expect("parses"))
            .examples()
            .len()
            <= 1
    );
}

fn transactions(journal: &Journal, text: &str) -> usize {
    Filter::parse(text, "2026-02-01")
        .unwrap_or_else(|why| panic!("{text}: {why}"))
        .expect("a filter")
        .apply(journal)
        .transactions()
}

/// Names as banks and people write them, metacharacters and all.
fn name() -> impl Strategy<Value = String> {
    proptest::collection::vec("[A-Ca-c'\"$()*+.?{}\\[\\]^\\\\!`&#1é-]{1,5}", 1..4)
        .prop_map(|words| words.join(" "))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    /// A payee's text picks its transactions, all of them, and as many as it
    /// says, whatever is in the name; and so does each spelling's.
    #[test]
    fn a_payee_s_text_picks_as_many_as_it_says(names in proptest::collection::vec(name(), 1..12)) {
        let text: String = names
            .iter()
            .map(|name| format!("2026-01-01 * (1) {name}\n    expenses:a  $1.00\n    assets:b\n\n"))
            .collect();
        let journal = parse_journal(&text, "names.journal").expect("parses");
        let vocabulary = Vocabulary::of(&journal);
        for payee in &vocabulary.payees {
            let found = vocabulary.payee(payee);
            for one in std::iter::once(&found).chain(&found.spellings) {
                let text = one.term.write().expect("quotes hold it");
                prop_assert_eq!(Some(transactions(&journal, &text)), one.count, "{}", &text);
            }
            prop_assert!(found.count >= Some(payee.transactions), "{}", payee.label);
            // Read back, it is the term that was written.
            let text = found.term.write().expect("quotes hold it");
            let words = crate::query::tokens(&text);
            prop_assert_eq!(words.len(), 1, "{}", &text);
            prop_assert_eq!(Term::read(&words[0]), found.term, "{}", &text);
        }
    }

    /// An account's text picks it and what is under it, and nothing else.
    #[test]
    fn an_account_s_text_picks_only_its_subtree(
        names in proptest::collection::vec("[ab]{1,2}(:[ab.$(]{1,2}){0,3}", 1..10)
    ) {
        let text: String = names
            .iter()
            .map(|name| format!("2026-01-01 x\n    {name}  $1.00\n    zz\n\n"))
            .collect();
        let journal = parse_journal(&text, "accounts.journal").expect("parses");
        let vocabulary = Vocabulary::of(&journal);
        for account in &vocabulary.accounts {
            let picked = vocabulary.accounts_in(&vocabulary.account_pattern(&account.name));
            let under: Vec<&str> = vocabulary
                .accounts
                .iter()
                .filter(|other| {
                    other.posted && crate::reports::account_matches(&account.name, &other.name)
                })
                .map(|other| other.name.as_str())
                .collect();
            prop_assert_eq!(picked, under, "{}", account.name);
        }
    }
}

/// Stocks named three ways or not at all, and symbols a pattern would read as
/// something else or that begin another's.
const HOLDINGS: &str = r#"
commodity AAPL
  ; name: Apple Inc.
commodity A
  ; name: Agile Instruments
commodity "BRK.B"
  ; name: Birch & Rook

account assets:broker     ; type: A
account expenses:apples   ; type: X

2026-01-01 Buy apple
    assets:broker              4 AAPL @ $10.00
    assets:bank

2026-01-02 Buy
    assets:broker              1 A @ $10.00
    assets:broker              1 "BRK.B" @ $10.00
    assets:bank

2026-01-03 Buy
    assets:broker              1 "BRKXB" @ $10.00  ; name: Brook Oxbow
    assets:broker              1 "^GSPC" @ $10.00
    assets:broker              1 "XGSPC" @ $10.00
    assets:broker              1 "T 4.5% '31" @ $10.00
    assets:bank

2026-01-04 Orchard
    expenses:apples              $5.00
    assets:bank
"#;

fn holdings() -> (Journal, Vocabulary) {
    let journal = parse_journal(HOLDINGS, "holdings.journal").expect("parses");
    let vocabulary = Vocabulary::of(&journal);
    (journal, vocabulary)
}

#[test]
fn a_stock_is_found_by_its_symbol_or_its_name() {
    let (_, vocabulary) = holdings();
    let on = |place, typed: &str| chosen(&vocabulary, typed, "", place);
    let apple = "Apple Inc. · AAPL (1) -> cur:AAPL |";
    // First on Holdings; elsewhere after what the words mean there.
    for typed in ["aapl", "APPLE", "apple inc"] {
        assert_eq!(on(Place::Holdings, typed)[0], apple, "{typed}");
    }
    let elsewhere = on(Place::Reports, "apple");
    assert_eq!(elsewhere[0], "expenses:apples (1) -> acct:apples |");
    assert_eq!(elsewhere[1], "Buy apple (1) -> payee:'buy apple' |");
    assert_eq!(elsewhere[2], apple);
    assert_eq!(on(Place::Journal, "apple")[2], apple);
    // The other words stay.
    assert_eq!(
        on(Place::Holdings, "broker apple")[0],
        "Apple Inc. · AAPL (1) -> broker cur:AAPL |"
    );
    // The symbol typed in full comes before one it begins.
    assert_eq!(
        on(Place::Holdings, "a")[..2],
        [
            "Agile Instruments · A (1) -> cur:A |".to_string(),
            apple.to_string()
        ]
    );
    // By name after the prefix too, and money still by its own.
    assert_eq!(on(Place::Reports, "cur:apple"), [apple]);
    assert_eq!(on(Place::Reports, "cur:$"), ["$ (4) -> cur:'[$]' |"]);
    // Another is another, not both at once.
    assert_eq!(
        on(Place::Holdings, "cur:AAPL agile")[0],
        "Agile Instruments · A (1) -> cur:'(AAPL|A)' |"
    );
}

#[test]
fn a_symbol_s_text_picks_only_that_symbol() {
    let (journal, vocabulary) = holdings();
    for commodity in &vocabulary.commodities {
        let text = Term::new("cur", vocabulary.symbol_pattern(&commodity.symbol))
            .write()
            .expect("it can be quoted");
        let filter = Filter::parse(&text, "2026-02-01")
            .expect("reads")
            .expect("a filter");
        let scope = filter.apply(&journal);
        let mut picked: Vec<&str> = Vec::new();
        for entry in scope.entries(&journal) {
            for posting in entry.postings() {
                picked.extend(
                    posting
                        .amounts
                        .iter()
                        .map(|amount| amount.commodity.0.as_str()),
                );
            }
        }
        picked.dedup();
        assert_eq!(picked, [commodity.symbol.as_str()], "{text}");
    }
    assert_eq!(vocabulary.symbol_pattern("BRK.B"), "BRK[.]B");
    assert_eq!(vocabulary.symbol_pattern("^GSPC"), "\\^GSPC");
}

/// On a report plain words are accounts, so a stock typed as one finds nothing,
/// and is one press away. On Holdings it is already what the words mean.
#[test]
fn a_stock_typed_as_a_plain_word_is_offered_on_a_report() {
    let (journal, vocabulary) = holdings();
    let offered = |text: &str, place| -> Vec<String> {
        vocabulary
            .instead(text, place, &journal, "2026-02-01")
            .into_iter()
            .map(|offer| {
                let reason = offer.reason.unwrap_or_default();
                format!("{reason} [{}] {}", offer.label, offer.text)
            })
            .collect()
    };
    assert_eq!(offered("apple", Place::Reports), [""; 0]);
    assert_eq!(
        offered("aapl", Place::Reports)[0],
        "No account is named “aapl”. [Show Apple Inc. · AAPL instead] cur:AAPL"
    );
    for text in ["aapl", "apple", "aapl birch"] {
        assert_eq!(offered(text, Place::Holdings), [""; 0], "{text}");
    }
    assert_eq!(
        offered("aapl or birch", Place::Holdings)[0],
        " [Match either] cur:'(AAPL|BRK[.]B)'"
    );
    assert_eq!(
        offered("orchard", Place::Holdings)[0],
        "No account or stock is named “orchard”. [Show the payee Orchard instead] payee:orchard"
    );
}
