//! Checks on hledger arguments that come from untrusted input (plan 49 §5.2,
//! plan 57 §3): the assistant's tool arguments, and Reporter's report blocks.
//!
//! The model is an allowlist built by the caller — a command it names, flags
//! it chooses — with free text allowed in exactly two places, each checked
//! here:
//!
//! - **Query terms** ([`check_query_term`], [`query_terms`]). hledger reads
//!   any argument after the command as a query term, unless it looks like
//!   something else. So a term may not start with `-` (it would be a flag:
//!   `-f /etc/passwd`, `--output-file=x`) or `@` (hledger reads `@FILE` as an
//!   *argument file*, from anywhere on disk, splices its lines in as
//!   arguments, and echoes them back in its errors), may not hold a control
//!   character, and is at most [`MAX_QUERY_TERM_LEN`] characters.
//! - **Plain words** ([`plain_word`]): option values such as a period or a
//!   `--pivot` tag, where the caller names the characters it accepts.
//!
//! Nothing here builds an argv; that stays with the caller, so the list of
//! what may be passed is next to the code that passes it.

use thiserror::Error;

/// The longest query term accepted, in bytes.
pub const MAX_QUERY_TERM_LEN: usize = 300;

/// The longest plain word ([`plain_word`]) accepted, in bytes.
pub const MAX_PLAIN_WORD_LEN: usize = 200;

/// Why a query term was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum QueryTermError {
    /// It starts with `-`, so hledger would read it as a flag.
    #[error("it may not start with '-'")]
    Flag,
    /// It starts with `@`, so hledger would read it as an argument file.
    #[error("it may not start with '@'")]
    ArgumentFile,
    /// It holds a control character (a newline, a tab, a NUL…).
    #[error("it may not hold a control character")]
    ControlCharacter,
    /// It is longer than [`MAX_QUERY_TERM_LEN`] characters (not bytes, so
    /// a non-ASCII term gets the same room as its error message promises).
    #[error("it is longer than {MAX_QUERY_TERM_LEN} characters")]
    TooLong,
}

/// Whether `term` may be passed to hledger as one query term, as it is.
///
/// The term is checked exactly as given: a caller that trims (as
/// [`query_terms`] does) trims first. An empty term passes; it is the
/// caller's choice whether to pass one at all.
///
/// # Errors
/// The first rule `term` breaks, in the order the rules are listed on
/// [`QueryTermError`].
pub fn check_query_term(term: &str) -> Result<(), QueryTermError> {
    if term.starts_with('-') {
        Err(QueryTermError::Flag)
    } else if term.starts_with('@') {
        Err(QueryTermError::ArgumentFile)
    } else if term.chars().any(char::is_control) {
        Err(QueryTermError::ControlCharacter)
    } else if term.chars().count() > MAX_QUERY_TERM_LEN {
        Err(QueryTermError::TooLong)
    } else {
        Ok(())
    }
}

/// A query term [`query_terms`] refused, with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("query term \"{term}\" isn't allowed ({reason})")]
pub struct RefusedTerm {
    /// The term, trimmed.
    pub term: String,
    /// Which rule it broke.
    pub reason: QueryTermError,
}

/// Query terms, trimmed and checked ([`check_query_term`]); blank terms are
/// dropped.
///
/// # Errors
/// The first term that breaks a rule.
pub fn query_terms<I, S>(terms: I) -> Result<Vec<String>, RefusedTerm>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    terms
        .into_iter()
        .filter_map(|term| {
            let term = term.as_ref().trim();
            (!term.is_empty()).then(|| {
                check_query_term(term)
                    .map(|()| term.to_string())
                    .map_err(|reason| RefusedTerm {
                        term: term.to_string(),
                        reason,
                    })
            })
        })
        .collect()
}

/// `text`, trimmed, if it is a non-empty word of at most
/// [`MAX_PLAIN_WORD_LEN`] bytes whose every character `allowed` accepts —
/// `None` otherwise. For option values: a period (`2026Q1`, `last month`),
/// a `--pivot` tag name.
pub fn plain_word(text: &str, allowed: impl Fn(char) -> bool) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty() && text.len() <= MAX_PLAIN_WORD_LEN && text.chars().all(allowed))
        .then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_argument_files_and_control_characters_are_refused() {
        assert_eq!(check_query_term("-f"), Err(QueryTermError::Flag));
        assert_eq!(
            check_query_term("--output-file=x"),
            Err(QueryTermError::Flag)
        );
        assert_eq!(
            check_query_term("@/etc/hosts"),
            Err(QueryTermError::ArgumentFile)
        );
        assert_eq!(
            check_query_term("a\nb"),
            Err(QueryTermError::ControlCharacter)
        );
        assert_eq!(
            check_query_term("x\u{0}"),
            Err(QueryTermError::ControlCharacter)
        );
        assert_eq!(
            check_query_term(&"a".repeat(MAX_QUERY_TERM_LEN + 1)),
            Err(QueryTermError::TooLong)
        );
        for ok in [
            "expenses",
            "not:desc:transfer",
            "amt:>100",
            "tag:client=acme",
            "desc:café",
            "",
            &"a".repeat(MAX_QUERY_TERM_LEN),
        ] {
            assert_eq!(check_query_term(ok), Ok(()), "{ok}");
        }
    }

    /// `query_terms` trims, so whitespace cannot hide a leading `-` or `@`,
    /// and drops blanks.
    #[test]
    fn terms_are_trimmed_before_they_are_checked() {
        assert_eq!(
            query_terms(["  expenses ", "", "   ", "food"]),
            Ok(vec!["expenses".to_string(), "food".to_string()])
        );
        let refused = query_terms(["ok", "  @args.txt"]).expect_err("an argument file");
        assert_eq!(refused.term, "@args.txt");
        assert_eq!(refused.reason, QueryTermError::ArgumentFile);
        assert!(query_terms(Vec::<String>::new()).expect("none").is_empty());
    }

    #[test]
    fn plain_words_are_trimmed_and_checked() {
        let period = |text| plain_word(text, |c| c.is_alphanumeric() || " .-/".contains(c));
        assert_eq!(period(" 2026Q1 "), Some("2026Q1"));
        assert_eq!(period("last month"), Some("last month"));
        assert_eq!(period("2026; rm"), None);
        assert_eq!(period("   "), None);
        assert_eq!(period(&"1".repeat(MAX_PLAIN_WORD_LEN + 1)), None);
    }

    #[test]
    fn the_length_limit_counts_characters_not_bytes() {
        assert_eq!(check_query_term(&"é".repeat(MAX_QUERY_TERM_LEN)), Ok(()));
        assert_eq!(
            check_query_term(&"é".repeat(MAX_QUERY_TERM_LEN + 1)),
            Err(QueryTermError::TooLong)
        );
    }
}
