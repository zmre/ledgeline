//! The comparison against the importer's own text and the journal's own files,
//! with a reader that loses things on purpose.

use super::*;
use crate::qb_journal_api::{self as book, PreviewAsk};
use ledgeline_core::import::audit::Part;
use ledgeline_core::qb_journal::QbTransaction;
use ledgeline_core::qif_import::parse_and_import;
use serde_json::{Value, json};
use tempfile::TempDir;

const FILE: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D1/5/26\nT-20\nMFor the roof; two coats\nN12\nL[Savings]\n^\n\
    D1/6/26\nT-100\nPHardware Barn\nMLong note that\nwent on: to a new line\nmand a second\n\
    \u{feff}Mand a third\nAPO Box 1\nA\nA\nA\nA\nAas agreed [1/6]\nSFood/Household\nENails\n$-60\n\
    SFood/Household\nEPaint\n$-40\n^\n\
    !Account\nNSavings\nTBank\n^\n!Type:Bank\n\
    D1/5/26\nT20\nMFrom Ann\nN88\nL[Checking]/Lake\n^\n";

struct Books {
    dir: TempDir,
    state: AppState,
}

impl Books {
    fn new(journal: &str) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let main = dir.path().join("main.journal");
        std::fs::write(&main, journal).expect("write");
        let state = AppState::from_journal_path(main).expect("opens");
        Self { dir, state }
    }

    /// Stage `FILE`, as a reader that then did `breaking` to it would have it.
    fn stage(&self, breaking: impl FnOnce(&mut QbJournal)) -> String {
        let mut parsed = parse_and_import("books.qif", FILE.as_bytes()).expect("imports");
        breaking(&mut parsed);
        let (id, _) = self.state.qb_stages().put(parsed, None).expect("staged");
        id.as_str().to_string()
    }

    fn before(&self, stage: &str) -> Value {
        let ask = PreviewAsk {
            suggested: true,
            ..PreviewAsk::default()
        };
        let preview = book::run_preview_with(&self.state, stage, &ask).expect("a preview");
        serde_json::to_value(preview).expect("json")
    }

    /// Import with every suggestion taken.
    fn commit(&self, stage: &str, extra: Value) -> Value {
        let preview = self.before(stage);
        let sources = preview["sources"].as_array().expect("sources");
        let mapping: serde_json::Map<String, Value> = sources
            .iter()
            .filter(|source| source["answeredBy"].is_null())
            .map(|source| {
                let name = source["name"].as_str().expect("a name").to_string();
                (name, json!({ "account": source["account"] }))
            })
            .collect();
        let mut request = json!({ "stageId": stage, "mapping": mapping });
        for (key, value) in extra.as_object().into_iter().flatten() {
            request[key] = value.clone();
        }
        let request = serde_json::from_value(request).expect("a request");
        let done = book::run_commit(&self.state, &request).expect("commits");
        serde_json::to_value(done).expect("json")
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("readable")
    }
}

fn missing(arrival: &Value) -> Vec<(String, u64, String)> {
    let listed = arrival["missing"].as_array().expect("missing").iter();
    listed
        .map(|m| {
            (
                m["part"].as_str().expect("part").to_string(),
                m["line"].as_u64().expect("line"),
                m["text"].as_str().expect("text").to_string(),
            )
        })
        .collect()
}

fn named(part: Part, line: u64, text: &str) -> (String, u64, String) {
    let part = serde_json::to_value(part).expect("json");
    (
        part.as_str().expect("a word").to_string(),
        line,
        text.to_string(),
    )
}

#[test]
fn everything_arrives() {
    let books = Books::new("");
    let stage = books.stage(|_| {});
    let before = &books.before(&stage)["arrival"];
    assert_eq!(missing(before), [], "{before}");
    let done = books.commit(&stage, json!({}));
    assert_eq!(done["imported"], 2, "{done}");
    let after = &done["arrival"];
    assert_eq!(before, after);
    assert_eq!(
        after["transactions"],
        json!({ "inFile": 3, "inBooks": 2, "joined": 1, "skipped": 0, "matched": 0, "missing": 0 })
    );
    assert_eq!(after["notes"]["inFile"], 9, "{after}");
    assert_eq!(after["notes"]["inBooks"], 9, "{after}");
    assert_eq!(after["checkNumbers"]["inBooks"], 2, "{after}");
    assert_eq!(after["leftOut"][0]["reason"], "address", "{after}");
}

/// A way for a reader to lose something, and what should be said about it.
type Break = (fn(&mut QbJournal), Part, u64, &'static str);

#[test]
fn whatever_the_reader_loses_is_named_before_and_after() {
    fn purchase(parsed: &mut QbJournal) -> &mut QbTransaction {
        &mut parsed.transactions[1]
    }
    fn without_note(parsed: &mut QbJournal, note: &str) {
        for txn in &mut parsed.transactions {
            for posting in &mut txn.postings {
                posting.memo = posting.memo.take().filter(|memo| memo != note);
                posting.more_notes.retain(|more| more != note);
            }
        }
    }
    let breaks: [Break; 11] = [
        (
            |p| without_note(p, "For the roof; two coats"),
            Part::Note,
            8,
            "For the roof; two coats",
        ),
        (
            |p| without_note(p, "Long note that"),
            Part::Note,
            15,
            "Long note that",
        ),
        (
            |p| without_note(p, "went on: to a new line"),
            Part::Note,
            16,
            "went on: to a new line",
        ),
        (
            |p| without_note(p, "and a second"),
            Part::Note,
            17,
            "and a second",
        ),
        (
            |p| without_note(p, "and a third"),
            Part::Note,
            18,
            "and a third",
        ),
        (
            |p| without_note(p, "as agreed [1/6]"),
            Part::Note,
            24,
            "as agreed [1/6]",
        ),
        (|p| without_note(p, "Paint"), Part::Note, 29, "Paint"),
        (|p| without_note(p, "From Ann"), Part::Note, 39, "From Ann"),
        (|p| without_note(p, "No. 88"), Part::CheckNumber, 40, "88"),
        (|p| p.transactions[0].num = None, Part::CheckNumber, 9, "12"),
        (
            |p| {
                purchase(p)
                    .postings
                    .iter_mut()
                    .for_each(|posting| posting.class = None)
            },
            Part::Class,
            25,
            "Household",
        ),
    ];
    for (breaking, part, line, text) in breaks {
        let books = Books::new("");
        let stage = books.stage(breaking);
        let expected = [named(part, line, text)];
        assert_eq!(missing(&books.before(&stage)["arrival"]), expected);
        let done = books.commit(&stage, json!({}));
        assert_eq!(missing(&done["arrival"]), expected);
        assert_eq!(done["arrival"]["missingEarlier"], 0, "{done}");
    }
}

#[test]
fn a_whole_entry_the_reader_loses_is_named() {
    let books = Books::new("");
    let stage = books.stage(|parsed| {
        parsed.transactions.remove(1);
    });
    let arrival = &books.commit(&stage, json!({}))["arrival"];
    assert_eq!(arrival["transactions"]["missing"], 1, "{arrival}");
    assert_eq!(missing(arrival)[0], named(Part::Transaction, 12, ""));
}

#[test]
fn the_files_are_read_again_not_taken_on_trust() {
    let books = Books::new("");
    let stage = books.stage(|_| {});
    books.commit(&stage, json!({}));
    // Another program changes the file, and nothing tells this one.
    let changed = books.text().replace("and a second", "");
    std::fs::write(books.dir.path().join("main.journal"), changed).expect("write");
    let arrival = &books.commit(&stage, json!({}))["arrival"];
    assert_eq!(missing(arrival), [named(Part::Note, 17, "and a second")]);
    assert_eq!(arrival["missingEarlier"], 1, "{arrival}");
}

#[test]
fn an_earlier_import_that_lost_notes_is_found_out() {
    let books = Books::new("");
    let lost = books.stage(|parsed| parsed.transactions[1].postings[0].more_notes.clear());
    books.commit(&lost, json!({}));
    let again = books.stage(|_| {});
    let preview = books.before(&again);
    assert_eq!(preview["idMatches"]["new"], 0, "{preview}");
    let arrival = &preview["arrival"];
    assert_eq!(arrival["missingTotal"], 4, "{arrival}");
    assert_eq!(arrival["missingEarlier"], 4, "{arrival}");
    // Importing again says so too, and leaves the entry as it is.
    let before = books.text();
    let done = books.commit(&again, json!({}));
    assert_eq!(done["arrival"]["missingEarlier"], 4, "{done}");
    assert_eq!(books.text(), before);
}

#[test]
fn each_account_says_what_it_comes_to() {
    let books = Books::new(
        "account assets:bank:savings  ; type: C, original: Savings\n\
         2025-12-01 opening\n    assets:bank:savings  $5.00\n    equity:opening\n",
    );
    let stage = books.stage(|_| {});
    let balances = &books.commit(&stage, json!({}))["balances"];
    let read: Vec<(&Value, &str)> = balances
        .as_array()
        .expect("balances")
        .iter()
        .map(|b| (&b["names"], b["balance"].as_str().expect("text")))
        .collect();
    assert_eq!(
        read,
        [
            (&json!(["Checking"]), "$-120.00"),
            (&json!(["Savings"]), "$25.00")
        ],
        "{balances}"
    );
}
