//! `include x.csv`: which files are read, what refuses them, that the entries
//! made from them are read-only, and that a change to any of the files is
//! seen. What the entries are is held to hledger's own answers elsewhere: the
//! `csv-*` cases of `fixtures/oracle/reports/` and the fixtures of
//! `fixtures/native-check/`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use ledgeline_core::edit::{EditError, EditOp, InsertPosition, JournalEditor};
use ledgeline_core::model::{FindingKind, Status, Tindex, Transaction};
use ledgeline_core::parse::{ParsedJournal, parse_journal_in};
use ledgeline_core::vault::{Availability, LocalVault, MemVault, Vault, VaultPath};
use ledgeline_core::{parse_journal, wire};

const RULES: &str = "fields date, description, amount\naccount1 assets:bank\ncurrency $\n";
const CSV: &str = "2026-01-02,bread,-4\n2026-01-09,milk,-2\n";

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("a vault path")
}

fn mem(files: &[(&str, &str)]) -> MemVault {
    files.iter().fold(MemVault::new(), |vault, (path, text)| {
        vault.with_file(path, *text)
    })
}

fn read(vault: &dyn Vault) -> ParsedJournal {
    parse_journal_in(vault, &vp("main.journal"), &HashMap::new()).expect("reads")
}

/// `main.journal` holding `include`, read over `files`.
fn including(include: &str, files: &[(&str, &str)]) -> ParsedJournal {
    let main = format!("include {include}\n");
    read(&mem(files).with_file("main.journal", main))
}

fn descriptions(parsed: &ParsedJournal) -> Vec<&str> {
    parsed
        .journal
        .transactions
        .iter()
        .map(|txn| txn.description.as_str())
        .collect()
}

/// The one finding: its kind, `file:line` and message.
fn finding(parsed: &ParsedJournal) -> (FindingKind, String, &str) {
    let [finding] = parsed.journal.findings.as_slice() else {
        panic!("one finding: {parsed:?}");
    };
    let file = finding.source_file.file_name().expect("a name");
    (
        finding.kind,
        format!("{}:{}", file.to_string_lossy(), finding.line),
        &finding.message,
    )
}

// ---------------------------------------------------------------------------
// Which files
// ---------------------------------------------------------------------------

#[test]
fn the_rules_file_is_the_data_s_name_with_rules_after_it() {
    let parsed = including("x.csv", &[("x.csv", CSV), ("x.csv.rules", RULES)]);
    assert_eq!(descriptions(&parsed), ["bread", "milk"]);
    let journal = &parsed.journal;
    assert!(journal.findings.is_empty(), "{:?}", journal.findings);
    let txn = &journal.transactions[1];
    assert_eq!(txn.source_file, parsed.journal.data_files[0].path);
    assert_eq!((txn.source_span.0.line, txn.source_span.1.line), (2, 3));
    assert!(journal.is_from_csv(txn));
    // Not one of the journals: those are what a writer may write to.
    assert_eq!(journal.source_files.len(), 1);

    // `x.rules` is not tried.
    let parsed = including("x.csv", &[("x.csv", CSV), ("x.rules", RULES)]);
    let (kind, at, message) = finding(&parsed);
    assert_eq!(
        (kind, at.as_str()),
        (FindingKind::CsvInclude, "main.journal:1")
    );
    assert!(message.contains("x.csv.rules"), "{message}");
}

#[test]
fn prefixes_and_extensions_are_read_as_hledger_reads_them() {
    let files = [
        ("x.CSV", CSV),
        ("x.CSV.rules", RULES),
        ("x.txt", CSV),
        ("x.txt.rules", RULES),
        ("s.txt", "2026-01-02;bread;-4\n"),
        ("s.txt.rules", RULES),
        ("j.csv", "2026-01-05 a journal\n    a  $1\n    b\n"),
    ];
    for (include, expected) in [
        ("x.CSV", vec!["bread", "milk"]),
        ("csv:x.txt", vec!["bread", "milk"]),
        ("ssv:s.txt", vec!["bread"]),
        ("journal:j.csv", vec!["a journal"]),
        ("x.CSV  ; the bank's", vec!["bread", "milk"]),
    ] {
        let parsed = including(include, &files);
        assert_eq!(descriptions(&parsed), expected, "{include}");
        assert!(parsed.journal.findings.is_empty(), "{include}");
    }
    // Part of the file's name to hledger.
    for include in ["rules:x.CSV.rules", "CSV:x.CSV", "Tsv:x.txt"] {
        let parsed = including(include, &files);
        assert_eq!(finding(&parsed).0, FindingKind::CsvInclude, "{include}");
        assert!(parsed.journal.transactions.is_empty(), "{include}");
    }
}

#[test]
fn a_rules_file_reads_the_newest_file_its_source_matches() {
    let rules = format!("source ./in/bank*.csv\n{RULES}");
    let vault = mem(&[("main.journal", "include b.rules\n"), ("b.rules", &rules)]);
    // Nothing there yet: hledger reads no transactions, and says nothing.
    let parsed = read(&vault);
    assert!(parsed.journal.transactions.is_empty());
    assert!(parsed.journal.findings.is_empty());

    vault.modify_externally("in/bank2.csv", "2026-01-01,two,1\n");
    vault.modify_externally("in/bank1.csv", "2026-01-01,one,1\n");
    let at = |s| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s);
    vault.set_modified("in/bank2.csv", at(100));
    vault.set_modified("in/bank1.csv", at(200));
    assert_eq!(descriptions(&read(&vault)), ["one"]);
    vault.set_modified("in/bank1.csv", at(100));
    assert_eq!(descriptions(&read(&vault)), ["two"], "a tie: the last name");

    let parsed = including("b.rules", &[("b.rules", RULES)]);
    assert!(finding(&parsed).2.contains("names no data"));
}

#[test]
fn a_wildcard_reads_each_file_it_matches_as_what_it_is() {
    let files = [
        ("d/a.csv", "2026-01-03,a,1\n"),
        ("d/a.csv.rules", RULES),
        ("d/b.journal", "2026-01-02 b\n    a  $1\n    b\n"),
        ("d/.hidden.csv", CSV),
    ];
    let parsed = including("d/*.csv", &files);
    assert_eq!(descriptions(&parsed), ["a"]);
    // The rules file matches too, and names no data of its own.
    let parsed = including("d/*", &files);
    assert_eq!(descriptions(&parsed), ["a", "b"]);
    assert_eq!(finding(&parsed).0, FindingKind::CsvInclude);
    // Nothing to match is hledger's error; here, the rest still reads.
    let parsed = including("d/*.ssv", &files);
    assert!(finding(&parsed).2.contains("No files were matched by"));
}

#[test]
fn only_the_journal_s_aliases_reach_the_entries() {
    let main = "\
commodity $1.000,00
decimal-mark ,
D EUR 1,00
Y 2030
alias assets:bank = assets:giro
apply account home
include x.csv
end apply account
end aliases
include x.csv
";
    let vault = mem(&[
        ("main.journal", main),
        ("x.csv", "2026-01-02,bread,-4.50\n"),
        ("x.csv.rules", RULES),
    ]);
    let parsed = read(&vault);
    let journal = &parsed.journal;
    let first: Vec<&str> = journal
        .transactions
        .iter()
        .map(|t| t.postings[0].account.0.as_str())
        .collect();
    assert_eq!(first, ["assets:giro", "assets:bank"]);
    let amount = &journal.transactions[0].postings[0].amounts[0];
    assert_eq!(
        (amount.quantity.mantissa, amount.quantity.places),
        (-450, 2)
    );
    assert_eq!(
        amount.style.decimal_mark,
        Some(','),
        "shown the journal's way"
    );
    // One file, read and listed once.
    assert_eq!(journal.data_files.len(), 2);
    assert_eq!(parsed.data.len(), 2);
}

#[test]
fn one_read_converts_a_file_once() {
    let vault = mem(&[
        ("main.journal", "include x.csv\ninclude x.csv\n"),
        ("x.csv", CSV),
        ("x.csv.rules", RULES),
    ]);
    let before = vault.read_count();
    assert_eq!(read(&vault).journal.transactions.len(), 4);
    assert_eq!(
        vault.read_count() - before,
        3,
        "each of the three files once"
    );
}

// ---------------------------------------------------------------------------
// What is wrong with it
// ---------------------------------------------------------------------------

#[test]
fn a_problem_is_named_at_its_row_or_rule_and_the_rest_still_reads() {
    let rest = "2026-01-01 kept\n    a  $1\n    b\n";
    let cases = [
        ("2026-01-02,ok,1\nsoon,bad,1\n", RULES, "x.csv:2"),
        ("2026-01-02,ok,1\n2026-01-03,bad,1 x 2\n", RULES, "x.csv:2"),
        ("2026-01-02,ok,1\n2026-01-03,\"open,1\n", RULES, "x.csv:3"),
        ("just one field\n", RULES, "x.csv:1"),
        (
            "2026-01-02,ok,1\n",
            "fields date, amount\nnonsense\n",
            "x.csv.rules:2",
        ),
        ("2026-01-02,ok,1\n", "include gone.rules\n", "x.csv.rules:1"),
        ("2026-01-02,ok,1\n", "account1 a\n", "main.journal:1"),
    ];
    for (csv, rules, expected) in cases {
        let vault = mem(&[
            ("main.journal", &format!("include x.csv\n\n{rest}")),
            ("x.csv", csv),
            ("x.csv.rules", rules),
        ]);
        let parsed = read(&vault);
        let (kind, at, message) = finding(&parsed);
        assert_eq!(
            (kind, at.as_str()),
            (FindingKind::CsvInclude, expected),
            "{message}"
        );
        assert_eq!(descriptions(&parsed), ["kept"], "{message}");
        let diagnostics = wire::journal_to_parse_diagnostics(&parsed.journal);
        let shown = serde_json::to_value(&diagnostics).expect("json");
        assert_eq!(shown[0]["rule"], "csv-include");
        assert_eq!(shown[0]["severity"], "error");
    }
}

#[test]
fn a_rules_file_with_a_command_is_refused_and_never_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let books = dir.path().canonicalize().expect("canonical");
    let canary = books.join("canary");
    let command = format!("source data.csv | touch {}\n{RULES}", canary.display());
    let write = |name: &str, text: &str| std::fs::write(books.join(name), text).expect("write");
    write("evil.rules", &command);
    write("x.csv", CSV);
    write("x.csv.rules", "include evil.rules\n");
    write("ok.journal", "2026-01-01 kept\n    a  $1\n    b\n");
    for include in ["evil.rules", "x.csv", "*.rules", "csv:x.csv"] {
        let text = format!("include {include}\ninclude ok.journal\n");
        write("main.journal", &text);
        let main = books.join("main.journal");
        let journal = parse_journal(&text, &main.to_string_lossy()).expect("reads");
        assert_eq!(journal.transactions.len(), 1, "{include}");
        let refused: Vec<_> = journal
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::CsvUnread)
            .collect();
        assert!(!refused.is_empty(), "{include}: {:?}", journal.findings);
        for finding in refused {
            assert!(finding.source_file.ends_with("evil.rules"), "{finding:?}");
            assert_eq!(finding.line, 1);
            assert!(finding.message.contains("never runs a command"));
        }
    }
    assert!(!canary.exists());

    // Also in rules with another fault, which hledger may not see as one: a
    // caller asks `unread_data` before it hands the books to hledger.
    write(
        "evil.rules",
        &format!("source data.csv | x\nnonsense\n{RULES}"),
    );
    for include in ["evil.rules", "x.csv"] {
        let text = format!("include {include}\n");
        let main = books.join("main.journal");
        let journal = parse_journal(&text, &main.to_string_lossy()).expect("reads");
        let unread = journal.unread_data().expect("refused");
        assert!(
            unread.message.contains("never runs a command"),
            "{unread:?}"
        );
    }
}

// What the parse didn't read, for any reason, is never handed to hledger, which
// may read it differently.
#[test]
fn books_with_an_include_that_was_not_read_are_unsafe_for_hledger() {
    for (include, rules) in [
        // White space hledger may take where this parser expects a space.
        ("evil.rules", "source\u{a0}| touch canary\n"),
        ("evil.rules", "source\u{b}| touch canary\n"),
        ("evil.rules", "source: | touch canary\nseparator ab\n"),
        ("gone.rules", ""),
        ("*.csv", ""),
    ] {
        let parsed = including(include, &[("evil.rules", rules)]);
        assert!(
            parsed.journal.unsafe_for_hledger().is_some(),
            "{include} {rules:?}: {:?}",
            parsed.journal.findings
        );
    }
    let fine = including("x.csv", &[("x.csv", CSV), ("x.csv.rules", RULES)]);
    assert_eq!(fine.journal.unsafe_for_hledger(), None);
}

// hledger picks how to read a file by its extension.
#[test]
fn a_rules_file_or_csv_data_is_never_the_journal_itself() {
    let evil = "comment\nsource | touch canary\n";
    for name in ["evil.rules", "EVIL.RULES", "x.csv", "x.Tsv"] {
        let vault = mem(&[(name, evil)]);
        let error = parse_journal_in(&vault, &vp(name), &HashMap::new())
            .expect_err(name)
            .to_string();
        assert!(error.contains("not a journal"), "{error}");
    }
    // Text already in hand is not a file hledger could be given: an import
    // checks the entries it makes under the data file's name.
    let made = "2026-01-01 x\n    a  $1\n    b\n";
    assert!(parse_journal(made, "bank.csv").is_ok());
}

#[test]
fn hidden_system_and_network_files_are_refused_by_every_route() {
    let files = [
        (".hid/x.csv", CSV),
        (".hid/x.csv.rules", RULES),
        ("x.csv", CSV),
        ("x.csv.rules", "include .hid/x.csv.rules\n"),
        (
            "by-source.rules",
            "source ./.hid/x.csv\nfields date, description, amount\n",
        ),
        (
            "net.rules",
            "source //server/share/x.csv\nfields date, description, amount\n",
        ),
        ("net.csv", CSV),
        ("net.csv.rules", "include //server/share/x.rules\n"),
    ];
    for include in [
        ".hid/x.csv",
        "x.csv",
        "by-source.rules",
        "//server/share/x.csv",
        "net.rules",
        "net.csv",
    ] {
        let parsed = including(include, &files);
        assert_eq!(finding(&parsed).0, FindingKind::CsvUnread, "{include}");
        assert!(parsed.journal.transactions.is_empty(), "{include}");
    }
}

/// Every file below `dir`: its bytes and modification time.
fn listing(dir: &Path) -> BTreeMap<String, (Vec<u8>, std::time::SystemTime)> {
    let mut all = BTreeMap::new();
    for entry in std::fs::read_dir(dir).expect("list").flatten() {
        let path = entry.path();
        if path.is_dir() {
            all.extend(listing(&path));
        } else {
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .expect("modified");
            all.insert(
                path.to_string_lossy().into_owned(),
                (std::fs::read(&path).expect("read"), modified),
            );
        }
    }
    all
}

#[test]
fn reading_writes_nothing_and_ignores_import_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let books = dir.path().canonicalize().expect("canonical");
    let rules = format!("source ./x.csv\narchive\ndedup uid %description\n{RULES}");
    for (name, text) in [
        ("main.journal", "include x.csv\ninclude b.rules\n"),
        ("x.csv", CSV),
        ("x.csv.rules", RULES),
        ("b.rules", &rules),
        // An import has seen all of it already.
        (".latest.x.csv", "2026-01-09\n"),
        (".seen.x.csv", "bread\nmilk\n"),
    ] {
        std::fs::write(books.join(name), text).expect("write");
    }
    let before = listing(&books);
    let editor = JournalEditor::open(books.join("main.journal")).expect("opens");
    assert_eq!(editor.journal().transactions.len(), 4);
    assert!(editor.changed_sources().is_empty());
    assert_eq!(listing(&books), before);
}

#[cfg(unix)]
#[test]
fn a_link_reads_the_rules_beside_the_link_and_keeps_outside_text_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    };
    write("shared/x.csv", CSV);
    write("shared/x.csv.rules", "account1 the-wrong-rules\n");
    write("books/linked.csv.rules", RULES);
    write("books/main.journal", "include linked.csv\n");
    std::os::unix::fs::symlink("../shared/x.csv", root.join("books/linked.csv")).expect("link");
    let main = root.join("books/main.journal");
    let editor = JournalEditor::open(&main).expect("opens");
    assert_eq!(editor.journal().transactions.len(), 2);
    let outside = ledgeline_core::journals::outside_files(&**editor.vault(), editor.journal());
    assert_eq!(outside, ["linked.csv"], "the notice names it");

    // The text of a file outside the folder never reaches a message.
    write("shared/x.csv", "2026-01-02,SECRET,not an amount SECRET\n");
    let editor = JournalEditor::open(&main).expect("opens");
    let findings = &editor.journal().findings;
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].line, 1);
    assert!(!findings[0].message.contains("SECRET"), "{findings:?}");
}

// A phone reads no file outside the folder it was given, and one in the cloud
// must arrive first: either stops the read, as for any include, so the app
// can ask for it and read again.
#[test]
fn a_file_the_host_can_fetch_stops_the_read() {
    let files = [
        ("main.journal", "include x.csv\n"),
        ("x.csv", CSV),
        ("x.csv.rules", "include common.rules\n"),
        ("common.rules", RULES),
    ];
    for away in ["x.csv", "x.csv.rules", "common.rules"] {
        let vault = mem(&files);
        vault.set_availability(away, Availability::NotDownloaded);
        let error = parse_journal_in(&vault, &vp("main.journal"), &HashMap::new())
            .expect_err(away)
            .to_string();
        assert!(
            error.contains("not downloaded") && error.contains(away),
            "{error}"
        );
    }
    // Windows calls nothing absolute without a drive, the default root included.
    let root = if cfg!(windows) {
        r"C:\ledgeline-mem-vault"
    } else {
        MemVault::DEFAULT_ROOT
    };
    for include in ["../x.csv", "~/x.csv"] {
        let vault =
            MemVault::with_root(root).with_file("main.journal", format!("include {include}\n"));
        let error =
            parse_journal_in(&vault, &vp("main.journal"), &HashMap::new()).expect_err("outside");
        assert!(error.include_refusal().is_some(), "{error}");
    }
    // Data only a rules file names is never worth the whole journal.
    let rules = format!("source x.csv\n{RULES}");
    let parsed = including("b.rules", &[("b.rules", &rules)]);
    let (kind, at, _) = finding(&parsed);
    assert_eq!((kind, at.as_str()), (FindingKind::CsvUnread, "b.rules:1"));
}

// ---------------------------------------------------------------------------
// Read-only
// ---------------------------------------------------------------------------

const BOOKS: &str = "\
2026-01-01 opening
    assets:bank      $100
    equity:opening

include x.csv

2026-01-20 rent
    expenses:rent     $50
    assets:bank
";

fn books() -> (Arc<MemVault>, JournalEditor) {
    let vault = Arc::new(mem(&[
        ("main.journal", BOOKS),
        ("x.csv", CSV),
        ("x.csv.rules", RULES),
    ]));
    let editor = JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
        .expect("opens");
    (vault, editor)
}

/// The entry with this description.
fn entry(editor: &JournalEditor, description: &str) -> Transaction {
    editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.description == description)
        .cloned()
        .unwrap_or_else(|| panic!("no {description}"))
}

fn text(vault: &MemVault, path: &str) -> String {
    String::from_utf8(vault.read(&vp(path)).expect("reads")).expect("UTF-8")
}

#[test]
fn no_edit_reaches_an_entry_made_from_csv_data() {
    let (vault, mut editor) = books();
    let milk = entry(&editor, "milk");
    let at = milk.index;
    let file = vp("x.csv");
    let rules = vp("x.csv.rules");
    type Edit<'a> = Box<dyn Fn(&mut JournalEditor) -> Result<(), EditError> + 'a>;
    let edits: Vec<(&str, Edit)> = vec![
        ("delete", Box::new(|e| e.delete_transaction(at))),
        ("replace", Box::new(|e| e.replace_transaction(at, &milk))),
        ("description", Box::new(|e| e.set_description(at, "cream"))),
        ("status", Box::new(|e| e.set_status(at, Status::Cleared))),
        (
            "account",
            Box::new(|e| e.set_posting_account(at, 0, "assets:cash")),
        ),
        ("tag", Box::new(|e| e.set_txn_tag(at, "seen", Some("")))),
        ("comment", Box::new(|e| e.set_txn_comment(at, "hm"))),
        (
            "posting tag",
            Box::new(|e| e.set_posting_tag(at, 0, "t", Some("v"))),
        ),
        (
            "add beside",
            Box::new(|e| e.add_transaction_to(&milk, &file)),
        ),
        (
            "add to rules",
            Box::new(|e| e.add_transaction_to(&milk, &rules)),
        ),
        ("lines", Box::new(|e| e.source_text(&file).map(|_| ()))),
        (
            "batch",
            Box::new(|e| {
                let fingerprint = ledgeline_core::edit::Fingerprint::of_bytes(b"");
                e.apply_batch(&[(at, fingerprint, vec![EditOp::SetStatus(Status::Cleared)])])
            }),
        ),
    ];
    for (what, edit) in edits {
        let error = edit(&mut editor).expect_err(what);
        let error = match error {
            EditError::BulkTransaction { source, .. } => *source,
            error => error,
        };
        assert!(
            matches!(error, EditError::FromCsv { .. }),
            "{what}: {error}"
        );
        assert!(error.to_string().contains("x.csv"), "{what}: {error}");
    }
    assert!(editor.dirty_files().is_empty());
    assert_eq!(editor.transaction_source(at), None);
    // It has a token, so a request about it is told why, not "no such entry".
    let token = editor.transaction_fingerprint(at).expect("one").token();
    let edits = [ledgeline_core::edit_wire::BatchEditIn {
        index: at.0,
        fingerprint: token,
        ops: vec![],
    }];
    let refused = ledgeline_core::edit_wire::apply_edits(&mut editor, &edits).expect_err("refused");
    assert!(refused.to_string().contains("made from x.csv"), "{refused}");
    assert_eq!(vault.write_count(), 0);
}

#[test]
fn entries_from_csv_data_are_never_where_a_new_one_goes() {
    // Its date neighbours are both rows of the CSV.
    let (vault, mut editor) = books();
    let new = |date: &str| Transaction {
        date: date.to_string(),
        description: format!("new {date}"),
        ..entry(&editor, "opening")
    };
    let (one, many) = (new("2026-01-05"), [new("2026-01-06"), new("2026-01-07")]);
    editor
        .add_transaction(&one, InsertPosition::DateOrdered)
        .expect("adds");
    editor
        .add_transactions(&many, InsertPosition::DateOrdered)
        .expect("adds");
    editor
        .delete_transaction(entry(&editor, "rent").index)
        .expect("deletes");
    editor.save().expect("saves");
    let main = text(&vault, "main.journal");
    let order: Vec<&str> = main
        .lines()
        .filter(|line| line.starts_with("2026") || line.starts_with("include"))
        .collect();
    assert_eq!(
        order,
        [
            "2026-01-01 opening",
            "2026-01-05 new 2026-01-05",
            "2026-01-06 new 2026-01-06",
            "2026-01-07 new 2026-01-07",
            "include x.csv",
        ]
    );
    assert_eq!(text(&vault, "x.csv"), CSV);
    assert_eq!(text(&vault, "x.csv.rules"), RULES);

    // A journal of nothing but CSV data still takes one.
    let vault = Arc::new(mem(&[
        ("main.journal", "include x.csv\n"),
        ("x.csv", CSV),
        ("x.csv.rules", RULES),
    ]));
    let mut editor =
        JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
            .expect("opens");
    editor
        .add_transaction(&one, InsertPosition::DateOrdered)
        .expect("adds");
    editor
        .add_transactions(&many, InsertPosition::DateOrdered)
        .expect("adds");
    editor.save().expect("saves");
    assert!(text(&vault, "main.journal").starts_with("include x.csv\n\n2026-01-05"));
}

#[test]
fn sorting_the_journal_leaves_csv_data_alone() {
    let (vault, mut editor) = books();
    let main = vp("main.journal");
    let moved = "2026-02-01 later\n    a  $1\n    b\n\n2026-01-03 earlier\n    a  $1\n    b\n\n";
    vault.modify_externally("main.journal", format!("{moved}include x.csv\n"));
    editor = editor.reopen().expect("reopens");
    let milk = entry(&editor, "milk").index;
    let (count, followed) = editor
        .sort_sources_following(&[main, vp("x.csv")], &[milk])
        .expect("sorts");
    assert!(count > 0);
    assert_eq!(followed, [entry(&editor, "milk").index]);
    editor.save().expect("saves");
    assert_eq!(text(&vault, "x.csv"), CSV);
}

#[test]
fn an_edit_neither_reads_nor_converts_the_data_again() {
    let (vault, mut editor) = books();
    // Rewritten since: the edit is checked against the books the user sees,
    // and the change is found by the next refresh.
    vault.modify_externally("x.csv", "2026-01-02,bread,-4\nno longer CSV that reads\n");
    let rent = entry(&editor, "rent").index;
    editor.set_status(rent, Status::Cleared).expect("edits");
    assert_eq!(editor.journal().transactions.len(), 4);
    assert_eq!(entry(&editor, "milk").index, Tindex(3));
    editor.save().expect("saves");
    assert_eq!(editor.changed_sources(), [vp("x.csv")]);
}

// ---------------------------------------------------------------------------
// Refresh
// ---------------------------------------------------------------------------

#[test]
fn a_change_to_any_of_the_files_is_seen() {
    let files = [
        ("main.journal", "include x.csv\ninclude b.rules\n"),
        ("x.csv", CSV),
        ("x.csv.rules", "include common.rules\n"),
        ("common.rules", RULES),
        ("b.rules", &format!("source ./in/*.csv\n{RULES}")),
        ("in/1.csv", CSV),
    ];
    for changed in [
        "x.csv",
        "x.csv.rules",
        "common.rules",
        "b.rules",
        "in/1.csv",
    ] {
        let vault = Arc::new(mem(&files));
        let editor =
            JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
                .expect("opens");
        assert!(editor.changed_sources().is_empty(), "{changed}");
        assert!(
            editor
                .source_fingerprints()
                .any(|(path, _)| path.as_str() == changed),
            "{changed}"
        );
        let same = text(&vault, changed);
        vault.modify_externally(changed, same.clone());
        assert!(
            editor.changed_sources().is_empty(),
            "{changed}: only touched"
        );
        vault.modify_externally(changed, format!("{same}# more\n"));
        assert_eq!(editor.changed_sources(), [vp(changed)]);
    }

    // A newer file the `source` now names instead.
    let vault = Arc::new(mem(&files));
    let editor = JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
        .expect("opens");
    vault.modify_externally("in/2.csv", CSV);
    vault.set_modified(
        "in/2.csv",
        std::time::SystemTime::now() + std::time::Duration::from_secs(60),
    );
    // Named by the rules file, whose `source` it is.
    assert_eq!(editor.changed_sources(), [vp("b.rules")]);
    let name = |path: &std::path::PathBuf| path.file_name().map(|n| n.to_owned());
    let chosen: Vec<_> = editor.chosen_data().iter().filter_map(name).collect();
    assert_eq!(chosen, ["2.csv"], "what a watcher looks at");
    let editor = editor.reopen().expect("reopens");
    assert!(editor.changed_sources().is_empty());

    // None there when the journal was read.
    let vault = Arc::new(mem(&files[..5]));
    let editor = JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
        .expect("opens");
    assert!(editor.changed_sources().is_empty());
    assert!(editor.chosen_data()[0].ends_with("in/_.csv"));
    vault.insert_file("in/1.csv", CSV);
    assert_eq!(editor.changed_sources(), [vp("b.rules")]);
}

#[test]
fn a_missing_file_is_watched_for() {
    let vault = Arc::new(mem(&[("main.journal", "include x.csv\n"), ("x.csv", CSV)]));
    let editor = JournalEditor::open_in(Arc::clone(&vault) as Arc<dyn Vault>, vp("main.journal"))
        .expect("opens");
    assert!(editor.changed_sources().is_empty());
    let watched: Vec<_> = editor
        .journal()
        .dependencies()
        .filter_map(|path| path.file_name()?.to_str())
        .collect();
    assert_eq!(watched, ["main.journal", "x.csv", "x.csv.rules"]);
    vault.modify_externally("x.csv.rules", RULES);
    assert_eq!(editor.changed_sources(), [vp("x.csv.rules")]);
    let editor = editor.reopen().expect("reopens");
    assert_eq!(editor.journal().transactions.len(), 2);
    assert!(editor.journal().findings.is_empty());
}

#[test]
fn the_desktop_s_vault_reads_them_too() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.journal"), BOOKS).expect("write");
    std::fs::write(dir.path().join("x.csv"), CSV).expect("write");
    std::fs::write(dir.path().join("x.csv.rules"), RULES).expect("write");
    let (vault, main) = LocalVault::for_journal(&dir.path().join("main.journal")).expect("a vault");
    let parsed = parse_journal_in(&vault, &main, &HashMap::new()).expect("reads");
    assert_eq!(parsed.journal.transactions.len(), 4);
}

/// Applying a deposit to an invoice, or linking the two, writes a tag. An
/// entry made from CSV data can't hold one, so it is never offered.
#[test]
fn settlement_never_offers_an_entry_it_could_not_tag() {
    use ledgeline_core::accrual::{AccrualRoles, apply, settle};

    let text = "account assets:bank  ; type: C\n\
                account assets:receivable  ; type: A, kpi: receivable\n\
                account revenue:work  ; type: R\n\n\
                2026-03-05 deposit written here\n    assets:bank   $100.00\n    revenue:work\n\n\
                2026-03-06 payment written here\n    assets:bank   $80.00\n    assets:receivable\n\n\
                include cash.csv\ninclude paid.csv\n";
    let rules = |account2: &str| {
        format!(
            "fields date, description, amount\naccount1 assets:bank\naccount2 {account2}\n\
             currency $\n"
        )
    };
    let parsed = read(&mem(&[
        ("main.journal", text),
        ("cash.csv", "2026-03-05,deposit from the csv,100.00\n"),
        ("cash.csv.rules", &rules("revenue:work")),
        ("paid.csv", "2026-03-06,payment from the csv,80.00\n"),
        ("paid.csv.rules", &rules("assets:receivable")),
    ]));
    let journal = &parsed.journal;
    assert_eq!(journal.transactions.len(), 4, "{:?}", journal.findings);
    let name = |position: usize| journal.transactions[position].description.as_str();
    let settings = settle::SettleSettings::default();

    let mut due = journal.transactions[0].postings[0].amounts[0].clone();
    due.quantity = ledgeline_core::Dec::new(10_000, 2);
    let invoice = apply::CashInvoice {
        number: "7".to_string(),
        party: None,
        date: "2026-03-01".to_string(),
        due,
    };
    let deposits = apply::candidates(journal, &invoice, &settings, "2026-03-31");
    let deposits: Vec<&str> = deposits.iter().map(|c| name(c.position)).collect();
    assert_eq!(deposits, ["deposit written here"]);

    let roles = AccrualRoles::of(journal);
    let payments = settle::candidates(journal, &roles, &settings, "2026-03-31");
    let payments: Vec<&str> = payments.iter().map(|c| name(c.at.position)).collect();
    assert_eq!(payments, ["payment written here"]);
}

// hledger 2 sets a sale's gain aside when it balances the entry, by the
// `type: G` accounts of the journal that includes the data.
#[test]
fn a_lot_sale_in_the_data_balances_by_the_journals_gain_accounts() {
    let rules = "fields date, description\naccount1 assets:shares\namount1 -5 AAPL {$10} @ $15\n\
                 account2 revenue:trading\naccount3 assets:cash\n";
    let books = |declared: &str| {
        let main = format!(
            "{declared}\n2026-01-01 buy\n    assets:shares  5 AAPL {{$10}}\n    assets:cash\n\ninclude sale.csv\n"
        );
        read(
            &mem(&[("sale.csv", "2026-02-01,sell\n"), ("sale.csv.rules", rules)])
                .with_file("main.journal", main),
        )
    };
    let parsed = books("account revenue:trading  ; type: G");
    assert_eq!(
        descriptions(&parsed),
        ["buy", "sell"],
        "{:?}",
        parsed.journal.findings
    );
    // The declaration is what balances it.
    assert_eq!(
        descriptions(&books("account revenue:trading  ; type: R")),
        ["buy"]
    );
}
