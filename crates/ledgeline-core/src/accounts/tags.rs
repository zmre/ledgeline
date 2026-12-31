//! Setting tags on an `account` directive in place (Track's "save
//! as tracker" and the assistant's `set_account_tag`). A tag already written
//! on one of the directive's indented `;` lines is changed where it is;
//! anything else on the lines stays byte for byte.
//!
//! Which lines those are is the parser's rule
//! ([`crate::parse::account_comment_line`]): the indented `;` lines directly
//! under the directive. A tag on a line after an indented `#` comment or a
//! subdirective is not the account's in hledger, so it is never edited in
//! place; the tag is written on the directive's line instead.

use crate::edit::{LineEdit, upsert_tag, without_tag_segment};
use crate::parse::{account_comment_line, tag_in_segment};

/// What to change in the comment of an account that is already declared.
/// Whatever it doesn't name stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountChange {
    pub account: String,
    /// Tags with one value, set.
    pub set: Vec<(String, String)>,
    /// Tags an account can have several of, each added beside the others.
    pub add: Vec<(String, String)>,
    /// Tags taken off, by name and value.
    pub remove: Vec<(String, String)>,
    /// The account's note. For one that has none: this doesn't look.
    pub note: Option<String>,
}

impl AccountChange {
    #[must_use]
    pub fn of(account: &str) -> Self {
        Self {
            account: account.to_string(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.add.is_empty() && self.remove.is_empty() && self.note.is_none()
    }
}

/// The line edits that set (`Some`) or remove (`None`) each tag on the
/// directive at 1-based `line` of `text`: on the line already carrying that
/// tag (the directive or one of its indented `;` lines), else on the
/// directive's own line. Empty when the tags already say so.
#[must_use]
pub fn directive_tag_edits(
    text: &str,
    line: usize,
    wanted: &[(&str, Option<&str>)],
) -> Vec<LineEdit> {
    comment_edits(text, line, |comments| {
        for (name, value) in wanted {
            let holder = comments
                .iter()
                .position(|comment| has_tag(comment, name))
                .unwrap_or(0);
            comments[holder] = upsert_tag(&comments[holder], name, *value);
        }
    })
}

/// The line edits that make `change` on the directive at 1-based `line` of
/// `text`. What it adds goes on the directive's own line, a note first.
#[must_use]
pub fn directive_change_edits(text: &str, line: usize, change: &AccountChange) -> Vec<LineEdit> {
    comment_edits(text, line, |comments| {
        for (name, value) in &change.set {
            let holder = comments
                .iter()
                .position(|comment| has_tag(comment, name))
                .unwrap_or(0);
            comments[holder] = upsert_tag(&comments[holder], name, Some(value));
        }
        for tag in &change.remove {
            for comment in comments.iter_mut() {
                *comment = without_tag(comment, tag);
            }
        }
        let own = &mut comments[0];
        for (name, value) in &change.add {
            *own = joined(own, &format!("{name}: {value}"));
        }
        if let Some(note) = &change.note {
            *own = joined(&format!(" {note}"), own.trim_start());
        }
    })
}

/// `comment` and `more`, a comma between them if both say something.
fn joined(comment: &str, more: &str) -> String {
    match (comment.trim().is_empty(), more.is_empty()) {
        (true, _) => format!(" {more}"),
        (false, true) => comment.to_string(),
        (false, false) => format!("{}, {more}", comment.trim_end()),
    }
}

/// `comment` without any `tag`, by name and value.
fn without_tag(comment: &str, tag: &(String, String)) -> String {
    let mut comment = comment.to_string();
    loop {
        let segments: Vec<&str> = comment.split(',').collect();
        let Some(at) = segments
            .iter()
            .position(|segment| tag_in_segment(segment).as_ref() == Some(tag))
        else {
            return comment;
        };
        comment = without_tag_segment(&segments, at);
    }
}

/// The line edits that `change` makes to the comment of the directive at
/// 1-based `line` of `text`: the text after each `;`, the directive's own
/// first, then its indented lines'.
fn comment_edits(text: &str, line: usize, change: impl FnOnce(&mut [String])) -> Vec<LineEdit> {
    let lines: Vec<&str> = text.lines().collect();
    let first = line.saturating_sub(1);
    if first >= lines.len() {
        return Vec::new();
    }
    let block: Vec<usize> = std::iter::once(first)
        .chain((first + 1..lines.len()).take_while(|&at| account_comment_line(lines[at]).is_some()))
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
            let marker = l.find(';').unwrap_or(0);
            (l[..=marker].to_string(), l[marker + 1..].to_string())
        }
    };
    let (prefixes, mut comments): (Vec<String>, Vec<String>) =
        block.iter().map(|&at| split(at)).unzip();
    change(&mut comments);
    block
        .into_iter()
        .zip(prefixes.into_iter().zip(comments))
        .filter_map(|(at, (prefix, comment))| {
            // A directive left with an empty comment loses its marker too.
            let new = if at == first && comment.trim().is_empty() {
                prefix.trim_end_matches(';').trim_end().to_string()
            } else {
                format!("{prefix}{comment}")
            };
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
#[must_use]
pub fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    (1..bytes.len()).find(|&at| {
        bytes[at] == b';' && (bytes[at - 1] == b'\t' || (at >= 2 && &bytes[at - 2..at] == b"  "))
    })
}

/// Whether `comment` holds the tag `name` (hledger's reading: the last word
/// before a `:` in a comma-separated segment).
#[must_use]
pub fn has_tag(comment: &str, name: &str) -> bool {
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

    fn edits(text: &str, line: usize, wanted: &[(&str, Option<&str>)]) -> Vec<(usize, String)> {
        directive_tag_edits(text, line, wanted)
            .into_iter()
            .map(|e| (e.line, e.replacement.unwrap_or_default()))
            .collect()
    }

    #[test]
    fn sets_on_a_bare_directive() {
        assert_eq!(
            edits(
                "account mood\n",
                1,
                &[("track", Some("score")), ("unit", Some("pts"))]
            ),
            vec![(1, "account mood  ; track:score, unit:pts".to_string())]
        );
    }

    #[test]
    fn changes_a_tag_where_it_is() {
        let text = "account fitness:run   ; type: X, track: level\n    ; unit: km\n";
        assert_eq!(
            edits(text, 1, &[("unit", Some("mi"))]),
            vec![(2, "    ; unit: mi".to_string())]
        );
    }

    #[test]
    fn a_tag_after_the_comment_lines_is_not_the_accounts() {
        // hledger: an indented `#` line ends the comment; `unit: km` below it
        // is not a tag of the account, so the edit goes on the directive.
        let text = "account fitness:run\n    # unit: km\n    ; unit: km\n";
        assert_eq!(
            edits(text, 1, &[("unit", Some("mi"))]),
            vec![(1, "account fitness:run  ; unit:mi".to_string())]
        );
        // A blank line ends it too.
        let text = "account fitness:run\n\n    ; unit: km\n";
        assert_eq!(
            edits(text, 1, &[("unit", Some("mi"))]),
            vec![(1, "account fitness:run  ; unit:mi".to_string())]
        );
    }

    #[test]
    fn a_tag_on_a_later_comment_line_is_changed_there() {
        let text = "account mood\n  ; note line\n\t; track: sum, unit: pts\n";
        assert_eq!(
            edits(text, 1, &[("track", Some("level"))]),
            vec![(3, "\t; track: level, unit: pts".to_string())]
        );
    }

    #[test]
    fn removing_the_last_tag_drops_the_marker() {
        assert_eq!(
            edits("account x  ; type: X\n", 1, &[("type", None)]),
            vec![(1, "account x".to_string())]
        );
        assert!(edits("account x\n", 1, &[("type", None)]).is_empty());
    }

    #[test]
    fn a_line_past_the_end_is_no_edit() {
        assert!(edits("account x\n", 3, &[("type", Some("X"))]).is_empty());
    }
}
