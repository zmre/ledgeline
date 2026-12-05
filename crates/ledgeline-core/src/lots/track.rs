//! The "track lots" action (plan 55 §5.1, WP6): the `lots:` tag on a
//! commodity's `commodity` directive, which is how hledger 2 turns lot
//! tracking on for a commodity and names its reduction method. There is no
//! other setting: the tag is the setting.
//!
//! This module plans the text change for one file and is pure;
//! [`crate::edit::JournalEditor::set_commodity_lots`] applies it across the
//! journal's files through the editor's usual validation.
//!
//! - A `lots:` tag already written for the commodity (on the directive's own
//!   line or on a comment line indented under it) has its value replaced, or
//!   is removed, in place.
//! - Else the first `commodity` directive for it gets the tag appended to its
//!   comment (`commodity AAPL  ; lots: FIFO`).
//! - Else the journal declares no such commodity, and the caller appends a
//!   directive.

use crate::model::Commodity;

/// One line to rewrite, 1-based, with the text it must have now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagEdit {
    /// The 1-based line number.
    pub line: usize,
    /// The line's current text, without its line ending.
    pub expected: String,
    /// The new text, or `None` to delete the line (an indented comment that
    /// held only the tag).
    pub replacement: Option<String>,
}

/// What [`plan`] found in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The file declares the commodity nowhere.
    NoDirective,
    /// A directive is here, without a `lots:` tag, and there is nothing to
    /// remove.
    Untagged,
    /// The change that sets (or removes) the tag in this file. `tagged` says
    /// whether it rewrites a tag already there (else it adds one to the
    /// directive's line).
    Edit { edit: TagEdit, tagged: bool },
    /// The tag already says that.
    Unchanged,
}

/// The `commodity` directives for `commodity` in `text`: each one's lines,
/// 0-based, header first, then the indented lines under it.
fn blocks(text: &str, commodity: &Commodity) -> Vec<Vec<usize>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        let declares = line
            .strip_prefix("commodity")
            .is_some_and(|rest| rest.starts_with([' ', '\t']))
            && crate::parse::commodity_directive_symbol(line).as_ref() == Some(commodity);
        if !declares {
            at += 1;
            continue;
        }
        let mut block = vec![at];
        at += 1;
        while at < lines.len() && lines[at].starts_with([' ', '\t']) && !lines[at].trim().is_empty()
        {
            block.push(at);
            at += 1;
        }
        out.push(block);
    }
    out
}

/// Where a comment starts on a line that can hold tags: after the first `;`
/// on the directive's own line, or after the `;`/`#` of an indented comment
/// line. `None` when the line has no comment.
fn comment_start(line: &str, header: bool) -> Option<usize> {
    if header {
        return line.find(';').map(|at| at + 1);
    }
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    trimmed.starts_with([';', '#']).then_some(indent + 1)
}

/// The tag name of one comma segment of a comment: the last word before its
/// first `:` (as the parser reads tags), if it is a tag at all.
fn tag_name(segment: &str) -> Option<&str> {
    let (head, _) = segment.split_once(':')?;
    head.split_whitespace().last()
}

/// The comma segment holding a `lots:` tag in `comment`, as a byte range.
fn lots_segment(comment: &str) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    for segment in comment.split(',') {
        let end = start + segment.len();
        if tag_name(segment).is_some_and(|name| name.eq_ignore_ascii_case("lots")) {
            return Some(start..end);
        }
        start = end + 1;
    }
    None
}

/// The current value of the `lots:` tag in a comma segment.
fn segment_value(segment: &str) -> &str {
    segment
        .split_once(':')
        .map_or("", |(_, value)| value.trim())
}

/// `line` with its `lots:` tag (in the comment from `from`, segment `range`
/// of it) set to `method`, or removed. `None` deletes the whole line (an
/// indented comment left empty).
fn rewritten(
    line: &str,
    from: usize,
    range: std::ops::Range<usize>,
    method: Option<&str>,
    header: bool,
) -> Option<String> {
    let comment = &line[from..];
    let segment = &comment[range.clone()];
    match method {
        Some(method) => {
            let colon = segment.find(':').unwrap_or(segment.len());
            let replaced = format!("{}: {method}", &segment[..colon]);
            Some(format!(
                "{}{}{}{}",
                &line[..from],
                &comment[..range.start],
                replaced,
                &comment[range.end..]
            ))
        }
        None => {
            let mut parts: Vec<&str> = comment.split(',').collect();
            let index = comment[..range.start].matches(',').count();
            parts.remove(index);
            let rest = parts.join(",");
            let rest = rest.trim_start_matches(',');
            if rest.trim().is_empty() {
                if header {
                    // Drop the `;` and the space before it.
                    Some(line[..from - 1].trim_end().to_string())
                } else {
                    None
                }
            } else {
                let lead = if rest.starts_with([' ', '\t']) {
                    ""
                } else {
                    " "
                };
                Some(format!("{}{lead}{}", &line[..from], rest.trim_end()))
            }
        }
    }
}

/// The edit that sets (`Some(method)`) or removes (`None`) the `lots:` tag
/// of `commodity` in one file's `text` (module docs).
#[must_use]
pub fn plan(text: &str, commodity: &Commodity, method: Option<&str>) -> Plan {
    let found = blocks(text, commodity);
    if found.is_empty() {
        return Plan::NoDirective;
    }
    let lines: Vec<&str> = text.lines().collect();
    for block in &found {
        for (k, &at) in block.iter().enumerate() {
            let line = lines[at].trim_end_matches('\r');
            let header = k == 0;
            let Some(from) = comment_start(line, header) else {
                continue;
            };
            let Some(range) = lots_segment(&line[from..]) else {
                continue;
            };
            let current = segment_value(&line[from..][range.clone()]);
            if method.is_some_and(|method| current.eq_ignore_ascii_case(method)) {
                return Plan::Unchanged;
            }
            return Plan::Edit {
                edit: TagEdit {
                    line: at + 1,
                    expected: line.to_string(),
                    replacement: rewritten(line, from, range, method, header),
                },
                tagged: true,
            };
        }
    }
    let Some(method) = method else {
        return Plan::Untagged;
    };
    let at = found[0][0];
    let line = lines[at].trim_end_matches('\r');
    let replacement = match line.find(';') {
        Some(_) if line.trim_end().ends_with(';') => format!("{} lots: {method}", line.trim_end()),
        Some(_) => format!("{}, lots: {method}", line.trim_end()),
        None => format!("{}  ; lots: {method}", line.trim_end()),
    };
    Plan::Edit {
        edit: TagEdit {
            line: at + 1,
            expected: line.to_string(),
            replacement: Some(replacement),
        },
        tagged: false,
    }
}

/// A new `commodity` directive tracking `commodity`'s lots by `method`, for
/// a journal that declares no such commodity.
#[must_use]
pub fn new_directive(commodity: &Commodity, method: &str) -> String {
    format!(
        "commodity {}  ; lots: {method}",
        crate::edit::render_commodity(&commodity.0)
    )
}

/// `method` as hledger spells it, if it is one hledger accepts.
#[must_use]
pub fn method_name(method: &str) -> Option<&'static str> {
    super::METHODS
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(method.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aapl() -> Commodity {
        Commodity("AAPL".to_string())
    }

    fn edit(text: &str, method: Option<&str>) -> Option<String> {
        match plan(text, &aapl(), method) {
            Plan::Edit { edit, .. } => edit.replacement,
            other => panic!("expected an edit, got {other:?}"),
        }
    }

    #[test]
    fn adds_a_tag_to_a_bare_directive() {
        assert_eq!(
            edit("commodity AAPL\n", Some("FIFO")).as_deref(),
            Some("commodity AAPL  ; lots: FIFO")
        );
        assert_eq!(
            edit("commodity 1.000 AAPL  ; note\n", Some("LIFO")).as_deref(),
            Some("commodity 1.000 AAPL  ; note, lots: LIFO")
        );
    }

    #[test]
    fn replaces_and_removes_a_tag_in_place() {
        let text = "commodity AAPL  ; lots: FIFO, sector: tech\n";
        assert_eq!(
            edit(text, Some("HIFO")).as_deref(),
            Some("commodity AAPL  ; lots: HIFO, sector: tech")
        );
        assert_eq!(
            edit(text, None).as_deref(),
            Some("commodity AAPL  ; sector: tech")
        );
        assert_eq!(
            edit("commodity AAPL  ; lots:\n", None).as_deref(),
            Some("commodity AAPL")
        );
        assert_eq!(plan(text, &aapl(), Some("fifo")), Plan::Unchanged);
    }

    #[test]
    fn finds_a_tag_on_an_indented_comment_line() {
        let text = "commodity AAPL\n  format 1.00 AAPL\n  ; lots: AVERAGE\n\n2026-01-01 x\n";
        match plan(text, &aapl(), Some("FIFO")) {
            Plan::Edit { edit, tagged } => {
                assert!(tagged);
                assert_eq!(edit.line, 3);
                assert_eq!(edit.replacement.as_deref(), Some("  ; lots: FIFO"));
            }
            other => panic!("{other:?}"),
        }
        match plan(text, &aapl(), None) {
            Plan::Edit { edit, .. } => assert_eq!(edit.replacement, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn other_commodities_and_missing_directives() {
        assert_eq!(
            plan("commodity AAPLX\n", &aapl(), Some("FIFO")),
            Plan::NoDirective
        );
        assert_eq!(plan("commodity AAPL\n", &aapl(), None), Plan::Untagged);
        assert_eq!(
            new_directive(&Commodity("VTI2".to_string()), "FIFO"),
            "commodity \"VTI2\"  ; lots: FIFO"
        );
        assert_eq!(method_name("averageall"), Some("AVERAGEALL"));
        assert_eq!(method_name("NONE"), None);
    }
}
