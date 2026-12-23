//! Reading the data file the way hledger's CSV reader does.
//!
//! This is deliberately **not** `crate::convert`: that module normalises a
//! statement for people (it sniffs the delimiter, drops a bank's preamble and
//! trailer, and writes comma-separated text), while hledger reads the file
//! exactly as the rules describe it. What hledger was seen to do:
//!
//! - The separator is the rules' `separator`, else the file extension's
//!   (`.tsv` tab, `.ssv` semicolon), else a comma.
//! - Text is decoded with the rules' `encoding`, else as UTF-8 (the locale
//!   the oracle runs hledger under). A UTF-8 byte-order mark is dropped.
//! - The top-level `skip N` drops the first N **non-blank lines of text**
//!   before anything is parsed as CSV, so a header that is not valid CSV can
//!   still be skipped. Blank lines before and among them are dropped too.
//! - The rest is strict RFC 4180: a value is quoted with `"` (a quote inside
//!   is doubled) or not quoted at all; an unquoted value may not contain a
//!   quote; nothing but a separator or a line break may follow a closing
//!   quote. Quoted values may span lines.
//! - A line that is empty or holds only spaces and tabs is not a record,
//!   wherever it is.

/// One CSV record, with where it sits in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The values, quotes removed, otherwise as written.
    pub fields: Vec<String>,
    /// The 1-based line the record starts on.
    pub line: usize,
    /// The line after its last one: a quoted value can span lines.
    pub end: usize,
}

/// Why the data could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// The 1-based line of the problem, 0 for the file as a whole.
    pub line: usize,
    /// What is wrong.
    pub message: String,
    /// The data may be fine: this reader doesn't know its encoding.
    pub unsupported: bool,
}

/// The separator a data file's name implies when the rules give none.
#[must_use]
pub fn separator_for(name: &str) -> char {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tsv") {
        '\t'
    } else if lower.ends_with(".ssv") {
        ';'
    } else {
        ','
    }
}

/// Decode the data file's bytes.
///
/// # Errors
///
/// A [`ReadError`] for an encoding name this reader does not know, or bytes
/// that are not valid in the encoding.
pub fn decode(bytes: &[u8], encoding: Option<&str>) -> Result<String, ReadError> {
    let fail = |message: String| ReadError {
        line: 0,
        message,
        unsupported: false,
    };
    let label = encoding.map(str::trim).filter(|label| !label.is_empty());
    let text = match label {
        None => String::from_utf8(bytes.to_vec())
            .map_err(|_| fail("the data is not valid UTF-8; add an `encoding` rule".into()))?,
        Some(label) => {
            let found =
                encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| ReadError {
                    unsupported: true,
                    ..fail(format!("the encoding `{label}` is not supported here"))
                })?;
            let (text, had_errors) = found.decode_without_bom_handling(bytes);
            if had_errors {
                return Err(fail(format!("the data is not valid {label}")));
            }
            text.into_owned()
        }
    };
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_string)
        .unwrap_or(text))
}

/// The records of `text`, after dropping its first `skip` non-blank lines.
///
/// # Errors
///
/// A [`ReadError`] at the first place the text is not valid CSV.
pub fn records(text: &str, separator: char, skip: usize) -> Result<Vec<Record>, ReadError> {
    let (start, first_line) = skipped(text, skip);
    let mut parser = Csv {
        chars: text[start..].char_indices().peekable(),
        text: &text[start..],
        separator,
        line: first_line,
    };
    let mut out = Vec::new();
    while let Some(record) = parser.record()? {
        let blank = record.quoted.iter().all(|q| !q)
            && record
                .fields
                .iter()
                .all(|f| f.chars().all(|c| c == ' ' || c == '\t'))
            && record.fields.len() == 1;
        if !blank {
            out.push(Record {
                fields: record.fields,
                line: record.line,
                end: record.end,
            });
        }
    }
    Ok(out)
}

/// Where parsing starts once `skip` non-blank lines are dropped, as a byte
/// offset and a 1-based line number.
fn skipped(text: &str, skip: usize) -> (usize, usize) {
    let mut offset = 0;
    let mut line = 1;
    let mut left = skip;
    for raw in text.split_inclusive('\n') {
        let content = raw.trim_end_matches(['\n', '\r']);
        let blank = content.chars().all(|c| c == ' ' || c == '\t');
        if !blank {
            if left == 0 {
                break;
            }
            left -= 1;
        }
        offset += raw.len();
        line += 1;
    }
    (offset, line)
}

struct RawRecord {
    fields: Vec<String>,
    quoted: Vec<bool>,
    line: usize,
    end: usize,
}

struct Csv<'t> {
    chars: std::iter::Peekable<std::str::CharIndices<'t>>,
    text: &'t str,
    separator: char,
    line: usize,
}

impl Csv<'_> {
    fn error<T>(&self, message: &str) -> Result<T, ReadError> {
        Err(ReadError {
            line: self.line,
            message: message.to_string(),
            unsupported: false,
        })
    }

    /// The next record, or `None` at the end of the text.
    fn record(&mut self) -> Result<Option<RawRecord>, ReadError> {
        if self.chars.peek().is_none() {
            return Ok(None);
        }
        let line = self.line;
        let mut fields = Vec::new();
        let mut quoted = Vec::new();
        loop {
            let (value, was_quoted) = self.field()?;
            fields.push(value);
            quoted.push(was_quoted);
            match self.chars.next() {
                Some((_, c)) if c == self.separator => {}
                Some((_, '\n')) => {
                    self.line += 1;
                    break;
                }
                Some((_, '\r')) => {
                    if matches!(self.chars.peek(), Some((_, '\n'))) {
                        self.chars.next();
                    }
                    self.line += 1;
                    break;
                }
                None => {
                    // The last line has no line break of its own.
                    self.line += 1;
                    break;
                }
                Some((_, c)) => return self.error(&format!("unexpected {c:?}")),
            }
        }
        Ok(Some(RawRecord {
            fields,
            quoted,
            line,
            end: self.line,
        }))
    }

    /// One value, leaving the cursor on the separator or line break after it.
    fn field(&mut self) -> Result<(String, bool), ReadError> {
        if matches!(self.chars.peek(), Some((_, '"'))) {
            self.chars.next();
            let mut value = String::new();
            loop {
                match self.chars.next() {
                    None => return self.error("a quoted value is never closed"),
                    Some((_, '"')) => {
                        if matches!(self.chars.peek(), Some((_, '"'))) {
                            self.chars.next();
                            value.push('"');
                        } else {
                            break;
                        }
                    }
                    Some((_, c)) => {
                        if c == '\n' {
                            self.line += 1;
                        }
                        value.push(c);
                    }
                }
            }
            match self.chars.peek() {
                None | Some((_, '\n' | '\r')) => {}
                Some((_, c)) if *c == self.separator => {}
                Some((_, c)) => {
                    let c = *c;
                    return self.error(&format!("unexpected {c:?} after a closing quote"));
                }
            }
            return Ok((value, true));
        }
        let start = self.chars.peek().map_or(self.text.len(), |(at, _)| *at);
        let mut end = start;
        while let Some(&(at, c)) = self.chars.peek() {
            if c == self.separator || c == '\n' || c == '\r' {
                break;
            }
            if c == '"' {
                return self.error("unexpected '\"' in a value that is not quoted");
            }
            self.chars.next();
            end = at + c.len_utf8();
        }
        Ok((self.text[start..end].to_string(), false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(text: &str, sep: char, skip: usize) -> Vec<Vec<String>> {
        records(text, sep, skip)
            .unwrap()
            .into_iter()
            .map(|r| r.fields)
            .collect()
    }

    #[test]
    fn quoted_values_span_lines_and_double_their_quotes() {
        let text = "a,\"b\nc\",\"say \"\"hi\"\"\"\nd,e,f\n";
        assert_eq!(
            fields(text, ',', 0),
            vec![vec!["a", "b\nc", "say \"hi\""], vec!["d", "e", "f"]]
        );
        let lines: Vec<usize> = records(text, ',', 0)
            .unwrap()
            .iter()
            .map(|r| r.line)
            .collect();
        assert_eq!(lines, vec![1, 3]);
        let ends: Vec<usize> = records(text.trim_end(), ',', 0)
            .unwrap()
            .iter()
            .map(|r| r.end)
            .collect();
        assert_eq!(ends, vec![3, 4]);
    }

    #[test]
    fn blank_lines_are_not_records_and_skip_counts_the_others() {
        let text = "\n \t\ntitle\n\t \ndate, amount\n2023-01-01, 1\n\n";
        assert_eq!(fields(text, ',', 2), vec![vec!["2023-01-01", " 1"]]);
    }

    #[test]
    fn skip_happens_before_csv_parsing() {
        assert!(records("2022-01-01,B\"B\",C\n", ',', 0).is_err());
        assert_eq!(
            fields("2022-01-01,B\"B\",C\n", ',', 1),
            Vec::<Vec<String>>::new()
        );
    }

    #[test]
    fn strictness() {
        assert!(records("\"a\" ,b\n", ',', 0).is_err());
        assert!(records("\"a\nb\n", ',', 0).is_err());
        assert_eq!(
            fields("a;b;c\r\nd;e;f", ';', 0),
            vec![vec!["a", "b", "c"], vec!["d", "e", "f"]]
        );
    }

    #[test]
    fn separators_by_name() {
        assert_eq!(separator_for("x.TSV"), '\t');
        assert_eq!(separator_for("x.ssv"), ';');
        assert_eq!(separator_for("x.csv"), ',');
    }
}
