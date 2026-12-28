//! hledger's import state files, read and written as `hledger import` does.
//!
//! - **`.latest.NAME`** (the default, `dedup date`): the latest transaction
//!   date in the data, once for each transaction on that date. On the next
//!   import, transactions dated before it are old, and so are the first that
//!   many on that date.
//! - **`.seen.NAME`** (`dedup uid TEMPLATE`): one `DATE KEY` line for each
//!   transaction imported, oldest first. A transaction is old when its key is
//!   in the file. New lines are added at the end; existing ones are kept as
//!   they are.
//!
//! A data file has one of the two. When its rules change from one kind to the
//! other, the first import still goes by the file that is there, then writes
//! the new kind and removes the old one ([`fresh`], [`after`]).
//!
//! hledger refuses the import when the file it goes by has a line it can't
//! read. [`check`] says so; the functions here pass such a line over, so check
//! first.
//!
//! These are plain functions over text and dates; reading and writing the
//! files is the caller's business.

use std::collections::HashSet;

use super::{Conversion, Dedup, Origin};

/// One data file's import state, as text: `.latest.NAME` and `.seen.NAME`,
/// each `None` when there is no such file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub latest: Option<String>,
    pub seen: Option<String>,
}

/// Which of `conversion`'s transactions an import against `before` would
/// add: everything after `.latest` (by date), not in `.seen` (by key), or
/// all of them under `dedup none`.
///
/// When the rules changed from one to the other and only the other's file is
/// there, that file decides: `dedup uid` without a `.seen` goes by `.latest`,
/// and `dedup date` without a `.latest` goes by the dates in `.seen`.
#[must_use]
pub fn fresh(conversion: &Conversion, before: &State) -> Vec<bool> {
    let dates = || -> Vec<&str> { conversion.origins.iter().map(|o| o.date.as_str()).collect() };
    match (conversion.dedup, &before.seen) {
        (Dedup::Date, seen) => {
            let latest = before
                .latest
                .clone()
                .filter(|text| read_latest(text).is_some())
                .or_else(|| seen.as_deref().map(seen_dates));
            new_since_latest(latest.as_deref(), &dates())
        }
        // An empty `.seen` is still a `.seen`: nothing has been imported.
        (Dedup::Uid, Some(seen)) => {
            let keys: Vec<&str> = conversion.origins.iter().map(seen_key).collect();
            new_since_seen(Some(seen), &keys)
        }
        (Dedup::Uid, None) => new_since_latest(before.latest.as_deref(), &dates()),
        (Dedup::None, _) => vec![true; conversion.origins.len()],
    }
}

/// The state after importing, or catching up on, `conversion` against
/// `before`. With nothing new ([`fresh`]) it is `before`, untouched.
/// Otherwise every transaction read is recorded in the file the rules use
/// (`.latest`: the newest date; `.seen`: each key it lacks), and the other
/// file goes, since it would no longer be kept up to date.
#[must_use]
pub fn after(conversion: &Conversion, before: &State) -> State {
    if !fresh(conversion, before).contains(&true) {
        return before.clone();
    }
    match conversion.dedup {
        Dedup::Date => {
            let dates: Vec<&str> = conversion.origins.iter().map(|o| o.date.as_str()).collect();
            State {
                latest: latest_text(before.latest.as_deref(), &dates),
                seen: None,
            }
        }
        Dedup::Uid => {
            let read: Vec<(&str, &str)> = conversion
                .origins
                .iter()
                .map(|o| (o.date.as_str(), seen_key(o)))
                .collect();
            State {
                latest: None,
                seen: seen_text(before.seen.as_deref(), &read),
            }
        }
        Dedup::None => before.clone(),
    }
}

/// Which of the two state files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateFile {
    Latest,
    Seen,
}

/// A line of a state file that says nothing hledger can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadLine {
    pub file: StateFile,
    /// 1-based.
    pub line: usize,
    pub text: String,
}

/// Whether an import by `dedup` can go by `before`. hledger stops at a line
/// it can't read: skipping it would import that line's row again. It reads
/// only the file it goes by (as [`fresh`] does), so a broken line in the
/// other one is no trouble.
///
/// # Errors
/// The first such line.
pub fn check(dedup: Dedup, before: &State) -> Result<(), BadLine> {
    let latest = || {
        before.latest.as_deref().map_or(Ok(()), |text| {
            first_bad(StateFile::Latest, text, latest_lines(text))
        })
    };
    let seen = |text: &str| first_bad(StateFile::Seen, text, seen_lines(text));
    match (dedup, before.seen.as_deref()) {
        (Dedup::None, _) => Ok(()),
        (Dedup::Uid, Some(text)) => seen(text),
        (Dedup::Uid, None) | (Dedup::Date, None) => latest(),
        (Dedup::Date, Some(text)) => {
            latest()?;
            if before.latest.as_deref().and_then(read_latest).is_none() {
                seen(text)?;
            }
            Ok(())
        }
    }
}

fn first_bad<T>(
    file: StateFile,
    text: &str,
    lines: impl Iterator<Item = (usize, Option<T>)>,
) -> Result<(), BadLine> {
    let mut lines = lines;
    match lines.find(|(_, read)| read.is_none()) {
        None => Ok(()),
        Some((line, _)) => Err(BadLine {
            file,
            line,
            text: text
                .lines()
                .nth(line - 1)
                .unwrap_or_default()
                .trim()
                .to_string(),
        }),
    }
}

/// The lines of a state file that aren't blank, trimmed, with their 1-based
/// numbers.
fn entries(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty())
}

/// Each line of a `.latest` file, as its date; `None` when it isn't one.
fn latest_lines(text: &str) -> impl Iterator<Item = (usize, Option<String>)> {
    entries(text).map(|(line, date)| (line, state_date(date)))
}

/// Each line of a `.seen` file, as its date and key; `None` when it isn't one.
fn seen_lines(text: &str) -> impl Iterator<Item = (usize, Option<(String, &str)>)> {
    entries(text).map(|(line, entry)| (line, seen_entry(entry)))
}

/// One line of a `.seen` file: a date (answered as `YYYY-MM-DD`), a space and
/// a key.
#[must_use]
pub fn seen_entry(line: &str) -> Option<(String, &str)> {
    let (date, key) = line.trim().split_once(' ')?;
    Some((state_date(date)?, key.trim()))
}

/// A state file's date as `YYYY-MM-DD`. hledger writes that, and also reads
/// `/`, `.` or nothing between the parts; the month and day are two digits.
fn state_date(text: &str) -> Option<String> {
    let parts: Vec<&str> = match text.find(['-', '/', '.']) {
        Some(at) => text.split(char::from(text.as_bytes()[at])).collect(),
        None => {
            let month = text.len().checked_sub(4)?;
            vec![
                text.get(..month)?,
                text.get(month..month + 2)?,
                text.get(month + 2..)?,
            ]
        }
    };
    let [year, month, day] = parts[..] else {
        return None;
    };
    if !(1..=4).contains(&year.len()) || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let iso = format!("{year:0>4}-{month}-{day}");
    super::dates::parse_default(&iso).map(|_| iso)
}

/// A transaction's `.seen` key.
fn seen_key(origin: &Origin) -> &str {
    origin.key.as_deref().unwrap_or_default()
}

/// A `dedup uid` key as hledger saves it: line breaks become spaces and the
/// outer whitespace goes.
#[must_use]
pub fn uid_key(rendered: &str) -> String {
    rendered
        .replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_string()
}

/// A record's `.seen` key when it has no `dedup uid` value of its own
/// (`dedup record`, or a `dedup uid` template that renders empty), as hledger
/// computes it: `#` and the 64-bit FNV-1a hash of the record's values, in
/// 16 lowercase hex digits. The values are joined by U+001F; the records of
/// a merged group are joined by U+001E.
#[must_use]
pub fn record_key<'a>(rows: impl IntoIterator<Item = &'a [String]>) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut eat = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    for (r, row) in rows.into_iter().enumerate() {
        if r > 0 {
            eat("\u{1e}".as_bytes());
        }
        for (f, field) in row.iter().enumerate() {
            if f > 0 {
                eat("\u{1f}".as_bytes());
            }
            eat(field.as_bytes());
        }
    }
    format!("#{hash:016x}")
}

/// A `.latest` file's date and how many times it is listed.
#[must_use]
pub fn read_latest(text: &str) -> Option<(String, usize)> {
    let dates: Vec<String> = latest_lines(text).filter_map(|(_, date)| date).collect();
    let latest = dates.iter().max()?;
    let count = dates.iter().filter(|d| *d == latest).count();
    Some((latest.clone(), count))
}

/// Which of `dates` (the transactions' dates, in order) are new since the
/// `.latest` file `latest`.
#[must_use]
pub fn new_since_latest(latest: Option<&str>, dates: &[&str]) -> Vec<bool> {
    let Some((latest, mut count)) = latest.and_then(read_latest) else {
        return vec![true; dates.len()];
    };
    dates
        .iter()
        .map(|date| match (*date).cmp(latest.as_str()) {
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Equal if count > 0 => {
                count -= 1;
                false
            }
            std::cmp::Ordering::Equal => true,
        })
        .collect()
}

/// The `.latest` file after reading transactions dated `dates`; `old`'s
/// text, unchanged, when none of them is new. The file never moves back: an
/// older statement, or one with fewer transactions on the last date, would
/// otherwise make the next import add transactions again.
#[must_use]
pub fn latest_text(old: Option<&str>, dates: &[&str]) -> Option<String> {
    let Some(latest) = dates.iter().max() else {
        return old.map(str::to_string);
    };
    let count = dates.iter().filter(|d| *d == latest).count();
    if let Some(old) = old
        && read_latest(old).is_some_and(|kept| kept >= ((*latest).to_string(), count))
    {
        return Some(old.to_string());
    }
    Some(format!("{latest}\n").repeat(count))
}

/// The keys a `.seen` file lists.
#[must_use]
pub fn seen_keys(text: &str) -> HashSet<String> {
    seen_lines(text)
        .filter_map(|(_, entry)| entry)
        .map(|(_, key)| key.to_string())
        .collect()
}

/// The dates a `.seen` file lists, one a line, as a `.latest` file has them.
fn seen_dates(text: &str) -> String {
    seen_lines(text)
        .filter_map(|(_, entry)| entry)
        .map(|(date, _)| format!("{date}\n"))
        .collect()
}

/// Which of `keys` are new since the `.seen` file `seen`.
#[must_use]
pub fn new_since_seen(seen: Option<&str>, keys: &[&str]) -> Vec<bool> {
    let known = seen.map(seen_keys).unwrap_or_default();
    keys.iter().map(|key| !known.contains(*key)).collect()
}

/// The `.seen` file after reading `(date, key)` transactions: `old`'s lines,
/// then a line for each transaction whose key is not among them (two for a
/// key read twice, as hledger writes them).
#[must_use]
pub fn seen_text(old: Option<&str>, read: &[(&str, &str)]) -> Option<String> {
    let known = old.map(seen_keys).unwrap_or_default();
    let mut out = old.unwrap_or_default().to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (date, key) in read {
        if !known.contains(*key) {
            out.push_str(&format!("{date} {key}\n"));
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_skips_the_dates_already_seen() {
        let latest = latest_text(None, &["2026-01-01", "2026-01-02", "2026-01-02"]);
        assert_eq!(latest.as_deref(), Some("2026-01-02\n2026-01-02\n"));
        let fresh = new_since_latest(
            latest.as_deref(),
            &["2026-01-02", "2026-01-02", "2026-01-02", "2026-01-05"],
        );
        assert_eq!(fresh, vec![false, false, true, true]);
        assert_eq!(
            latest_text(Some("2026-01-02\n"), &[]).as_deref(),
            Some("2026-01-02\n")
        );
    }

    #[test]
    fn a_file_with_nothing_new_leaves_latest_where_it_was() {
        let old = "2026-03-01\n2026-03-01\n";
        for dates in [
            &["2026-01-05", "2026-01-09"][..],
            &["2026-02-27", "2026-03-01"][..],
            &["2026-03-01", "2026-03-01"][..],
        ] {
            assert_eq!(latest_text(Some(old), dates).as_deref(), Some(old));
        }
        assert_eq!(
            latest_text(Some(old), &["2026-03-01"; 3]).as_deref(),
            Some("2026-03-01\n2026-03-01\n2026-03-01\n")
        );
        assert_eq!(
            latest_text(Some(old), &["2026-01-05", "2026-03-02"]).as_deref(),
            Some("2026-03-02\n")
        );
    }

    #[test]
    fn seen_keeps_old_lines_and_appends() {
        let seen = seen_text(None, &[("2026-01-01", "a1"), ("2026-01-02", "a2")]).unwrap();
        assert_eq!(
            new_since_seen(Some(&seen), &["a2", "a4"]),
            vec![false, true]
        );
        let seen = seen_text(Some(&seen), &[("2025-12-31", "a4")]).unwrap();
        assert_eq!(seen, "2026-01-01 a1\n2026-01-02 a2\n2025-12-31 a4\n");
        assert_eq!(uid_key("  x\ny  "), "x y");
    }

    /// Five transactions, three of them on 2026-01-02, read by rules that end
    /// in `dedup`.
    fn converted(dedup: &str) -> Conversion {
        let rules = format!(
            "skip 1\nfields id,date,description,amount\naccount1 a:bank\naccount2 e:x\n{dedup}\n"
        );
        let csv = "id,date,desc,amt\na1,2026-01-01,one,1\na2,2026-01-02,two,2\n\
                   a3,2026-01-02,three,3\na4,2026-01-02,four,4\na5,2026-01-03,five,5\n";
        super::super::convert(
            std::path::Path::new("bank.csv"),
            csv.as_bytes(),
            std::path::Path::new("bank.csv.rules"),
            &mut |_| Ok(rules.clone()),
        )
        .expect("converts")
    }

    fn state(latest: Option<&str>, seen: Option<&str>) -> State {
        State {
            latest: latest.map(str::to_string),
            seen: seen.map(str::to_string),
        }
    }

    /// How many of [`converted`]'s five each state lets through, the last
    /// ones, and what is kept after. Each row is what hledger 2.0.99 does.
    #[test]
    fn rules_that_change_kind_go_by_the_file_that_is_there() {
        let all = "2026-01-01 a1\n2026-01-02 a2\n2026-01-02 a3\n2026-01-02 a4\n2026-01-03 a5\n";
        let uid = converted("dedup uid %id");
        let date = converted("dedup date");
        for (conversion, before, new, after_import) in [
            // `.latest` only, with one or two of the day's three read.
            (
                &uid,
                state(Some("2026-01-02\n"), None),
                3,
                state(None, Some(all)),
            ),
            (
                &uid,
                state(Some("2026-01-02\n2026-01-02\n"), None),
                2,
                state(None, Some(all)),
            ),
            // Nothing new: both files stay as they are.
            (
                &uid,
                state(Some("2026-02-02\n"), None),
                0,
                state(Some("2026-02-02\n"), None),
            ),
            (
                &uid,
                state(Some("2026-01-02\n"), Some(all)),
                0,
                state(Some("2026-01-02\n"), Some(all)),
            ),
            // An empty `.seen` counts, and wins over `.latest`.
            (
                &uid,
                state(Some("2026-01-02\n"), Some("")),
                5,
                state(None, Some(all)),
            ),
            // `.seen`'s dates stand in for `.latest`, whatever its keys.
            (
                &date,
                state(None, Some("2026-01-02 y\n2026-01-01 z\n")),
                3,
                state(Some("2026-01-03\n"), None),
            ),
            (
                &date,
                state(Some(""), Some("2026-01-02 y\n")),
                3,
                state(Some("2026-01-03\n"), None),
            ),
            (
                &date,
                state(None, Some("2026-03-01 y\n")),
                0,
                state(None, Some("2026-03-01 y\n")),
            ),
            // Both: `.latest` decides.
            (
                &date,
                state(Some("2026-01-01\n"), Some("2026-01-03 y\n")),
                4,
                state(Some("2026-01-03\n"), None),
            ),
        ] {
            let expected: Vec<bool> = (0..5).map(|n| n >= 5 - new).collect();
            assert_eq!(fresh(conversion, &before), expected, "{before:?}");
            assert_eq!(after(conversion, &before), after_import, "{before:?}");
        }

        // Both files, some keys seen: `.seen` decides, and gains the rest.
        let before = state(Some("2026-01-03\n"), Some("2026-01-01 a1\n2026-01-02 a4\n"));
        assert_eq!(fresh(&uid, &before), [false, true, true, false, true]);
        assert_eq!(
            after(&uid, &before),
            state(
                None,
                Some("2026-01-01 a1\n2026-01-02 a4\n2026-01-02 a2\n2026-01-02 a3\n2026-01-03 a5\n")
            )
        );

        // `dedup record` changes over the same way; `dedup none` touches neither.
        let record = converted("dedup record");
        let before = state(Some("2026-01-02\n"), None);
        assert_eq!(fresh(&record, &before), [false, false, true, true, true]);
        let kept = after(&record, &before);
        assert_eq!(kept.latest, None);
        assert_eq!(kept.seen.map(|seen| seen.lines().count()), Some(5));
        let before = state(Some("2026-01-02\n"), Some("2026-01-01 a1\n"));
        assert_eq!(after(&converted("dedup none"), &before), before);
    }

    /// What hledger 2.0.99 does with each line of a `.seen` file.
    #[test]
    fn a_seen_line_is_a_date_a_space_and_a_key() {
        for (line, read) in [
            ("2026-01-01 a1", Some(("2026-01-01", "a1"))),
            ("  2026-01-01   a 1  ", Some(("2026-01-01", "a 1"))),
            ("2026-01-01 a1\r", Some(("2026-01-01", "a1"))),
            ("2026/01/01 a1", Some(("2026-01-01", "a1"))),
            ("2026.01.01 a1", Some(("2026-01-01", "a1"))),
            ("20260101 a1", Some(("2026-01-01", "a1"))),
            ("26-01-01 a1", Some(("0026-01-01", "a1"))),
            ("2026-01-01", None),
            ("2026-01-01 ", None),
            ("2026-01-01\ta1", None),
            ("2026-02-30 a1", None),
            ("2026-1-1 a1", None),
            ("2026-01/01 a1", None),
            ("2026-01-01T00:00 a1", None),
            ("hello", None),
        ] {
            let text = format!("2026-01-01 a0\n\n   \n{line}\n");
            let before = state(None, Some(&text));
            let refused = check(Dedup::Uid, &before);
            match read {
                Some((date, key)) => {
                    assert_eq!(refused, Ok(()), "{line:?}");
                    let last = seen_lines(&text).last().and_then(|(_, entry)| entry);
                    assert_eq!(last, Some((date.to_string(), key)), "{line:?}");
                }
                None => {
                    let bad = refused.expect_err(line);
                    assert_eq!((bad.file, bad.line), (StateFile::Seen, 4), "{line:?}");
                    assert_eq!(bad.text, line.trim());
                }
            }
        }
        // A byte order mark, as Notepad adds, is no part of the first line.
        assert_eq!(
            check(Dedup::Uid, &state(None, Some("\u{feff}2026-01-01 a1\n"))),
            Ok(())
        );
    }

    /// hledger reads only the file it goes by, so only that one can stop it.
    #[test]
    fn a_broken_line_counts_in_the_file_the_rules_go_by() {
        let good = "2026-01-01 a1\n";
        let latest = "2026-01-01\n";
        let refused = |dedup, latest, seen| {
            check(dedup, &state(latest, seen))
                .err()
                .map(|bad| (bad.file, bad.line))
        };
        assert_eq!(
            refused(Dedup::Uid, Some("x"), Some("x")),
            Some((StateFile::Seen, 1))
        );
        assert_eq!(refused(Dedup::Uid, Some("x"), Some(good)), None);
        assert_eq!(
            refused(Dedup::Uid, Some("2026-01-01\nx\n"), None),
            Some((StateFile::Latest, 2))
        );
        assert_eq!(refused(Dedup::Date, Some(latest), Some("x")), None);
        assert_eq!(
            refused(Dedup::Date, Some("x"), None),
            Some((StateFile::Latest, 1))
        );
        // With nothing in `.latest`, dates come from `.seen`.
        for latest in [None, Some(""), Some("\n \n")] {
            assert_eq!(
                refused(Dedup::Date, latest, Some("2026-01-01 a1\nx\n")),
                Some((StateFile::Seen, 2))
            );
        }
        assert_eq!(refused(Dedup::None, Some("x"), Some("x")), None);
        assert_eq!(refused(Dedup::Uid, None, None), None);
    }

    /// Dates are compared as dates, however the file writes them.
    #[test]
    fn a_state_file_may_write_dates_with_slashes() {
        assert_eq!(
            new_since_latest(Some("2026/01/02\n"), &["2026-01-02", "2026-01-03"]),
            [false, true]
        );
        assert_eq!(new_since_seen(Some("2026/01/02   a1\n"), &["a1"]), [false]);
    }

    #[test]
    fn record_keys_are_fnv_1a_over_the_values() {
        // The published FNV-1a 64 test vectors: "" and "a".
        assert_eq!(record_key(std::iter::empty()), "#cbf29ce484222325");
        let a = vec!["a".to_string()];
        assert_eq!(record_key([a.as_slice()]), "#af63dc4c8601ec8c");
        // Keys hledger wrote to `.seen` for these records.
        let one: Vec<String> = ["2026-01-01", "Alpha", "-1.00"].map(String::from).into();
        assert_eq!(record_key([one.as_slice()]), "#d2e7f7d7458a9fa7");
        let two: Vec<String> = ["2026-01-01", "cont", "x"].map(String::from).into();
        assert_eq!(
            record_key([one.as_slice(), two.as_slice()]),
            "#2e2543ef13014eb5"
        );
    }
}
