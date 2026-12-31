//! Names Excel has rules about: sheets, files, and text inside a chart.

use std::collections::HashSet;

/// The longest sheet name Excel takes, in UTF-16 units.
const MAX_SHEET_NAME: usize = 31;

/// Each title as a sheet name Excel takes, none the same as another or as
/// `first` in any case: a repeat gets " (2)", " (3)"….
pub(super) fn sheet_names<'a>(
    first: &str,
    titles: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    // Excel keeps "History" for itself.
    let mut taken = HashSet::from([first.to_lowercase(), "history".to_string()]);
    titles
        .into_iter()
        .map(|title| {
            let base = sheet_name(title);
            let mut name = base.clone();
            let mut n = 2;
            while !taken.insert(name.to_lowercase()) {
                let suffix = format!(" ({n})");
                let room = MAX_SHEET_NAME - suffix.len();
                name = format!("{}{suffix}", clip(&base, room).trim_end());
                n += 1;
            }
            name
        })
        .collect()
}

/// `title` without the characters Excel refuses, at most 31 long, with no
/// apostrophe at either end; "Table" when nothing is left.
fn sheet_name(title: &str) -> String {
    let allowed: String = title
        .chars()
        .map(|c| match c {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let spaced = allowed.split_whitespace().collect::<Vec<_>>().join(" ");
    let edge = |c: char| c == '\'' || c == ' ';
    let name = clip(spaced.trim_matches(edge), MAX_SHEET_NAME).trim_matches(edge);
    if name.is_empty() {
        "Table".to_string()
    } else {
        name.to_string()
    }
}

/// The start of `text`, at most `units` UTF-16 units of it.
pub(super) fn clip(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..at];
        }
    }
    text
}

/// `text` with its control characters as spaces.
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `text` as a chart's title or a series' name. The chart writer reads
/// `=Sheet1!$A$1`, and `Food!A1` without the `=`, as a reference to a cell; an
/// invisible joiner keeps a name that looks like one a name.
pub(super) fn literal(text: &str) -> String {
    const JOINER: char = '\u{2060}';
    let text = clip(text, 255);
    let mut out = String::with_capacity(text.len() + 6);
    if text.starts_with('=') {
        out.push(JOINER);
    }
    for c in plain(text).chars() {
        out.push(c);
        if c == '!' {
            out.push(JOINER);
        }
    }
    out
}

/// The workbook's file name for a report at `path`: `reports/health.md` →
/// `health.xlsx`.
#[must_use]
pub fn file_name(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = base
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        .map_or(base, |(stem, _)| stem);
    let stem = plain(stem);
    match stem.trim() {
        "" => "report.xlsx".to_string(),
        stem => format!("{stem}.xlsx"),
    }
}

/// The workbook's file name for one block, by its title: `Top payees` →
/// `top-payees.xlsx`.
#[must_use]
pub fn slug(title: &str) -> String {
    let words = title
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let short: String = words.chars().take(60).collect();
    match short.trim_end_matches('-') {
        "" => "report.xlsx".to_string(),
        name => format!("{name}.xlsx"),
    }
}

/// The `Content-Disposition` of a download saved as `name`.
#[must_use]
pub fn attachment(name: &str) -> String {
    let encoded: String = name
        .bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._".contains(&b) => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    format!("attachment; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_follow_excels_rules() {
        let names = sheet_names(
            "Cover",
            [
                "Spending: food/rent [2026]?",
                "'Quoted'",
                "cover",
                "HISTORY",
                "",
                "::",
                "tab\there",
            ],
        );
        assert_eq!(
            names,
            [
                "Spending food rent 2026",
                "Quoted",
                "cover (2)",
                "HISTORY (2)",
                "Table",
                "Table (2)",
                "tab here",
            ]
        );
    }

    #[test]
    fn long_and_repeated_names_stay_apart_within_the_limit() {
        let long = "A very long title that goes on and on for ever";
        // An emoji is two units to Excel.
        let emoji = "🏦".repeat(20);
        let names = sheet_names("Cover", [long, long, &long.to_uppercase(), &emoji]);
        assert_eq!(names[0], "A very long title that goes on");
        assert_eq!(names[1], "A very long title that goes (2)");
        assert_eq!(names[2], "A VERY LONG TITLE THAT GOES (3)");
        assert_eq!(names[3].chars().count(), 15);
        for name in &names {
            assert!(name.encode_utf16().count() <= 31, "{name}");
            rust_xlsxwriter::utility::check_sheet_name(name).expect("Excel takes it");
        }
    }

    #[test]
    fn a_name_that_looks_like_a_reference_stays_a_name() {
        assert_eq!(literal("Spending"), "Spending");
        assert_eq!(literal("Food!A1"), "Food!\u{2060}A1");
        assert_eq!(literal("=1+1"), "\u{2060}=1+1");
        assert_eq!(literal("a\nb"), "a b");
    }

    #[test]
    fn files_are_named_after_the_report_or_the_block() {
        assert_eq!(file_name("reports/health.md"), "health.xlsx");
        assert_eq!(file_name("Q1.2026.markdown"), "Q1.2026.xlsx");
        assert_eq!(file_name(""), "report.xlsx");
        assert_eq!(slug("Top payees"), "top-payees.xlsx");
        assert_eq!(slug("Été 2026"), "été-2026.xlsx");
        assert_eq!(slug("—"), "report.xlsx");
        assert_eq!(
            attachment("été \"1\".xlsx"),
            "attachment; filename*=UTF-8''%C3%A9t%C3%A9%20%221%22.xlsx"
        );
    }
}
