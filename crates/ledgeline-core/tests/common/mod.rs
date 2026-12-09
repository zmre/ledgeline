//! Shared test helpers for the parity suites: fixture loading and a recursive,
//! key-ignoring JSON semantic comparator.
//!
//! The comparator mirrors the pattern proven in `transactions_parity.rs`: two
//! JSON trees are equal when every non-ignored key matches, arrays match
//! elementwise, and numbers match by canonical decimal text (so i128/i64/u64
//! representation never causes a false mismatch).

#![allow(dead_code)]

use ledgeline_core::{Journal, parse_journal};
use serde_json::Value;
use std::path::PathBuf;

/// Keys ignored everywhere by default: `floatingPoint` (display-only, brittle
/// under float equality) and `sourceName` (an environment-specific absolute
/// path). The exact decimal lives in `decimalMantissa`/`decimalPlaces`, which we
/// still compare.
///
/// Plus the two hledger 2 readings the wire carries that hledger 1.52's
/// snapshots cannot (plan 55): `preal`, served beside `ptype` (D6), and
/// `tprecedingcomment`, which 1.52 always left empty and hledger 2 fills with
/// the comment lines above a transaction (D7). The 2.0 corpus
/// (`tests/corpus.rs`) compares both.
pub const DEFAULT_IGNORED_KEYS: [&str; 4] =
    ["floatingPoint", "sourceName", "preal", "tprecedingcomment"];

/// The repository `fixtures/` directory.
#[must_use]
pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .canonicalize()
        .expect("fixtures directory should resolve")
}

/// Parse `fixtures/sample.journal`, recording its absolute path as the source
/// name (so `sourceName` fields match the committed snapshots).
#[must_use]
pub fn fixture_journal() -> Journal {
    let journal_path = fixtures_dir().join("sample.journal");
    let text = std::fs::read_to_string(&journal_path).expect("sample.journal readable");
    let source_name = journal_path.to_string_lossy().to_string();
    parse_journal(&text, &source_name).expect("journal parses")
}

/// Read and parse a snapshot under `fixtures/api/v1.52/`.
#[must_use]
pub fn read_snapshot(name: &str) -> Value {
    let path = fixtures_dir().join("api/v1.52").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name} readable: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name} parses: {e}"))
}

/// Compare two JSON values semantically, ignoring [`DEFAULT_IGNORED_KEYS`].
///
/// # Errors
/// Returns the JSON path plus the differing values on the first mismatch.
pub fn compare(path: &str, expected: &Value, actual: &Value) -> Result<(), String> {
    compare_with(path, expected, actual, &DEFAULT_IGNORED_KEYS)
}

/// Compare two JSON values semantically, ignoring the given keys anywhere they
/// occur in the tree.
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

/// A minimal xlsx built in memory: one sheet, `Statement`, whose
/// `<sheetData>` is `sheet_data`, plus `xl/sharedStrings.xml` when given.
///
/// For the allocation-bomb tests, whose whole point is a workbook no exporter
/// would write — a committed fixture holding one would look like a mistake.
/// Cells are written by hand: `<c r="A1" t="inlineStr"><is><t>Date</t></is></c>`
/// or `<c r="B2"><v>-54.2</v></c>`.
pub fn xlsx(sheet_data: &str, shared_strings: Option<&str>) -> Vec<u8> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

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
        Some(("_rels/.rels", package.as_str())),
        Some(("xl/workbook.xml", workbook.as_str())),
        Some(("xl/_rels/workbook.xml.rels", rels.as_str())),
        Some(("xl/worksheets/sheet1.xml", sheet.as_str())),
        shared_strings.map(|strings| ("xl/sharedStrings.xml", strings)),
    ];

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in parts.into_iter().flatten() {
        zip.start_file(name, SimpleFileOptions::default())
            .expect("a zip entry starts");
        zip.write_all(body.as_bytes()).expect("a zip entry writes");
    }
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

// ---------------------------------------------------------------------------
// The one deliberate change from the captured TypeScript goldens
// ---------------------------------------------------------------------------

/// Apply the thousands-grouping rule the TypeScript never had
/// ([`ledgeline_core::journal_meta::digit_grouping`]) to a captured golden:
/// every `{commodity, style}` object of an undeclared commodity takes the
/// commodity's grouping. Everything else in the capture stays as recorded.
pub fn regroup(value: &mut Value, journal: &Journal) {
    let grouping = grouping_json(journal);
    regroup_with(value, &grouping);
}

/// The second deliberate change: bare numbers are a commodity (`""`) like any
/// other in [`ledgeline_core::journal_meta::dominant_commodity`]. The captured
/// TypeScript skipped them and answered `$` for a journal that posts nothing
/// else, which labelled such books in dollars (GitHub #161). So where the
/// journal's amounts are ALL bare numbers, the captured `$` becomes `""`. A
/// journal that also posts a symbol keeps its recorded answer.
pub fn recount_bare(dominant: &Value, journal: &Journal) -> Value {
    let mut amounts = journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .flat_map(|posting| &posting.amounts)
        .peekable();
    let only_bare = amounts.peek().is_some() && amounts.all(|amount| amount.commodity.0.is_empty());
    if only_bare && dominant == "$" {
        Value::String(String::new())
    } else {
        dominant.clone()
    }
}

/// Each undeclared commodity's grouping as the goldens write it:
/// `[mark, [sizes]]`, or `null` for none.
pub fn grouping_json(journal: &Journal) -> std::collections::HashMap<String, Value> {
    ledgeline_core::journal_meta::digit_grouping(journal)
        .into_iter()
        .map(|(commodity, groups)| {
            let json = groups.map_or(Value::Null, |groups| {
                serde_json::json!([groups.mark.to_string(), groups.sizes])
            });
            (commodity.to_string(), json)
        })
        .collect()
}

fn regroup_with(value: &mut Value, grouping: &std::collections::HashMap<String, Value>) {
    match value {
        Value::Object(map) => {
            let commodity = map
                .get("commodity")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let (Some(commodity), Some(Value::Object(style))) = (commodity, map.get_mut("style"))
                && let Some(groups) = grouping.get(&commodity)
            {
                style.insert("digitGroups".to_string(), groups.clone());
            }
            for child in map.values_mut() {
                regroup_with(child, grouping);
            }
        }
        Value::Array(items) => {
            for child in items {
                regroup_with(child, grouping);
            }
        }
        _ => {}
    }
}

/// Formatted text with every `,`, `.`, `'`, `_` and space that sits between two digits
/// removed, so a formatted amount compares equal whether or not it is grouped.
/// Used on both sides of a comparison of formatted strings (search text, chart
/// labels), where the new grouping is the only intended difference.
pub fn ungrouped(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars
        .iter()
        .enumerate()
        .filter(|&(at, c)| {
            let between_digits = at > 0
                && chars.get(at + 1).is_some_and(char::is_ascii_digit)
                && chars[at - 1].is_ascii_digit();
            !(between_digits && (matches!(c, ',' | '.' | '\'' | '_') || c.is_whitespace()))
        })
        .map(|(_, c)| *c)
        .collect()
}
