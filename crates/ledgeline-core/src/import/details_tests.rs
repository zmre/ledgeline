use super::*;
use crate::JournalEditor;
use crate::model::Tindex;
use crate::parse_journal;

fn entry(text: &str) -> Transaction {
    let journal = parse_journal(text, "a.journal").expect("parses");
    journal.transactions.into_iter().next().expect("an entry")
}

/// `held` with what it is missing of `file`, and what was found.
fn filled(held: &str, file: &str, noted: Option<usize>) -> (String, Missing) {
    let found = missing(&entry(held), &entry(file), noted);
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("a.journal");
    std::fs::write(&path, held).expect("write");
    let mut editor = JournalEditor::open(&path).expect("opens");
    if !found.ops.is_empty() {
        let fingerprint = editor.transaction_fingerprints(&[Tindex(1)])[0]
            .clone()
            .expect("the entry");
        editor
            .apply_batch(&[(Tindex(1), fingerprint, found.ops.clone())])
            .expect("the edits fit");
    }
    let text = editor.text();
    // The second time there is nothing to do.
    let again = missing(&entry(&text), &entry(file), noted);
    assert!(
        again.is_empty() && again.ops.is_empty(),
        "{again:?}\n{text}"
    );
    (text, found)
}

fn parts(details: &[Detail]) -> Vec<(DetailKind, &str, Option<&str>)> {
    details
        .iter()
        .map(|d| (d.kind, d.text.as_str(), d.account.as_deref()))
        .collect()
}

const FILE: &str = "2024-03-05 * (1041) Garden Shop  ; For the fence, id: q-1\n\
    \x20   assets:checking  $-30.00\n\
    \x20   expenses:garden   $20.00  ; Posts, class: Lake\n\
    \x20   expenses:tools    $10.00\n";

#[test]
fn an_entry_with_nothing_gains_all_of_it() {
    let held = "2024-03-05 * Garden Shop  ; id: q-1\n\
        \x20   assets:checking  $-30.00\n\
        \x20   expenses:garden   $20.00\n\
        \x20   expenses:tools\n";
    let (text, found) = filled(held, FILE, Some(0));
    assert_eq!(
        text,
        FILE.replace("expenses:tools    $10.00", "expenses:tools")
    );
    assert_eq!(
        parts(&found.added),
        [
            (DetailKind::CheckNumber, "1041", None),
            (DetailKind::Note, "For the fence", None),
            (DetailKind::Note, "Posts", Some("expenses:garden")),
            (DetailKind::Class, "Lake", Some("expenses:garden")),
        ]
    );
    assert_eq!(found.kept, []);
}

#[test]
fn what_a_person_changed_stays_and_only_empty_places_are_filled() {
    // Another payee, category and note, a class of their own, and tags.
    let held = "2024-03-06 ! The garden shop  ; gift for Ann, id: q-1, trip: spring\n\
        \x20   assets:checking  $-30.00  ; reconciled:2024-03-31\n\
        \x20   expenses:presents   $20.00  ; class: Home\n\
        \x20   ; a line below\n\
        \x20   expenses:tools    $10.00\n";
    let (text, found) = filled(held, FILE, Some(0));
    assert_eq!(text, held.replace("! The", "! (1041) The"));
    assert_eq!(
        parts(&found.kept),
        [
            (DetailKind::Note, "For the fence", None),
            (DetailKind::Note, "Posts", Some("expenses:presents")),
            (DetailKind::Class, "Lake", Some("expenses:presents")),
        ]
    );
}

#[test]
fn a_number_someone_typed_stays() {
    let held = FILE.replace("(1041)", "(77)");
    let (text, found) = filled(&held, FILE, Some(0));
    assert_eq!(text, held);
    assert_eq!(
        parts(&found.kept),
        [(DetailKind::CheckNumber, "1041", None)]
    );
}

#[test]
fn a_note_is_found_and_finished_where_earlier_versions_wrote_it() {
    let earlier = |note: &str| {
        format!(
            "2024-03-05 * (1041) Garden Shop  ; id: q-1\n\
             \x20   assets:checking  $-30.00  ; {note}\n\
             \x20   expenses:garden   $20.00  ; Posts, class: Lake\n\
             \x20   expenses:tools    $10.00\n"
        )
    };
    let (text, found) = filled(&earlier("For the fence"), FILE, Some(0));
    assert_eq!(text, earlier("For the fence"));
    assert_eq!((found.added, found.kept), (vec![], vec![]));

    let file = FILE.replace("For the fence", "For the fence / and the gate");
    let (text, found) = filled(
        &earlier("For the fence, reconciled:2024-03-31"),
        &file,
        Some(0),
    );
    assert_eq!(
        text,
        earlier("For the fence / and the gate, reconciled:2024-03-31")
    );
    assert_eq!(
        parts(&found.added),
        [(DetailKind::Note, "and the gate", Some("assets:checking"))]
    );

    // Put right by hand: theirs is not added a second time beside it.
    let (text, found) = filled(&earlier("For the new fence"), FILE, Some(0));
    assert_eq!(text, earlier("For the new fence"));
    assert_eq!(
        parts(&found.kept),
        [(DetailKind::Note, "For the fence", Some("assets:checking"))]
    );
}

#[test]
fn a_note_that_is_the_payee_already_is_not_missing() {
    let held = "2024-03-05 Rent share  ; id: q-1\n    a  $1\n    b\n";
    let file = "2024-03-05 Rent share  ; Rent share, id: q-1\n    a  $1\n    b  $-1\n";
    assert_eq!(filled(held, file, Some(0)).0, held);
}

#[test]
fn a_line_that_is_gone_is_reported() {
    let held = "2024-03-05 (1041) Garden Shop  ; For the fence, id: q-1\n\
        \x20   assets:checking  $-30.00\n\
        \x20   expenses:garden   $30.00\n";
    let (text, found) = filled(held, FILE, Some(0));
    assert_eq!(text, held);
    assert_eq!(
        parts(&found.kept),
        [
            (DetailKind::Note, "Posts", Some("expenses:garden")),
            (DetailKind::Class, "Lake", Some("expenses:garden"))
        ]
    );
}

#[test]
fn text_with_commas_addresses_and_two_classes_is_filled_whole() {
    let held = "2024-03-05 Garden Shop\n    ; id: q-1\n    a  $1  ; class: Ann:Lake\n    b\n";
    let file = "2024-03-05 Garden Shop  ; Nails, screws, https://example.com/x?a=1 , id: q-1\n\
        \x20   a  $1  ; class: Ann, class: Lake\n    b  $-1  ; class: Ann, class: Lake\n";
    let (text, _) = filled(held, file, None);
    assert_eq!(
        text,
        "2024-03-05 Garden Shop  ; Nails, screws, https://example.com/x?a=1\n    ; id: q-1\n\
         \x20   a  $1  ; class: Ann:Lake\n    b  ; class: Ann, class: Lake\n"
    );
}

/// A line that is gone is named by its own account, not by that of whatever is
/// in its place now.
#[test]
fn what_is_not_added_names_the_line_it_was_for() {
    let held = "2024-03-05 * Garden Shop  ; id: q-1\n    assets:checking  $-30.00\n    \
                expenses:rest     $30.00\n";
    let (_, found) = filled(held, FILE, None);
    let kept = parts(&found.kept);
    assert!(
        kept.contains(&(DetailKind::Note, "Posts", Some("expenses:garden"))),
        "{kept:?}"
    );
}

#[test]
fn postings_pair_by_account_and_amount_first() {
    let of = |text: &str| entry(text).postings;
    let from = of("2024-01-01 x\n    a  $1\n    b  $1\n    c  $-2\n");
    let to = of("2024-01-01 x\n    b  $1\n    moved  $1\n    c  $-2\n");
    assert_eq!(pair_postings(&from, &to, true), [Some(1), Some(0), Some(2)]);
    assert_eq!(pair_postings(&from, &to, false), [None, Some(0), Some(2)]);
}

#[test]
fn lines_once_added_up_get_both_notes() {
    let held = "2024-03-05 x\n    a  $30  ; Seeds\n    b  $-30\n";
    let file = "2024-03-05 x\n    a  $10  ; Seeds / peas\n    a  $20  ; Seeds / beans\n    \
                b  $-30\n";
    let (text, found) = filled(held, file, None);
    assert_eq!(text, held.replace("; Seeds", "; Seeds / peas / beans"));
    assert_eq!(
        parts(&found.added),
        [(DetailKind::Note, "peas / beans", Some("a"))]
    );
}

#[test]
fn a_note_goes_in_front_of_a_comma_left_behind() {
    let held = "2024-03-05 Garden Shop  ; , id: q-1\n    a  $1\n    b\n";
    let file = "2024-03-05 Garden Shop  ; Seeds, id: q-1\n    a  $1\n    b  $-1\n";
    assert_eq!(filled(held, file, None).0, held.replace("; ,", "; Seeds,"));
}

#[test]
fn a_note_of_several_lines_goes_on_one() {
    let held = "2024-03-05 Garden Shop  ; id: q-1\n    a  $1\n    b\n";
    let file = "2024-03-05 Garden Shop  ; Seeds\n    ; and peas, id: q-1\n    a  $1  ; Oak\n    \
                ; Elm\n    b  $-1\n";
    let (text, found) = filled(held, file, None);
    assert_eq!(
        text,
        "2024-03-05 Garden Shop  ; Seeds / and peas, id: q-1\n    a  $1  ; Oak / Elm\n    b\n"
    );
    assert_eq!(
        parts(&found.added),
        [
            (DetailKind::Note, "Seeds / and peas", None),
            (DetailKind::Note, "Oak / Elm", Some("a"))
        ]
    );
}

#[test]
fn a_tag_given_twice_with_another_between_is_added_once() {
    let held = "2024-03-05 Garden Shop\n    a  $1\n    b\n";
    let file = "2024-03-05 Garden Shop  ; bed: Oak, who: Ann, bed: Elm\n    a  $1\n    b  $-1\n";
    let (text, found) = filled(held, file, None);
    assert_eq!(
        text,
        held.replace("Shop", "Shop  ; bed: Oak, bed: Elm, who: Ann")
    );
    assert_eq!(found.added.len(), 3, "{:?}", found.added);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(300))]

    /// Whatever an entry and its file say: the second time there is nothing to
    /// do (which `filled` checks), and what was there still is.
    #[test]
    fn filling_in_only_ever_adds(
        held in proptest::collection::vec(0..COMMENTS.len(), 3),
        file in proptest::collection::vec(0..COMMENTS.len(), 3),
        codes in (0..3_usize, 0..3_usize),
        noted in proptest::option::of(0..2_usize),
    ) {
        let text = |comments: &[usize], code: usize| {
            let [head, a, b] = [0, 1, 2].map(|at| match COMMENTS[comments[at]] {
                "" => String::new(),
                comment => format!("  ; {comment}"),
            });
            let code = ["", "(7) ", "(0) "][code];
            format!("2024-03-05 {code}Shop{head}\n    a  $1{a}\n    b  $-1{b}\n")
        };
        let before = text(&held, codes.0);
        let (after, _) = filled(&before, &text(&file, codes.1), noted);
        let lines = |text: &str| -> Vec<Transaction> {
            parse_journal(text, "a.journal").expect("parses").transactions
        };
        let (before, after) = (&lines(&before)[0], &lines(&after)[0]);
        proptest::prop_assert_eq!(&before.description, &after.description);
        proptest::prop_assert!(before.code.is_empty() || before.code == after.code);
        let comments = |txn: &Transaction| -> Vec<String> {
            let postings = txn.postings.iter().map(|posting| posting.comment.clone());
            std::iter::once(txn.comment.clone()).chain(postings).collect()
        };
        for (was, is) in comments(before).iter().zip(comments(after)) {
            for part in was.split([',', '/']).map(str::trim) {
                proptest::prop_assert!(is.contains(part), "{} is not in {}", part, is);
            }
        }
        for (was, is) in before.postings.iter().zip(&after.postings) {
            proptest::prop_assert_eq!(&was.account, &is.account);
            proptest::prop_assert_eq!(&was.amounts, &is.amounts);
        }
    }
}

const COMMENTS: [&str; 14] = [
    "",
    "Seeds",
    "Seeds / peas",
    "Seeds / peas / beans",
    "id: q-1",
    "Seeds, id: q-1",
    ", id: q-1",
    "class: Lake",
    "class: Lake, class: Ann",
    "class: Lake:Ann",
    "Seeds, class: Ann",
    "mine, trip: spring",
    "Nails, screws, https://example.com/x",
    "/",
];

/// An entry that is all `text`'s first line says, and one transfer.
fn side(first: &str, comment: &str) -> Transaction {
    entry(&format!(
        "2024-03-05 {first}\n    assets:savings  $50.00  ; {comment}\n    assets:checking\n"
    ))
}

#[test]
fn a_line_says_what_the_other_side_of_its_transfer_does() {
    let held = entry(
        "2024-03-05 (7) Acme  ; Pay day, id: q-1\n\
        \x20   assets:savings   $50.00  ; House, class: Lake\n\
        \x20   income:salary   $-90.00\n\
        \x20   assets:checking\n",
    );
    let said = |held: &Transaction, other: &Transaction| with_side(held, 0, other);
    let other = side("(12) From checking  ; Pay day, id: q-2", "Roof, class: Sea");
    // Not what the entry says already, whoever it says it of.
    assert_eq!(
        said(&held, &other),
        "House / Roof / No. 12, class: Lake, class: Sea\n"
    );
    let again = entry(
        "2024-03-05 (12) Acme  ; id: q-1\n    assets:savings  $50.00  ; House / Roof\n    a\n",
    );
    assert_eq!(said(&again, &side("(12) x", "Roof")), "House / Roof\n");

    let mut file = held;
    say_side(&mut file, 0, &side("(7) From checking", "Roof, class: Sea"));
    let line = &file.postings[0].comment;
    assert!(line.starts_with("House / Roof, class: "), "{line}");
    assert!(!line.contains("No. 7"), "{line}");
}

#[test]
fn two_comments_become_one_and_keep_every_word() {
    for (own, more, all) in [
        ("", "", ""),
        ("House", "", "House\n"),
        ("", "Roof, class: Sea", "Roof, class: Sea\n"),
        ("House, class: Lake", "Roof", "House / Roof, class: Lake\n"),
        ("House / Roof", "Roof", "House / Roof\n"),
        (
            "House\nmine",
            "Roof\ntheirs",
            "House / Roof\nmine\ntheirs\n",
        ),
        ("class: Lake", "House, class: Lake", "House, class: Lake\n"),
        // A tag can have the words of the note.
        (
            "House, class: Lake House",
            "Roof",
            "House / Roof, class: Lake House\n",
        ),
        (
            "class: Lake House, House",
            "Roof",
            "class: Lake House, House / Roof\n",
        ),
        (
            "class: Lake House, House, note: x",
            "Roof",
            "Roof, class: Lake House, House, note: x\n",
        ),
    ] {
        assert_eq!(both(own, more), all, "{own:?} and {more:?}");
    }
}
