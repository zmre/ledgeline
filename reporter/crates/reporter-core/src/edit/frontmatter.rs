//! Frontmatter edits: one key's lines replaced, inserted before the closing
//! `---`, or removed. Every other line, comment and key order stays.

use super::{EditError, eol_of};
use crate::report::Frontmatter;

/// Set top-level `key` to `value` (a YAML value as text, written after
/// `key: `; [`yaml_scalar`] quotes plain text, [`yaml_lines`] writes a block).
/// A line break in `value` is written as the file's own. Replaces the key's lines, or
/// adds it before the closing `---`; a report with no frontmatter gets one.
///
/// # Errors
/// [`EditError::Frontmatter`] when the frontmatter's lines can't be matched
/// to its keys (an unusual layout), so the edit would be a guess.
pub fn set_key(text: &str, key: &str, value: &str) -> Result<String, EditError> {
    let eol = eol_of(text);
    let frontmatter = Frontmatter::parse(text, &mut Vec::new());
    let line = format!("{key}: {}{eol}", value.replace('\n', eol));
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

/// `value` as a one-line YAML scalar: plain when every YAML reader (1.2
/// and 1.1 alike) reads it back as the same string, else single-quoted
/// (`'` doubled), else double-quoted with escapes when it holds line breaks
/// or other control characters. Each form is checked by loading
/// `key: <scalar>` back with yaml-rust2 (MBR's parser), so a value that
/// would read as a number, a bool, null, a nested map or a comment is
/// never written plain.
#[must_use]
pub fn yaml_scalar(value: &str) -> String {
    if plain_safe(value) && reads_back(value, value) {
        return value.to_string();
    }
    if !value.chars().any(char::is_control) {
        let single = format!("'{}'", value.replace('\'', "''"));
        if reads_back(&single, value) {
            return single;
        }
    }
    double_quoted(value)
}

/// `lines` as a YAML literal block (`|`, two-space indent), read back as
/// the lines joined by line breaks; `None` when it wouldn't read back so
/// (a blank or space-edged line), and the caller writes [`yaml_scalar`].
#[must_use]
pub fn yaml_lines(lines: &[&str]) -> Option<String> {
    let block = lines
        .iter()
        .fold("|".to_string(), |block, line| format!("{block}\n  {line}"));
    let mut value = lines.join("\n");
    value.push('\n');
    (!lines.is_empty()
        && lines.iter().all(|l| !l.is_empty() && l.trim() == *l)
        && reads_back(&block, &value))
    .then_some(block)
}

/// The screen before the read-back: indicators, comment and mapping
/// markers, and the words and numbers some YAML reader types (YAML 1.1's
/// `yes`/`on`/`y`, `0x1F`, `1_000`, `1:20`) even where yaml-rust2 wouldn't.
fn plain_safe(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(|c: char| c.is_whitespace() || "-?:,[]{}#&*!|>'\"%@`".contains(c))
        && !value.ends_with(|c: char| c.is_whitespace() || c == ':')
        && !value.contains(": ")
        && !value.contains(":\t")
        && !value.contains(" #")
        && !value.contains("\t#")
        && !value.chars().any(char::is_control)
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n" | "null" | "~"
        )
        && !looks_numeric(value)
}

/// A YAML 1.1 or 1.2 number spelling: a digit (after an optional sign or
/// point) then only number characters (`0x1F`, `0o17`, `1_000`, `1:20:30`,
/// `.5`, `1e3`), or a float word (`.inf`, `nan`).
fn looks_numeric(value: &str) -> bool {
    let body = value.trim_start_matches(['+', '-']);
    let word = matches!(
        body.to_ascii_lowercase().as_str(),
        ".inf" | "inf" | "infinity" | ".nan" | "nan"
    );
    let digits = body
        .trim_start_matches('.')
        .starts_with(|c: char| c.is_ascii_digit())
        && body
            .chars()
            .all(|c| c.is_ascii_hexdigit() || "xXoO_.:+-".contains(c));
    word || digits || value.parse::<f64>().is_ok()
}

/// Whether `key: <scalar>` loads as a one-key map holding the string
/// `value`.
fn reads_back(scalar: &str, value: &str) -> bool {
    use yaml_rust2::{Yaml, YamlLoader};
    let Ok(docs) = YamlLoader::load_from_str(&format!("key: {scalar}\n")) else {
        return false;
    };
    let [Yaml::Hash(hash)] = docs.as_slice() else {
        return false;
    };
    hash.len() == 1
        && hash.get(&Yaml::String("key".to_string())) == Some(&Yaml::String(value.to_string()))
}

/// A double-quoted YAML scalar: `\`, `"` and control characters escaped,
/// so a line break stays on the one line.
fn double_quoted(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() && u32::from(c) <= 0xff => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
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

    /// `key: <yaml_scalar(value)>` loads back as `value`.
    fn round_trips(value: &str) {
        let line = format!("key: {}\n", yaml_scalar(value));
        let docs = yaml_rust2::YamlLoader::load_from_str(&line).unwrap();
        assert_eq!(docs[0]["key"].as_str(), Some(value), "{line}");
    }

    #[test]
    fn scalars_that_yaml_would_type_or_split_are_quoted() {
        for (value, written) in [
            ("Spending:", "'Spending:'"),
            ("a: b", "'a: b'"),
            ("a:\tb", "\"a:\\tb\""),
            ("0x1F", "'0x1F'"),
            ("0o17", "'0o17'"),
            ("1_000", "'1_000'"),
            ("1:20", "'1:20'"),
            (".inf", "'.inf'"),
            ("yes", "'yes'"),
            ("Y", "'Y'"),
            ("Off", "'Off'"),
            ("null", "'null'"),
            ("NULL", "'NULL'"),
            ("~", "'~'"),
            (" lead", "' lead'"),
            ("trail ", "'trail '"),
            ("#tag", "'#tag'"),
            ("x #y", "'x #y'"),
            ("'quoted'", "'''quoted'''"),
            ("\"dq\"", "'\"dq\"'"),
            ("say \"hi\"", "say \"hi\""),
        ] {
            assert_eq!(yaml_scalar(value), written, "{value:?}");
            round_trips(value);
        }
        for plain in [
            "Coffee & tea (2026)",
            "a:b",
            "x#y",
            "Q1 costs",
            "1st quarter",
        ] {
            assert_eq!(yaml_scalar(plain), plain);
            round_trips(plain);
        }
    }

    #[test]
    fn line_breaks_and_controls_stay_on_one_line() {
        for value in ["two\nlines", "cr\r\nlf", "bell\u{7}", "back\\slash\n\"q\""] {
            let written = yaml_scalar(value);
            assert!(!written.contains(['\n', '\r']), "{written}");
            assert!(written.starts_with('"'), "{written}");
            round_trips(value);
        }
    }

    #[test]
    fn relative_entries() {
        assert_eq!(relative_entry("reports", "all.journal"), "../all.journal");
        assert_eq!(relative_entry("", "books/all.journal"), "books/all.journal");
        assert_eq!(relative_entry("a/b", "a/c/x.journal"), "../c/x.journal");
        assert_eq!(relative_entry("a", "a/x.journal"), "x.journal");
    }
}
