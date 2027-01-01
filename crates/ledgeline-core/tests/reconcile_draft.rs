//! A half-done statement kept in a file, and picked up again in books that
//! have changed since.

use ledgeline_core::Dec;
use ledgeline_core::edit::{EditOp, JournalEditor};
use ledgeline_core::feeds::devices::DeviceId;
use ledgeline_core::model::{Commodity, Status};
use ledgeline_core::reconcile::draft::file_name;
use ledgeline_core::reconcile::{Ask, Draft, Drafts, Session, Tick, open};
use proptest::prelude::*;

const BOOKS: &str = "\
2026-03-02 Grocer
    expenses:food            $54.12
    assets:bank:checking

2026-03-09 Baker
    expenses:food             $4.00
    assets:bank:checking

2026-03-09 Baker
    expenses:food             $4.00
    assets:bank:checking

2026-03-20 Bookshop
    expenses:unknown          $7.00
    assets:bank:checking
";

fn editor(text: &str) -> JournalEditor {
    JournalEditor::from_text("/draft/books.journal", text).expect("parses")
}

fn session(editor: &JournalEditor) -> Session {
    let ask = Ask {
        account: "assets:bank:checking".into(),
        commodity: Commodity("$".into()),
        date: "2026-03-31".into(),
        inclusive: None,
    };
    open(editor, &ask, None).expect("a session")
}

/// Everything in `editor` ticked, and back from a file.
fn all_ticked(editor: &JournalEditor) -> Draft {
    let session = session(editor);
    let mut drafts = Drafts::default();
    drafts.put(Draft {
        account: session.account.clone(),
        commodity: session.commodity.clone(),
        date: session.date.clone(),
        statement: Dec::parse("-69.12", '.').ok(),
        inclusive: Some(session.inclusive),
        reopen: None,
        ticked: session
            .rows
            .iter()
            .map(|row| Tick {
                id: row.id.clone(),
                date: row.date.clone(),
                quantity: row.quantity,
                description: editor.journal().transactions[row.position]
                    .description
                    .clone(),
            })
            .collect(),
        lost: Vec::new(),
    });
    let text = drafts.to_text().expect("something to keep");
    let read = Drafts::parse(&text);
    assert_eq!(read, drafts, "{text}");
    read.iter().next().expect("one").clone()
}

fn lost<'a>(draft: &'a Draft, editor: &JournalEditor) -> Vec<&'a str> {
    let session = session(editor);
    let (kept, lost) = draft.resume(&session);
    assert_eq!(kept.len() + lost.len(), draft.ticked.len());
    lost.iter().map(|tick| tick.description.as_str()).collect()
}

/// Categorised, marked, and moved down by an entry added above: still ticked.
#[test]
fn ticks_survive_edits_that_change_nothing_on_the_statement() {
    let mut editor = editor(BOOKS);
    let draft = all_ticked(&editor);
    let index = editor.journal().transactions[3].index;
    let fingerprint = editor.transaction_fingerprints(&[index])[0]
        .clone()
        .expect("there");
    let ops = vec![
        EditOp::SetStatus(Status::Cleared),
        EditOp::SetPostingAccount {
            posting: 0,
            account: "expenses:books".into(),
        },
    ];
    editor
        .apply_batch(&[(index, fingerprint, ops)])
        .expect("edits");
    assert!(lost(&draft, &editor).is_empty());

    let more = format!("2026-03-01 Early\n    income  $-9\n    assets:bank:checking\n\n{BOOKS}");
    assert!(lost(&draft, &self::editor(&more)).is_empty());
}

#[test]
fn a_changed_or_deleted_entry_is_named() {
    let draft = all_ticked(&editor(BOOKS));
    let corrected = editor(&BOOKS.replace("$54.12", "$45.12"));
    assert_eq!(lost(&draft, &corrected), ["Grocer"]);
    let later = editor(&BOOKS.replace("2026-03-20", "2026-04-02"));
    assert_eq!(lost(&draft, &later), ["Bookshop"]);
    // One of two alike: one tick is left, whichever it was.
    let baker = "2026-03-09 Baker\n    expenses:food             $4.00\n    \
                 assets:bank:checking\n\n";
    let once = editor(&BOOKS.replacen(baker, "", 1));
    assert_eq!(lost(&draft, &once), ["Baker"]);
}

/// Two alike are told apart by their order alone, so with the first one
/// changed the second is the first. It is still the one that was ticked.
#[test]
fn a_tick_stays_with_the_second_of_two_alike_when_the_first_is_changed() {
    let mut draft = all_ticked(&editor(BOOKS));
    let first = draft
        .ticked
        .iter()
        .position(|tick| tick.description == "Baker")
        .expect("there");
    draft.ticked.remove(first);
    let corrected = editor(&BOOKS.replacen("$4.00", "$4.50", 1));
    let (kept, lost) = draft.resume(&session(&corrected));
    assert_eq!((kept.len(), lost.len()), (3, 0));
}

/// Two alike were ticked, one went, and the other was then unticked. The one
/// that went doesn't tick it again, nor itself when it is back.
#[test]
fn a_lost_tick_takes_no_other_s_place() {
    let mut draft = all_ticked(&editor(BOOKS));
    let second = draft
        .ticked
        .iter()
        .rposition(|tick| tick.description == "Baker")
        .expect("there");
    draft.lost.push(draft.ticked.remove(second));
    draft.ticked.retain(|tick| tick.description != "Baker");
    let baker = "2026-03-09 Baker\n    expenses:food             $4.00\n    \
                 assets:bank:checking\n\n";
    let once = session(&editor(&BOOKS.replacen(baker, "", 1)));
    let (kept, lost) = draft.resume(&once);
    assert_eq!((kept.len(), lost), (2, draft.lost.iter().collect()));
    let (kept, lost) = draft.resume(&session(&editor(BOOKS)));
    assert_eq!((kept.len(), lost.len()), (2, 0));
}

#[test]
fn each_statement_has_one() {
    let draft = |account: &str, commodity: &str, date: &str, reopen: Option<&str>| Draft {
        account: account.into(),
        commodity: Commodity(commodity.into()),
        date: date.into(),
        statement: None,
        inclusive: None,
        reopen: reopen.map(Into::into),
        ticked: Vec::new(),
        lost: Vec::new(),
    };
    let mut drafts = Drafts::default();
    drafts.put(draft("a", "$", "2026-02-28", Some("2026-02-28")));
    drafts.put(draft("a", "$", "2026-03-31", None));
    drafts.put(draft("a", "EUR", "2026-03-31", None));
    // Its day was changed: the same statement still.
    drafts.put(draft("a", "$", "2026-04-30", None));
    let mut read = Drafts::parse(&drafts.to_text().expect("kept"));
    assert_eq!(read, drafts);
    assert_eq!(read.iter().count(), 3);
    let dollars = Commodity("$".into());
    let day = |draft: Option<&Draft>| draft.map(|draft| draft.date.clone());
    let april = Some("2026-04-30".to_string());
    let february = Some("2026-02-28".to_string());
    assert_eq!(day(read.get("a", &dollars, None)), april);
    assert_eq!(day(read.get("a", &dollars, Some("2026-02-28"))), february);
    assert_eq!(day(read.first("a", &dollars)), april);

    assert!(read.remove("a", &dollars, None) && !read.remove("a", &dollars, None));
    assert_eq!(day(read.first("a", &dollars)), february);
    // With March finished, February can't be done again.
    assert!(read.finished("a", &dollars, None));
    assert!(read.finished("a", &Commodity("EUR".into()), None));
    assert_eq!(read.to_text(), None, "nothing left: no file");
}

#[test]
fn what_cannot_be_read_is_left_out() {
    for text in [
        "",
        "not toml [[",
        "version = 2\n[[draft]]\naccount = \"a\"\ncommodity = \"$\"\ndate = \"2026-03-31\"\n",
        "version = 1\ndraft = 3\n",
    ] {
        assert_eq!(Drafts::parse(text), Drafts::default(), "{text}");
    }
    let drafts = Drafts::parse(
        "version = 1\n[[draft]]\naccount = \"a\"\n\n[[draft]]\naccount = \"b\"\n\
         commodity = \"$\"\ndate = \"2026-03-31\"\nstatement = \"much\"\n\
         ticked = [1, [\"x\"], [\"id\", \"2026-03-02\", \"-4.00\", \"Baker\"], []]\n",
    );
    let read: Vec<_> = drafts.iter().collect();
    assert_eq!(read.len(), 1);
    assert_eq!((read[0].statement, read[0].ticked.len()), (None, 1));
}

#[test]
fn the_file_is_hidden_and_the_device_s_own() {
    let device = DeviceId::from_bytes([0x7f, 0x3c, 0x9a, 0x41, 0xe2, 0xb8]);
    assert_eq!(file_name(&device), ".ledgeline-reconcile-7f3c9a41e2b8.toml");
}

proptest! {
    /// Any payee, whatever is in it, comes back as it was.
    #[test]
    fn any_text_is_kept(account in "\\PC{1,20}", description in any::<String>(), cents in any::<i64>()) {
        let mut drafts = Drafts::default();
        drafts.put(Draft {
            account,
            commodity: Commodity(description.clone()),
            date: "2026-03-31".into(),
            statement: Some(Dec::new(i128::from(cents), 2)),
            inclusive: Some(true),
            reopen: None,
            ticked: vec![Tick {
                id: "a#2".into(),
                date: "2026-03-02".into(),
                quantity: Dec::new(i128::from(cents), 2),
                description,
            }; 2],
            lost: vec![Tick {
                id: "b".into(),
                date: "2026-03-02".into(),
                quantity: Dec::new(1, 0),
                description: "Baker".into(),
            }],
        });
        prop_assert_eq!(Drafts::parse(&drafts.to_text().expect("kept")), drafts);
    }
}
