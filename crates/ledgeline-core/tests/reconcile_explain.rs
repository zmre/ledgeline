//! What a difference could be: one planted mistake for each kind of idea, and
//! the coincidences that must never be offered as one.

use ledgeline_core::edit::JournalEditor;
use ledgeline_core::model::Commodity;
use ledgeline_core::reconcile::explain::{Kind, MAX_IDEAS, TIME_LIMIT, Which};
use ledgeline_core::reconcile::{Ask, Explained, Fix, Group, Idea, Session, explain, open};
use ledgeline_core::{Dec, Journal};
use proptest::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CHECKING: &str = "assets:bank:checking";
/// Long enough that a busy machine finds everything.
/// A day of the year the books here are of.
const TODAY: &str = "2026-12-31";
const PATIENT: Duration = Duration::from_secs(20);

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

struct Case {
    journal: Arc<Journal>,
    session: Session,
}

impl Case {
    fn of(text: &str, account: &str, date: &str) -> Self {
        let editor = JournalEditor::from_text("/explain/books.journal", text).expect("parses");
        let ask = Ask {
            account: account.to_string(),
            commodity: Commodity("$".into()),
            date: date.to_string(),
            inclusive: None,
        };
        let session = open(&editor, &ask, None).expect("a session");
        Self {
            journal: Arc::clone(editor.journal()),
            session,
        }
    }

    fn march(text: &str) -> Self {
        Self::of(text, CHECKING, "2026-03-31")
    }

    fn name(&self, position: usize) -> &str {
        &self.journal.transactions[position].description
    }

    fn ids(&self, wanted: impl Fn(&str) -> bool) -> HashSet<String> {
        self.session
            .rows
            .iter()
            .filter(|row| row.group != Group::After && wanted(self.name(row.position)))
            .map(|row| row.id.clone())
            .collect()
    }

    fn explain(&self, statement: &str, ticked: &HashSet<String>) -> Explained {
        explain(
            &self.journal,
            &self.session,
            dec(statement),
            ticked,
            TODAY,
            PATIENT,
        )
        .expect("adds up")
    }

    /// With everything ticked but `left_off`.
    fn all_but(&self, statement: &str, left_off: &[&str]) -> Vec<Idea> {
        let ticked = self.ids(|name| !left_off.contains(&name));
        self.explain(statement, &ticked).ideas
    }
}

fn kinds(ideas: &[Idea]) -> Vec<Kind> {
    ideas.iter().map(|idea| idea.kind).collect()
}

fn entry(date: &str, name: &str, amount: &str) -> String {
    format!("{date} {name}\n    {CHECKING}  ${amount}\n    equity:other\n\n")
}

/// $1000.00 in, and three payments: $638.88 at the end of March.
fn books() -> String {
    [
        entry("2026-03-01", "Pay", "1000.00"),
        entry("2026-03-05", "Grocer", "-54.12"),
        entry("2026-03-11", "Rent", "-300.00"),
        entry("2026-03-20", "Bookshop", "-7.00"),
    ]
    .concat()
}

#[test]
fn nothing_to_say_when_it_matches() {
    let case = Case::march(&books());
    let all = case.ids(|_| true);
    let explained = case.explain("638.88", &all);
    assert!(explained.difference.is_zero() && explained.ideas.is_empty() && !explained.partial);
}

#[test]
fn an_entry_that_was_not_ticked() {
    let case = Case::march(&books());
    let ideas = case.all_but("638.88", &["Bookshop"]);
    assert_eq!(kinds(&ideas), [Kind::Unticked]);
    assert!(!ideas[0].fact);
    assert_eq!(
        ideas[0].message,
        "Is “Bookshop” on March 20, for $-7.00, on your statement? With it ticked, everything \
         matches."
    );
    assert_eq!(
        ideas[0].fix,
        Fix::Tick(case.ids(|n| n == "Bookshop").into_iter().collect())
    );
    assert_eq!(case.name(ideas[0].positions[0]), "Bookshop");
}

#[test]
fn an_entry_of_another_year_is_named_with_its_year() {
    let text = format!("{}{}", entry("2024-08-07", "Transit", "-25.03"), books());
    let case = Case::march(&text);
    let ideas = case.all_but("613.85", &["Transit"]);
    let fits = &ideas[0];
    assert_eq!(fits.kind, Kind::Unticked);
    assert!(
        fits.message
            .starts_with("Is “Transit” on August 7, 2024, for"),
        "{}",
        fits.message
    );
}

#[test]
fn an_entry_that_should_not_be_ticked() {
    let case = Case::march(&books());
    let ideas = case.all_but("645.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::Ticked, Kind::StatementDate]);
    assert_eq!(
        ideas[0].fix,
        Fix::Untick(case.ids(|n| n == "Bookshop").into_iter().collect())
    );
}

/// Which of three coffees it is can't be known, so none is singled out.
#[test]
fn one_of_several_alike_is_not_picked() {
    let text = format!(
        "{}{}{}",
        books(),
        entry("2026-03-14", "Cafe Uno", "-7.00"),
        entry("2026-03-28", "Kiosk", "-7.00")
    );
    let case = Case::march(&text);
    let ideas = case.all_but("638.88", &["Bookshop", "Cafe Uno", "Kiosk"]);
    assert_eq!(ideas[0].kind, Kind::Unticked);
    assert_eq!(ideas[0].fix, Fix::Show);
    assert_eq!(ideas[0].positions.len(), 3);
    assert!(
        ideas[0].message.contains("3 entries of $-7.00"),
        "{}",
        ideas[0].message
    );
}

#[test]
fn an_entry_dated_just_after() {
    let text = books() + &entry("2026-04-02", "Tailor", "-31.00");
    let ideas = Case::march(&text).all_but("607.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::DatedAfter, Kind::StatementDate]);
    assert!(
        ideas[0]
            .message
            .contains("change its date to March 31 or earlier")
    );
}

#[test]
fn an_entry_made_twice() {
    let text = books() + &entry("2026-03-22", "BOOKSHOP 0042", "-7.00");
    let case = Case::march(&text);
    let ideas = case.all_but("638.88", &[]);
    assert_eq!(ideas[0].kind, Kind::Duplicate);
    assert_eq!(
        ideas[0].message,
        "“BOOKSHOP 0042” on March 22 looks like the same payment as “Bookshop” on March 20. Was \
         it entered twice?"
    );
    let Fix::Delete(position) = ideas[0].fix else {
        panic!("{:?}", ideas[0].fix)
    };
    assert_eq!(case.name(position), "BOOKSHOP 0042");
}

/// The bank's own row is the one to keep, though it came in second.
#[test]
fn of_a_pair_the_one_the_bank_did_not_send_is_the_copy() {
    let text = books() + &entry("2026-03-22", "BOOKSHOP 0042  ; id:b7", "-7.00");
    let case = Case::march(&text);
    let Fix::Delete(position) = case.all_but("638.88", &[])[0].fix else {
        panic!("a duplicate")
    };
    assert_eq!(case.name(position), "Bookshop");
}

#[test]
fn two_payments_alike_are_not_called_a_copy() {
    // Both from the bank; another shop; too far apart.
    for (name, first, date) in [
        ("BOOKSHOP  ; id:b7", "Bookshop  ; id:b6", "2026-03-22"),
        ("Florist", "Bookshop", "2026-03-21"),
        ("Bookshop", "Bookshop", "2026-03-24"),
    ] {
        let text = books().replace("Bookshop", first) + &entry(date, name, "-7.00");
        let ideas = Case::march(&text).all_but("638.88", &[]);
        assert_eq!(ideas[0].kind, Kind::Ticked, "{name}");
        assert_eq!(ideas[0].fix, Fix::Show);
    }
}

#[test]
fn an_entry_the_wrong_way_round() {
    let ideas = Case::march(&books()).all_but("652.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::WrongSign]);
    assert!(ideas[0].message.contains(
        "“Bookshop” on March 20 is $-7.00 in your books. If your statement has it as $7.00"
    ));
}

#[test]
fn the_same_amount_in_another_account() {
    let other = |account: &str, date: &str| {
        format!("{date} Tailor\n    {account}  $-31.00\n    expenses:clothes\n\n")
    };
    let text = books() + &other("liabilities:visa", "2026-03-15");
    let ideas = Case::march(&text).all_but("607.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::WrongAccount]);
    assert_eq!(
        ideas[0].message,
        "“Tailor” on March 15, for $-31.00, is in liabilities:visa. Should it be in checking?"
    );
    // Not one that is reconciled there, nor an expense, nor one long ago.
    let closed = "2026-03-31 Statement balance  ; reconciled:2026-03-31, statement:-31\n    \
                  liabilities:visa  $0 = $-31\n\n";
    for text in [
        format!("{text}{closed}"),
        books() + &other("expenses:tailor", "2026-03-15"),
        books() + &other("liabilities:visa", "2026-01-15"),
    ] {
        let ideas = Case::march(&text).all_but("607.88", &[]);
        assert_eq!(kinds(&ideas), [Kind::Missing], "{text}");
    }
}

#[test]
fn two_digits_swapped_in_an_entry() {
    // The bank says $45.12.
    let case = Case::march(&books());
    let ideas = case.all_but("647.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::SwappedDigits]);
    assert_eq!(
        ideas[0].message,
        "“Grocer” on March 5 is $-54.12 in your books. If your statement says $-45.12, two \
         digits are swapped."
    );
    // Left unticked because it didn't agree: still found.
    let ideas = case.all_but("647.88", &["Grocer"]);
    assert_eq!(kinds(&ideas), [Kind::SwappedDigits]);
}

/// Off by a multiple of nine, which anyone will tell you means swapped digits.
/// No entry's digits swap to make it, so it isn't said.
#[test]
fn dividing_by_nine_is_not_swapped_digits() {
    let case = Case::march(&books());
    for statement in ["620.88", "647.87", "548.88", "638.97"] {
        let ideas = case.all_but(statement, &[]);
        assert!(
            !kinds(&ideas).contains(&Kind::SwappedDigits),
            "{statement}: {ideas:?}"
        );
    }
}

#[test]
fn a_decimal_point_in_the_wrong_place() {
    // $7.00 for $70.00, and $300.00 for $3.00.
    for (statement, name) in [("575.88", "Bookshop"), ("935.88", "Rent")] {
        let ideas = Case::march(&books()).all_but(statement, &[]);
        assert_eq!(kinds(&ideas), [Kind::SlippedPoint], "{statement}");
        assert!(ideas[0].message.contains(name));
    }
}

#[test]
fn two_or_three_that_add_up() {
    let text = books()
        + &entry("2026-03-23", "Chemist", "-19.37")
        + &entry("2026-03-24", "Baker", "-4.44");
    let case = Case::march(&text);
    let ideas = case.all_but("615.07", &["Bookshop", "Chemist"]);
    assert_eq!(kinds(&ideas), [Kind::AddUp]);
    assert_eq!(
        ideas[0].message,
        "Are “Bookshop” on March 20 and “Chemist” on March 23 on your statement? They aren't \
         ticked, and together they come to $-26.37, exactly what you're off by."
    );
    let ideas = case.all_but("615.07", &["Bookshop", "Chemist", "Baker"]);
    assert_eq!(kinds(&ideas), [Kind::AddUp]);
    assert_eq!(ideas[0].positions.len(), 3);
    // Ticked, and not on it.
    let ideas = case.all_but("638.88", &[]);
    let Fix::Untick(ids) = &ideas[0].fix else {
        panic!("{ideas:?}")
    };
    assert_eq!(
        ids.iter().cloned().collect::<HashSet<_>>(),
        case.ids(|name| matches!(name, "Chemist" | "Baker"))
    );
}

/// Dozens of pairs of coffees come to $8.00. That says nothing.
#[test]
fn sums_that_many_entries_make_are_not_offered() {
    let coffees: String = (1..=12)
        .map(|day| {
            entry(
                &format!("2026-03-{:02}", day * 2),
                &format!("Stop {day}"),
                "-4.00",
            )
        })
        .collect();
    let text = books() + &coffees;
    let case = Case::march(&text);
    let ticked = case.ids(|name| !name.starts_with("Stop"));
    let ideas = case.explain("630.88", &ticked).ideas;
    assert_eq!(kinds(&ideas), [Kind::Missing]);
}

/// A sum is only looked for when no one entry fits.
#[test]
fn a_sum_never_buries_the_entry_that_fits() {
    let text =
        books() + &entry("2026-03-23", "Chemist", "-3.00") + &entry("2026-03-24", "Baker", "-4.00");
    let ideas = Case::march(&text).all_but("638.88", &["Bookshop", "Chemist", "Baker"]);
    assert!(!kinds(&ideas).contains(&Kind::AddUp), "{ideas:?}");
    assert_eq!(ideas[0].kind, Kind::Unticked);
}

#[test]
fn the_balance_typed_wrong() {
    let case = Case::march(&books());
    let ideas = case.all_but("683.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::StatementDigits]);
    assert_eq!(ideas[0].fix, Fix::Statement(dec("638.88")));
    let ideas = case.all_but("-638.88", &[]);
    assert_eq!(kinds(&ideas), [Kind::StatementSign]);
    assert_eq!(ideas[0].fix, Fix::Statement(dec("638.88")));
}

/// A card's statement says what is owed, so the message does too.
#[test]
fn a_card_s_balance_is_said_as_the_statement_prints_it() {
    let text = "\
2026-03-04 Bistro
    liabilities:visa  $-54.12
    expenses:food

";
    let case = Case::of(text, "liabilities:visa", "2026-03-31");
    let ideas = case.all_but("54.12", &[]);
    let sign = ideas
        .iter()
        .find(|idea| idea.kind == Kind::StatementSign)
        .expect("the sign");
    assert_eq!(
        sign.message,
        "What you ticked comes to $54.12, and you typed $-54.12. Type what you owe as a positive \
         number, and a credit as a negative one."
    );
}

/// A purchase on a card is negative in the books and positive on its statement.
#[test]
fn a_card_s_entries_are_said_as_the_statement_prints_them() {
    let text = "\
2026-03-04 Bistro
    liabilities:visa  $-54.12
    expenses:food

2026-03-09 Ferry
    liabilities:visa  $-18.00
    expenses:travel

";
    let case = Case::of(text, "liabilities:visa", "2026-03-31");
    let ideas = case.all_but("-72.12", &["Ferry"]);
    assert_eq!(
        ideas[0].message,
        "Is “Ferry” on March 9, for $18.00, on your statement? With it ticked, everything \
         matches."
    );
    let ideas = case.all_but("-80.12", &[]);
    assert_eq!(
        ideas.last().expect("a guess").message,
        "Nothing in your books fits. It may be an entry you haven't recorded, for $8.00."
    );
}

#[test]
fn a_statement_that_ends_on_another_day() {
    let case = Case::march(&books());
    let ideas = case.all_but("645.88", &["Bookshop", "Rent"]);
    let day = ideas
        .iter()
        .find(|idea| idea.kind == Kind::StatementDate)
        .expect("another day");
    assert_eq!(day.fix, Fix::Date("2026-03-11".into()));
    // The whole of March is not another day.
    let ideas = case.all_but("638.88", &["Bookshop", "Rent"]);
    assert!(!kinds(&ideas).contains(&Kind::StatementDate), "{ideas:?}");
}

#[test]
fn a_start_that_changed_is_said_as_a_fact() {
    let closed = "2026-02-28 * Statement balance  ; reconciled:2026-02-28, statement:50.00\n    \
                  assets:bank:checking  $0 = $62.50\n\n";
    let text = entry("2026-02-10", "Gift", "62.50") + closed + &books();
    let case = Case::march(&text);
    let ideas = case.all_but("688.88", &[]);
    assert_eq!(ideas[0].kind, Kind::StartChanged);
    assert!(ideas[0].fact);
    assert_eq!(
        ideas[0].message,
        "What you had reconciled through February 28 has changed by $12.50 since. That is \
         exactly what you're off by."
    );
    assert_eq!(ideas[0].fix, Fix::Changed);
    // It is so even when it isn't the reason, and doesn't claim to be.
    let ideas = case.all_but("701.00", &[]);
    assert_eq!(ideas[0].kind, Kind::StartChanged);
    assert!(!ideas[0].message.contains("exactly"));
}

#[test]
fn when_nothing_fits_an_entry_is_missing() {
    let ideas = Case::march(&books()).all_but("607.67", &[]);
    assert_eq!(kinds(&ideas), [Kind::Missing]);
    assert_eq!(ideas[0].fix, Fix::Add(dec("-31.21")));
    assert!(ideas[0].message.contains("may be"), "{}", ideas[0].message);
}

#[test]
fn the_entries_that_match_by_themselves_are_offered_when_there_is_one_answer() {
    let text = books()
        .replace("Pay", "* Pay")
        .replace("Grocer", "* Grocer")
        .replace("Rent", "Rent  ; id:b1")
        .replace("* Pay", "* Pay  ; id:b0");
    let case = Case::march(&text);
    let none = HashSet::new();
    let exact = |statement: &str| case.explain(statement, &none).exact.map(|(which, _)| which);
    assert_eq!(exact("945.88"), Some(Which::Cleared));
    assert_eq!(exact("700"), Some(Which::FromBank));
    assert_eq!(exact("645.88"), Some(Which::ClearedOrFromBank));
    assert_eq!(exact("638.88"), Some(Which::All));
    assert_eq!(exact("1"), None);
    // Already ticked: nothing to offer.
    let cleared = case.ids(|name| matches!(name, "Pay" | "Grocer"));
    assert_eq!(case.explain("945.88", &cleared).exact, None);
    // Two that both come to it: neither is.
    let text = format!(
        "{text}{}{}",
        entry("2026-03-25", "In", "5.00"),
        entry("2026-03-26", "Out", "-5.00")
    );
    let case = Case::march(&text);
    assert_eq!(
        case.explain("645.88", &none).exact.map(|(which, _)| which),
        Some(Which::ClearedOrFromBank)
    );
    let text = text
        .replace("Bookshop", "* Bookshop")
        .replace("Rent", "* Rent");
    let case = Case::march(&text);
    assert_eq!(case.explain("638.88", &none).exact, None);
}

#[test]
fn out_of_time_it_says_so_and_offers_only_what_it_checked() {
    let text: String = (0..400)
        .map(|at| {
            entry(
                "2026-03-10",
                &format!("Shop {at}"),
                &format!("-{}.{:02}", at * 7 + 1, at % 100),
            )
        })
        .collect();
    let case = Case::march(&text);
    let start = Instant::now();
    let explained = explain(
        &case.journal,
        &case.session,
        dec("12345.67"),
        &HashSet::new(),
        TODAY,
        Duration::ZERO,
    )
    .expect("adds up");
    assert!(explained.partial);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(explained.ideas.iter().all(|idea| idea.kind != Kind::AddUp));
    assert_eq!(TIME_LIMIT, Duration::from_millis(50));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Whatever is wrong, every fix offered closes the gap to exactly zero.
    #[test]
    fn every_fix_makes_it_match(
        lines in prop::collection::vec((1u32..=31, -900i32..900, any::<bool>(), any::<bool>()), 1..14),
        off in -900i32..900,
    ) {
        // An account that never held anything has no statement.
        prop_assume!(lines.iter().any(|(_, dollars, ..)| *dollars != 0));
        let text: String = lines
            .iter()
            .enumerate()
            .map(|(at, (day, dollars, cleared, _))| {
                let mark = if *cleared { "* " } else { "" };
                entry(&format!("2026-03-{day:02}"), &format!("{mark}Shop {at}"), &format!("{dollars}.00"))
            })
            .collect();
        let case = Case::march(&text);
        let ticked: HashSet<String> = case.ids(|name| {
            let at: usize = name.trim_start_matches("Shop ").parse().expect("numbered");
            lines[at].3
        });
        let zero = Dec::zero();
        let books = zero.sub(case.session.difference(zero, &ticked).expect("adds")).expect("adds");
        let statement = books.add(Dec::new(i128::from(off), 0)).expect("adds");
        let explained = explain(&case.journal, &case.session, statement, &ticked, TODAY, PATIENT).expect("adds up");
        prop_assert_eq!(explained.ideas.is_empty(), off == 0);
        prop_assert!(explained.ideas.len() <= MAX_IDEAS);
        let left = |statement: Dec, ticked: &HashSet<String>| {
            case.session.difference(statement, ticked).expect("adds")
        };
        for idea in &explained.ideas {
            prop_assert!(!idea.fact, "nothing here is known");
            match &idea.fix {
                Fix::Tick(ids) => {
                    prop_assert!(ids.iter().all(|id| !ticked.contains(id)));
                    let more = ticked.iter().chain(ids).cloned().collect();
                    prop_assert!(left(statement, &more).is_zero(), "{:?}", idea);
                }
                Fix::Untick(ids) => {
                    prop_assert!(ids.iter().all(|id| ticked.contains(id)));
                    let fewer = ticked.iter().filter(|id| !ids.contains(id)).cloned().collect();
                    prop_assert!(left(statement, &fewer).is_zero(), "{:?}", idea);
                }
                Fix::Statement(balance) => prop_assert!(left(*balance, &ticked).is_zero()),
                Fix::Add(more) => prop_assert_eq!(books.add(*more).expect("adds"), statement),
                Fix::Date(day) => {
                    let through: HashSet<String> = case
                        .session
                        .rows
                        .iter()
                        .filter(|row| row.date <= *day)
                        .map(|row| row.id.clone())
                        .collect();
                    prop_assert!(left(statement, &through).is_zero());
                }
                Fix::Delete(position) => {
                    let row = case.session.rows.iter().find(|row| row.position == *position).expect("a row");
                    prop_assert_eq!(left(statement, &ticked).add(row.quantity).expect("adds"), zero);
                }
                Fix::Show | Fix::Changed => {}
            }
        }
        if let Some((_, ids)) = &explained.exact {
            prop_assert!(left(statement, &ids.iter().cloned().collect()).is_zero());
        }
    }
}
