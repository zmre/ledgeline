//! Setting tags on an `account` directive in place (plan 57: Track's "save
//! as tracker" and the assistant's `set_account_tag`). A tag already written
//! on one of the directive's indented `;` lines is changed where it is;
//! anything else on the lines stays byte for byte.
//!
//! Which lines those are is the parser's rule
//! ([`crate::parse::account_comment_line`]): the indented `;` lines directly
//! under the directive. A tag on a line after an indented `#` comment or a
//! subdirective is not the account's in hledger, so it is never edited in
//! place; the tag is written on the directive's line instead.

use crate::edit::{LineEdit, upsert_tag};
use crate::parse::account_comment_line;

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
        *comment = upsert_tag(comment, name, *value);
    }
    comments
        .into_iter()
        .filter_map(|(at, prefix, comment)| {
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
