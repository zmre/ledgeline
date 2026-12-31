//! Writing query terms: the text a suggestion puts in the field.
//!
//! What is written has to read the same to this engine, to hledger, and to a
//! shell it is pasted into after an hledger command. So a value is quoted
//! whenever a shell would read something into it, and a character that means
//! something in a regular expression is written as `.`, which reads well, or
//! where that would match too much, in brackets (`[$]`).

use crate::query::PREFIXES;

/// One term of a query, taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Term {
    pub(super) negated: bool,
    /// Without its colon. Empty for a bare word.
    pub(super) prefix: String,
    /// The value, its quotes dropped.
    pub(super) value: String,
}

impl Term {
    pub(super) fn new(prefix: &str, value: impl Into<String>) -> Self {
        Self {
            negated: false,
            prefix: prefix.to_string(),
            value: value.into(),
        }
    }

    /// A word of a query, its quotes already dropped.
    pub(super) fn read(word: &str) -> Self {
        let (negated, rest) = word
            .strip_prefix("not:")
            .map_or((false, word), |rest| (true, rest));
        let (prefix, value) = PREFIXES
            .iter()
            .find_map(|prefix| Some((*prefix, rest.strip_prefix(prefix)?)))
            .unwrap_or(("", rest));
        Self {
            negated,
            prefix: match prefix {
                "::" => "find",
                prefix => prefix.trim_end_matches(':'),
            }
            .to_string(),
            value: value.to_string(),
        }
    }

    /// The term as text; `None` when no quotes can hold its value.
    pub(super) fn write(&self) -> Option<String> {
        let mut out = String::new();
        if self.negated {
            out.push_str("not:");
        }
        if !self.prefix.is_empty() {
            out.push_str(&self.prefix);
            out.push(':');
        }
        out.push_str(&quoted(&self.value)?);
        Some(out)
    }

    /// This or `other`, as one term, where a query of both would mean both at
    /// once and so nothing: a transaction has one payee. `None` where two such
    /// terms can stand side by side.
    pub(super) fn either(&self, other: &Self) -> Option<Self> {
        if self.negated || other.negated || self.prefix != other.prefix {
            return None;
        }
        let value = match self.prefix.as_str() {
            "payee" | "find" | "note" | "code" => alternatives(&self.value, &other.value),
            "type" => other
                .value
                .chars()
                .fold(self.value.clone(), |mut letters, letter| {
                    if !letters.contains(letter) {
                        letters.push(letter);
                    }
                    letters
                }),
            // Anchored without a group: `cur:A|B` reads as `^A` or `B$`.
            "cur" => format!(
                "({})",
                alternatives(ungrouped(&self.value), ungrouped(&other.value))
            ),
            "tag" => {
                let (name, value) = split_tag(&self.value);
                let (other_name, other_value) = split_tag(&other.value);
                if name != other_name {
                    return None;
                }
                match (value, other_value) {
                    (Some(value), Some(other)) => {
                        format!("{name}={}", alternatives(value, other))
                    }
                    // One value of it, after asking for any.
                    (None, _) => other.value.clone(),
                    (_, None) => self.value.clone(),
                }
            }
            _ => return None,
        };
        Some(Self::new(&self.prefix, value))
    }
}

/// A `tag:` value's name and, after its `=`, its value.
pub(super) fn split_tag(value: &str) -> (&str, Option<&str>) {
    value
        .split_once('=')
        .map_or((value, None), |(name, value)| (name, Some(value)))
}

/// `a|b`, or the one of them when they are the same.
pub(super) fn alternatives(a: &str, b: &str) -> String {
    if a.split('|').any(|held| held == b) {
        a.to_string()
    } else {
        format!("{a}|{b}")
    }
}

fn ungrouped(value: &str) -> &str {
    value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(value)
}

/// Whether a shell, and hledger, read `c` as itself outside quotes.
fn plain(c: char) -> bool {
    c.is_alphanumeric() || "_:.,/@%+=-".contains(c)
}

/// `value` in the quotes it needs, if any.
fn quoted(value: &str) -> Option<String> {
    if !value.is_empty() && value.chars().all(plain) {
        return Some(value.to_string());
    }
    let quote = if value.contains('\'') { '"' } else { '\'' };
    (!value.contains(quote)).then(|| format!("{quote}{value}{quote}"))
}

/// `text` as a pattern that is easy to read: any character that would mean
/// something, in a pattern, a shell or quotes, is `.`, any one character.
pub(super) fn loose(text: &str) -> String {
    unwrapped(text)
        .chars()
        .map(|c| if special(c) || unquotable(c) { '.' } else { c })
        .collect()
}

/// `text` as a pattern of nothing else, as far as it can be written.
pub(super) fn strict(text: &str) -> String {
    let mut out = String::new();
    for c in unwrapped(text).chars() {
        if unquotable(c) {
            out.push('.');
        } else if special(c) {
            out.extend(['[', c, ']']);
        } else {
            out.push(c);
        }
    }
    out
}

/// [`strict`], with a backslash before what brackets can't hold instead of any
/// one character. Harder to read, so for a name `strict` can't tell from
/// another. `None` where a shell would read it as something else.
pub(super) fn escaped(text: &str) -> Option<String> {
    // In double quotes, which a quote in the text asks for, a shell reads more.
    if text.contains(['\'', '"']) || text.contains(char::is_control) {
        return None;
    }
    let mut out = String::new();
    for c in text.chars() {
        if "^\\[]".contains(c) {
            out.extend(['\\', c]);
        } else if special(c) {
            out.extend(['[', c, ']']);
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// `text`, its first letter any one character if it would be quotes around the
/// rest: hledger drops those even inside others.
fn unwrapped(text: &str) -> String {
    match text.strip_prefix('\'') {
        Some(rest) if rest.ends_with('\'') => format!(".{rest}"),
        _ => text.to_string(),
    }
}

fn special(c: char) -> bool {
    ".$()*+?{}|".contains(c)
}

/// What brackets can't hold in every reader, or a shell reads in quotes.
fn unquotable(c: char) -> bool {
    "^\\[]\"`!".contains(c) || c.is_control()
}

/// The terms joined by `or`, as one boolean query.
pub(super) fn any_of(terms: &[String]) -> Option<String> {
    let inside = terms.join(" or ");
    if !inside.contains('"') {
        Some(format!("expr:\"{inside}\""))
    } else if !inside.contains('\'') {
        Some(format!("expr:'{inside}'"))
    } else {
        None
    }
}
