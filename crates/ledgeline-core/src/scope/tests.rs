use super::*;
use crate::decimal::Dec;
use crate::model::Commodity;
use crate::parse::parse_journal;

const TODAY: &str = "2026-06-15";

const BOOKS: &str = "\
account assets:biz:checking  ; type: C, class: shop
account assets:bank          ; type: C
account income:biz           ; type: R
account expenses:food        ; type: X
account equity:retained      ; type: E

2026-01-05 Pine Street Studio | logo
    assets:biz:checking    $500.00
    income:biz

2026-01-10 Owner's draw
    assets:bank            $120.00
    assets:biz:checking   $-120.00

2026-01-20 Corner Shop
    expenses:food           $30.00
    assets:bank

2026-02-01 Buy euros
    assets:biz:checking   100.00 EUR @ $1.10
    assets:biz:checking     $-10.00
    assets:bank

2026-02-02 Two kinds of money at once
    assets:bank            $-25.00
    assets:bank            -40.00 EUR
    assets:biz:checking

2026-03-01 Set aside
    assets:biz:checking     $50.00
    income:biz             $-50.00
    (budget:food)           $20.00

2026-12-31 Close
    income:biz             $550.00
    equity:retained
";

fn journal(text: &str) -> Journal {
    parse_journal(text, "inline.journal").unwrap_or_else(|e| panic!("{e}"))
}

fn scope(journal: &Journal, text: &str) -> Scope {
    Filter::parse(text, TODAY)
        .unwrap_or_else(|e| panic!("{text}: {e}"))
        .expect("a filter")
        .apply(journal)
}

/// What a filter picked: each entry's description, the accounts and amounts
/// counted, and how it crosses.
fn picked(journal: &Journal, text: &str) -> Vec<(String, Vec<String>, Crossing)> {
    scope(journal, text)
        .entries(journal)
        .into_iter()
        .map(|entry| {
            let postings = entry
                .postings()
                .map(|posting| {
                    let amounts: Vec<String> = posting
                        .amounts
                        .iter()
                        .map(|a| format!("{} {}", a.quantity.plain(), a.commodity.0))
                        .collect();
                    format!("{} {}", posting.account.0, amounts.join(", "))
                })
                .collect();
            (entry.txn.description.clone(), postings, entry.crossing)
        })
        .collect()
}

fn money(amounts: &[(&str, i128)]) -> MixedAmount {
    amounts
        .iter()
        .fold(MixedAmount::new(), |mut sum, (symbol, cents)| {
            sum.accumulate(&Commodity((*symbol).to_string()), Dec::new(*cents, 2))
                .expect("adds");
            sum
        })
}

/// The leftover of each entry `text` picks part of.
fn leftovers(journal: &Journal, text: &str) -> Vec<(Crossing, MixedAmount)> {
    scope(journal, text)
        .entries(journal)
        .into_iter()
        .filter(|entry| entry.crossing != Crossing::None)
        .map(|entry| (entry.crossing, entry.leftover().expect("adds")))
        .collect()
}

#[test]
fn an_empty_filter_is_the_whole_books() {
    assert_eq!(Filter::parse("", TODAY), Ok(None));
    assert_eq!(Filter::parse("  \t ", TODAY), Ok(None));
}

#[test]
fn a_bare_word_is_part_of_an_account_name() {
    let books = journal(BOOKS);
    let found = |text| {
        picked(&books, text)
            .into_iter()
            .map(|(description, ..)| description)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("food"), ["Corner Shop", "Set aside"]);
    // Not of a payee's.
    assert!(found("corner").is_empty());
    assert_eq!(found("payee:corner"), ["Corner Shop"]);
}

#[test]
fn an_entry_counted_in_part_keeps_its_whole_transaction() {
    let books = journal(BOOKS);
    let scope = scope(&books, ":biz");
    let draw = scope
        .entries(&books)
        .into_iter()
        .find(|entry| entry.txn.description == "Owner's draw")
        .expect("the draw");
    assert_eq!(draw.txn.postings.len(), 2);
    assert_eq!(
        draw.postings()
            .map(|posting| posting.account.0.as_str())
            .collect::<Vec<_>>(),
        ["assets:biz:checking"]
    );
    assert_eq!(draw.leftover(), Ok(money(&[("$", -12_000)])));
    assert_eq!(scope.transactions(), 6);
    assert_eq!(scope.postings(), 9);
}

#[test]
fn what_is_left_over_is_at_cost_and_per_commodity() {
    let books = journal(BOOKS);
    assert_eq!(
        leftovers(&books, ":biz"),
        [
            (Crossing::Rest, money(&[("$", -12_000)])),
            // 100 EUR at $1.10, less the $10.
            (Crossing::Rest, money(&[("$", 10_000)])),
            (Crossing::Rest, money(&[("$", 2_500), ("EUR", 4_000)])),
            (Crossing::Closing, money(&[("$", 55_000)])),
        ]
    );
}

#[test]
fn an_unbalanced_virtual_posting_leaves_nothing_over() {
    let books = journal(BOOKS);
    // All that balances is counted: the set-aside is no part of it.
    let rest: Vec<_> = picked(&books, "biz payee:aside");
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].2, Crossing::None);
    // And alone it is not money from the rest of the books.
    assert_eq!(
        leftovers(&books, "budget"),
        [(Crossing::Rest, MixedAmount::new())]
    );
}

/// Two years of books, a life in each year's file.
const OPENED: &str = "\
account assets:bank    ; type: C
account assets:biz     ; type: C
account assets:wallet  ; type: C
account liabilities:card  ; type: L
account net worth      ; type: E
account income:biz     ; type: R

2025-01-01 Where things stood
    assets:bank            $900.00
    assets:biz             $500.00
    liabilities:card      $-100.00
    net worth

2025-01-01 Sale
    assets:biz              $50.00
    income:biz

2025-02-01 Owner puts more in
    assets:biz              $70.00
    net worth

2025-03-01 A wallet nobody had written down
    assets:wallet:biz       $20.00
    net worth

2025-12-31 Close the books
    assets:bank           $-900.00
    assets:biz            $-620.00
    net worth

2026-01-01 Open them again
    assets:bank            $900.00
    assets:biz             $620.00
    net worth
";

#[test]
fn what_accounts_first_held_is_told_from_money_moved_since() {
    let books = journal(OPENED);
    assert_eq!(
        leftovers(&books, "biz"),
        [
            // Equity by its declared type, whatever it's called.
            (Crossing::Opening, money(&[("$", 50_000)])),
            // An owner's money in an account already in use.
            (Crossing::Rest, money(&[("$", 7_000)])),
            (Crossing::Opening, money(&[("$", 2_000)])),
            // A yearly close and reopening give and take the same.
            (Crossing::Rest, money(&[("$", -62_000)])),
            (Crossing::Rest, money(&[("$", 62_000)])),
        ]
    );
}

#[test]
fn a_filter_s_opposite_leaves_the_other_half_of_a_starting_balance() {
    let books = journal(OPENED);
    let opening = |text| {
        leftovers(&books, text)
            .into_iter()
            .filter(|(crossing, _)| *crossing == Crossing::Opening)
            .map(|(_, amount)| amount)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        opening("not:biz"),
        [money(&[("$", -50_000)]), money(&[("$", -2_000)])]
    );
}

#[test]
fn an_entry_with_income_in_it_opens_nothing() {
    let books = journal(
        "\
2025-01-01 A start with a sale in it
    assets:biz              $70.00
    income:biz             $-20.00
    equity:opening

2025-01-02 First transfer
    assets:other            $30.00
    assets:third
",
    );
    assert_eq!(
        leftovers(&books, "assets:biz"),
        [(Crossing::Rest, money(&[("$", 7_000)]))]
    );
    assert_eq!(
        leftovers(&books, "assets:other"),
        [(Crossing::Rest, money(&[("$", 3_000)]))]
    );
}

#[test]
fn a_commodity_term_cuts_a_posting_down_to_it() {
    let books = journal(BOOKS);
    let both = "assets:biz:checking 25.00 $, 40.00 EUR".to_string();
    assert_eq!(
        picked(&books, ":biz payee:kinds"),
        [(
            "Two kinds of money at once".to_string(),
            vec![both],
            Crossing::Rest
        )]
    );
    assert_eq!(
        picked(&books, "payee:kinds cur:EUR"),
        [(
            "Two kinds of money at once".to_string(),
            vec![
                "assets:bank -40.00 EUR".to_string(),
                "assets:biz:checking 40.00 EUR".to_string()
            ],
            // Its euros balance, but the filter left dollars out.
            Crossing::Rest
        )]
    );
    assert_eq!(
        leftovers(&books, "payee:kinds cur:EUR"),
        [(Crossing::Rest, MixedAmount::new())]
    );
    // Negated, it leaves out a posting that holds any, as in hledger.
    assert_eq!(
        picked(&books, "payee:kinds not:cur:EUR")[0].1,
        ["assets:bank -25.00 $"]
    );
}

#[test]
fn a_tag_is_the_posting_s_its_entry_s_or_its_account_s() {
    let books = journal(
        "\
account assets:shop  ; class: shop

2026-01-01 One
    assets:shop:till   $1
    income:a          $-1

2026-01-02 Two  ; class: shop
    assets:bank        $2
    income:b          $-2

2026-01-03 Three
    assets:bank        $3
    expenses:c         $4  ; class: shop
    income:c          $-7
",
    );
    let accounts: Vec<Vec<String>> = picked(&books, "tag:class=shop")
        .into_iter()
        .map(|(_, postings, _)| postings)
        .collect();
    assert_eq!(
        accounts,
        [
            vec!["assets:shop:till 1 $".to_string()],
            vec!["assets:bank 2 $".to_string(), "income:b -2 $".to_string()],
            vec!["expenses:c 4 $".to_string()],
        ]
    );
}

/// Terms that belong to the page, wherever they are written, each refused by
/// name.
#[test]
fn a_term_that_would_fight_the_page_is_refused() {
    for (text, term) in [
        ("date:2026", "date:"),
        ("food date:lastmonth", "date:"),
        ("not:date:2026-01", "date:"),
        ("date2:2026", "date2:"),
        ("depth:2", "depth:"),
        ("not:depth:nonsense", "depth:"),
        ("change:>100", "change:"),
        ("food balance:<0", "balance:"),
        ("inacct:assets", "inacct:"),
        ("inacctonly:assets", "inacctonly:"),
        ("expr:'food or date:2026'", "date:"),
        ("expr:'(food and not depth:3)'", "depth:"),
        ("not:expr:'food and balance:>1'", "balance:"),
        ("expr:'desc:\"a b\" change:>1'", "change:"),
        ("any:'inacct:assets'", "inacct:"),
        ("all:'not date2:2026'", "date2:"),
    ] {
        let error = Filter::parse(text, TODAY).expect_err(text).to_string();
        assert!(
            error.starts_with(&format!("`{term}` can't be used in this filter.")),
            "{text}: {error}"
        );
    }
}

/// The same words inside something else are not those terms.
#[test]
fn a_value_that_looks_like_a_refused_term_is_not_one() {
    for text in [
        "desc:'date: tomorrow'",
        "'desc:sell by date:2026'",
        "expr:'desc:\"best date:2026\" or food'",
        "tag:date",
        "assets:balance",
        "update",
        "acct:inacct",
        "note:depth:2",
    ] {
        assert!(
            matches!(Filter::parse(text, TODAY), Ok(Some(_))),
            "{text}: {:?}",
            Filter::parse(text, TODAY)
        );
    }
}

#[test]
fn a_filter_that_can_t_be_read_says_why() {
    let why = |text| Filter::parse(text, TODAY).expect_err(text).to_string();
    assert_eq!(
        why("type:Q"),
        "This filter can't be read: `type:Q` is not a set of account type letters (ALERXCVGUM)"
    );
    assert!(why("expr:'(food'").starts_with("This filter can't be read: "));
    assert!(why("(food").starts_with("This filter can't be read: "));
    // hledger would silently drop this and all after it.
    assert_eq!(
        why("payee:'corner shop'food not:biz"),
        "There is something right after a closing quote: `food not:biz`. Put a space before it."
    );
}

/// A `find:` period is placed by the day the filter is read on.
#[test]
fn a_relative_find_is_read_against_today() {
    let books = journal(BOOKS);
    let on = |today: &str| {
        Filter::parse("find:lastmonth", today)
            .expect("reads")
            .expect("a filter")
            .apply(&books)
            .transactions()
    };
    assert_eq!(on("2026-02-10"), 3);
    assert_eq!(on("2026-06-10"), 0);
    // So it isn't the same filter on another day, as one without dates is.
    let read = |text: &str, today: &str| Filter::parse(text, today).expect("reads");
    assert_ne!(
        read("find:lastmonth", "2026-02-10"),
        read("find:lastmonth", "2026-06-10")
    );
    assert_eq!(read("biz", "2026-02-10"), read("biz", "2026-06-10"));
}
