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
/// text, unchanged, when there are none.
#[must_use]
pub fn latest_text(old: Option<&str>, dates: &[&str]) -> Option<String> {
    let Some(latest) = dates.iter().max() else {
        return old.map(str::to_string);
    };
    let lines: String = dates
        .iter()
        .filter(|d| *d == latest)
        .map(|d| format!("{d}\n"))
        .collect();
    Some(lines)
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
}
