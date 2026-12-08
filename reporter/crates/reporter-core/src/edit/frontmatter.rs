//! Frontmatter edits: one key's lines replaced, inserted before the closing
//! `---`, or removed. Every other line, comment and key order stays.

use super::{EditError, eol_of};
use crate::report::Frontmatter;

/// Set top-level `key` to `value` (a YAML value as text, written after
/// `key: `; [`yaml_scalar`] quotes plain text). Replaces the key's lines, or
/// adds it before the closing `---`; a report with no frontmatter gets one.
///
/// # Errors
/// [`EditError::Frontmatter`] when the frontmatter's lines can't be matched
/// to its keys (an unusual layout), so the edit would be a guess.
pub fn set_key(text: &str, key: &str, value: &str) -> Result<String, EditError> {
    let eol = eol_of(text);
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    let line = format!("{key}: {value}{eol}");
    let Some(located) = &frontmatter.located else {
        let bom = if text.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        return Ok(format!("{bom}---{eol}{line}---{eol}{}", &text[bom.len()..]));
    };
    if frontmatter.entries.is_empty() && !text[located.content.clone()].trim().is_empty() {
        return Err(EditError::Frontmatter);
    }
    let (range, replacement) = match frontmatter.entries.iter().find(|e| e.key == key) {
        Some(entry) => (entry.span.clone(), line),
        None => (located.content.end..located.content.end, line),
    };
    Ok(format!(
        "{}{replacement}{}",
        &text[..range.start],
        &text[range.end..]
    ))
}

/// Remove top-level `key` and its lines; the text is unchanged without it.
///
/// # Errors
/// As [`set_key`].
pub fn remove_key(text: &str, key: &str) -> Result<String, EditError> {
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    let Some(located) = &frontmatter.located else {
        return Ok(text.to_string());
    };
    if frontmatter.entries.is_empty() && !text[located.content.clone()].trim().is_empty() {
        return Err(EditError::Frontmatter);
    }
    Ok(match frontmatter.entries.iter().find(|e| e.key == key) {
        Some(entry) => format!("{}{}", &text[..entry.span.start], &text[entry.span.end..]),
        None => text.to_string(),
    })
}

/// `value` as a YAML scalar: plain when YAML reads it back as the same
/// text, else single-quoted (`'` doubled).
#[must_use]
pub fn yaml_scalar(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.starts_with(|c: char| c.is_whitespace() || "-?:,[]{}#&*!|>'\"%@`".contains(c))
        && !value.ends_with(char::is_whitespace)
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.chars().any(char::is_control)
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~"
        )
        && value.parse::<f64>().is_err();
    if plain {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
}

/// A `journal:` entry for a report in folder `report_dir` naming the
/// journal at `journal` (both root-relative, `/`-separated): the relative
/// path (`../all.journal`), the plain name when they share a folder.
#[must_use]
pub fn relative_entry(report_dir: &str, journal: &str) -> String {
    let from: Vec<&str> = report_dir.split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = journal.split('/').filter(|s| !s.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = std::iter::repeat_n("..", from.len() - common).collect();
    parts.extend(&to[common..]);
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_replaces_or_adds_one_key() {
        let text = "---\ntype: report\njournal: old.journal\ntitle: X\n---\nbody\n";
        assert_eq!(
            set_key(text, "journal", "../all.journal").unwrap(),
            "---\ntype: report\njournal: ../all.journal\ntitle: X\n---\nbody\n"
        );
        let list = "---\ntype: report\njournal:\n  - a.journal\n  - b.journal\n---\n";
        assert_eq!(
            set_key(list, "journal", "c.journal").unwrap(),
            "---\ntype: report\njournal: c.journal\n---\n"
        );
        assert_eq!(
            set_key("---\ntype: report\n---\n", "title", "Hi").unwrap(),
            "---\ntype: report\ntitle: Hi\n---\n"
        );
        assert_eq!(
            set_key("body\r\n", "type", "report").unwrap(),
            "---\r\ntype: report\r\n---\r\nbody\r\n"
        );
    }

    #[test]
    fn remove_takes_the_key_and_its_lines() {
        let text = "---\ntype: report\njournal:\n  - a.journal\ntitle: X\n---\n";
        assert_eq!(
            remove_key(text, "journal").unwrap(),
            "---\ntype: report\ntitle: X\n---\n"
        );
        assert_eq!(remove_key(text, "nope").unwrap(), text);
    }

    #[test]
    fn scalars_quote_what_yaml_would_misread() {
        assert_eq!(yaml_scalar("../all.journal"), "../all.journal");
        assert_eq!(yaml_scalar("My report"), "My report");
        assert_eq!(yaml_scalar("a: b"), "'a: b'");
        assert_eq!(yaml_scalar("yes"), "'yes'");
        assert_eq!(yaml_scalar("2026"), "'2026'");
        assert_eq!(yaml_scalar("it's #1"), "'it''s #1'");
        assert_eq!(yaml_scalar("[x]"), "'[x]'");
        assert_eq!(yaml_scalar(""), "''");
    }

    #[test]
    fn relative_entries() {
        assert_eq!(relative_entry("reports", "all.journal"), "../all.journal");
        assert_eq!(relative_entry("", "books/all.journal"), "books/all.journal");
        assert_eq!(relative_entry("a/b", "a/c/x.journal"), "../c/x.journal");
        assert_eq!(relative_entry("a", "a/x.journal"), "x.journal");
    }
}
