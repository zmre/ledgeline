//! `str::trim`, `trim_start` and `trim_end` with an ASCII fast path, for the
//! parser's per-line, per-posting and per-amount trims.
//!
//! The std methods decode and test one `char` at a time; journal text is
//! almost all ASCII, so these skip ASCII whitespace by byte and hand over to
//! std only when the byte at the edge is non-ASCII — it may start Unicode
//! whitespace (U+00A0, U+3000, …), which std trims and so must these. The
//! results are identical to std's for every input (see the proptest below).
//!
//! The ASCII set is exactly the ASCII part of `char::is_whitespace`:
//! `\t \n \x0B \x0C \r` and space. (`u8::is_ascii_whitespace` and
//! `str::trim_ascii` leave out `\x0B`, and the latter keeps Unicode
//! whitespace, so neither is a drop-in.)

/// Whether `byte` is ASCII and `char::is_whitespace`.
const fn is_ascii_ws(byte: u8) -> bool {
    matches!(byte, b'\t'..=b'\r' | b' ')
}

pub(crate) trait FastTrim {
    /// Same as [`str::trim`].
    fn fast_trim(&self) -> &str;
    /// Same as [`str::trim_start`].
    fn fast_trim_start(&self) -> &str;
    /// Same as [`str::trim_end`].
    fn fast_trim_end(&self) -> &str;
}

impl FastTrim for str {
    #[inline]
    fn fast_trim(&self) -> &str {
        self.fast_trim_start().fast_trim_end()
    }

    #[inline]
    fn fast_trim_start(&self) -> &str {
        let bytes = self.as_bytes();
        let start = bytes
            .iter()
            .position(|&byte| !is_ascii_ws(byte))
            .unwrap_or(bytes.len());
        // `start` sits on an ASCII byte or the end, so it is a char boundary.
        let rest = &self[start..];
        if rest.as_bytes().first().is_some_and(|byte| !byte.is_ascii()) {
            rest.trim_start()
        } else {
            rest
        }
    }

    #[inline]
    fn fast_trim_end(&self) -> &str {
        let bytes = self.as_bytes();
        let end = bytes
            .iter()
            .rposition(|&byte| !is_ascii_ws(byte))
            .map_or(0, |last| last + 1);
        // `end` follows an ASCII whitespace byte or is the end (or 0), so it
        // is a char boundary.
        let rest = &self[..end];
        if rest.as_bytes().last().is_some_and(|byte| !byte.is_ascii()) {
            rest.trim_end()
        } else {
            rest
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FastTrim;
    use proptest::prelude::*;

    /// Every ASCII and Unicode whitespace char, a few near-misses, and text.
    const PIECES: &[&str] = &[
        " ", "\t", "\n", "\x0B", "\x0C", "\r", "\u{85}", "\u{A0}", "\u{1680}", "\u{2000}",
        "\u{2007}", "\u{200A}", "\u{2028}", "\u{2029}", "\u{202F}", "\u{205F}", "\u{3000}",
        "\u{1C}", "\u{1F}", "\u{200B}", "\u{FEFF}", "a", "$", "é", "€", "日", "🙂", "-1.5",
    ];

    fn same_as_std(text: &str) {
        assert_eq!(text.fast_trim(), text.trim(), "{text:?}");
        assert_eq!(text.fast_trim_start(), text.trim_start(), "{text:?}");
        assert_eq!(text.fast_trim_end(), text.trim_end(), "{text:?}");
    }

    #[test]
    fn edge_cases_match_std() {
        for text in [
            "",
            " ",
            "\u{A0}",
            " \u{A0} ",
            "\u{A0}x\u{3000}",
            " \t x y \r\n",
            "x",
            "\u{3000} \u{A0}",
            "é ",
            " é",
            "\x0B$1\x0B",
            "\u{1F}x\u{1F}",
        ] {
            same_as_std(text);
        }
    }

    proptest! {
        #[test]
        fn matches_std_on_whitespace_heavy_text(
            parts in prop::collection::vec(prop::sample::select(PIECES), 0..12)
        ) {
            same_as_std(&parts.concat());
        }

        #[test]
        fn matches_std_on_arbitrary_text(text in any::<String>()) {
            same_as_std(&text);
        }
    }
}
