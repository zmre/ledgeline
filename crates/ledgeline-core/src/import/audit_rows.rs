//! Do a statement's check numbers and memos arrive?
//!
//! For a statement the rules file decides, and it is easy to write one that
//! never mentions a column: nothing goes wrong, and the check numbers are just
//! not there. [`count_rows`] reads the download's own lines, with nothing from
//! [`crate::convert`], and [`check`] looks for each check number and memo in
//! the entry its row became.
//!
//! A row has no name of its own that both sides know, so it is matched to an
//! entry by its amount, and by what it says when several have the same one. A
//! row no entry is left for was skipped, by the rules file or because the
//! journal has it already, and nothing in it counts as missing.
//!
//! A spreadsheet has no lines to count, so [`count_rows`] answers `None` for
//! one.

use super::audit::{Check, LISTED, Missing, Part, Tally, decoded, squeeze, without_mark};
use crate::convert::SourceFormat;
use crate::decimal::Dec;
use crate::model::Transaction;
use std::borrow::Cow;
use std::collections::HashMap;

/// A statement's rows, as counted without its reader.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawRows {
    pub rows: Vec<RawRow>,
}

/// One row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawRow {
    /// 1-based.
    pub line: usize,
    /// As written.
    pub date: String,
    pub payee: String,
    /// Everything in it that can be its amount.
    pub amounts: Vec<Dec>,
    /// Each with its own line, since OFX puts one tag on each.
    pub number: Option<(usize, String)>,
    pub memo: Option<(usize, String)>,
}

/// Count what a download's own lines hold: the `statement`-th statement of an
/// OFX file, or a CSV. `None` for a format without lines, a CSV with no column
/// headings, and one with neither a check number nor a memo column.
#[must_use]
pub fn count_rows(format: SourceFormat, bytes: &[u8], statement: usize) -> Option<RawRows> {
    let text = decoded(bytes);
    match format {
        SourceFormat::Ofx | SourceFormat::Qfx | SourceFormat::Qbo => ofx_rows(&text, statement),
        SourceFormat::Csv | SourceFormat::Tsv | SourceFormat::Ssv => [',', ';', '\t', '|']
            .into_iter()
            .find_map(|delimiter| delimited_rows(&text, delimiter)),
        _ => None,
    }
}

/// An amount as a file writes it: `-1,234.50`, `(12.00)`, `1.234,5`. Without
/// its sign, which a rules file may turn round.
fn amount(text: &str) -> Option<Dec> {
    let kept: String = text
        .chars()
        .filter(|c| {
            !matches!(c, '-' | '+' | '(' | ')' | '\'' | '$' | '€' | '£') && !c.is_whitespace()
        })
        .collect();
    let figures = |c: char| c.is_ascii_digit() || matches!(c, '.' | ',');
    if !kept.chars().all(figures) || !kept.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // The last mark begins the cents, unless it is one of several or exactly
    // three digits follow a comma.
    let last = kept.rfind(['.', ',']).filter(|at| {
        let mark = &kept[*at..=*at];
        let groups = mark == "," && kept.len() - at == 4;
        !groups && kept.matches(mark).count() == 1
    });
    let places = last.map_or(0, |at| kept.len() - at - 1);
    let digits: String = kept.chars().filter(char::is_ascii_digit).collect();
    Some(
        Dec {
            mantissa: digits.parse().ok()?,
            places: u32::try_from(places).ok()?,
        }
        .normalized(),
    )
}

fn filled(text: &str) -> Option<String> {
    let text = text.trim();
    (!squeeze(text).is_empty()).then(|| text.to_string())
}

/// `0001024` is check 1024, and `0` is no check.
fn check_number(text: &str) -> Option<String> {
    filled(text).filter(|text| !text.chars().all(|c| c == '0'))
}

// ---------------------------------------------------------------------------
// OFX
// ---------------------------------------------------------------------------

fn ofx_rows(text: &str, statement: usize) -> Option<RawRows> {
    let mut rows = Vec::new();
    let mut statements = 0;
    let mut row: Option<RawRow> = None;
    let mut line = 1;
    for piece in text.split_inclusive('<') {
        let at = line;
        line += piece.matches('\n').count();
        let Some((tag, value)) = piece.trim_end_matches('<').split_once('>') else {
            continue;
        };
        let tag = tag.trim().to_ascii_uppercase();
        match tag.as_str() {
            "STMTRS" | "CCSTMTRS" => statements += 1,
            "STMTTRN" | "/STMTTRN" | "/BANKTRANLIST" => {
                rows.extend(row.take());
                if tag == "STMTTRN" && statements == statement + 1 {
                    row = Some(RawRow {
                        line: at,
                        ..RawRow::default()
                    });
                }
            }
            _ => {}
        }
        let Some(row) = &mut row else { continue };
        let value = unescaped(value);
        match tag.as_str() {
            "DTPOSTED" => row.date = value.trim().chars().take(8).collect(),
            "TRNAMT" => row.amounts.extend(amount(&value)),
            "NAME" if row.payee.is_empty() => row.payee = value.trim().to_string(),
            "MEMO" => row.memo = filled(&value).map(|text| (at, text)).or(row.memo.take()),
            "CHECKNUM" => row.number = check_number(&value).map(|text| (at, text)),
            _ => {}
        }
    }
    rows.extend(row);
    (statements > statement).then_some(RawRows { rows })
}

/// The entities a bank writes. Any other stays as it is.
fn unescaped(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').filter(|end| *end <= 8).and_then(|end| {
            let name = &rest[1..end];
            let named = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => name.strip_prefix('#').and_then(|code| {
                    let code = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => code.parse(),
                    };
                    code.ok().and_then(char::from_u32)
                }),
            };
            named.map(|c| (c, end + 1))
        });
        let (c, length) = entity.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out.into()
}

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

/// What a CSV's column is, going by its heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Date,
    Payee,
    Number,
    Memo,
    /// A running balance: a figure, but not the row's.
    Balance,
    Other,
}

impl Column {
    fn of(heading: &str) -> Self {
        let words: String = heading
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '#' {
                    c
                } else {
                    ' '
                }
            })
            .collect();
        let words = words.to_lowercase();
        let words: Vec<&str> = words.split_whitespace().collect();
        let has = |any: &[&str]| words.iter().any(|word| any.contains(word));
        let check = has(&["check", "cheque", "chk", "check#", "chk#"]);
        let numbered = has(&["number", "no", "num", "nbr", "#", "check#", "chk#"]);
        let names_a_slip = has(&["or", "slip"]);
        if has(&["checknum", "checknumber", "checkno", "chequenumber"])
            || (check && (words.len() == 1 || numbered || names_a_slip))
        {
            Self::Number
        } else if has(&["memo", "memos", "note", "notes", "comment", "comments"]) {
            Self::Memo
        } else if has(&["balance", "bal"]) {
            Self::Balance
        } else if has(&["date", "posted"]) {
            Self::Date
        } else if has(&["description", "payee", "name", "merchant"]) {
            Self::Payee
        } else {
            Self::Other
        }
    }
}

/// How far down a CSV's headings can be, under a bank's own preamble.
const PREAMBLE: usize = 40;

fn delimited_rows(text: &str, delimiter: char) -> Option<RawRows> {
    let mut records = records(text, delimiter);
    let columns = records.by_ref().take(PREAMBLE).find_map(|(_, cells)| {
        let columns: Vec<Column> = cells.iter().map(|cell| Column::of(cell)).collect();
        let has = |column| columns.contains(&column);
        (columns.len() >= 3 && has(Column::Date) && (has(Column::Number) || has(Column::Memo)))
            .then_some(columns)
    })?;
    let rows = records.map(|(line, cells)| {
        let mut row = RawRow {
            line,
            ..RawRow::default()
        };
        for (column, cell) in columns.iter().zip(&cells) {
            match column {
                Column::Date if row.date.is_empty() => row.date = cell.trim().to_string(),
                Column::Payee if row.payee.is_empty() => row.payee = cell.trim().to_string(),
                Column::Number => row.number = check_number(cell).map(|text| (line, text)),
                Column::Memo if row.memo.is_none() => {
                    row.memo = filled(cell).map(|text| (line, text));
                }
                Column::Other => row.amounts.extend(amount(cell)),
                _ => {}
            }
        }
        row
    });
    Some(RawRows {
        rows: rows.filter(|row| !row.amounts.is_empty()).collect(),
    })
}

/// `text`'s records with the line each begins on. A quoted cell can hold the
/// delimiter, a line break and `""`.
fn records(text: &str, delimiter: char) -> impl Iterator<Item = (usize, Vec<String>)> {
    let mut chars = without_mark(text).chars().peekable();
    let mut line = 1;
    std::iter::from_fn(move || {
        chars.peek()?;
        let begins = line;
        let mut cells = vec![String::new()];
        let mut quoted = false;
        while let Some(c) = chars.next() {
            if c == '\n' {
                line += 1;
            }
            let cell = cells.last_mut()?;
            match c {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' if quoted => quoted = false,
                '"' if cell.trim().is_empty() => {
                    cell.clear();
                    quoted = true;
                }
                _ if quoted => cell.push(c),
                '\n' => break,
                _ if c == delimiter => cells.push(String::new()),
                _ => cell.push(c),
            }
        }
        Some((begins, cells))
    })
}

// ---------------------------------------------------------------------------
// The comparison
// ---------------------------------------------------------------------------

/// One entry, ready to be searched.
struct Entry {
    date: String,
    text: String,
    words: Vec<String>,
}

impl Entry {
    fn of(txn: &Transaction) -> Self {
        // A bank likes to build its id from the check number, which is no place
        // to read one.
        let without_id = |comment: &String, tags: &[(String, String)]| {
            let ids = tags
                .iter()
                .filter(|(name, id)| name == "id" && !id.is_empty());
            ids.fold(comment.clone(), |text, (_, id)| {
                text.replacen(id.as_str(), "", 1)
            })
        };
        let mut said = vec![txn.code.clone(), txn.description.clone()];
        said.push(without_id(&txn.comment, &txn.tags));
        let postings = txn.postings.iter();
        said.extend(postings.map(|posting| without_id(&posting.comment, &posting.tags)));
        let words = said
            .iter()
            .flat_map(|text| text.split(|c: char| !c.is_alphanumeric()))
            .map(plain_number);
        Self {
            date: txn.date.replace('-', ""),
            text: said.iter().map(|text| squeeze(text) + "\n").collect(),
            words: words.collect(),
        }
    }

    fn has_number(&self, number: &str) -> bool {
        let is_plain = number.chars().all(char::is_alphanumeric);
        self.words.contains(&plain_number(number))
            || (!is_plain && self.text.contains(&squeeze(number)))
    }

    fn has_memo(&self, memo: &str) -> bool {
        self.text.contains(&squeeze(memo))
    }

    /// How much of `row` is here. What it says counts for more than its day,
    /// which a rules file can take from another column.
    fn likeness(&self, row: &RawRow) -> usize {
        let number = row.number.as_ref().is_some_and(|(_, n)| self.has_number(n));
        let memo = row.memo.as_ref().is_some_and(|(_, m)| self.has_memo(m));
        2 * (usize::from(number) + usize::from(memo))
            + usize::from(self.date == row.date.replace('-', ""))
    }
}

fn plain_number(text: &str) -> String {
    text.trim().trim_start_matches('0').to_string()
}

/// Look for `raw`'s check numbers and memos in `entries`, which this import
/// adds or has added.
#[must_use]
pub fn check<'a>(raw: &RawRows, entries: impl IntoIterator<Item = &'a Transaction>) -> Check {
    let mut found: Vec<Entry> = Vec::new();
    let mut by_amount: HashMap<(i128, u32), Vec<usize>> = HashMap::new();
    for txn in entries {
        for amount in txn.postings.iter().flat_map(|posting| &posting.amounts) {
            let amount = amount
                .quantity
                .abs()
                .unwrap_or(amount.quantity)
                .normalized();
            let with = by_amount
                .entry((amount.mantissa, amount.places))
                .or_default();
            if with.last() != Some(&found.len()) {
                with.push(found.len());
            }
        }
        found.push(Entry::of(txn));
    }

    // Each row with every entry it could be, the likeliest pairs first.
    let mut pairs: Vec<(usize, usize, usize)> = Vec::new();
    for (at, row) in raw.rows.iter().enumerate() {
        for entry in row
            .amounts
            .iter()
            .filter_map(|a| by_amount.get(&(a.mantissa, a.places)))
            .flatten()
        {
            pairs.push((found[*entry].likeness(row), at, *entry));
        }
    }
    pairs.sort_by_key(|(likeness, row, entry)| (std::cmp::Reverse(*likeness), *row, *entry));
    let mut of_row: Vec<Option<usize>> = vec![None; raw.rows.len()];
    let mut taken = vec![false; found.len()];
    for (_, row, entry) in pairs {
        if of_row[row].is_none() && !taken[entry] {
            of_row[row] = Some(entry);
            taken[entry] = true;
        }
    }

    let mut check = Check {
        transactions: Tally::default(),
        notes: Tally::default(),
        check_numbers: Tally::default(),
        classes: Tally::default(),
        missing: Vec::new(),
        missing_total: 0,
        missing_earlier: 0,
        left_out: Vec::new(),
        balances: Vec::new(),
    };
    for (row, entry) in raw.rows.iter().zip(&of_row) {
        let entry = entry.map(|at| &found[at]);
        let count = |tally: &mut Tally, is_in: Option<bool>| {
            tally.in_file += 1;
            match is_in {
                Some(true) => tally.in_books += 1,
                Some(false) => tally.missing += 1,
                None => tally.skipped += 1,
            }
        };
        count(&mut check.transactions, entry.map(|_| true));
        let mut missing = Vec::new();
        if let Some((line, number)) = &row.number {
            let is_in = entry.map(|entry| entry.has_number(number));
            count(&mut check.check_numbers, is_in);
            missing.extend((is_in == Some(false)).then_some((Part::CheckNumber, line, number)));
        }
        if let Some((line, memo)) = &row.memo {
            let is_in = entry.map(|entry| entry.has_memo(memo));
            count(&mut check.notes, is_in);
            missing.extend((is_in == Some(false)).then_some((Part::Note, line, memo)));
        }
        missing.sort_by_key(|(_, line, _)| **line);
        check.missing_total += missing.len();
        let room = LISTED.saturating_sub(check.missing.len());
        check.missing.extend(
            missing
                .into_iter()
                .take(room)
                .map(|(part, line, text)| Missing {
                    part,
                    line: *line,
                    text: text.clone(),
                    date: row.date.clone(),
                    payee: row.payee.clone(),
                    id: None,
                    earlier: false,
                }),
        );
    }
    check
}

/// The comparison in words, a line for each kind of thing the file has any of,
/// and then what isn't used.
#[must_use]
pub fn report(check: &Check, saved: bool) -> Vec<String> {
    let place = if saved { "in the journal" } else { "used" };
    let kinds = [
        (Part::CheckNumber, &check.check_numbers),
        (Part::Note, &check.notes),
    ];
    let kinds = kinds.into_iter().filter(|(_, tally)| tally.in_file > 0);
    let mut lines: Vec<String> = kinds
        .map(|(part, tally)| {
            let mut said = vec![format!("{} {place}", tally.in_books)];
            if tally.missing > 0 {
                said.push(format!("{} not", tally.missing));
            }
            if tally.skipped > 0 {
                said.push(format!("{} in rows this import skips", tally.skipped));
            }
            format!("{}: {}", part.counted(tally.in_file), said.join(", "))
        })
        .collect();
    lines.extend(check.missing_report());
    lines
}

#[cfg(test)]
#[path = "audit_rows_tests.rs"]
mod tests;
