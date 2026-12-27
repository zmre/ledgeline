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
//! These are plain functions over text and dates; reading and writing the
//! files is the caller's business.

use std::collections::HashSet;

use super::{Conversion, Dedup};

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
#[must_use]
pub fn fresh(conversion: &Conversion, before: &State) -> Vec<bool> {
    match conversion.dedup {
        Dedup::Date => {
            let dates: Vec<&str> = conversion.origins.iter().map(|o| o.date.as_str()).collect();
            new_since_latest(before.latest.as_deref(), &dates)
        }
        Dedup::Uid => {
            let keys: Vec<&str> = conversion
                .origins
                .iter()
                .map(|o| o.key.as_deref().unwrap_or_default())
                .collect();
            new_since_seen(before.seen.as_deref(), &keys)
        }
        Dedup::None => vec![true; conversion.origins.len()],
    }
}

/// The state after importing the transactions of `conversion` marked in
/// `imported` (what [`fresh`] answered for an import; all of them for a
/// catch-up). `.latest` records the newest date of every transaction read,
/// unless it already holds a later one; `.seen` gains the keys imported. The file the rules don't use is left as
/// it was.
#[must_use]
pub fn after(conversion: &Conversion, before: &State, imported: &[bool]) -> State {
    match conversion.dedup {
        Dedup::Date => {
            let dates: Vec<&str> = conversion.origins.iter().map(|o| o.date.as_str()).collect();
            State {
                latest: latest_text(before.latest.as_deref(), &dates),
                seen: before.seen.clone(),
            }
        }
        Dedup::Uid => {
            let added: Vec<(&str, &str)> = conversion
                .origins
                .iter()
                .zip(imported)
                .filter(|(_, imported)| **imported)
                .map(|(o, _)| (o.date.as_str(), o.key.as_deref().unwrap_or_default()))
                .collect();
            State {
                latest: before.latest.clone(),
                seen: seen_text(before.seen.as_deref(), &added),
            }
        }
        Dedup::None => before.clone(),
    }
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
    let dates: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let latest = dates.iter().max()?;
    let count = dates.iter().filter(|d| *d == latest).count();
    Some(((*latest).to_string(), count))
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
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.split_once(' ')
                .map_or(line, |(_, key)| key)
                .to_string()
        })
        .collect()
}

/// Which of `keys` are new since the `.seen` file `seen`.
#[must_use]
pub fn new_since_seen(seen: Option<&str>, keys: &[&str]) -> Vec<bool> {
    let known = seen.map(seen_keys).unwrap_or_default();
    keys.iter().map(|key| !known.contains(*key)).collect()
}

/// The `.seen` file after importing `(date, key)` transactions: `old`'s lines,
/// then a line for each key not already there.
#[must_use]
pub fn seen_text(old: Option<&str>, imported: &[(&str, &str)]) -> Option<String> {
    let mut known = old.map(seen_keys).unwrap_or_default();
    let mut out = old.unwrap_or_default().to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (date, key) in imported {
        if known.insert((*key).to_string()) {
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
