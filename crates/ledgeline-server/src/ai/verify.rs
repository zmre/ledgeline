//! Numbers in prose (plan 49 §6.4): a cheap check that marks any amount in
//! the model's answer that didn't come from this conversation — a tool
//! result, a dataset, or the user's own words. It can't catch everything; it
//! catches the worst case, an invented total.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::datasets::{Cell, Dataset, plain};
use super::provider::Message;

/// Amount-like numbers: grouped (`1,234.56`), decimal (`12.5`), or long
/// whole numbers (`12345`), with an optional currency sign.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[$€£¥]?\s?-?(?:\d{1,3}(?:,\d{3})+(?:\.\d+)?|\d+\.\d+|\d{4,})")
        .expect("a valid pattern")
});

/// Dates and periods, removed before looking for numbers.
static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b\d{4}-\d{2}(?:-\d{2})?\b|\b\d{4}Q[1-4]\b|\b\d{1,2}/\d{1,2}/\d{2,4}\b")
        .expect("a valid pattern")
});

/// Exact amounts as JSON reports send them (`ledgeline_report`):
/// `{"mantissa": "2142004", "places": 2}` or `{"m": "…", "p": 2}`, either
/// order. The model is told to read them as mantissa / 10^places, so the
/// decimal it writes must count as seen.
static EXACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#""(?:mantissa|m)"\s*:\s*"?(-?\d+)"?\s*,\s*"(?:places|p)"\s*:\s*(\d+)|"(?:places|p)"\s*:\s*(\d+)\s*,\s*"(?:mantissa|m)"\s*:\s*"?(-?\d+)"?"#,
    )
    .expect("a valid pattern")
});

/// The canonical decimals of every [`EXACT`] amount in `text`.
fn exact_numbers(text: &str) -> Vec<String> {
    EXACT
        .captures_iter(text)
        .filter_map(|found| {
            let (mantissa, places) = match (found.get(1), found.get(2)) {
                (Some(m), Some(p)) => (m.as_str(), p.as_str()),
                _ => (found.get(4)?.as_str(), found.get(3)?.as_str()),
            };
            let places: usize = places.parse().ok().filter(|p| *p <= 30)?;
            let digits = mantissa.trim_start_matches('-');
            let padded = format!("{digits:0>width$}", width = places + 1);
            let (whole, frac) = padded.split_at(padded.len() - places);
            canonical(&format!("{whole}.{frac}"))
        })
        .collect()
}

/// A number's canonical form: no sign, no currency, no grouping, no trailing
/// fractional zeros. `-$1,234.50` → `1234.5`.
fn canonical(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if digits.is_empty() {
        return None;
    }
    let digits = if digits.contains('.') {
        digits
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        digits
    };
    let digits = digits.trim_start_matches('0');
    Some(if digits.is_empty() || digits.starts_with('.') {
        format!("0{digits}")
    } else {
        digits.to_string()
    })
}

/// Every amount-like number in `text`, as written, with its canonical form.
fn numbers(text: &str) -> Vec<(String, String)> {
    let cleaned = DATE.replace_all(text, " ");
    NUMBER
        .find_iter(&cleaned)
        .filter_map(|found| {
            let written = found.as_str().trim().to_string();
            let key = canonical(&written)?;
            // A bare year is not an amount.
            let year = !written.contains(['.', ',', '$', '€', '£', '¥'])
                && key.len() == 4
                && key.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y));
            (!year).then_some((written, key))
        })
        .collect()
}

/// Canonical numbers the conversation has seen.
pub(crate) fn known(
    transcript: &[Message],
    datasets: &[std::sync::Arc<Dataset>],
) -> HashSet<String> {
    let mut known: HashSet<String> = transcript
        .iter()
        .flat_map(|message| match message {
            Message::User { text, .. } => numbers(text),
            Message::ToolResult { content, .. } => numbers(content),
            Message::Assistant { .. } => Vec::new(),
        })
        .map(|(_, key)| key)
        .chain(transcript.iter().flat_map(|message| match message {
            Message::ToolResult { content, .. } => exact_numbers(content),
            _ => Vec::new(),
        }))
        .collect();
    for dataset in datasets {
        for row in &dataset.rows {
            for cell in row {
                match cell {
                    Cell::Amount(mixed) => {
                        known.extend(mixed.0.iter().filter_map(|(_, q)| canonical(&plain(*q))))
                    }
                    Cell::Int(n) => known.extend(canonical(&n.to_string())),
                    _ => {}
                }
            }
        }
    }
    known
}

/// The numbers in `answer` that `known` doesn't have, as written, once each.
pub(crate) fn unverified(answer: &str, known: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    numbers(answer)
        .into_iter()
        .filter(|(_, key)| !known.contains(key))
        .filter(|(written, _)| seen.insert(written.clone()))
        .map(|(written, _)| written)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_forms() {
        assert_eq!(canonical("-$1,234.50").as_deref(), Some("1234.5"));
        assert_eq!(canonical("120.00").as_deref(), Some("120"));
        assert_eq!(canonical("0.05").as_deref(), Some("0.05"));
    }

    #[test]
    fn dates_and_years_are_not_amounts() {
        let found: Vec<String> =
            numbers("In 2026, on 2026-03-14 and in 2026Q1 you spent $1,234.50 and 12.5 units")
                .into_iter()
                .map(|(_, key)| key)
                .collect();
        assert_eq!(found, vec!["1234.5", "12.5"]);
    }

    #[test]
    fn exact_report_amounts_count_as_seen() {
        let transcript = vec![Message::ToolResult {
            call_id: "1".into(),
            content: r#"{"values":[{"$":{"mantissa":"2142004","places":2}},{"$":{"p":2,"m":"-5"}},{"x":{"m":"7","p":0}}]}"#.into(),
        }];
        let known = known(&transcript, &[]);
        assert_eq!(
            unverified(
                "Net worth is $21,420.04, dust $0.05, 7 units, not $99.10.",
                &known
            ),
            vec!["$99.10".to_string()]
        );
    }

    #[test]
    fn invented_totals_are_flagged() {
        let transcript = vec![Message::ToolResult {
            call_id: "1".into(),
            content: "| expenses:food | $120.50 |\n| expenses:dining | $14.00 |".into(),
        }];
        let known = known(&transcript, &[]);
        let answer =
            "Food was $120.50 and dining $14. Together that's $135.50, about 4,000 a year.";
        assert_eq!(
            unverified(answer, &known),
            vec!["$135.50".to_string(), "4,000".to_string()]
        );
    }
}
