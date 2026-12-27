//! A tracker's unit as a declared commodity.
//!
//! hledger takes `12 mi` without a `commodity mi` directive; only `hledger
//! check commodities` (and `-s`) complains, and an undeclared unit shows
//! with whatever style its first amount had. So Reporter never declares
//! one silently: [`missing_commodity`] says when a unit has no directive,
//! [`super::log`] and [`super::save_as_tracker`] report it, and
//! [`declare_commodity`] writes the directive when the user says yes.
//!
//! "Declared" means a `commodity` directive names it (with a style or
//! symbol-only, `commodity mi`), a `D` directive does, or a commodity alias
//! is it. Core's [`Journal`] doesn't record a symbol-only directive, so the
//! journal files' own lines are read too.
//!
//! The directive is `commodity 1.0 mi` in the style amounts of that
//! commodity already have, with as many decimal places as the books already
//! use (hledger rounds display to the declared places), and at least one
//! (hledger 2 refuses a directive without a decimal mark), two for a
//! currency symbol (`commodity $1.00`). It goes
//! after the last `commodity` directive of the first journal file that has
//! one, else just above the tracker's `account` directive, else at the end
//! of the main journal.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::edit::{JournalEditor, render_amount};
use ledgeline_core::model::Journal;
use ledgeline_core::parse::{ParsedJournal, commodity_directive_symbol, parse_journal_in};
use ledgeline_core::time::TimeFormat;
use ledgeline_core::vault::{Vault, VaultError, VaultPath};

use super::TrackError;
use super::entry::{Outside, amount_in};

/// Every commodity `parsed` declares.
#[must_use]
pub fn declared_commodities(parsed: &ParsedJournal) -> BTreeSet<String> {
    declared_in(
        &parsed.journal,
        parsed
            .sources
            .iter()
            .filter(|s| s.time_format.is_none())
            .filter_map(|s| s.read.as_ref().map(|(text, _)| text.as_str())),
    )
}

/// `unit`, when it is a commodity `parsed` doesn't declare; `None` for no
/// unit (a bare number) or a declared one.
#[must_use]
pub fn missing_commodity(parsed: &ParsedJournal, unit: Option<&str>) -> Option<String> {
    let unit = unit.filter(|u| !u.is_empty())?;
    (!declared_commodities(parsed).contains(unit)).then(|| unit.to_string())
}

/// The commodities the journal's data and its files' `commodity` lines
/// declare.
fn declared_in<'a>(journal: &Journal, texts: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let mut declared: BTreeSet<String> = journal
        .commodity_styles
        .iter()
        .map(|(c, _)| c.0.clone())
        .chain(journal.commodity_tags.iter().map(|(c, _)| c.0.clone()))
        .chain(journal.default_commodity.iter().map(|c| c.0.clone()))
        .chain(
            journal
                .commodity_aliases
                .iter()
                .flat_map(|a| [a.commodity.0.clone(), a.symbol.clone()]),
        )
        .collect();
    for text in texts {
        let lines: Vec<&str> = text.lines().collect();
        declared.extend(
            commodity_lines(&lines)
                .filter_map(|at| commodity_directive_symbol(lines[at]))
                .map(|c| c.0),
        );
    }
    declared
}

fn is_commodity_line(line: &str) -> bool {
    line.strip_prefix("commodity")
        .is_some_and(|rest| rest.starts_with([' ', '\t']))
}

/// The indices of `lines` that are `commodity` directives: outside every
/// `comment` … `end comment` block, which hledger skips (one with no
/// `end comment` runs to the end of the file, as in hledger).
fn commodity_lines<'a>(lines: &'a [&'a str]) -> impl Iterator<Item = usize> + 'a {
    let mut in_block = false;
    lines.iter().enumerate().filter_map(move |(at, line)| {
        if in_block {
            in_block = line.trim() != "end comment";
            return None;
        }
        if line.split_whitespace().next() == Some("comment") && !line.starts_with([' ', '\t']) {
            in_block = true;
            return None;
        }
        is_commodity_line(line).then_some(at)
    })
}

/// The journal-format files of the editor's journal and their texts
/// (unreadable ones left out: this only informs).
pub(crate) fn editor_texts(editor: &mut JournalEditor) -> Vec<(VaultPath, String)> {
    let paths: Vec<VaultPath> = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .filter(|path| TimeFormat::of_path(path.as_str()).is_none())
        .collect();
    paths
        .into_iter()
        .filter_map(|path| editor.source_text(&path).ok().map(|text| (path, text)))
        .collect()
}

/// `unit` when the editor's journal doesn't declare it.
pub(crate) fn missing_in_editor(editor: &mut JournalEditor, unit: Option<&str>) -> Option<String> {
    let unit = unit.filter(|u| !u.is_empty())?;
    // The parsed journal usually answers; only a symbol-only directive needs
    // the files' text (a big price file's too), copied to be read.
    if declared_in(editor.journal(), std::iter::empty()).contains(unit) {
        return None;
    }
    let texts = editor_texts(editor);
    let declared = declared_in(editor.journal(), texts.iter().map(|(_, t)| t.as_str()));
    (!declared.contains(unit)).then(|| unit.to_string())
}

/// What [`declare_commodity`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommodityDeclared {
    /// The file written (the main journal when nothing changed).
    pub file: VaultPath,
    /// The directive (empty when the commodity was already declared).
    pub line: String,
    /// Whether anything was written.
    pub changed: bool,
}

/// Add a `commodity` directive for `unit` (see the [module docs](self) for
/// its spelling and place); `near_account` is the tracker whose `account`
/// directive it may go above. Nothing is written when `unit` is already
/// declared.
///
/// # Errors
/// [`TrackError::Invalid`] for an empty unit or a directive that would not
/// read back as declaring it; [`TrackError::Outside`] when the file is
/// outside the folder and `outside` refuses; [`TrackError::Changed`] and
/// [`TrackError::Write`]. Nothing is written on any error.
pub fn declare_commodity(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    unit: &str,
    near_account: Option<&str>,
    outside: Outside,
) -> Result<CommodityDeclared, TrackError> {
    let unit = unit.trim();
    if unit.is_empty() || unit.contains(['\n', '\r', ';']) {
        return Err(TrackError::Invalid(format!(
            "`{unit}` can't be a commodity"
        )));
    }
    let mut editor = JournalEditor::open_in(Arc::clone(&vault), main.clone())?;
    let texts = editor_texts(&mut editor);
    let journal = Arc::clone(editor.journal());
    if declared_in(&journal, texts.iter().map(|(_, t)| t.as_str())).contains(unit) {
        return Ok(CommodityDeclared {
            file: main.clone(),
            line: String::new(),
            changed: false,
        });
    }
    let line = directive(&journal, unit);

    // After the last `commodity` directive (and its indented lines) of the
    // first journal file with one.
    let after_directives = texts.iter().find_map(|(path, text)| {
        let lines: Vec<&str> = text.lines().collect();
        let last = commodity_lines(&lines).last()?;
        let end = (last + 1..lines.len())
            .take_while(|&at| lines[at].starts_with([' ', '\t']) && !lines[at].trim().is_empty())
            .last()
            .unwrap_or(last);
        Some((path.clone(), end + 1))
    });
    // Else just above the tracker's `account` directive.
    let above_account = || {
        let declaration = journal
            .accounts
            .iter()
            .find(|d| Some(d.name.0.as_str()) == near_account)?;
        let path = editor.source_path(&declaration.source_file)?;
        Some((path, (declaration.position.line as usize).saturating_sub(1)))
    };
    let (file, at_line) = match after_directives.or_else(above_account) {
        Some(found) => found,
        None => {
            let lines = texts
                .iter()
                .find(|(path, _)| path == main)
                .map_or(0, |(_, text)| text.lines().count());
            (main.clone(), lines)
        }
    };
    if outside == Outside::Refuse && editor.is_outside_folder(&file) {
        return Err(TrackError::Outside(file.to_string()));
    }
    let text = editor.source_text(&file)?;
    let revision = editor
        .file_revision(&file)
        .cloned()
        .ok_or(TrackError::Changed)?;
    let new_text = insert_line(&text, at_line, &line);

    // The journal must read the same, plus the declaration.
    let overrides = HashMap::from([(file.clone(), new_text.clone())]);
    let reparsed = parse_journal_in(&*vault, main, &overrides).map_err(|e| {
        TrackError::Invalid(format!("`{line}` would make the journal unreadable: {e}"))
    })?;
    let declared_now = declared_in(
        &reparsed.journal,
        texts.iter().map(|(path, t)| {
            if *path == file {
                new_text.as_str()
            } else {
                t.as_str()
            }
        }),
    );
    if reparsed.journal.transactions.len() != journal.transactions.len()
        || !declared_now.contains(unit)
    {
        return Err(TrackError::Invalid(format!(
            "`{line}` would not read back as declaring {unit}; nothing was written"
        )));
    }
    vault
        .replace(&file, new_text.as_bytes(), &revision)
        .map_err(|error| match error {
            VaultError::Changed { .. } => TrackError::Changed,
            other => TrackError::Write {
                path: file.to_string(),
                message: std::io::Error::from(other.kind()).to_string(),
            },
        })?;
    Ok(CommodityDeclared {
        file,
        line,
        changed: true,
    })
}

/// `commodity 1.0 mi`, `commodity $1.00`: one unit in the style the
/// journal writes the commodity in, with the places described in the
/// [module docs](self).
fn directive(journal: &Journal, unit: &str) -> String {
    let symbol = {
        let mut chars = unit.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_alphanumeric())
    };
    let seen = journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .flat_map(|p| &p.amounts)
        .filter(|a| a.commodity.0 == unit)
        .map(|a| a.style.precision.max(a.quantity.places))
        .max();
    let floor = if symbol { 2 } else { 1 };
    let places = seen.unwrap_or(0).clamp(floor, 10);
    let one = Dec::new(10_i128.pow(places), places);
    format!(
        "commodity {}",
        render_amount(&amount_in(journal, Some(unit), one))
    )
}

/// `text` with `line` inserted before 0-based line `at` (at the end when
/// `at` is past it), in the file's line ending; appended after a blank line
/// when it goes at the end of a non-empty file.
fn insert_line(text: &str, at: usize, line: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if at >= lines.len() {
        let separator = match (text.is_empty(), text.ends_with('\n')) {
            (true, _) => "",
            (false, true) => newline,
            (false, false) => "\n\n",
        };
        return format!("{text}{separator}{line}{newline}");
    }
    let mut out = String::with_capacity(text.len() + line.len() + 2);
    for (index, existing) in lines.iter().enumerate() {
        if index == at {
            out.push_str(line);
            out.push_str(newline);
        }
        out.push_str(existing);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_keeps_every_other_byte() {
        assert_eq!(insert_line("a\nb\n", 1, "x"), "a\nx\nb\n");
        assert_eq!(insert_line("a\nb\n", 9, "x"), "a\nb\n\nx\n");
        assert_eq!(insert_line("a\r\nb\r\n", 0, "x"), "x\r\na\r\nb\r\n");
        assert_eq!(insert_line("", 0, "x"), "x\n");
    }

    #[test]
    fn commodity_lines_in_a_comment_block_are_not_directives() {
        let text = "commodity 1.0 kg\n    format 1.0 kg\ncomment\ncommodity 1.0 mi\nend comment\n\
                    2026-01-01 x\n    a  1 kg\n    b\ncomment\ncommodity 1.0 km\n";
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(commodity_lines(&lines).collect::<Vec<_>>(), vec![0]);
    }
}
