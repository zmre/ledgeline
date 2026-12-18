//! The writer's round trip, over every corpus fixture.
//!
//! Each transaction of each `fixtures/corpus/**/*.journal` is re-rendered with
//! [`JournalEditor::render_transaction`] — [`format_transaction`] for its place
//! in the file, its blank legs left blank as an editor sends them — and spliced
//! back where it was. The result must read back as the same model.
//!
//! Opt-in (`LEDGELINE_HLEDGER_WRITER_CHECK=1`, run by `just hledger-checks`):
//! real hledger must agree too. Every fixture it accepts must still pass
//! `hledger check` after the re-render, and `print -O json` must be unchanged
//! apart from source positions. Under hledger 2 that covers every lot form;
//! under hledger 1 (`just hledger-checks hledger1`) the books 1.x reads at all
//! — the plain ones — so a plain book keeps passing `hledger1 check`.
//!
//! The re-render is deliberately the bare formatter, not the editor's
//! verbatim-keeping replace: that would keep every unchanged line and prove
//! nothing about the renderer.

use ledgeline_core::edit::JournalEditor;
#[allow(unused_imports)] // the docs link it
use ledgeline_core::edit::format_transaction;
use ledgeline_core::model::{Amount, Posting, Transaction};
use std::path::{Path, PathBuf};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/corpus")
}

/// A scratch copy of the corpus — the 1.52 set and the hledger 2 one, each
/// directory's files side by side so `include`s still resolve — and every
/// journal in it. The error sets (`errors/`) are not journals anything should
/// write into. Nothing is ever written under `fixtures/`.
fn scratch_corpus() -> (tempfile::TempDir, Vec<PathBuf>) {
    let scratch = tempfile::tempdir().expect("scratch dir");
    let mut journals = Vec::new();
    for (from, to) in [
        (corpus_dir(), scratch.path().join("corpus")),
        (
            corpus_dir().join("hledger2"),
            scratch.path().join("hledger2"),
        ),
    ] {
        std::fs::create_dir_all(&to).expect("create scratch corpus");
        for entry in std::fs::read_dir(&from).expect("read corpus dir") {
            let path = entry.expect("dir entry").path();
            if !path.is_file() {
                continue;
            }
            let copy = to.join(path.file_name().expect("a file name"));
            std::fs::copy(&path, &copy).expect("copy fixture");
            if copy.extension().is_some_and(|ext| ext == "journal") {
                journals.push(copy);
            }
        }
    }
    journals.sort();
    assert!(journals.len() > 50, "the corpus is where it should be");
    (scratch, journals)
}

/// `path` with `.rerendered` before its extension, beside it.
fn beside(path: &Path) -> PathBuf {
    path.with_extension("rerendered.journal")
}

/// `path`'s text with every transaction it holds itself re-rendered in place,
/// or `None` when it holds none (or does not parse: the corpus pins some
/// parse divergences on purpose).
fn rerendered(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).expect("read fixture");
    let editor = JournalEditor::open(path).ok()?;
    let main = std::fs::canonicalize(path).expect("canonical path");
    let mut txns: Vec<&Transaction> = editor
        .journal()
        .transactions
        .iter()
        .filter(|txn| txn.source_file == main)
        .collect();
    if txns.is_empty() {
        return None;
    }
    txns.sort_by_key(|txn| txn.source_span.0.line);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    for txn in txns {
        let start = txn.source_span.0.line as usize - 1;
        let end = (txn.source_span.1.line as usize - 1).min(lines.len());
        out.extend(lines[at..start].iter().copied());
        let rendered = editor
            .render_transaction(txn.index)
            .expect("renders")
            .expect("exists");
        out.push_str(&rendered);
        at = end;
    }
    out.extend(lines[at..].iter().copied());
    Some((text, out))
}

/// The model fields a writer must keep: everything but where it came from.
/// The spellings too — an alias the file wrote stays that alias, and a line
/// inside `apply account` stays short — so a re-render keeps how the entry
/// was written, not just what it means.
fn comparable(txn: &Transaction) -> String {
    let amount = |a: &Amount| {
        format!(
            "{:?} {:?} {:?} {:?} as={:?}",
            a.commodity,
            a.quantity,
            a.cost,
            a.lot,
            a.commodity_as_written.as_ref().map(|w| &w.symbol)
        )
    };
    let posting = |p: &Posting| {
        format!(
            "{:?} {:?} {} as={:?} [{}] {:?} {:?} {:?} {:?} {:?} elided={} generated={}",
            p.status,
            p.ptype,
            p.account.0,
            p.account_as_written,
            p.amounts.iter().map(amount).collect::<Vec<_>>().join(" + "),
            p.balance_assertion
                .as_ref()
                .map(|b| (amount(&b.amount), b.inclusive, b.total)),
            p.date,
            p.date2,
            p.comment,
            p.tags,
            p.elided,
            p.generated.is_some(),
        )
    };
    format!(
        "{} {:?} {:?} {:?} {:?} {:?} {:?} {:?} prefix={:?}\n{}",
        txn.date,
        txn.date2,
        txn.status,
        txn.code,
        txn.description,
        txn.comment,
        txn.preceding_comment,
        txn.tags,
        txn.account_prefix,
        txn.postings
            .iter()
            .map(posting)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[test]
fn every_corpus_transaction_reads_back_as_written() {
    let (_scratch, journals) = scratch_corpus();
    let mut checked = 0;
    for path in journals {
        let Some((original, out)) = rerendered(&path) else {
            continue;
        };
        std::fs::write(beside(&path), &out).expect("write the re-render");
        let reread = JournalEditor::open(beside(&path)).unwrap_or_else(|e| {
            panic!("{} re-rendered does not parse: {e}\n{out}", path.display())
        });
        let before = JournalEditor::open(&path).expect("parses");
        let all = |editor: &JournalEditor| -> Vec<String> {
            editor
                .journal()
                .transactions
                .iter()
                .map(comparable)
                .collect()
        };
        let (was, now) = (all(&before), all(&reread));
        assert_eq!(
            was.len(),
            now.len(),
            "{}: transaction count\n{out}",
            path.display()
        );
        for (a, b) in was.iter().zip(&now) {
            assert_eq!(
                a,
                b,
                "{} re-rendered:\n{out}\n(was:\n{original})",
                path.display()
            );
        }
        checked += 1;
    }
    assert!(
        checked > 50,
        "only {checked} fixtures had transactions to check"
    );
}

// ---------------------------------------------------------------------------
// Opt-in: does hledger agree?
// ---------------------------------------------------------------------------

const OPT_IN: &str = "LEDGELINE_HLEDGER_WRITER_CHECK";

fn hledger() -> String {
    std::env::var("LEDGELINE_HLEDGER").unwrap_or_else(|_| "hledger".to_string())
}

fn run(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(hledger())
        .args(args)
        .env_remove("LEDGER_FILE")
        .output()
        .expect("hledger runs")
}

/// `print -O json` with every source position removed, and the display
/// style of each posting's (and asserted) amount.
///
/// Why the style goes: the renderer writes a plain number — no digit groups,
/// the value's own places (`1000 EUR` for `1_000.00 EUR`, `$40` for
/// `$800.00 * 0.05`) — and hledger infers a commodity's display style from how
/// its amounts are spelled, so a pure re-render can change `asdigitgroups`,
/// `asprecision` or `asdecimalmark` while every value stays exact. The editor's
/// replace keeps every unchanged posting's line, so in practice only a posting
/// the user changed is respelled. The styles of a cost (`acost`) and of a lot
/// basis (`acostbasis`, which hledger reports as the literal was written) are
/// still compared.
fn printed(path: &Path) -> serde_json::Value {
    let output = run(&[
        "-f".as_ref(),
        path.as_os_str(),
        "print".as_ref(),
        "-O".as_ref(),
        "json".as_ref(),
    ]);
    assert!(
        output.status.success(),
        "print {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    strip_positions(&mut json);
    json
}

fn strip_positions(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for key in ["tsourcepos", "baposition"] {
                map.remove(key);
            }
            for key in ["pamount", "baamount"] {
                strip_amount_styles(map.get_mut(key));
            }
            map.values_mut().for_each(strip_positions);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_positions),
        _ => {}
    }
}

/// Drop `astyle` from an amount (or each of a list of amounts), leaving its
/// `acost` and `acostbasis` as they are.
fn strip_amount_styles(amounts: Option<&mut serde_json::Value>) {
    match amounts {
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                strip_amount_styles(Some(item));
            }
        }
        Some(serde_json::Value::Object(amount)) => {
            amount.remove("astyle");
        }
        _ => {}
    }
}

/// Whether the hledger under test is 1.x, which reads the hledger 2 corpus
/// differently by design: only the 1.52 corpus is compared then.
fn is_hledger1() -> bool {
    let output = run(&["--version".as_ref()]);
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .nth(1)
        .is_some_and(|version| version.starts_with("1."))
}

/// The first place two JSON values differ, as `path: left != right`.
fn first_difference(a: &serde_json::Value, b: &serde_json::Value, at: &str) -> Option<String> {
    use serde_json::Value;
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            x.keys()
                .chain(y.keys())
                .find_map(|key| match (x.get(key), y.get(key)) {
                    (Some(p), Some(q)) => first_difference(p, q, &format!("{at}/{key}")),
                    (p, q) => Some(format!("{at}/{key}: {p:?} != {q:?}")),
                })
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .find_map(|(i, (p, q))| first_difference(p, q, &format!("{at}/{i}"))),
        _ if a == b => None,
        _ => Some(format!("{at}: {a} != {b}")),
    }
}

fn checks(path: &Path) -> Result<(), String> {
    let output = run(&["-f".as_ref(), path.as_os_str(), "check".as_ref()]);
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

#[test]
fn hledger_reads_every_rerendered_fixture_as_it_read_the_original() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped; set {OPT_IN}=1 to run it");
        return;
    }
    let (_scratch, journals) = scratch_corpus();
    let mut compared = Vec::new();
    let mut differences = Vec::new();
    let hledger1 = is_hledger1();
    for path in journals {
        if hledger1 && path.parent().is_some_and(|dir| dir.ends_with("hledger2")) {
            continue;
        }
        // A fixture this hledger refuses (a pinned error) says nothing about
        // the writer.
        if checks(&path).is_err() {
            continue;
        }
        let Some((_, out)) = rerendered(&path) else {
            continue;
        };
        std::fs::write(beside(&path), &out).expect("write the re-render");
        if let Err(error) = checks(&beside(&path)) {
            panic!(
                "{} re-rendered fails `{} check`:\n{error}\n{out}",
                path.display(),
                hledger()
            );
        }
        if let Some(difference) = first_difference(&printed(&path), &printed(&beside(&path)), "") {
            differences.push(format!(
                "{}: {difference}",
                path.file_name().unwrap().to_string_lossy()
            ));
        }
        compared.push(path.file_name().unwrap().to_string_lossy().into_owned());
    }
    eprintln!(
        "{} fixtures compared under {}: {compared:?}",
        compared.len(),
        hledger()
    );
    assert!(
        differences.is_empty(),
        "`{} print -O json` changed after the re-render:\n{}",
        hledger(),
        differences.join("\n")
    );
    assert!(
        compared.len() > 20,
        "only {} fixtures compared",
        compared.len()
    );
}

// ---------------------------------------------------------------------------
// Lots the writer creates: what they look like, and that hledger 2
// accepts them
// ---------------------------------------------------------------------------

mod created {
    use ledgeline_core::Dec;
    use ledgeline_core::edit::{InsertPosition, JournalEditor};
    use ledgeline_core::lot_writer::{LotSpec, LotTracking, lot_amount};
    use ledgeline_core::model::{
        AccountName, Amount, AmountStyle, Commodity, CommoditySide, Posting, PostingType,
        SourcePos, Status, Tindex, Transaction,
    };
    use std::path::PathBuf;

    fn amount(symbol: &str, mantissa: i128, places: u32) -> Amount {
        let side = if symbol == "$" {
            CommoditySide::Left
        } else {
            CommoditySide::Right
        };
        Amount {
            commodity_as_written: None,
            commodity: Commodity(symbol.into()),
            quantity: Dec::new(mantissa, places),
            style: AmountStyle {
                side,
                spaced: side == CommoditySide::Right,
                decimal_mark: Some('.'),
                digit_groups: None,
                precision: places,
            },
            cost: None,
            lot: None,
        }
    }

    fn posting(account: &str, amounts: Vec<Amount>) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName(account.into()),
            amounts,
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: vec![],
            generated: None,
            elided: false,
            lot: None,
            lot_marks: ledgeline_core::model::LotMarks::default(),
        }
    }

    /// A two-leg entry on `date`: the lot leg and an amountless balancing leg
    /// the editor writes out.
    fn entry(date: &str, description: &str, lot: Amount, other: &str) -> Transaction {
        Transaction {
            account_prefix: None,
            index: Tindex(0),
            date: date.into(),
            date2: None,
            status: Status::Unmarked,
            code: String::new(),
            description: description.into(),
            comment: String::new(),
            preceding_comment: String::new(),
            tags: vec![],
            postings: vec![posting("assets:broker", vec![lot]), posting(other, vec![])],
            source_span: (
                SourcePos { line: 1, column: 1 },
                SourcePos { line: 1, column: 1 },
            ),
            source_file: PathBuf::new(),
        }
    }

    const BOOK: &str = "\
account equity:opening  ; type: E
account revenues:gain  ; type: G
commodity TAG  ; lots: FIFO
";

    /// One row: an entry on `date` whose lot leg is `units` of a
    /// commodity, written with `spec` and `price` under `tracking`, balanced
    /// by an amountless `other` leg.
    struct Row {
        date: &'static str,
        what: &'static str,
        units: (&'static str, i128),
        spec: Option<LotSpec>,
        price: Option<Amount>,
        tracking: LotTracking,
        other: &'static str,
    }

    impl Row {
        #[allow(clippy::too_many_arguments)] // a table row, read across
        fn new(
            date: &'static str,
            what: &'static str,
            units: (&'static str, i128),
            spec: Option<LotSpec>,
            price: Option<Amount>,
            tracking: LotTracking,
            other: &'static str,
        ) -> Self {
            Self {
                date,
                what,
                units,
                spec,
                price,
                tracking,
                other,
            }
        }
    }

    /// The invented book every row writes into, and its text.
    fn written_book() -> (tempfile::TempDir, PathBuf, String) {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("lots.journal");
        std::fs::write(&path, BOOK).expect("write book");
        let mut editor = JournalEditor::open(&path).expect("opens");
        let spec = |date: &str| LotSpec::new().dated(date).costing(amount("$", 4000, 2));
        let add = |editor: &mut JournalEditor, date: &str, what: &str, lot: Amount, other: &str| {
            editor
                .add_transaction(&entry(date, what, lot, other), InsertPosition::Append)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
        };
        let usd = || Some(amount("$", 7000, 2));
        let (off, tagged, annotated) = (
            LotTracking::Off,
            LotTracking::Tagged,
            LotTracking::Annotated,
        );
        let labelled = || Some(spec("2025-06-01").labelled("L1"));
        let rows = [
            Row::new(
                "2026-01-02",
                "plain buy",
                ("OFF", 10),
                None,
                Some(amount("$", 5000, 2)),
                off,
                "assets:cash",
            ),
            Row::new(
                "2026-01-03",
                "plain sale",
                ("OFF", -4),
                None,
                usd(),
                off,
                "assets:cash",
            ),
            Row::new(
                "2026-01-02",
                "opening lots",
                ("TAG", 5),
                labelled(),
                None,
                tagged,
                "equity:opening",
            ),
            Row::new(
                "2026-01-02",
                "tagged buy",
                ("TAG", 10),
                Some(spec("2026-01-02")),
                None,
                tagged,
                "assets:cash",
            ),
            Row::new(
                "2026-01-05",
                "tagged sale",
                ("TAG", -4),
                None,
                usd(),
                tagged,
                "assets:cash",
            ),
            Row::new(
                "2026-01-06",
                "picked lot",
                ("TAG", -1),
                labelled(),
                usd(),
                tagged,
                "assets:cash",
            ),
            Row::new(
                "2026-01-02",
                "annotated buy",
                ("ANN", 10),
                Some(spec("2026-01-02")),
                None,
                annotated,
                "assets:cash",
            ),
            Row::new(
                "2026-01-03",
                "annotated dated buy",
                ("ANN", 2),
                Some(spec("2025-12-01")),
                None,
                annotated,
                "assets:cash",
            ),
            Row::new(
                "2026-01-05",
                "annotated sale",
                ("ANN", -4),
                None,
                usd(),
                annotated,
                "assets:cash",
            ),
        ];
        for row in rows {
            let lot = lot_amount(
                &amount(row.units.0, row.units.1, 0),
                row.spec.as_ref(),
                row.price.as_ref(),
                row.date,
                row.tracking,
            )
            .unwrap_or_else(|e| panic!("{}: {e}", row.what));
            add(&mut editor, row.date, row.what, lot, row.other);
        }
        editor.save().expect("saves");
        let text = std::fs::read_to_string(&path).expect("read back");
        (dir, path, text)
    }

    #[test]
    fn every_row_is_written_in_its_least_syntax() {
        let (_dir, _path, text) = written_book();
        // An entry without a lot annotation keeps its blank leg, exactly as
        // today's writers leave it: hledger gives it the cost.
        for line in [
            "    assets:broker  10 OFF @ $50.00\n    assets:cash\n",
            "    assets:broker  -4 OFF @ $70.00\n    assets:cash\n",
            "    assets:broker   5 TAG {2025-06-01, \"L1\", $40.00}\n    equity:opening  $-200.00\n",
            "    assets:broker  10 TAG @ $40.00\n    assets:cash\n",
            "    assets:broker  -4 TAG @ $70.00\n    assets:cash\n",
            "    assets:broker  -1 TAG {2025-06-01, \"L1\", $40.00} @ $70.00\n    assets:cash    $70.00\n",
            "    assets:broker  10 ANN {$40.00}\n    assets:cash    $-400.00\n",
            "    assets:broker  2 ANN {2025-12-01, $40.00}\n    assets:cash    $-80.00\n",
            "    assets:broker  -4 ANN {} @ $70.00\n    assets:cash    $280.00\n",
        ] {
            assert!(text.contains(line), "missing\n{line}in\n{text}");
        }
    }

    #[test]
    fn hledger_2_accepts_every_row() {
        if std::env::var_os(super::OPT_IN).is_none() || super::is_hledger1() {
            eprintln!("skipped; set {}=1 with hledger 2 to run it", super::OPT_IN);
            return;
        }
        let (_dir, path, text) = written_book();
        if let Err(error) = super::checks(&path) {
            panic!("`hledger check` refuses the written book:\n{error}\n{text}");
        }
    }
}
