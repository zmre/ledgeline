//! "Save as tracker" (plan 57 §6): an explicit user action that writes
//! `track:` (and `unit:`) onto the account's `account` directive, so an
//! inferred tracker becomes a declared one. Tags already written elsewhere
//! on the directive (its indented `;` lines) are changed where they are;
//! everything else on the line stays byte for byte. An account with no
//! directive gets one at the end of the main journal.

use std::sync::Arc;

use ledgeline_core::edit::{JournalEditor, LineEdit, upsert_tag};
use ledgeline_core::time::accounts::check_tag_value;
use ledgeline_core::time::check_account;
use ledgeline_core::vault::{Vault, VaultPath};

use super::TrackError;
use super::entry::Outside;
use super::model::{Kind, Source, Trackers};

/// What [`save_as_tracker`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    /// The file holding the directive.
    pub file: VaultPath,
    /// The directive's line as it now reads.
    pub line: String,
    /// Whether a new directive was added (else one was edited).
    pub added: bool,
    /// Whether anything changed (the tags may already say so).
    pub changed: bool,
    /// The tracker's unit when no `commodity` directive declares it, for the
    /// caller to offer [`declare_commodity`](super::declare_commodity).
    pub missing_commodity: Option<String>,
}

/// Declare `account` a `kind` tracker, in `unit` when given: set `track:`
/// and `unit:` on its first `account` directive, or add
/// `account NAME  ; track:KIND, unit:UNIT` to the main journal.
///
/// # Errors
/// [`TrackError::Invalid`] for an account name or unit that can't be
/// written; [`TrackError::Outside`] when the directive's file is outside the
/// folder and `outside` refuses; [`TrackError::Changed`] and the editor's
/// errors otherwise. Nothing is written on any error.
pub fn save_as_tracker(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    account: &str,
    kind: Kind,
    unit: Option<&str>,
    outside: Outside,
) -> Result<Declared, TrackError> {
    check_account(account).map_err(|e| TrackError::Invalid(e.to_string()))?;
    let unit = unit.map(str::trim).filter(|u| !u.is_empty());
    if let Some(unit) = unit {
        check_tag_value(unit).map_err(|e| TrackError::Invalid(e.to_string()))?;
    }
    let mut editor = JournalEditor::open_in(vault, main.clone())?;
    let declaration = editor
        .journal()
        .accounts
        .iter()
        .find(|d| d.name.0 == account)
        .map(|d| (d.source_file.clone(), d.position.line as usize));
    let wanted: Vec<(&str, &str)> = std::iter::once(("track", kind.name()))
        .chain(unit.map(|u| ("unit", u)))
        .collect();

    let declared = match declaration {
        Some((key, line)) => {
            let file = editor.source_path(&key).ok_or_else(|| {
                TrackError::Journal(format!("the file declaring {account} is not readable"))
            })?;
            if outside == Outside::Refuse && editor.is_outside_folder(&file) {
                return Err(TrackError::Outside(file.to_string()));
            }
            let text = editor.source_text(&file)?;
            let edits = directive_edits(&text, line, &wanted);
            let changed = !edits.is_empty();
            editor.edit_lines(&file, &edits)?;
            let line_text = editor
                .source_text(&file)?
                .lines()
                .nth(line.saturating_sub(1))
                .unwrap_or_default()
                .to_string();
            Declared {
                file,
                line: line_text,
                added: false,
                changed,
                missing_commodity: None,
            }
        }
        None => {
            let comment = wanted.iter().fold(String::new(), |comment, (name, value)| {
                upsert_tag(&comment, name, Some(value))
            });
            let line = format!("account {account}  ;{comment}");
            editor.append_directives(&line)?;
            Declared {
                file: editor.main().clone(),
                line,
                added: true,
                changed: true,
                missing_commodity: None,
            }
        }
    };

    let trackers = Trackers::read(editor.journal());
    let saved = trackers.get(account).is_some_and(|t| {
        t.kind == kind
            && t.source == Source::Declared
            && unit.is_none_or(|u| t.unit.as_deref() == Some(u))
    });
    if !saved {
        return Err(TrackError::Invalid(format!(
            "{account} would not read back as a {kind} tracker; nothing was written"
        )));
    }
    let unit = trackers.get(account).and_then(|t| t.unit.clone());
    let missing_commodity = super::commodity::missing_in_editor(&mut editor, unit.as_deref());
    if declared.changed {
        editor.save()?;
    }
    Ok(Declared {
        missing_commodity,
        ..declared
    })
}

/// The line edits that set each `(name, value)` on the directive at 1-based
/// `line`: on the line already carrying that tag (the directive or one of
/// its indented `;` lines), else on the directive's own line.
fn directive_edits(text: &str, line: usize, wanted: &[(&str, &str)]) -> Vec<LineEdit> {
    let lines: Vec<&str> = text.lines().collect();
    let first = line.saturating_sub(1);
    let block: Vec<usize> = std::iter::once(first)
        .chain((first + 1..lines.len()).take_while(|&at| {
            let l = lines[at];
            l.starts_with([' ', '\t']) && l.trim_start().starts_with([';', '#'])
        }))
        .collect();
    // Each line's (prefix through the comment marker, comment text).
    let split = |at: usize| -> (String, String) {
        let l = lines[at];
        if at == first {
            match comment_start(l) {
                Some(marker) => (l[..=marker].to_string(), l[marker + 1..].to_string()),
                None => (format!("{}  ;", l.trim_end()), String::new()),
            }
        } else {
            let marker = l.find([';', '#']).unwrap_or(0);
            (l[..=marker].to_string(), l[marker + 1..].to_string())
        }
    };
    let mut comments: Vec<(usize, String, String)> = block
        .iter()
        .map(|&at| {
            let (prefix, comment) = split(at);
            (at, prefix, comment)
        })
        .collect();
    for (name, value) in wanted {
        let holder = comments
            .iter()
            .position(|(_, _, comment)| has_tag(comment, name))
            .unwrap_or(0);
        let (_, _, comment) = &mut comments[holder];
        *comment = upsert_tag(comment, name, Some(value));
    }
    comments
        .into_iter()
        .filter_map(|(at, prefix, comment)| {
            let new = format!("{prefix}{comment}");
            (new != lines[at]).then(|| LineEdit {
                line: at + 1,
                expected: lines[at].to_string(),
                replacement: Some(new),
            })
        })
        .collect()
}

/// Where an `account` directive's comment starts: a `;` after two spaces or
/// a tab (a single-spaced `;` is part of the name, as hledger reads it).
fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    (1..bytes.len()).find(|&at| {
        bytes[at] == b';' && (bytes[at - 1] == b'\t' || (at >= 2 && &bytes[at - 2..at] == b"  "))
    })
}

/// Whether `comment` holds the tag `name` (hledger's reading: the last word
/// before a `:` in a comma-separated segment).
fn has_tag(comment: &str, name: &str) -> bool {
    comment.split(',').any(|segment| {
        segment.split_once(':').is_some_and(|(head, _)| {
            head.split_whitespace()
                .last()
                .is_some_and(|word| word == name)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edits(text: &str, line: usize, wanted: &[(&str, &str)]) -> Vec<(usize, String)> {
        directive_edits(text, line, wanted)
            .into_iter()
            .map(|e| (e.line, e.replacement.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn adds_a_comment_to_a_bare_directive() {
        assert_eq!(
            edits("account mood\n", 1, &[("track", "score"), ("unit", "pts")]),
            vec![(1, "account mood  ; track:score, unit:pts".to_string())]
        );
    }

    #[test]
    fn changes_a_tag_where_it_is_and_keeps_the_rest() {
        let text = "account fitness:run   ; type: X, track: level\n    ; unit: km\naccount other\n";
        assert_eq!(
            edits(text, 1, &[("track", "sum"), ("unit", "mi")]),
            vec![
                (1, "account fitness:run   ; type: X, track: sum".to_string()),
                (2, "    ; unit: mi".to_string()),
            ]
        );
    }

    #[test]
    fn nothing_to_do_when_the_tags_already_say_so() {
        assert!(edits("account x  ; track: sum\n", 1, &[("track", "sum")]).is_empty());
    }

    #[test]
    fn a_single_spaced_semicolon_is_part_of_the_name() {
        assert_eq!(comment_start("account a ;b"), None);
        assert_eq!(comment_start("account a  ;b"), Some(11));
        assert_eq!(comment_start("account a\t;b"), Some(10));
    }
}
