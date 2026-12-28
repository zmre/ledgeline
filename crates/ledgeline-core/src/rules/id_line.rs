//! Turning on a rules file's commented-out `dedup uid` line.
//!
//! The rules files that come with the fetcher recipes have `# dedup uid %id`
//! in them, because the released hledger 2.0 refuses the line. Without it,
//! hledger goes by date, and a row that arrives late is missed or imported
//! twice.

use std::path::Path;

use super::exec::program::{self, DedupMode, Program, ReadFile};

/// A commented-out `dedup uid` line, and the file with it turned on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdLine {
    /// The line without its comment mark: `dedup uid %id`.
    pub directive: String,
    /// The whole file with that line turned on, and nothing else changed.
    pub text: String,
}

/// The line in `text` (the rules file at `path`) that would make its imports
/// go by id, when they go by date now and the line is commented out. `read`
/// answers the files it includes.
///
/// `None` unless the line names one of the file's `fields`, and turning it on
/// changes how imports dedup and nothing else about the rules.
pub fn commented_out(path: &Path, text: &str, read: &mut ReadFile<'_>) -> Option<IdLine> {
    let mut start = 0;
    let candidates: Vec<(usize, usize, &str)> = text
        .split_inclusive('\n')
        .filter_map(|line| {
            let at = start;
            start += line.len();
            let directive = line.strip_prefix(['#', ';'])?.trim_start();
            id_field(directive).map(|field| (at, at + line.len() - directive.len(), field))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let mut load = |text: &str| -> Option<Program> {
        let mut read = |file: &Path| {
            if file == path {
                Ok(text.to_string())
            } else {
                read(file)
            }
        };
        program::load(path, &mut read).ok()
    };
    let now = load(text)?;
    if now.settings.dedup.is_some() {
        return None;
    }
    let as_now = format!("{now:?}");
    candidates.into_iter().find_map(|(line, directive, field)| {
        if !now.fields.contains(&field.to_lowercase()) {
            return None;
        }
        let turned_on = format!("{}{}", &text[..line], &text[directive..]);
        let mut then = load(&turned_on)?;
        let (mode, _) = then.settings.dedup.take()?;
        (matches!(mode, DedupMode::Uid(_)) && format!("{then:?}") == as_now).then(|| IdLine {
            directive: text[directive..]
                .lines()
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_string(),
            text: turned_on,
        })
    })
}

/// The field `NAME` of a line that is `dedup uid %NAME` and nothing else.
fn id_field(directive: &str) -> Option<&str> {
    let mut words = directive.split_whitespace();
    let (Some("dedup"), Some("uid"), Some(field), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return None;
    };
    field.strip_prefix('%').filter(|name| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(text: &str) -> Option<IdLine> {
        commented_out(Path::new("/books/bank.rules"), text, &mut |file| {
            if file == Path::new("/books/shared.rules") {
                Ok("dedup date\n".to_string())
            } else {
                Err(std::io::ErrorKind::NotFound.into())
            }
        })
    }

    const TOP: &str = "skip 1\nfields date, id, amount\naccount1 assets:bank\n";

    #[test]
    fn only_that_line_changes() {
        for (off, on) in [
            ("# dedup uid %id\n", "dedup uid %id\n"),
            ("#dedup uid %ID\n", "dedup uid %ID\n"),
            ("; dedup  uid %id  \r\n", "dedup  uid %id  \r\n"),
            ("# dedup uid %id", "dedup uid %id"),
        ] {
            let rules = format!("# Why ids: dedup uid is better.\r\n{TOP}");
            let found = offer(&format!("{rules}{off}")).expect(off);
            assert_eq!(found.text, format!("{rules}{on}"));
            assert_eq!(found.directive, on.trim_end());
        }
    }

    #[test]
    fn nothing_to_turn_on() {
        for text in [
            // No such line, or one that is only talked about.
            TOP.to_string(),
            format!("{TOP}# With dedup uid %id on, late rows come in.\n"),
            format!("{TOP}# dedup uid %id is better\n"),
            // Already decided, here or in an included file.
            format!("{TOP}dedup uid %id\n# dedup uid %id\n"),
            format!("{TOP}dedup none\n# dedup uid %id\n"),
            format!("{TOP}include shared.rules\n# dedup uid %id\n"),
            // Not one of its fields.
            format!("{TOP}# dedup uid %ref\n"),
            // Inside a rule, where it would mean something else.
            format!("{TOP}if food\n# dedup uid %id\n  account2 expenses:food\n"),
            // Rules that don't work as they are.
            format!("{TOP}include missing.rules\n# dedup uid %id\n"),
        ] {
            assert_eq!(offer(&text), None, "{text}");
        }
    }
}
