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
pub mod each_row;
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
    /// The same place, when it is a line of a rules file.
    pub at: Option<Loc>,
    /// The 1-based line of the data that is not valid CSV, for data that
    /// could not be split into records.
    pub data_line: Option<usize>,
    /// The data record it happened on: its 1-based number and line.
    pub record: Option<(usize, usize)>,
    /// What went wrong.
    pub message: String,
    /// The rules use something this engine doesn't run (a construct whose
    /// meaning it doesn't reproduce exactly, like `timezone` or a regular
    /// expression feature), as opposed to rules or data hledger would refuse
    /// too. A desktop app can hand such a file to hledger instead.
    pub unsupported: bool,
}

impl ExecError {
    /// An error at a line of a rules file.
    pub fn at_rule(at: &Loc, message: impl Into<String>) -> Self {
        Self {
            rule: Some(at.to_string()),
            at: Some(at.clone()),
            data_line: None,
            record: None,
            message: message.into(),
            unsupported: false,
        }
    }

    /// An error about a whole file.
    pub fn at_file(path: &Path, message: impl Into<String>) -> Self {
        Self {
            rule: Some(path.display().to_string()),
            at: None,
            data_line: None,
            record: None,
            message: message.into(),
            unsupported: false,
        }
    }

    /// An error with no rule to point at.
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            rule: None,
            at: None,
            data_line: None,
            record: None,
            message: message.into(),
            unsupported: false,
        }
    }

    /// This error, marked as a construct the engine doesn't run
    /// ([`ExecError::unsupported`]).
    #[must_use]
    pub fn unsupported(mut self) -> Self {
        self.unsupported = true;
        self
    }

    /// This error, marked unsupported when `unsupported` is true.
    #[must_use]
    pub fn unsupported_if(self, unsupported: bool) -> Self {
        if unsupported {
            self.unsupported()
        } else {
            self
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
    /// The data line after its last record's last line (a `merge` rule joins
    /// several).
    pub end: usize,
    /// Its date, `YYYY-MM-DD`.
    pub date: String,
    /// Its `.seen` key, when the rules use `dedup uid` or `dedup record`.
    pub key: Option<String>,
}

/// The result of a conversion.
#[derive(Debug, Clone)]
pub struct Conversion {
    /// The transactions, in hledger's order, as hledger 2 reads them with
    /// `--ignore-lots` ([`crate::lots::ignoring_lots`]), as an import does.
    pub journal: Journal,
    /// Where each transaction came from, in the same order.
    pub origins: Vec<Origin>,
    /// How the rules detect records already imported.
    pub dedup: Dedup,
    /// What hledger warns about while reading these rules and data, without
    /// its `Warning: FILE:` prefix.
    pub warnings: Vec<String>,
}

/// The rules' `dedup` choice, as far as state files go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dedup {
    /// `.latest.NAME`: overlap detection by date (the default).
    Date,
    /// `.seen.NAME`: keys from `dedup uid` or `dedup record`
    /// ([`Origin::key`]).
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
    let bytes =
        std::fs::read(csv).map_err(|e| ExecError::at_file(csv, format!("can't read it: {e}")))?;
    convert(csv, &bytes, rules, &mut |path: &Path| {
        std::fs::read_to_string(path)
    })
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
    let generated = generate(program, csv, bytes, ',')?;
    let source_name = generated_name(csv);
    let journal = match crate::parse::parse_journal(&generated.text(), &source_name) {
        Ok(journal) => journal,
        Err(error) => return Err(generated.locate(&source_name, &error.to_string())),
    };
    let Generated {
        entries,
        dedup,
        warnings,
        ..
    } = generated;
    // The journal parser reports an unbalanced entry rather than refusing
    // the file; hledger refuses CSV data that makes one.
    let unbalanced = crate::parse::check_transaction_balances(&journal)
        .map_err(|e| ExecError::plain(e.to_string()))?;
    if let Some(problem) = unbalanced.first()
        && let Some((entry, origin)) = entries.get(problem.transaction_index)
    {
        return Err(ExecError::plain(format!(
            "the transaction generated from this record is unbalanced: {}\n{}",
            problem.message(),
            entry.text.trim_end()
        ))
        .on_record(origin.record, origin.line));
    }
    // The entries as an import reads them: hledger 2 with `--ignore-lots`.
    let journal = crate::lots::ignoring_lots(&journal);
    Ok(Conversion {
        journal,
        origins: entries.into_iter().map(|(_, origin)| origin).collect(),
        dedup,
        warnings,
    })
}

/// The journal text a data file's records become, before it is read back.
pub struct Generated {
    /// Each entry and where it came from, in hledger's order.
    pub entries: Vec<(build::Entry, Origin)>,
    /// What precedes them: the rules' `decimal-mark` as a directive, so the
    /// amounts read as the rules say.
    pub header: String,
    /// See [`Conversion::dedup`].
    pub dedup: Dedup,
    /// See [`Conversion::warnings`].
    pub warnings: Vec<String>,
}

impl Generated {
    /// The entries as one journal's text, in order.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = self.header.clone();
        for (entry, _) in &self.entries {
            text.push_str(&entry.text);
            text.push('\n');
        }
        text
    }

    /// The error a failed parse of [`Self::text`] comes to: each entry is
    /// tried on its own to find the record behind it. An entry that only
    /// fails alongside the others (a balance assignment, say) is reported
    /// without one.
    #[must_use]
    pub fn locate(&self, name: &str, message: &str) -> ExecError {
        for (entry, origin) in &self.entries {
            let text = format!("{}{}", self.header, entry.text);
            if let Err(error) = crate::parse::parse_journal(&text, name) {
                return ExecError::plain(format!(
                    "the transaction generated from this record is not valid: {error}\n{}",
                    entry.text.trim_end()
                ))
                .on_record(origin.record, origin.line);
            }
        }
        ExecError::plain(format!(
            "the generated transactions are not valid: {message}"
        ))
    }
}

/// Run the rules over the data, up to the journal text it becomes.
/// `separator` applies when neither the rules nor the file's extension
/// (`.ssv`, `.tsv`) names one: a comma, or what an `include`'s `ssv:` or
/// `tsv:` prefix says.
///
/// # Errors
///
/// As [`convert_file`].
pub fn generate(
    program: &Program,
    csv: &Path,
    bytes: &[u8],
    separator: char,
) -> Result<Generated, ExecError> {
    let data_name = csv.display().to_string();
    let text = reader::decode(bytes, program.settings.encoding.as_deref())
        .map_err(|e| ExecError::at_file(csv, e.message).unsupported_if(e.unsupported))?;
    let separator =
        program
            .settings
            .separator
            .unwrap_or_else(|| match reader::separator_for(&data_name) {
                ',' => separator,
                named => named,
            });
    let records =
        reader::records(&text, separator, program.settings.skip.unwrap_or(0)).map_err(|e| {
            ExecError {
                data_line: Some(e.line),
                ..ExecError::at_file(csv, format!("line {}: {}", e.line, e.message))
            }
        })?;
    let date = match &program.settings.date_format {
        Some((format, at)) => {
            // hledger's strptime knows more directives than this reader; it
            // decides about the ones refused here.
            Some(
                dates::DateFormat::compile(format)
                    .map_err(|m| ExecError::at_rule(at, m).unsupported())?,
            )
        }
        None => None,
    };
    let formats = eval::Formats {
        date,
        decimal_mark: program.settings.decimal_mark,
    };
    let groups = eval::groups(program, &formats, &records)?;

    let keyed = matches!(
        &program.settings.dedup,
        Some((DedupMode::Uid(_) | DedupMode::Record, _))
    );
    let mut entries = Vec::with_capacity(groups.len());
    for group in &groups {
        let line = group.rows[0].line;
        let wrap = |e: ExecError| e.on_record(group.number, line);
        // hledger refuses a record it converts (not one an `if` rule skips)
        // with a single field, whatever the rules read from it.
        if group.rows.iter().any(|row| row.fields.len() < 2) {
            return Err(wrap(ExecError::plain(
                "this CSV record has less than two fields; perhaps the separator is wrong (it \
                 can be set with a `separator` rule)",
            )));
        }
        let mut values = eval::Values::new(program, &formats, group).map_err(wrap)?;
        let entry = build::entry(program, &formats, &mut values).map_err(wrap)?;
        let key = if keyed {
            let rendered = match &program.settings.dedup {
                Some((DedupMode::Uid(template), at)) => {
                    dedup::uid_key(&values.render(template, at).map_err(wrap)?)
                }
                _ => String::new(),
            };
            // `dedup record`, and a `dedup uid` template that comes out
            // empty, key the record by a hash of its values, as hledger does.
            Some(if rendered.is_empty() {
                dedup::record_key(group.rows.iter().map(|row| row.fields.as_slice()))
            } else {
                rendered
            })
        } else {
            None
        };
        entries.push((
            entry,
            Origin {
                record: group.number,
                line,
                end: group.rows.last().map_or(line, |row| row.end),
                date: String::new(),
                key,
            },
        ));
    }
    for (entry, origin) in &mut entries {
        origin.date.clone_from(&entry.date);
    }
    let mut warnings = Vec::new();
    let semicolons = entries.iter().filter(|(e, _)| e.replaced_semicolon).count();
    if semicolons > 0 {
        warnings.push(format!(
            "replaced ';' with '.,' in {semicolons} description(s), since journal format can't \
             represent it"
        ));
    }
    let parens = entries.iter().filter(|(e, _)| e.replaced_paren).count();
    if parens > 0 {
        warnings.push(format!(
            "replaced ')' with ']' in {parens} code(s), since journal format can't represent it"
        ));
    }
    warnings.extend(program.warnings.iter().cloned());
    warnings.extend(unused_rows(program, &groups));
    order(program, &mut entries);

    let header = program
        .settings
        .decimal_mark
        .map(|mark| format!("decimal-mark {mark}\n\n"))
        .unwrap_or_default();
    let dedup = match &program.settings.dedup {
        None | Some((DedupMode::Date, _)) => Dedup::Date,
        Some((DedupMode::Uid(_) | DedupMode::Record, _)) => Dedup::Uid,
        Some((DedupMode::None, _)) => Dedup::None,
    };
    Ok(Generated {
        entries,
        header,
        dedup,
        warnings,
    })
}

/// hledger's warning when `merge by` or `merge while` joined more rows than
/// the rules read, without an `each row` block to read them: once, for the
/// first such record, counting the others.
fn unused_rows(program: &Program, groups: &[eval::Group<'_>]) -> Option<String> {
    if program.each_row.is_some() {
        return None;
    }
    let last = program.last_row_read();
    let mut unused = groups.iter().filter_map(|group| {
        let written = group.merge.and_then(program::Merge::variable)?;
        (group.rows.len() > last).then_some((group.rows.len(), written))
    });
    let (rows, written) = unused.next()?;
    let others = match unused.count() {
        0 => String::new(),
        1 => " (here and in 1 other record)".to_string(),
        n => format!(" (here and in {n} other records)"),
    };
    let read = if last == 1 {
        "row 1".to_string()
    } else {
        format!("rows 1 to {last}")
    };
    Some(format!(
        "merge {written} joined {rows} rows here, but the rules use only {read}, so the others \
         are ignored{others}.\nTo use them, refer to their fields with a row number (eg \
         %FIELD_{}), or make postings from every row with an each row block.",
        last + 1
    ))
}

/// The name the generated journal is parsed under: the data file's, so
/// positions and messages point at it.
fn generated_name(csv: &Path) -> String {
    let name = csv
        .file_name()
        .map_or_else(|| PathBuf::from("data.csv"), PathBuf::from);
    name.display().to_string()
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
    pub(crate) fn run(
        csv: &str,
        rules: &str,
        others: &[(&str, &str)],
    ) -> Result<Conversion, ExecError> {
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
                files.get(path).cloned().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "no such file")
                })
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
                    .map(|a| {
                        format!(
                            "{}{}",
                            a.commodity.0,
                            crate::display::format_dec(a.quantity, &a.style, a.quantity.places)
                        )
                    })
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
        assert!(
            text.starts_with("data.csv.rules:1: could not parse \"not a date\""),
            "{text}"
        );
        assert!(text.ends_with("(CSV record 2, line 2)"), "{text}");
    }

    #[test]
    fn source_commands_are_refused() {
        let mut read = |_: &Path| Ok("source x.csv | sort\ndate %1\n".to_string());
        let program = program::load(Path::new("r.rules"), &mut read).unwrap();
        assert!(source_pattern(&program).is_err());
        let mut read = |_: &Path| Ok("source ~/Downloads/bank*.csv\ndate %1\n".to_string());
        let program = program::load(Path::new("r.rules"), &mut read).unwrap();
        assert_eq!(
            source_pattern(&program).unwrap().as_deref(),
            Some("~/Downloads/bank*.csv")
        );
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

    // Each expectation below is what hledger 2 prints for the same files.

    fn print_with(csv: &str, rules: &str, others: &[(&str, &str)]) -> String {
        let conversion = run(csv, rules, others).unwrap_or_else(|e| panic!("{e}"));
        let mut out = String::new();
        for txn in &conversion.journal.transactions {
            out.push_str(&txn.date);
            if let Some(date2) = &txn.date2 {
                out.push_str(&format!("={date2}"));
            }
            out.push_str(&format!(" {}", txn.description));
            if !txn.comment.is_empty() {
                out.push_str(&format!(" ; {}", txn.comment.trim()));
            }
            out.push('\n');
            for posting in &txn.postings {
                let amounts: Vec<String> = posting
                    .amounts
                    .iter()
                    .map(|a| {
                        let number =
                            crate::display::format_dec(a.quantity, &a.style, a.quantity.places);
                        match (a.commodity.0.as_str(), a.style.side) {
                            ("", _) => number,
                            (c, crate::model::CommoditySide::Left) => format!("{c}{number}"),
                            (c, crate::model::CommoditySide::Right) => format!("{number} {c}"),
                        }
                    })
                    .collect();
                let assertion = posting
                    .balance_assertion
                    .as_ref()
                    .map(|b| format!(" = {}", b.amount.quantity.mantissa))
                    .unwrap_or_default();
                out.push_str(
                    &format!(
                        "  {} {}{assertion}\n",
                        posting.account.0,
                        amounts.join(", ")
                    )
                    .replace(" \n", "\n"),
                );
            }
        }
        out
    }

    #[test]
    fn if_rules_or_and_and_not() {
        let out = print_with(
            "2026-01-01,Coffee shop,-3\n2026-01-02,Tea house,-2\n2026-01-03,Tea house,-9\n2026-01-04,Rent,-500\n",
            "fields date, description, amount\naccount1 assets:bank\nif Coffee\n account2 expenses:coffee\n\
             if %description Tea\n& %amount -2\n account2 expenses:tea\nif ! %description Rent\n comment not rent\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-01-01 Coffee shop ; not rent\n  assets:bank -3\n  expenses:coffee 3\n\
             2026-01-02 Tea house ; not rent\n  assets:bank -2\n  expenses:tea 2\n\
             2026-01-03 Tea house ; not rent\n  assets:bank -9\n  expenses:unknown 9\n\
             2026-01-04 Rent\n  assets:bank -500\n  expenses:unknown 500\n"
        );
    }

    #[test]
    fn if_tables_and_match_groups() {
        let out = print_with(
            "2026-01-01,Grocery store,-30\n2026-01-02,Gas station,-40\n",
            "fields date, description, amount\naccount1 assets:bank\nif,account2,description\n\
             %description (gro)cery,expenses:\\1,shop \\1\n%description gas,expenses:fuel,\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-01-01 shop Gro\n  assets:bank -30\n  expenses:Gro 30\n\
             2026-01-02 Gas station\n  assets:bank -40\n  expenses:fuel 40\n"
        );
    }

    #[test]
    fn skip_and_end_in_if_rules() {
        let out = print_with(
            "title\n2026-01-01,a,1\nSUBTOTAL,x,1\n2026-01-02,b,2\nEND,,\n2026-01-03,c,3\n",
            "skip 1\nfields date, description, amount\naccount1 assets:bank\nif ^SUBTOTAL\n skip\nif ^END\n end\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-01-01 a\n  assets:bank 1\n  income:unknown -1\n2026-01-02 b\n  assets:bank 2\n  income:unknown -2\n"
        );
    }

    #[test]
    fn merged_records_and_their_fields() {
        let out = print_with(
            "2026-09-02,CONVERT,-100.00,USD\n2026-09-02,CONVERT,90.00,EUR\n2026-09-03,PAY,-5.00,USD\n",
            "fields date, type, amt, cur\ndescription %type\naccount1 assets:%cur\namount1 %amt %cur\n\
             if %type CONVERT\n merge 1\n account2 assets:%cur_2\n amount2 %amt_2 %cur_2\nif %type PAY\n account2 expenses:misc\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-09-02 CONVERT\n  assets:USD -100.00 USD\n  assets:EUR 90.00 EUR\n\
             2026-09-03 PAY\n  assets:USD -5.00 USD\n  expenses:misc 5.00 USD\n"
        );
    }

    #[test]
    fn yearless_dates_and_date2() {
        let out = print_with(
            "15/03,Shop,1.50,20/03\n02/12,Other,2,\n",
            "fields d, description, amount, d2\ndate-format %d/%m\ndate %d\naccount1 a\nif Shop\n date2 %d2\n",
            &[],
        );
        assert_eq!(
            out,
            "1970-03-15=1970-03-20 Shop\n  a 1.50\n  income:unknown -1.50\n1970-12-02 Other\n  a 2\n  income:unknown -2\n"
        );
        // An assigned date2 that is empty is an error.
        let error = run(
            "15/03,Shop,1,\n",
            "fields d, description, amount, d2\ndate-format %d/%m\ndate %d\ndate2 %d2\n",
            &[],
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("could not parse \"\" as a date"),
            "{error}"
        );
    }

    #[test]
    fn includes_and_field_references() {
        let out = print_with(
            "2026-01-01,a,1\n",
            "include common.rules\naccount1 assets:%desc\n",
            &[(
                "common.rules",
                "fields date, desc, amount\ndescription <%desc> %(desc)x %{upper(%desc)}\n",
            )],
        );
        assert_eq!(
            out,
            "2026-01-01 <a> ax A\n  assets:a 1\n  income:unknown -1\n"
        );
    }

    #[test]
    fn newest_first_and_intra_day_reversed() {
        let out = print_with(
            "2026-01-02,b2,1\n2026-01-02,b1,1\n2026-01-01,a2,1\n2026-01-01,a1,1\n",
            "fields date, description, amount\nnewest-first\nintra-day-reversed\naccount1 a\n",
            &[],
        );
        let order: Vec<&str> = out.lines().filter(|l| !l.starts_with(' ')).collect();
        assert_eq!(
            order,
            vec![
                "2026-01-01 a2",
                "2026-01-01 a1",
                "2026-01-02 b2",
                "2026-01-02 b1"
            ]
        );
    }

    #[test]
    fn balance_assertions_and_currency() {
        let conversion = run(
            "2026-01-01,a,10,110\n2026-01-02,b,-5,\n",
            "fields date, description, amount, balance\nbalance-type ==\ncurrency $\naccount1 assets:bank\naccount2 income:x\n",
            &[],
        )
        .unwrap();
        let first = &conversion.journal.transactions[0].postings[0];
        let assertion = first.balance_assertion.as_ref().expect("an assertion");
        assert_eq!(assertion.amount.commodity.0, "$");
        assert_eq!(assertion.amount.quantity, crate::Dec::new(110, 0));
        assert!(assertion.total);
        assert!(
            conversion.journal.transactions[1].postings[0]
                .balance_assertion
                .is_none()
        );
    }

    #[test]
    fn amount_expressions_take_the_currency() {
        let out = print_with(
            "2026-01-01,a,800.00\n",
            "fields date, description, amt\namount1 %amt * 0.05\ncurrency EUR\naccount1 a\naccount2 b\n",
            &[],
        );
        assert_eq!(out, "2026-01-01 a\n  a EUR40.00\n  b EUR-40.00\n");
    }

    #[test]
    fn amount_in_and_out() {
        let out = print_with(
            "2026-01-01,a,,5\n2026-01-02,b,(7),\n2026-01-03,c,--3,\n",
            "fields date, description, amount-in, amount-out\naccount1 a\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-01-01 a\n  a -5\n  expenses:unknown 5\n2026-01-02 b\n  a -7\n  expenses:unknown 7\n\
             2026-01-03 c\n  a 3\n  income:unknown -3\n"
        );
        let error = run(
            "2026-01-01,a,2,5\n",
            "fields date, description, amount-in, amount-out\naccount1 a\n",
            &[],
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("more than one non-zero amount"),
            "{error}"
        );
    }

    #[test]
    fn dedup_uid_keys() {
        let conversion = run(
            "x1,2026-01-01,a,1\n\" x2\n\",2026-01-02,b,1\n",
            "fields id, date, description, amount\naccount1 a\ndedup uid %id\n",
            &[],
        )
        .unwrap();
        assert_eq!(conversion.dedup, Dedup::Uid);
        let keys: Vec<Option<&str>> = conversion
            .origins
            .iter()
            .map(|o| o.key.as_deref())
            .collect();
        assert_eq!(keys, vec![Some("x1"), Some("x2")]);
    }

    #[test]
    fn a_merge_key_that_reads_an_hledger_field_is_refused_as_unsupported() {
        let rules = "fields id, date, amt\nmerge by %{description}\naccount1 a\n";
        let error = run("1,2026-01-01,5\n", rules, &[]).unwrap_err();
        assert!(error.unsupported, "{error}");
        assert!(error.to_string().starts_with("data.csv.rules:"), "{error}");
    }

    #[test]
    fn each_row_references_read_the_posting_s_own_fields() {
        // A default's `%{amount}` is each posting's amount; a posting's own
        // `%{comment}` is the default it replaces.
        let rules = "fields id, date, net\neach row\n amount %net\n comment order:%id, amount %{amount}\n \
             posting\n  account income:sales\n  amount -%{amount}\n  comment %{comment}, sales\n \
             posting\n  account assets:receivable\n";
        assert_eq!(
            print_with("1,2026-01-01,100\n", rules, &[]),
            "2026-01-01 \n  income:sales -100\n  assets:receivable 100\n"
        );
        assert_eq!(
            posting_comments("1,2026-01-01,100\n", rules),
            ["order:1, amount -100, sales", "order:1, amount 100"]
        );
    }

    fn posting_comments(csv: &str, rules: &str) -> Vec<String> {
        let conversion = run(csv, rules, &[]).unwrap_or_else(|e| panic!("{e}"));
        conversion.journal.transactions[0]
            .postings
            .iter()
            .map(|p| p.comment.trim().to_string())
            .collect()
    }

    #[test]
    fn each_row_reads_the_top_level_currency_for_its_row() {
        let csv = "1,2026-01-01,a,10,USD\n1,2026-01-01,b,-9,EUR\n";
        let rules = "fields id, date, acct, amt, cur\nmerge by %id\ncurrency %cur\neach row\n \
             account %acct\n amount %amt\n comment from %{currency}\n";
        assert_eq!(
            print_with(csv, rules, &[]),
            "2026-01-01 \n  a USD10\n  b EUR-9\n"
        );
        assert_eq!(posting_comments(csv, rules), ["from USD", "from EUR"]);
    }

    #[test]
    fn a_posting_block_reads_the_match_groups_of_the_if_around_it() {
        let out = print_with(
            "1,2026-01-01,food,3\n",
            "fields id, date, cat, amt\neach row\n if %cat ^(food|travel)$\n  posting\n   \
             account expenses:\\1\n   amount %amt\n posting\n  account assets:cash\n  amount -%amt\n",
            &[],
        );
        assert_eq!(out, "2026-01-01 \n  expenses:food 3\n  assets:cash -3\n");
    }

    #[test]
    fn with_each_row_the_unnumbered_amounts_are_the_block_s() {
        // A `fields` list just names the column ...
        let out = print_with(
            "1,2026-01-01,assets:cash,10\n1,2026-01-01,income:job,-10\n",
            "fields id, date, account, amount\nmerge by %id\neach row\n account %account\n \
             amount %amount\n",
            &[],
        );
        assert_eq!(out, "2026-01-01 \n  assets:cash 10\n  income:job -10\n");
        // ... and a rule outside the block is an error at the first one.
        let error = run(
            "1,2026-01-01,a,10\n",
            "fields id, date, acct, amt\nif %amt ^-\n amount-out %amt\nbalance %amt\neach row\n \
             account %acct\n amount %amt\n",
            &[],
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with("data.csv.rules:3:"), "{message}");
        assert!(
            message.contains("amount-out can't be used outside the each row block")
                && message.contains("a numbered name like amount1-out"),
            "{message}"
        );
    }

    #[test]
    fn each_with_anything_after_it_in_an_if_rule_is_misplaced() {
        let error = run(
            "1,2026-01-01,x\n",
            "fields id, date, x\nif %date .\n each rows\n",
            &[],
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("each row must be at top level"),
            "{error}"
        );
    }

    /// hledger's own error tests for the merge and each row rules
    /// (hledger/test/errors/csv{eachrowfield,mergedrecord,mergevalue}.test).
    #[test]
    fn hledger_s_merge_and_each_row_error_tests_fail_here_too() {
        let header = "#!/usr/bin/env -S hledger check -f \n# See rules.\n";
        let cases = [
            (
                header.to_string(),
                "skip 2\nfields date, amount\neach row\n description %date\n",
                "description can't be used in an each row block",
            ),
            (
                format!("{header}1001,,\n,2026-01-05,1\n"),
                "skip 2\nfields id, date, amount\nmerge while %id ^$\n",
                "could not parse \"\" as a date",
            ),
            (
                header.to_string(),
                "skip 2\nfields date, amount\nmerge by date\n",
                "merge by should be followed by CSV field references (%name or %{...}) \
                 separated by spaces, not: date",
            ),
        ];
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|(csv, rules, expected)| match run(csv, rules, &[]) {
                Err(error) if error.to_string().contains(expected) => None,
                Err(error) => Some(format!("{rules:?}: {error}")),
                Ok(_) => Some(format!("{rules:?}: converted")),
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn rows_a_variable_merge_joins_and_nothing_reads_are_warned_about_once() {
        let csv = "1,2026-01-01,a,1\n1,2026-01-01,b,-1\n1,2026-01-01,c,5\n\
                   2,2026-01-02,a,1\n2,2026-01-02,b,-1\n2,2026-01-02,c,5\n";
        let rules = "fields id, date, acct, amt\nmerge by %id\naccount1 %acct\namount1 %amt\n\
                     account2 %acct_2\namount2 %{concat(%amt_2)}\n";
        let warnings = run(csv, rules, &[]).unwrap().warnings;
        assert_eq!(
            warnings,
            vec![
                "merge by %id joined 3 rows here, but the rules use only rows 1 to 2, so the \
                 others are ignored (here and in 1 other record).\nTo use them, refer to their \
                 fields with a row number (eg %FIELD_3), or make postings from every row with \
                 an each row block."
                    .to_string()
            ]
        );
        // Not with `merge N`, whose count the rules chose, nor when a
        // declared name only looks like a later row's.
        let counted = "fields id, date, acct, amt\nmerge 2\naccount1 %acct\namount1 %amt\n\
                       account2 b\n";
        assert!(run(csv, counted, &[]).unwrap().warnings.is_empty());
        let declared = "fields id, date, acct, amt_3\nmerge by %id\naccount1 %acct\n\
                        amount1 %amt_3\naccount2 b\n";
        let warnings = run(csv, declared, &[]).unwrap().warnings;
        assert!(
            warnings.iter().all(|w| w.contains("rules use only row 1,")),
            "{warnings:?}"
        );
    }

    #[test]
    fn field_one_is_the_first_row() {
        let csv = "7,2026-01-01,5\n7,2026-01-01,-5\n";
        // With a merge rule or without one.
        for rules in [
            "fields id, date, amt\nmerge 1\ndescription [%id_1]\naccount1 a\namount1 %amt\naccount2 b\namount2 %amt_2\n",
            "fields id, date, amt\nmerge by %id\ndescription [%id_1]\naccount1 a\namount1 %amt\naccount2 b\namount2 %amt_2\n",
            "fields id, date, amt\ndescription [%id_1]\naccount1 a\namount1 %amt\naccount2 b\n",
        ] {
            let out = print_with(csv, rules, &[]);
            assert!(out.starts_with("2026-01-01 [7]\n"), "{rules}\n{out}");
        }
    }

    #[test]
    fn each_row_postings_follow_the_numbered_ones() {
        let out = print_with(
            "1,2026-01-01,a,3\n1,2026-01-01,b,4\n2,2026-01-02,c,5\n",
            "fields id, date, cat, amt\nmerge by %id\ndescription %id\naccount1 assets:cash\n\
             each row\n account expenses:%cat\n amount %amt\n",
            &[],
        );
        assert_eq!(
            out,
            "2026-01-01 1\n  assets:cash -7\n  expenses:a 3\n  expenses:b 4\n\
             2026-01-02 2\n  assets:cash -5\n  expenses:c 5\n"
        );
    }

    #[test]
    fn whole_record_matchers_see_commas_and_functions_take_quoted_regexes() {
        let out = print_with(
            "2026-01-01;ACME*12 a;5\n",
            "separator ;\nfields date, description, amount\naccount1 a\nif ^2026-01-01,acme\n account2 commajoined\n\
             description %{replace(%description, \"\\\\*[0-9]+\", \"\")}\n",
            &[],
        );
        assert_eq!(out, "2026-01-01 ACME a\n  a 5\n  commajoined -5\n");
    }

    /// A lot subaccount in an account rule (hledger #2882) is read as
    /// `hledger --ignore-lots` reads it, and written as `hledger import`
    /// writes it: the name, with the lot on the amount too, and the blank
    /// leg left blank.
    #[test]
    fn a_lot_subaccount_rule_reads_and_writes_as_hledger_imports_it() {
        let conversion = run(
            "2026-01-15,1.500\n",
            "fields date, cost\ndecimal-mark ,\naccount1 assets:b:{%date, %cost EUR}\n\
             amount1 2 AAA\naccount2 equity:x\n",
            &[],
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let txn = &conversion.journal.transactions[0];
        assert_eq!(txn.postings[0].account.0, "assets:b:{2026-01-15, 1500 EUR}");
        assert_eq!(txn.postings[1].amounts[0].quantity, crate::Dec::new(-2, 0));
        let text = crate::import::engine::print_text(&conversion.journal);
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            lines[..3],
            [
                "2026-01-15",
                "assets:b:{2026-01-15, 1500 EUR} 2 AAA {2026-01-15, 1500 EUR}",
                "equity:x",
            ],
            "{text}"
        );
    }
}
