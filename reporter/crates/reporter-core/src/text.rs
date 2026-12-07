//! Small text helpers shared by the grammar and the validator.

use std::borrow::Cow;

/// Quote `word` so `shlex::split` reads it back as exactly one word.
///
/// `shlex::quote` would do, but it quotes every shell metacharacter (`=`,
/// `,`, `%`, `$`…), so a canonical source would read `'--budget=x'`. shlex's
/// *parser* only treats whitespace, both quotes, the backslash and a `#` that
/// starts a word as special, so only those need quoting here. Words with
/// control characters never get this far (the validator refuses them).
///
/// `word_start` says whether `word` begins a shell word (a query term) or
/// follows `--flag=` inside one, where a `#` is just a character.
pub(crate) fn shell_quote(word: &str, word_start: bool) -> Cow<'_, str> {
    let special = |c: char| matches!(c, ' ' | '\t' | '\n' | '"' | '\'' | '\\');
    let needs =
        (word_start && (word.is_empty() || word.starts_with('#'))) || word.chars().any(special);
    if !needs {
        return Cow::Borrowed(word);
    }
    let mut quoted = String::with_capacity(word.len() + 2);
    quoted.push('"');
    for c in word.chars() {
        // Inside double quotes shlex unescapes `\"`, `\\`, `` \` `` and `\$`
        // and keeps every other character, `$` and backtick included.
        if matches!(c, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    Cow::Owned(quoted)
}

/// Whether `text` holds a control character (C0, DEL or C1).
pub(crate) fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_what_shlex_reads_specially() {
        assert_eq!(shell_quote("--budget=x", true), "--budget=x");
        assert_eq!(shell_quote("amt:>0", true), "amt:>0");
        assert_eq!(shell_quote("$", true), "$");
        assert_eq!(shell_quote("this month", false), "\"this month\"");
        assert_eq!(shell_quote("#tag", true), "\"#tag\"");
        assert_eq!(shell_quote("#tag", false), "#tag");
        assert_eq!(shell_quote("", true), "\"\"");
        assert_eq!(shell_quote(r#"a"b\c"#, true), r#""a\"b\\c""#);
    }

    #[test]
    fn quoted_words_split_back_to_themselves() {
        for word in [
            "",
            "a b",
            "it's",
            r#"say "hi""#,
            r"back\slash",
            "#x",
            "$HOME",
            "`x`",
            "tab\there",
        ] {
            let quoted = shell_quote(word, true);
            assert_eq!(
                shlex::split(&quoted),
                Some(vec![word.to_string()]),
                "{word:?} → {quoted}"
            );
        }
    }
}
