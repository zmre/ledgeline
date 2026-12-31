//! Each way of losing something, done on purpose: the reader is given the file
//! with a line blanked out or changed, and the count is of the file as it was.

use super::*;
use crate::parse::parse_journal;
use crate::qb_journal::{QbPosting, QbTransaction};
use crate::qif_import::parse_and_import;
use crate::{journal_text, qif};

/// The entries of `parsed`, near enough to how the importer writes them.
fn written(parsed: &QbJournal) -> Vec<Transaction> {
    let line = |posting: &QbPosting| {
        let notes = posting.memo.iter().chain(&posting.more_notes);
        let notes: Vec<String> = notes.map(|n| journal_text::comment(n)).collect();
        let classes = posting.classes().map(journal_text::tag_value);
        let parts =
            std::iter::once(notes.join(" / ")).chain(classes.map(|c| format!("class: {c}")));
        let comment: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
        let amount = crate::edit::render_dec(posting.amount, '.');
        let account = journal_text::account_name(&posting.account);
        format!("    {account}  {amount}  ; {}\n", comment.join(", "))
    };
    let entry = |txn: &QbTransaction| {
        let code = journal_text::code(txn.num.as_deref().unwrap_or_default());
        let payee = journal_text::description(txn.name.as_deref().unwrap_or_default());
        let lines: String = txn.postings.iter().map(line).collect();
        format!("{} ({code}) {payee}  ; id: {}\n{lines}\n", txn.date, txn.id)
    };
    let text: String = parsed.transactions.iter().map(entry).collect();
    parse_journal(&text, "test.journal")
        .expect("the entries parse")
        .transactions
}

/// The file `original` compared with what a reader that sees `seen` makes of
/// it.
fn misread(original: &str, seen: &str) -> Check {
    let mut parsed = parse_and_import("Checking.qif", seen.as_bytes()).expect("imports");
    parsed.raw = Some(count_qif(original.as_bytes()));
    of(&parsed)
}

fn of(parsed: &QbJournal) -> Check {
    let entries = written(parsed);
    check(parsed, &Entries::new(&entries), &Known::default()).expect("a QIF file is counted")
}

fn missing(check: &Check) -> Vec<(Part, usize, &str)> {
    let each = check.missing.iter();
    each.map(|m| (m.part, m.line, m.text.as_str())).collect()
}

fn tally(in_file: usize, in_books: usize, missing: usize) -> Tally {
    Tally {
        in_file,
        in_books,
        missing,
        ..Tally::default()
    }
}

/// Everything a record can say, once each.
const EVERYTHING: &str = "!Account
NChecking
TBank
^
!Type:Bank
D1/5/26
T-42.50
N1001
PCorner Grocer
MWeekly shop; two bags
msecond note
\u{feff}Mhidden note
APO Box 1
AFairview
A
A
A
Aas agreed
LFood:Groceries/Household
^
D1/6/26
T-100.00
PHardware Barn
MLong note that
went on to a new line
Sent by post
SHome/Lake house
ENails [1/6]
$-60.00
SHome/Lake house
EPaint: blue
$-40.00
^
";

/// `text` with line `number` replaced.
fn with_line(text: &str, number: usize, new: &str) -> String {
    let lines = text.split('\n').enumerate();
    let lines = lines.map(|(at, line)| if at + 1 == number { new } else { line });
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn a_file_read_well_is_complete() {
    let check = misread(EVERYTHING, EVERYTHING);
    assert_eq!(missing(&check), []);
    assert!(check.is_complete());
    assert_eq!(check.transactions, tally(2, 2, 0));
    assert_eq!(check.check_numbers, tally(1, 1, 0));
    assert_eq!(check.notes, tally(8, 8, 0));
    // The two splits say the same class.
    assert_eq!(check.classes, tally(2, 2, 0));
    let left_out: Vec<_> = check
        .left_out
        .iter()
        .map(|l| (l.lines.code, l.reason))
        .collect();
    assert_eq!(left_out, [('A', Reason::Address)]);
}

#[test]
fn each_way_of_losing_a_note_names_its_line() {
    for (line, seen, text) in [
        // The first note, dropped, cut short, or put out of its place.
        (10, "", "Weekly shop; two bags"),
        (10, "MWeekly shop", "Weekly shop; two bags"),
        (10, "PWeekly shop; two bags", "Weekly shop; two bags"),
        // A second one.
        (11, "", "second note"),
        // One behind a character nobody can see.
        (12, "", "hidden note"),
        // The message in an address.
        (18, "", "as agreed"),
        // A note over several lines.
        (24, "", "Long note that"),
        (25, "", "went on to a new line"),
        // A split's.
        (28, "", "Nails [1/6]"),
        (31, "", "Paint: blue"),
        (31, "ENails [1/6]", "Paint: blue"),
    ] {
        let check = misread(EVERYTHING, &with_line(EVERYTHING, line, seen));
        let expected = (Part::Note, line, text);
        assert!(
            missing(&check).contains(&expected),
            "{line}: {:?}",
            check.missing
        );
        // With its first line gone, what is left of a long note is no note.
        let lost = if line == 24 { 2 } else { 1 };
        assert_eq!(check.missing_total, lost, "{line}: {:?}", check.missing);
        assert_eq!(
            (check.notes.in_file, check.notes.missing),
            (8, lost),
            "{line}"
        );
        assert!(!check.is_complete());
    }
}

#[test]
fn a_lost_note_says_which_record_it_was_in() {
    let check = misread(EVERYTHING, &with_line(EVERYTHING, 28, ""));
    let [lost] = &check.missing[..] else {
        panic!("{:?}", check.missing)
    };
    assert_eq!(
        (lost.date.as_str(), lost.payee.as_str()),
        ("1/6/26", "Hardware Barn")
    );
    assert!(lost.id.as_deref().is_some_and(|id| id.starts_with("qif-")));
    assert!(!lost.earlier);
}

#[test]
fn a_note_inside_another_does_not_hide_that_it_is_lost() {
    let file = "!Type:Bank\nD1/5/26\nT-9\nMLunch with Ann\nSFood\nEAnn\n$-9\n^\n";
    let check = misread(file, &with_line(file, 6, ""));
    assert_eq!(missing(&check), [(Part::Note, 6, "Ann")]);
}

#[test]
fn a_lost_check_number_and_a_lost_class_are_named() {
    let check = misread(EVERYTHING, &with_line(EVERYTHING, 8, ""));
    assert_eq!(missing(&check), [(Part::CheckNumber, 8, "1001")]);
    assert_eq!(check.check_numbers, tally(1, 0, 1));
    let check = misread(EVERYTHING, &with_line(EVERYTHING, 19, "LFood:Groceries"));
    assert_eq!(missing(&check), [(Part::Class, 19, "Household")]);
}

#[test]
fn a_lost_record_takes_its_notes_with_it() {
    let start = EVERYTHING.find("D1/6/26").expect("the second record");
    let check = misread(EVERYTHING, &EVERYTHING[..start]);
    assert_eq!(check.transactions, tally(2, 1, 1));
    assert_eq!(missing(&check)[0], (Part::Transaction, 21, ""));
    assert_eq!(check.notes.missing, 4);
    assert_eq!(check.missing_total, 5);
}

#[test]
fn a_reader_that_ends_a_record_early_is_caught() {
    // `!Important` in the middle of a record, taken for a header.
    let file = "!Type:Bank\nD1/5/26\nT-9\nMCall first\n!Important\nPAnn\n^\n";
    let check = misread(file, file);
    assert_eq!(missing(&check), []);
    let check = misread(file, &file.replace("!Important", "^"));
    let lost = missing(&check);
    assert!(lost.contains(&(Part::Note, 5, "!Important")), "{lost:?}");
}

#[test]
fn the_dropped_copy_of_a_transfer_must_leave_everything_behind() {
    let file = "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-20\nMFor the roof\nN12\nL[Savings]\n^\n\
        !Account\nNSavings\nTBank\n^\n!Type:Bank\nD1/5/26\nT20\nMFrom Ann\nN88\nL[Checking]/Lake\n^\n";
    let mut parsed = parse_and_import("x.qif", file.as_bytes()).expect("imports");
    let check = of(&parsed);
    assert_eq!(missing(&check), []);
    assert_eq!(
        (check.transactions.in_books, check.transactions.joined),
        (1, 1)
    );
    assert_eq!(check.notes, tally(2, 2, 0));

    let posting = &mut parsed.transactions[0].postings[1];
    posting.more_notes.clear();
    posting.class = None;
    assert_eq!(
        missing(&of(&parsed)),
        [
            (Part::Note, 19, "From Ann"),
            (Part::CheckNumber, 20, "88"),
            (Part::Class, 21, "Lake"),
        ]
    );
}

#[test]
fn what_is_in_a_record_that_cant_be_read_is_skipped_not_missing() {
    let file = "!Type:Bank\nD1/5/26\nT-9\nMKept\n^\nDlast week\nT-9\nMSkipped\nN7\n^\n";
    let check = misread(file, file);
    assert_eq!(missing(&check), []);
    assert_eq!(
        (check.transactions.in_books, check.transactions.skipped),
        (1, 1)
    );
    assert_eq!((check.notes.in_books, check.notes.skipped), (1, 1));
    assert_eq!(check.check_numbers.skipped, 1);
}

#[test]
fn transactions_in_a_section_nobody_reads_are_missing() {
    let file = "!Type:Bank\nD1/5/26\nT-9\n^\n!Type:Invoice\nD1/6/26\nT50\nPAnn\nMDeposit\n^\n\
        !Type:Memorized\nKD\nT-9\nPGrocer\n^\n";
    let check = misread(file, file);
    assert_eq!(check.transactions, tally(2, 1, 1));
    assert_eq!(
        missing(&check),
        [
            (Part::Transaction, 6, "!Type:Invoice"),
            (Part::Note, 9, "Deposit")
        ]
    );
    let sections = check
        .left_out
        .iter()
        .filter(|l| l.reason == Reason::Section);
    assert!(sections.count() > 0);
}

#[test]
fn an_entry_with_another_date_or_total_is_not_the_record() {
    let file = "!Type:Bank\nD1/15/26\nT-1,234.50\nPStore\nLFood\n^\n";
    let parsed = parse_and_import("x.qif", file.as_bytes()).expect("imports");
    assert_eq!(missing(&of(&parsed)), []);
    let mut wrong = parsed.clone();
    wrong.transactions[0].date = "2026-01-16".to_string();
    assert_eq!(missing(&of(&wrong)), [(Part::Line, 2, "D1/15/26")]);
    let mut wrong = parsed;
    for posting in &mut wrong.transactions[0].postings {
        posting.amount = Dec::zero();
    }
    assert_eq!(missing(&of(&wrong)), [(Part::Line, 3, "T-1,234.50")]);
}

/// The reader may say it left out a second date or amount, and it is still
/// money that isn't in the books.
#[test]
fn a_record_the_reader_dropped_is_missing_though_it_says_so() {
    let run_on = "!Type:Bank\nD1/15/26\nT10\nPOne\nD1/16/26\nT20\nPTwo\n^\n";
    let mut parsed = parse_and_import("x.qif", b"!Type:Bank\nD1/15/26\nT10\nPOne\nKx\nKy\nKz\n^\n")
        .expect("imports");
    parsed.raw = Some(count_qif(run_on.as_bytes()));
    let found = missing(&of(&parsed)).len();
    assert_eq!(found, 2, "{:?}", of(&parsed).missing);
    // As it is read now: a problem, and neither of the two is imported.
    let parsed = parse_and_import("x.qif", run_on.as_bytes());
    let check = of(&parsed.expect("imports"));
    assert_eq!(missing(&check), []);
    assert_eq!(check.transactions.skipped, 1);
}

fn invested(action: &str, fields: &str) -> Check {
    let file =
        format!("!Account\nNBroker\nTInvst\n^\n!Type:Invst\nD1/15/26\nN{action}\n{fields}^\n");
    let parsed = parse_and_import("x.qif", file.as_bytes()).expect("imports");
    of(&parsed)
}

#[test]
fn an_action_that_moves_no_cash_and_has_an_amount_is_missing() {
    for action in ["ContribX", "WithdrwX", "XIn", "XOut", "Div", "MiscExp"] {
        let check = invested(action, "T7.00\nL[Checking]\n$7.00\n");
        assert_eq!(missing(&check), [], "{action}");
    }
    for fields in ["T7.00\n", "$7.00\n"] {
        let check = invested("Grant", fields);
        assert_eq!(missing(&check), [(Part::Line, 8, fields.trim_end())]);
        assert!(!check.is_complete());
    }
    assert!(invested("Reminder", "T0.00\n").is_complete());
}

#[test]
fn a_share_split_is_listed_for_a_person_to_see() {
    let check = invested("StkSplit", "YACME\nQ20\n");
    assert!(check.is_complete());
    let [split] = &check.left_out[..] else {
        panic!("{:?}", check.left_out)
    };
    assert_eq!(
        (split.reason, &split.lines.lines[..]),
        (Reason::ShareSplit, &[7][..])
    );
    let said = check.report(true);
    assert!(
        said[1].starts_with("not used: 1 line, a share split"),
        "{said:?}"
    );
}

#[test]
fn a_total_is_compared_however_the_file_writes_it() {
    for (text, mark, amounts) in [
        ("-1,234.50", None, &["-1234.5"][..]),
        ("1.234,50", None, &["1234.5"]),
        ("1'234.50", None, &["1234.5"]),
        ("$ 12", None, &["12"]),
        ("1.234.567", None, &["1234567"]),
        ("1.234", Some(','), &["1234"]),
        ("1.234", Some('.'), &["1.234"]),
        ("0,125", Some('.'), &["0.125"]),
        ("1,234", None, &["1.234", "1234"]),
    ] {
        let read: Vec<String> = figures(text, mark)
            .into_iter()
            .map(|amount| crate::edit::render_dec(amount.normalized(), '.'))
            .collect();
        assert_eq!(read, amounts, "{text}");
    }
}

#[test]
fn a_corrected_record_is_compared_with_the_correction() {
    use crate::qb_journal::RecordFix;
    use crate::qif_import::parse_and_import_with;
    let file = b"!Type:Bank\nDnever\nTsome\nPStore\n^\n";
    let fix = RecordFix {
        line: 2,
        date: Some("2026-01-15".to_string()),
        amount: Some("-7.5".to_string()),
    };
    let parsed = parse_and_import_with("x.qif", file, &[fix]).expect("imports");
    let check = of(&parsed);
    assert_eq!(missing(&check), []);
    assert_eq!(check.transactions, tally(1, 1, 0));
}

#[test]
fn a_file_with_bare_carriage_returns_arrives_whole() {
    let file = EVERYTHING.replace('\n', "\r");
    let check = misread(&file, &file);
    assert_eq!(missing(&check), []);
    assert_eq!(check.transactions, tally(2, 2, 0));
}

#[test]
fn a_line_nothing_accounts_for_is_missing() {
    let file = "!Type:Bank\nD1/5/26\nT-9\nZodd\n^\n";
    let mut parsed = parse_and_import("x.qif", file.as_bytes()).expect("imports");
    assert_eq!(missing(&of(&parsed)), []);
    parsed.ignored.clear();
    assert_eq!(missing(&of(&parsed)), [(Part::Line, 4, "Zodd")]);
}

#[test]
fn an_entry_from_an_earlier_import_is_said_to_be_one() {
    let mut parsed = parse_and_import("x.qif", EVERYTHING.as_bytes()).expect("imports");
    parsed.transactions[0].postings[0].memo = None;
    let id = parsed.transactions[0].id.clone();
    let entries = written(&parsed);
    let entries = Entries::new(&entries);
    let known = Known {
        earlier: HashSet::from([id.as_str()]),
        ..Known::default()
    };
    let found = check(&parsed, &entries, &known).expect("counted");
    assert_eq!((found.missing_total, found.missing_earlier), (1, 1));
    assert!(found.missing[0].earlier);
    // What the user took out in the review isn't missing.
    let known = Known {
        edited: HashSet::from([id.as_str()]),
        ..Known::default()
    };
    assert!(
        check(&parsed, &entries, &known)
            .expect("counted")
            .is_complete()
    );
}

/// The user corrected it since. The file still says what it said, and every
/// import of it would report that.
#[test]
fn a_date_or_an_amount_corrected_since_an_earlier_import_is_not_missing() {
    let parsed = parse_and_import("x.qif", EVERYTHING.as_bytes()).expect("imports");
    let id = parsed.transactions[0].id.clone();
    let mut corrected = written(&parsed);
    corrected[0].date = "2026-01-07".to_string();
    for posting in &mut corrected[0].postings {
        posting.amounts[0].quantity = Dec::new(4321, 2);
    }
    let entries = Entries::new(&corrected);
    let just_added = check(&parsed, &entries, &Known::default()).expect("counted");
    assert!(just_added.missing.iter().any(|lost| lost.text == "D1/5/26"));
    let known = Known {
        earlier: HashSet::from([id.as_str()]),
        ..Known::default()
    };
    let found = check(&parsed, &entries, &known).expect("counted");
    assert_eq!(missing(&found), []);
}

#[test]
fn a_record_left_out_for_an_entry_of_the_books_own_is_counted_as_that() {
    let parsed = parse_and_import("x.qif", EVERYTHING.as_bytes()).expect("imports");
    let id = parsed.transactions[0].id.clone();
    let all = written(&parsed);
    let typed = crate::parse_journal(
        "2026-01-04 grocer  ; second note\n    a  $-42.50\n    b\n",
        "journal",
    )
    .expect("it reads");
    let mut entries = Entries::new(&all[1..]);
    entries.know_as(&id, &typed.transactions[0]);
    let known = Known {
        matched: HashSet::from([id.as_str()]),
        ..Known::default()
    };
    let found = check(&parsed, &entries, &known).expect("counted");
    assert_eq!(missing(&found), []);
    let transactions = Tally {
        matched: 1,
        ..tally(2, 1, 0)
    };
    assert_eq!(found.transactions, transactions);
    // One of its notes is there, and nothing says that the others are.
    assert_eq!(found.notes.missing, 0);
    assert!(found.notes.matched > 0, "{:?}", found.notes);
    assert!(
        found.report(false)[0].ends_with("1 to go in the books, 1 left out, matched to yours"),
        "{:?}",
        found.report(false)
    );
}

#[test]
fn a_byte_order_mark_read_as_windows_text_hides_nothing() {
    // `é` in Windows-1252 makes the whole file that, the mark included.
    let mut bytes = b"!Type:Bank\nD1/5/26\nT-9\nPCaf\xe9\n".to_vec();
    bytes.extend_from_slice(b"\xef\xbb\xbfMTwo coffees\n^\n");
    let parsed = parse_and_import("x.qif", &bytes).expect("imports");
    let check = of(&parsed);
    assert_eq!(missing(&check), []);
    assert_eq!(check.notes, tally(1, 1, 0));
}

#[test]
fn every_fixture_arrives_whole() {
    let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures");
    let mut read = 0;
    for dir in [
        "import/qif",
        "export/qif/holding",
        "export/qif/investments",
        "export/qif/multi-currency",
        "export/qif/non-english",
        "export/qif/sample",
        "export/qif/splits-transfers",
    ] {
        for file in std::fs::read_dir(format!("{fixtures}/{dir}")).expect("the fixtures") {
            let path = file.expect("an entry").path();
            let name = path.to_string_lossy().into_owned();
            if !qif::has_qif_extension(&name) {
                continue;
            }
            let bytes = std::fs::read(&path).expect("reads");
            let parsed = parse_and_import(&name, &bytes).expect("imports");
            let check = of(&parsed);
            assert_eq!(missing(&check), [], "{name}");
            assert_eq!(check.transactions.in_file, parsed.places.len(), "{name}");
            read += 1;
        }
    }
    assert!(read > 15, "{read}");
}

/// An id says which records an entry is made of, and only its lines say that
/// each of them is there.
#[test]
fn a_record_whose_entry_has_no_line_left_for_it_is_missing() {
    let transfer = "D1/5/26\nT-100.00\nPMoved\nL[Savings]\n^\n";
    let text = format!("!Account\nNChecking\nTBank\n^\n!Type:Bank\n{transfer}{transfer}");
    let parsed = parse_and_import("x.qif", text.as_bytes()).expect("imports");
    let [first, second] = &parsed.places[..] else {
        panic!("{:?}", parsed.places);
    };
    let known = Known {
        accounts: HashMap::from([("Checking", "assets:checking".to_string())]),
        ..Known::default()
    };
    let against = |lines: &str| {
        let ids = format!("2026-01-05 Moved  ; id: {}, id: {}\n", first.id, second.id);
        let journal = parse_journal(&format!("{ids}{lines}"), "a.journal").expect("parses");
        check(&parsed, &Entries::new(&journal.transactions), &known).expect("counted")
    };
    let one = "    assets:checking  $-100.00\n";
    let to = "    assets:savings\n";
    assert_eq!(missing(&against(&format!("{one}{one}{to}"))), []);
    let lost = against(&format!("{one}{to}"));
    assert_eq!(missing(&lost), [(Part::Transaction, second.line, "")]);
    assert_eq!(
        (lost.transactions.in_books, lost.transactions.missing),
        (1, 1)
    );
    // One amount that is another now is only that: no record took the line.
    let changed = against(&format!("{}{to}", one.replace("100", "90")));
    assert_eq!(changed.transactions.missing, 0);
    assert!(
        missing(&changed)
            .iter()
            .all(|(part, ..)| *part == Part::Line)
    );
}

/// Two transfers of one day and amount can stand in for each other, and a person
/// can have put one of them somewhere else since. Neither is missing.
#[test]
fn a_record_that_is_there_as_another_entry_is_not_missing() {
    let transfer = "D1/5/26\nT-100.00\nPMoved\nL[Savings]\n^\n";
    let text = format!("!Account\nNChecking\nTBank\n^\n!Type:Bank\n{transfer}{transfer}");
    let parsed = parse_and_import("x.qif", text.as_bytes()).expect("imports");
    let ids: Vec<&str> = parsed.places.iter().map(|at| at.id.as_str()).collect();
    let against = |others: &str, is_earlier: bool| {
        let known = Known {
            accounts: HashMap::from([("Checking", "assets:checking".to_string())]),
            earlier: ids.iter().copied().filter(|_| is_earlier).collect(),
            ..Known::default()
        };
        let head = format!("2026-01-05 Moved  ; id: {}, id: {}\n", ids[0], ids[1]);
        let text = format!("{head}{others}");
        let journal = parse_journal(&text, "a.journal").expect("parses");
        let entries = journal.transactions.iter();
        let known_by_id = Entries::new(entries.clone().take(1)).among(entries);
        let check = check(&parsed, &known_by_id, &known).expect("counted");
        check.transactions.missing
    };
    let one = "    assets:checking  $-100.00\n    assets:savings\n";
    let alike = format!("{one}\n2026-01-05 Moved\n{one}");
    assert_eq!(against(&alike, false), 0);
    assert_eq!(
        against(&alike.replace("\n2026-01-05", "\n2026-01-06"), false),
        1
    );
    // Its line is for something else by now, or a part of it is.
    let elsewhere =
        "    assets:checking  $-100.00\n    expenses:food  $-100.00\n    assets:savings\n";
    let part = "    assets:checking  $-100.00\n    assets:checking:joint  $-60.00\n    \
                expenses:food  $-40.00\n    assets:savings\n";
    for lines in [elsewhere, part] {
        assert_eq!(against(lines, true), 0, "{lines}");
        assert_eq!(against(lines, false), 1, "{lines}");
    }
}

proptest::proptest! {
    /// Whatever the lines are, the reader and the count agree that everything
    /// is somewhere.
    #[test]
    fn nothing_is_missing_from_a_file_of_any_lines(
        lines in proptest::collection::vec(
            proptest::prop_oneof![
                proptest::strategy::Just("D1/5/26".to_string()),
                "T-?[1-9][0-9]{0,3}\\.[0-9]{2}",
                "[MmE][A-Za-z;:/ ]{0,8}",
                "[A-Z][a-z]{1,5}( [a-z]{1,4})?",
                "S(Food|Home/Kids|\\[Savings\\]/Lake)",
                "\\$-?[1-9][0-9]{0,2}",
                "L(Food|Home/Kids|\\[Savings\\]/Lake)",
                "N[1-9][0-9]{0,3}",
                "P(Coffee|Tea)",
                "A[a-z]{0,4}",
                proptest::strategy::Just("^".to_string()),
            ],
            0..40,
        )
    ) {
        let text = format!("!Type:Bank\nD1/5/26\nT1\n^\n{}\n^\n", lines.join("\n"));
        let parsed = parse_and_import("x.qif", text.as_bytes()).expect("imports");
        let check = of(&parsed);
        proptest::prop_assert_eq!(missing(&check), vec![], "{}", text);
    }
}
