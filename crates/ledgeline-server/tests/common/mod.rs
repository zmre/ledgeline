//! Test helpers for the server integration suite: fixture loading, snapshot
//! reading, the account contract projection, and the same key-ignoring JSON
//! semantic comparator used by the core parity tests.
//!
//! The comparator is duplicated here (rather than shared from `ledgeline-core`)
//! because a crate's `tests/common` module cannot be imported across crate
//! boundaries, and we deliberately keep this test-only utility out of the
//! library's public API.

#![allow(dead_code)]

use ledgeline_core::{Journal, parse_journal};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

/// As `ledgeline-core`'s: plus `preal` (served beside `ptype`) and
/// `tprecedingcomment` (empty in every hledger 1.52 snapshot; hledger 2 fills
/// it), which a 1.52 snapshot cannot hold.
pub const DEFAULT_IGNORED_KEYS: [&str; 4] =
    ["floatingPoint", "sourceName", "preal", "tprecedingcomment"];

/// `{(aname, aditags-or-null)}`: `None` = undeclared, `Some(tags)` = declared.
pub type AccountContract = BTreeSet<(String, Option<Vec<(String, String)>>)>;

#[must_use]
pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .canonicalize()
        .expect("fixtures directory should resolve")
}

#[must_use]
pub fn fixture_journal_path() -> PathBuf {
    fixtures_dir().join("sample.journal")
}

#[must_use]
pub fn fixture_journal() -> Journal {
    let path = fixture_journal_path();
    let text = std::fs::read_to_string(&path).expect("sample.journal readable");
    let source_name = path.to_string_lossy().to_string();
    parse_journal(&text, &source_name).expect("journal parses")
}

#[must_use]
pub fn read_snapshot(name: &str) -> Value {
    let path = fixtures_dir().join("api/v1.52").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name} readable: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name} parses: {e}"))
}

/// The `/accounts` SPA contract: `{(aname, aditags-or-null)}`. `None` marks an
/// undeclared account; `Some(vec)` a declared one (empty vec = declared, no
/// tags). `adata` is never read here.
#[must_use]
pub fn account_contract(value: &Value) -> AccountContract {
    value
        .as_array()
        .expect("accounts is an array")
        .iter()
        .map(|node| {
            let name = node["aname"].as_str().expect("aname string").to_string();
            let tags = match node.get("adeclarationinfo") {
                Some(Value::Object(info)) => Some(
                    info["aditags"]
                        .as_array()
                        .expect("aditags array")
                        .iter()
                        .map(|pair| {
                            let entries = pair.as_array().expect("tag pair array");
                            (
                                entries[0].as_str().expect("tag key").to_string(),
                                entries[1].as_str().expect("tag value").to_string(),
                            )
                        })
                        .collect(),
                ),
                _ => None,
            };
            (name, tags)
        })
        .collect()
}

/// Compare two JSON values semantically, ignoring [`DEFAULT_IGNORED_KEYS`].
///
/// # Errors
/// Returns the JSON path plus the differing values on the first mismatch.
pub fn compare(path: &str, expected: &Value, actual: &Value) -> Result<(), String> {
    compare_with(path, expected, actual, &DEFAULT_IGNORED_KEYS)
}

/// Compare two JSON values semantically, ignoring the given keys anywhere.
///
/// # Errors
/// Returns the JSON path plus the differing values on the first mismatch.
pub fn compare_with(
    path: &str,
    expected: &Value,
    actual: &Value,
    ignored: &[&str],
) -> Result<(), String> {
    match (expected, actual) {
        (Value::Object(expected_map), Value::Object(actual_map)) => {
            for (key, expected_value) in expected_map {
                if ignored.contains(&key.as_str()) {
                    continue;
                }
                match actual_map.get(key) {
                    Some(actual_value) => {
                        compare_with(
                            &format!("{path}.{key}"),
                            expected_value,
                            actual_value,
                            ignored,
                        )?;
                    }
                    None => return Err(format!("{path}.{key}: missing in actual output")),
                }
            }
            for key in actual_map.keys() {
                if ignored.contains(&key.as_str()) {
                    continue;
                }
                if !expected_map.contains_key(key) {
                    return Err(format!("{path}.{key}: unexpected key in actual output"));
                }
            }
            Ok(())
        }
        (Value::Array(expected_items), Value::Array(actual_items)) => {
            if expected_items.len() != actual_items.len() {
                return Err(format!(
                    "{path}: array length expected {} but was {}",
                    expected_items.len(),
                    actual_items.len()
                ));
            }
            for (index, (expected_value, actual_value)) in
                expected_items.iter().zip(actual_items).enumerate()
            {
                compare_with(
                    &format!("{path}[{index}]"),
                    expected_value,
                    actual_value,
                    ignored,
                )?;
            }
            Ok(())
        }
        (Value::Number(expected_number), Value::Number(actual_number)) => {
            if expected_number.to_string() == actual_number.to_string() {
                Ok(())
            } else {
                Err(format!(
                    "{path}: number expected {expected_number} but was {actual_number}"
                ))
            }
        }
        _ => {
            if expected == actual {
                Ok(())
            } else {
                Err(format!("{path}: expected {expected} but was {actual}"))
            }
        }
    }
}

type XlsxZip = zip::ZipWriter<std::io::Cursor<Vec<u8>>>;

/// A minimal xlsx built in memory: one sheet, `Statement`, whose
/// `<sheetData>` is `sheet_data`, plus `xl/sharedStrings.xml` when given.
///
/// For the allocation-bomb tests, whose whole point is a workbook no exporter
/// would write — a committed fixture holding one would look like a mistake.
/// Cells are written by hand: `<c r="A1" t="inlineStr"><is><t>Date</t></is></c>`
/// or `<c r="B2"><v>-54.2</v></c>`.
pub fn xlsx(sheet_data: &str, shared_strings: Option<&str>) -> Vec<u8> {
    xlsx_with(sheet_data, |zip| {
        if let Some(strings) = shared_strings {
            zip.start_file("xl/sharedStrings.xml", SimpleFileOptions::default())
                .expect("a zip entry starts");
            zip.write_all(strings.as_bytes())
                .expect("a zip entry writes");
        }
    })
}

/// [`xlsx`], with the caller writing any further entries (`sharedStrings.xml`)
/// straight into the zip — so one too big to hold in memory can be streamed.
fn xlsx_with(sheet_data: &str, extra: impl FnOnce(&mut XlsxZip)) -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const RELATIONSHIPS: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{RELATIONSHIPS}"><sheets><sheet name="Statement" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let package = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{RELATIONSHIPS}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{RELATIONSHIPS}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let sheet =
        format!(r#"<worksheet xmlns="{MAIN}"><sheetData>{sheet_data}</sheetData></worksheet>"#);
    let parts = [
        ("_rels/.rels", package.as_str()),
        ("xl/workbook.xml", workbook.as_str()),
        ("xl/_rels/workbook.xml.rels", rels.as_str()),
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
    ];

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in parts {
        zip.start_file(name, SimpleFileOptions::default())
            .expect("a zip entry starts");
        zip.write_all(body.as_bytes()).expect("a zip entry writes");
    }
    extra(&mut zip);
    zip.finish().expect("the zip finishes").into_inner()
}

/// The two-cell workbook from the original report: a real two-row table in
/// `A1:B2`, and one number at `XFD1048576` — the last cell a sheet can have.
/// Made dense, the bounding box is 16,384 columns by 1,048,576 rows: ~17 billion
/// cells, ~550 GB.
pub fn sparse_bomb_xlsx() -> Vec<u8> {
    xlsx(
        concat!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Date</t></is></c>"#,
            r#"<c r="B1" t="inlineStr"><is><t>Amount</t></is></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>2026-01-05</t></is></c>"#,
            r#"<c r="B2"><v>-54.2</v></c></row>"#,
            r#"<row r="1048576"><c r="XFD1048576"><v>1</v></c></row>"#,
        ),
        None,
    )
}

/// How much text the one shared string in [`shared_strings_bomb_xlsx`]
/// inflates to: more than half the worker's 2 GiB budget, so the buffer
/// reading it cannot double again.
const SHARED_STRING_BOMB_BYTES: usize = 1536 * 1024 * 1024;

/// A workbook that asks for gigabytes while merely being *opened*: its
/// shared-string table holds one string of 1.5 GiB of `a`, which deflates to a
/// few MB, and `calamine` reads each shared string whole before the sheet is
/// touched. No size cap in the spreadsheet lane can see this coming (the file
/// is small), so only the sandboxed worker's memory budget stops it — which is
/// what makes it the test of that budget. Never parse it in-process.
///
/// It used to declare `uniqueCount="10000000000"` instead, which calamine
/// reserved for up front; 0.39 caps that reserve, so the bytes are now real.
/// They are streamed into the zip a MiB at a time, never held.
pub fn shared_strings_bomb_xlsx() -> Vec<u8> {
    const CHUNK: usize = 1024 * 1024;
    xlsx_with(r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#, |zip| {
        zip.start_file("xl/sharedStrings.xml", SimpleFileOptions::default())
            .expect("a zip entry starts");
        zip.write_all(
            br#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1"><si><t>"#,
        )
        .expect("a zip entry writes");
        let chunk = vec![b'a'; CHUNK];
        (0..SHARED_STRING_BOMB_BYTES / CHUNK)
            .for_each(|_| zip.write_all(&chunk).expect("a zip entry writes"));
        zip.write_all(b"</t></si></sst>")
            .expect("a zip entry writes");
    })
}

/// Point the import routes' workbook worker at the `ledgeline` binary cargo
/// built for this suite.
///
/// The routes parse spreadsheets by re-executing the current binary, and in an
/// in-process suite that is the test harness, which does not know how to be a
/// worker. Idempotent, so every `Tree` constructor can call it.
pub fn use_built_workbook_worker() {
    ledgeline::set_worker_executable(env!("CARGO_BIN_EXE_ledgeline"));
}

/// What [`stub_path`] appends to a stub's name: `.cmd` on Windows, nothing
/// elsewhere.
///
/// Windows runs no `#!` script, so there the stub is a batch file. Windows
/// picks a program's interpreter by its extension, and `std::process::Command`
/// runs a `.cmd` (through `cmd.exe`) only when it is named in full — which a
/// stub always is, since every candidate `Hledger::resolve` tries before `PATH`
/// is a full path.
const STUB_SUFFIX: &str = if cfg!(windows) { ".cmd" } else { "" };

/// Where [`write_stub`] puts the stub called `name` in `dir`.
#[must_use]
pub fn stub_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{STUB_SUFFIX}"))
}

/// Write an executable fake `hledger` that prints `banner` on stdout whatever
/// it is asked, and return its absolute path ([`stub_path`]).
///
/// A stub rather than the real binary so the suites are hermetic: `cargo test`
/// must pass on a machine with no hledger installed. This one runs on every
/// platform; a test whose stub must do more than print a banner (echo its
/// arguments, read stdin, fail) is a shell script and Unix-only.
///
/// # Panics
/// If `banner` holds a character `cmd.exe` would read as syntax rather than
/// print, or the stub cannot be written.
pub fn write_stub(dir: &Path, name: &str, banner: &str) -> PathBuf {
    assert!(
        !banner.contains(['&', '|', '<', '>', '^', '%', '\'', '"']),
        "{banner:?} must print verbatim from sh and cmd alike"
    );
    let path = stub_path(dir, name);
    // `@` stops cmd echoing the line itself; CRLF is a batch file's native
    // line ending (cmd misreads some LF-only files).
    let script = if cfg!(windows) {
        format!("@echo {banner}\r\n")
    } else {
        format!("#!/bin/sh\nprintf '%s\\n' '{banner}'\n")
    };
    std::fs::write(&path, script).expect("write hledger stub");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod the stub executable");
    }
    path
}

/// `path` relative to `root`, `/`-separated on every platform — the spelling
/// the API and the tests' expectations use for a file in the books.
///
/// # Panics
/// If `path` is not under `root`.
#[must_use]
pub fn relative_slash(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("a path under the root")
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// `uri`, naming the text the entry it changes has now (`?fingerprint=`), as
/// every client does. Any other request is left as it is, and so is a `uri`
/// that already has a query.
pub async fn as_read(state: &ledgeline::AppState, method: &str, uri: &str) -> String {
    let index = uri
        .strip_prefix("/api/transactions/")
        .and_then(|index| index.parse::<u32>().ok())
        .filter(|_| method != "GET");
    let Some(index) = index else {
        return uri.to_string();
    };
    let request = axum::http::Request::builder()
        .uri(format!("/api/review/item/{index}"))
        .body(axum::body::Body::empty())
        .expect("request builds");
    let response = tower::ServiceExt::oneshot(ledgeline::router_with_state(state.clone()), request)
        .await
        .expect("router responds");
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body collects")
        .to_bytes();
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    answer["item"]["fingerprint"].as_str().map_or_else(
        || uri.to_string(),
        |token| format!("{uri}?fingerprint={token}"),
    )
}
