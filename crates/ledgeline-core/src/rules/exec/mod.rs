//! The native CSV rules engine: hledger's CSV reader, in Rust.
//!
//! [`convert_file`] runs a rules file over a data file and gives back the
//! journal hledger would read from them (`hledger -f data.csv --rules
//! data.rules print`), as a core [`Journal`]. It follows hledger's manual and
//! the behaviour of hledger's own test suite, and is checked against hledger
//! itself by the import oracle (`tests/oracle_import.rs`).
//!
//! The work is split into steps that mirror how hledger describes rules
//! evaluation:
//!
//! - [`program`] reads the rules (through [`crate::rules`]' parser) into a
//!   [`Program`](program::Program), inlining includes and checking what can
//!   be checked before any data is read.
//! - [`reader`] decodes and splits the data into records.
//! - [`eval`] applies `skip`/`end`/merging, matches `if` rules and works out
//!   each hledger field's value, with [`template`] for `%`-references and
//!   functions, [`regex`] for hledger's regular expression dialect and
//!   [`dates`] for `date-format`.
//! - [`build`] turns the values into journal text, which core's journal
//!   parser reads, so balancing, amount expressions and balance assignments
//!   work exactly as in a journal file.
//! - [`dedup`] holds the import state files (`.latest.*`, `.seen.*`).
//!
//! Account aliases are not applied here: the journal comes back with the
//! account names the rules produced, so a caller can rewrite them afterwards
//! the way `--alias` does.

pub mod build;
pub mod dates;
pub mod dedup;
pub mod eval;
pub mod program;
pub mod reader;
pub mod regex;
pub mod template;

use std::path::{Path, PathBuf};

use crate::model::Journal;
use program::{DedupMode, Loc, Program, ReadFile};

/// Why a rules file and data could not be converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecError {
    /// Where in the rules the problem is, as `FILE:LINE` or `FILE`.
    pub rule: Option<String>,
    /// The data record it happened on: its 1-based number and line.
    pub record: Option<(usize, usize)>,
    /// What went wrong.
    pub message: String,
}

impl ExecError {
    /// An error at a line of a rules file.
    pub fn at_rule(at: &Loc, message: impl Into<String>) -> Self {
        Self {
            rule: Some(at.to_string()),
            record: None,
            message: message.into(),
        }
    }

    /// An error about a whole file.
    pub fn at_file(path: &Path, message: impl Into<String>) -> Self {
        Self {
            rule: Some(path.display().to_string()),
            record: None,
            message: message.into(),
        }
    }

    /// An error with no rule to point at.
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            rule: None,
            record: None,
            message: message.into(),
        }
    }

    /// This error, noted as happening on record `number` (at `line`) of the
    /// data, unless it already names one.
    #[must_use]
    pub fn on_record(mut self, number: usize, line: usize) -> Self {
        self.record.get_or_insert((number, line));
        self
    }
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(rule) = &self.rule {
            write!(f, "{rule}: ")?;
        }
        write!(f, "{}", self.message)?;
        if let Some((number, line)) = self.record {
            write!(f, " (CSV record {number}, line {line})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ExecError {}

/// Where one transaction came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The 1-based number of its (first) record among those read.
    pub record: usize,
    /// The data line that record starts on.
    pub line: usize,
    /// Its date, `YYYY-MM-DD`.
    pub date: String,
    /// Its `dedup uid` key, when the rules have one.
    pub key: Option<String>,
}

/// The result of a conversion.
#[derive(Debug, Clone)]
pub struct Conversion {
    /// The transactions, in hledger's order.
    pub journal: Journal,
    /// Where each transaction came from, in the same order.
    pub origins: Vec<Origin>,
    /// How the rules detect records already imported.
    pub dedup: Dedup,
}

/// The rules' `dedup` choice, as far as state files go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dedup {
    /// `.latest.NAME`: overlap detection by date (the default).
    Date,
    /// `.seen.NAME`: keys from `dedup uid` ([`Origin::key`]).
    Uid,
    /// No state.
    None,
}

/// Convert the data file `csv` with the rules file `rules`, reading both
/// (and any included rules) from disk.
///
/// # Errors
///
/// An [`ExecError`] naming the rules line and, once the data is being read,
/// the record, for anything hledger would refuse.
pub fn convert_file(csv: &Path, rules: &Path) -> Result<Conversion, ExecError> {
    let bytes = std::fs::read(csv).map_err(|e| ExecError::at_file(csv, format!("can't read it: {e}")))?;
    convert(csv, &bytes, rules, &mut |path: &Path| std::fs::read_to_string(path))
}

/// [`convert_file`] with the data given as bytes (named `csv`, for its
/// extension and messages) and rules files read through `read`.
///
/// # Errors
///
/// As [`convert_file`].
pub fn convert(
    csv: &Path,
    bytes: &[u8],
    rules: &Path,
    read: &mut ReadFile<'_>,
) -> Result<Conversion, ExecError> {
    let program = program::load(rules, read)?;
    convert_with(&program, csv, bytes)
}

/// The pattern a rules file's `source` rule names, to be resolved by the
/// caller's file discovery. A `source | COMMAND` data cleaning command is
/// refused: Ledgeline does not run commands named in rules files.
///
/// # Errors
///
/// An [`ExecError`] at the `source` line for a command.
pub fn source_pattern(program: &Program) -> Result<Option<String>, ExecError> {
    let Some((source, at)) = &program.settings.source else {
        return Ok(None);
    };
    if source.contains('|') {
        return Err(ExecError::at_rule(
            at,
            "a `source` rule with a data cleaning command (`|`) is not run here; \
             run the command yourself and name its output instead",
        ));
    }
    Ok(Some(source.clone()))
}

/// Convert data with rules already loaded.
///
/// # Errors
///
/// As [`convert_file`].
pub fn convert_with(program: &Program, csv: &Path, bytes: &[u8]) -> Result<Conversion, ExecError> {
    let data_name = csv.display().to_string();
    let text = reader::decode(bytes, program.settings.encoding.as_deref())
        .map_err(|e| ExecError::at_file(csv, e.message))?;
    let separator = program.settings.separator.unwrap_or_else(|| reader::separator_for(&data_name));
    let records = reader::records(&text, separator, program.settings.skip.unwrap_or(0))
        .map_err(|e| ExecError::at_file(csv, format!("line {}: {}", e.line, e.message)))?;
    let date = match &program.settings.date_format {
        Some((format, at)) => Some(dates::DateFormat::compile(format).map_err(|m| ExecError::at_rule(at, m))?),
        None => None,
    };
    let formats = eval::Formats {
        date,
        decimal_mark: program.settings.decimal_mark,
    };
    let groups = eval::groups(program, &formats, &records)?;

    let uid = match &program.settings.dedup {
        Some((DedupMode::Uid(template), at)) => Some((template, at)),
        _ => None,
    };
    let mut entries = Vec::with_capacity(groups.len());
    for group in &groups {
        let line = group.rows[0].line;
        let wrap = |e: ExecError| e.on_record(group.number, line);
        let mut values = eval::Values::new(program, &formats, group).map_err(wrap)?;
        let entry = build::entry(program, &formats, &mut values).map_err(wrap)?;
        let key = match uid {
            Some((template, at)) => Some(dedup::uid_key(&values.render(template, at).map_err(wrap)?)),
            None => None,
        };
        entries.push((entry, Origin {
            record: group.number,
            line,
            date: String::new(),
            key,
        }));
    }
    for (entry, origin) in &mut entries {
        origin.date.clone_from(&entry.date);
    }
    order(program, &mut entries);

    let header = program
        .settings
        .decimal_mark
        .map(|mark| format!("decimal-mark {mark}\n\n"))
        .unwrap_or_default();
    let mut journal_text = header.clone();
    for (entry, _) in &entries {
        journal_text.push_str(&entry.text);
        journal_text.push('\n');
    }
    let source_name = generated_name(csv);
    let journal = match crate::parse::parse_journal(&journal_text, &source_name) {
        Ok(journal) => journal,
        Err(error) => return Err(locate(&entries, &header, &source_name, &error.to_string())),
    };
    let dedup = match &program.settings.dedup {
        None | Some((DedupMode::Date, _)) => Dedup::Date,
        Some((DedupMode::Uid(_), _)) => Dedup::Uid,
        Some((DedupMode::None, _)) => Dedup::None,
        Some((DedupMode::Record, at)) => {
            return Err(ExecError::at_rule(
                at,
                "`dedup record` is not supported here yet; use `dedup uid` with the fields that \
                 identify a record",
            ));
        }
    };
    Ok(Conversion {
        journal,
        origins: entries.into_iter().map(|(_, origin)| origin).collect(),
        dedup,
    })
}

/// The name the generated journal is parsed under: the data file's, so
/// positions and messages point at it.
fn generated_name(csv: &Path) -> String {
    let name = csv
        .file_name()
        .map_or_else(|| PathBuf::from("data.csv"), PathBuf::from);
    name.display().to_string()
}

/// The error a failed journal parse comes to: each entry is tried on its
/// own to find the record behind it. An entry that only fails alongside the
/// others (a balance assignment, say) is reported without one.
fn locate(entries: &[(build::Entry, Origin)], header: &str, name: &str, message: &str) -> ExecError {
    for (entry, origin) in entries {
        let text = format!("{header}{}", entry.text);
        if let Err(error) = crate::parse::parse_journal(&text, name) {
            return ExecError::plain(format!(
                "the transaction generated from this record is not valid: {error}\n{}",
                entry.text.trim_end()
            ))
            .on_record(origin.record, origin.line);
        }
    }
    ExecError::plain(format!("the generated transactions are not valid: {message}"))
}

/// Put the transactions in hledger's order: records read newest first
/// (said by `newest-first`, or seen from the first record's date being after
/// the last one's) are reversed, `intra-day-reversed` reverses each day's
/// records, and then they are sorted by date, keeping the order within a
/// date.
fn order(program: &Program, entries: &mut [(build::Entry, Origin)]) {
    if program.settings.intra_day_reversed {
        let mut start = 0;
        while start < entries.len() {
            let mut end = start + 1;
            while end < entries.len() && entries[end].0.date == entries[start].0.date {
                end += 1;
            }
            entries[start..end].reverse();
            start = end;
        }
    }
    let descending = match (entries.first(), entries.last()) {
        (Some(first), Some(last)) => first.0.date > last.0.date,
        _ => false,
    };
    if program.settings.newest_first || descending {
        entries.reverse();
    }
    entries.sort_by(|a, b| a.0.date.cmp(&b.0.date));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Convert `csv` (as `data.csv`) with the rules `rules`, plus any other
    /// rules files in `others`.
    pub(crate) fn run(csv: &str, rules: &str, others: &[(&str, &str)]) -> Result<Conversion, ExecError> {
        let mut files: HashMap<PathBuf, String> = others
            .iter()
            .map(|(name, text)| (PathBuf::from(name), (*text).to_string()))
            .collect();
        files.insert(PathBuf::from("data.csv.rules"), rules.to_string());
        convert(
            Path::new("data.csv"),
            csv.as_bytes(),
            Path::new("data.csv.rules"),
            &mut |path: &Path| {
                files
                    .get(path)
                    .cloned()
                    .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such file"))
            },
        )
    }

    fn print(csv: &str, rules: &str) -> String {
        let conversion = run(csv, rules, &[]).unwrap_or_else(|e| panic!("{e}"));
        let mut out = String::new();
        for txn in &conversion.journal.transactions {
            out.push_str(&format!("{} {}\n", txn.date, txn.description));
            for posting in &txn.postings {
                let amounts: Vec<String> = posting
                    .amounts
                    .iter()
                    .map(|a| format!("{}{}", a.commodity.0, crate::display::format_dec(a.quantity, &a.style, a.quantity.places)))
                    .collect();
                out.push_str(&format!("  {} {}\n", posting.account.0, amounts.join(", ")));
            }
        }
        out
    }

    #[test]
    fn a_simple_file() {
        let out = print(
            "2026-01-02,Coffee,-3.50\n2026-01-01,Rent,-500\n",
            "fields date, description, amount\ncurrency $\naccount1 assets:bank\n",
        );
        assert_eq!(
            out,
            "2026-01-01 Rent\n  assets:bank $-500\n  expenses:unknown $500\n\
             2026-01-02 Coffee\n  assets:bank $-3.50\n  expenses:unknown $3.50\n"
        );
    }

    #[test]
    fn errors_name_the_rule_and_record() {
        let error = run(
            "2026-01-02,a\nnot a date,b\n",
            "fields date, description\naccount1 a\n",
            &[],
        )
        .unwrap_err();
        let text = error.to_string();
        assert!(text.starts_with("data.csv.rules:1: could not parse \"not a date\""), "{text}");
        assert!(text.ends_with("(CSV record 2, line 2)"), "{text}");
    }

    #[test]
    fn source_commands_are_refused() {
        let mut read = |_: &Path| Ok("source x.csv | sort\ndate %1\n".to_string());
        let program = program::load(Path::new("r.rules"), &mut read).unwrap();
        assert!(source_pattern(&program).is_err());
        let mut read = |_: &Path| Ok("source ~/Downloads/bank*.csv\ndate %1\n".to_string());
        let program = program::load(Path::new("r.rules"), &mut read).unwrap();
        assert_eq!(source_pattern(&program).unwrap().as_deref(), Some("~/Downloads/bank*.csv"));
    }

    #[test]
    fn newest_first_files_are_reversed() {
        let out = print(
            "2026-01-02,b,1\n2026-01-02,a,1\n2026-01-01,z,1\n",
            "fields date, description, amount\naccount1 x\n",
        );
        let order: Vec<&str> = out.lines().filter(|l| !l.starts_with(' ')).collect();
        assert_eq!(order, vec!["2026-01-01 z", "2026-01-02 a", "2026-01-02 b"]);
    }
}
