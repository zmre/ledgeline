//! Account aliases, applied as hledger 2.0 applies them while it reads a
//! journal. Each fact was verified with `print -O json` on
//! invented journals, 2026-12-04.
//!
//! - **Where.** Every account name read after the alias, in its file and in
//!   the files it then includes: transaction, periodic (`~`) and auto-posting
//!   (`=`) postings, `account` directives, and timedot/timeclock entries.
//!   Not the account names in queries, and never names read before it.
//! - **Order.** The most recently declared alias first, each one rewriting
//!   the previous one's result: with `alias a = b` then `alias b = c`, `a`
//!   reads as `b`. All of them apply BEFORE the `apply account` parent
//!   (hledger 1 applied the parent first).
//! - **Account `alias:` tags** (and Ledger's indented `alias NAME`) are plain
//!   aliases from that name to the account as written in its directive
//!   (before any `apply account` parent), in force from the directive on and
//!   ended by `end aliases` like any other.
//! - **Plain** `alias OLD = NEW` matches `OLD` exactly or as a parent
//!   (`OLD:…`), case-sensitively.
//! - **Regex** `alias /RE/ = REPL` replaces every match, case-insensitively;
//!   `\1`…`\9` in `REPL` are the groups (empty for one that did not take part,
//!   an error for one the regex lacks), and nothing else is special in it
//!   (`\\`, `$1` and `&` are literal).
//!
//! # The regex dialect
//!
//! hledger's is POSIX ERE (`regex-tdfa`); Rust's `regex` crate is not. Three
//! differences are bridged: matching is case-insensitive; an escaped letter or
//! digit is that literal character (`\d` is `d` to hledger, verified); and a
//! match is the LONGEST at its start, as POSIX has it (`/a|ab/` on `abc`
//! matches `ab`; Rust's leftmost-first would take `a`), found by retrying the
//! pattern anchored at each later end. One is not: a pattern containing `$`
//! keeps Rust's leftmost-first match, since the retry would move `$`. A
//! pattern the `regex` crate cannot compile is a strict-syntax finding and the
//! alias is not applied; hledger refuses the journal.

use regex::{Captures, Regex, RegexBuilder};

/// The largest compiled program one alias pattern may build, as
/// [`crate::query`] bounds a query term.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// One alias in force, ready to apply.
#[derive(Debug, Clone)]
pub(super) enum AliasRule {
    /// `alias OLD = NEW`, or an account's `alias:` tag.
    Plain { from: String, to: String },
    /// `alias /RE/ = REPL`.
    Regex(Box<RegexAlias>),
}

/// A compiled regex alias.
#[derive(Debug, Clone)]
pub(super) struct RegexAlias {
    /// The pattern as written, for messages.
    written: String,
    /// The pattern, translated and case-insensitive.
    find: Regex,
    /// The same, anchored at the end of whatever haystack it is given, for the
    /// longest-match retry; `None` when the retry is not used.
    to_end: Option<Regex>,
    replacement: String,
}

impl AliasRule {
    /// A plain alias.
    pub(super) fn plain(from: &str, to: &str) -> Self {
        Self::Plain {
            from: from.to_string(),
            to: to.to_string(),
        }
    }

    /// A regex alias, or why the pattern can't be used.
    pub(super) fn regex(pattern: &str, replacement: &str) -> Result<Self, String> {
        let translated = translate(pattern);
        let build = |source: &str| {
            RegexBuilder::new(source)
                .case_insensitive(true)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
        };
        let find = build(&translated).map_err(|error| {
            format!("alias /{pattern}/ is not a regular expression Ledgeline can read: {error}")
        })?;
        let to_end = (translated.contains('|') && !has_unescaped(&translated, '$'))
            .then(|| build(&format!(r"(?:{translated})\z")).ok())
            .flatten();
        Ok(Self::Regex(Box::new(RegexAlias {
            written: pattern.to_string(),
            find,
            to_end,
            replacement: replacement.to_string(),
        })))
    }

    /// `name` with this alias applied, or why it can't be.
    fn apply(&self, name: &str) -> Result<String, String> {
        match self {
            Self::Plain { from, to } => Ok(match name.strip_prefix(from.as_str()) {
                Some("") => to.clone(),
                Some(rest) if rest.starts_with(':') => format!("{to}{rest}"),
                _ => name.to_string(),
            }),
            Self::Regex(alias) => alias.replace_all(name),
        }
    }
}

impl RegexAlias {
    fn replace_all(&self, name: &str) -> Result<String, String> {
        let mut out = String::with_capacity(name.len());
        let mut copied = 0;
        let mut at = 0;
        while at <= name.len() {
            let Some(found) = self.find.captures_at(name, at) else {
                break;
            };
            let whole = found.get(0).map_or(at..at, |m| m.range());
            let captures = self.longest(name, whole.start, whole.end).unwrap_or(found);
            let span = captures.get(0).map_or(whole.clone(), |m| m.range());
            out.push_str(&name[copied..span.start]);
            out.push_str(&self.expand(&captures, name)?);
            copied = span.end;
            at = if span.is_empty() {
                // An empty match: step over one character, as `replace_all`
                // does, so `/x*/` fires between every pair of characters.
                match name[span.end..].chars().next() {
                    Some(next) => span.end + next.len_utf8(),
                    None => break,
                }
            } else {
                span.end
            };
        }
        out.push_str(&name[copied..]);
        Ok(out)
    }

    /// The longest match starting at `start`, when it ends after `end`.
    fn longest<'h>(&self, name: &'h str, start: usize, end: usize) -> Option<Captures<'h>> {
        let to_end = self.to_end.as_ref()?;
        name.char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(name.len()))
            .filter(|&stop| stop > end)
            .rev()
            .find_map(|stop| {
                to_end
                    .captures_at(&name[..stop], start)
                    .filter(|captures| captures.get(0).is_some_and(|m| m.start() == start))
            })
    }

    /// The replacement with `\N` expanded.
    fn expand(&self, captures: &Captures<'_>, name: &str) -> Result<String, String> {
        let mut out = String::new();
        let mut chars = self.replacement.chars().peekable();
        while let Some(c) = chars.next() {
            match (c, chars.peek().and_then(|next| next.to_digit(10))) {
                ('\\', Some(group)) => {
                    chars.next();
                    let group = group as usize;
                    if group >= captures.len() {
                        return Err(format!(
                            "problem in account alias /{}/ applied to {name}: no match group \
                             exists for backreference \"\\{group}\"",
                            self.written
                        ));
                    }
                    out.push_str(captures.get(group).map_or("", |m| m.as_str()));
                }
                _ => out.push(c),
            }
        }
        Ok(out)
    }
}

/// `--alias` options, as hledger applies them: after every `alias`
/// directive and `apply account` parent (`--alias p=q` turns `p:b:x`, read
/// under `apply account p`, into `q:b:x`), in the order written, each
/// rewriting the previous one's result (`--alias b=z --alias /^z/=w` turns
/// `b:y` into `w:y`). Verified on hledger 2.0.99, 2026-12-19. They rename
/// every account name the journal holds, `account` directives included.
#[derive(Debug, Clone, Default)]
pub struct CliAliases(Vec<AliasRule>);

impl CliAliases {
    /// The `--alias` values, each `OLD=NEW` or `/REGEX/=REPLACEMENT`, as an
    /// `alias` directive writes them.
    ///
    /// # Errors
    /// The first value hledger would refuse, and why.
    pub fn parse<S: AsRef<str>>(values: &[S]) -> Result<Self, String> {
        values
            .iter()
            .map(|value| {
                let value = value.as_ref();
                let line = format!("alias {value}");
                let alias = super::parse_alias_directive(&line, 0, std::path::Path::new(""))
                    .map_err(|_| format!("--alias {value} is not OLD=NEW or /REGEX/=NEW"))?;
                if alias.regex {
                    AliasRule::regex(&alias.pattern, &alias.replacement)
                } else {
                    Ok(AliasRule::plain(&alias.pattern, &alias.replacement))
                }
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `name` with every alias applied, first to last.
    ///
    /// # Errors
    /// A regex replacement naming a group its pattern lacks.
    pub fn apply(&self, name: &str) -> Result<String, String> {
        self.0
            .iter()
            .try_fold(name.to_string(), |name, rule| rule.apply(&name))
    }
}

/// `name` with every alias in `rules` applied, the most recent (last) first.
pub(super) fn apply(rules: &[AliasRule], name: &str) -> Result<String, String> {
    rules
        .iter()
        .rev()
        .try_fold(name.to_string(), |name, rule| rule.apply(&name))
}

/// A POSIX ERE pattern in the `regex` crate's syntax: an escaped letter or
/// digit is just that character, as `regex-tdfa` reads it.
fn translate(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(next) if next.is_ascii_alphanumeric() => out.push(next),
            Some(next) => {
                out.push('\\');
                out.push(next);
            }
            None => out.push_str(r"\\"),
        }
    }
    out
}

/// Whether `pattern` holds `target` outside a backslash escape and a bracket
/// expression.
fn has_unescaped(pattern: &str, target: char) -> bool {
    let mut chars = pattern.chars();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => in_class = true,
            ']' => in_class = false,
            c if c == target && !in_class => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(list: &[(&str, &str, bool)]) -> Vec<AliasRule> {
        list.iter()
            .map(|(from, to, regex)| {
                if *regex {
                    AliasRule::regex(from, to).expect("compiles")
                } else {
                    AliasRule::plain(from, to)
                }
            })
            .collect()
    }

    fn applied(list: &[(&str, &str, bool)], name: &str) -> String {
        apply(&rules(list), name).expect("applies")
    }

    #[test]
    fn plain_aliases_match_the_name_or_a_parent_case_sensitively() {
        let list = [("checking", "assets:bank:checking", false)];
        assert_eq!(applied(&list, "checking"), "assets:bank:checking");
        assert_eq!(applied(&list, "checking:sub"), "assets:bank:checking:sub");
        assert_eq!(applied(&list, "Checking"), "Checking");
        assert_eq!(applied(&list, "checkingx"), "checkingx");
    }

    #[test]
    fn alias_options_apply_in_the_order_given() {
        // hledger 2.0.99 (2026-12-19): each `--alias` rewrites the previous
        // one's result, unlike directives, where the latest applies first.
        let options = CliAliases::parse(&["b=z", "/^z/=w"]).expect("parses");
        assert_eq!(options.apply("b:y").expect("applies"), "w:y");
        assert!(CliAliases::parse(&["foo"]).is_err());
        assert!(CliAliases::parse::<&str>(&[]).expect("parses").is_empty());
    }

    #[test]
    fn the_latest_alias_applies_first() {
        // hledger 2.0: `a` reads as `b`, `b` as `c`.
        let list = [("a", "b", false), ("b", "c", false)];
        assert_eq!(applied(&list, "a"), "b");
        assert_eq!(applied(&list, "b"), "c");
    }

    #[test]
    fn regex_aliases_replace_every_match_as_hledger_does() {
        // Each expectation is hledger 2.0's `print` (2026-12-04).
        assert_eq!(applied(&[("a", "X", true)], "aa:ba"), "XX:bX");
        assert_eq!(
            applied(&[("^(b+)(c|cd)$", "<\\2|\\1>", true)], "bbcd"),
            "<cd|bb>"
        );
        assert_eq!(
            applied(&[("food", "expenses:food", true)], "Food"),
            "expenses:food"
        );
        assert_eq!(applied(&[("^z", "", true)], "zz:q"), "z:q");
        // POSIX leftmost-longest, and `\d` is a literal `d`.
        assert_eq!(applied(&[("a|ab", "X", true)], "abc"), "Xc");
        assert_eq!(
            applied(&[("[[:digit:]]+", "N", true), ("\\d", "D", true)], "q12d3"),
            "qNDN"
        );
        // Empty matches fire between every character.
        assert_eq!(applied(&[("x*", "Y", true)], "a:b"), "YaY:YbY");
        // Only `\N` is special in the replacement.
        assert_eq!(
            applied(&[("^(a)(b)?$", "<\\1|\\2|\\\\|\\n|$1|&>", true)], "a"),
            "<a||\\\\|\\n|$1|&>"
        );
    }

    #[test]
    fn a_missing_group_and_a_bad_pattern_are_refused() {
        let missing = rules(&[("^(a)$", "\\3", true)]);
        assert!(apply(&missing, "a").is_err_and(|e| e.contains("backreference")));
        assert!(AliasRule::regex("[", "x").is_err());
    }
}
