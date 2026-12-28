//! Numbers as a user types them: the quick log, full entry, goals and the
//! CLI all read them here, by the decimal mark the books write.
//!
//! **Which mark** ([`Marks::of_commodity`]): the commodity's directive, else
//! a `decimal-mark` directive, which is how the journal is read; else, where
//! either mark would be read, how the commodity's own amounts are written,
//! else a comma when every other commodity that shows a mark shows one. Whole
//! numbers show none.
//!
//! **What is read** ([`Mark::read`]):
//!
//! | Typed | Books with a point | Books with a comma |
//! | --- | --- | --- |
//! | `3.1` | 3.1 | 3.1 |
//! | `3,1` | refused | 3.1 |
//! | `1.250` | 1.25 | 1.25 |
//! | `1,250` | 1250 | 1.25 |
//! | `1,234.50` | 1234.5 | 1234.5 |
//! | `1.234,50` | refused | 1234.5 |
//!
//! A lone point is a decimal mark in both: the iPhone app sends one whatever
//! its region, and so does every number Reporter fills in.

use std::collections::HashMap;

use ledgeline_core::model::{Amount, Journal};
use ledgeline_core::{Dec, DecError};

/// The mark a commodity's decimals are written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// `3.1`
    #[default]
    Point,
    /// `3,1`
    Comma,
}

impl Mark {
    fn of(mark: char) -> Self {
        if mark == ',' {
            Self::Comma
        } else {
            Self::Point
        }
    }

    /// The character.
    #[must_use]
    pub fn char(self) -> char {
        match self {
            Self::Point => '.',
            Self::Comma => ',',
        }
    }

    /// `text` as a number (see the [module docs](self)).
    ///
    /// # Errors
    /// Why not, in a sentence: it is no number, or could be two.
    pub fn read(self, text: &str) -> Result<Dec, String> {
        let text = text.trim();
        let read = match self {
            Self::Point => Dec::parse_strict(text, '.'),
            Self::Comma if text.matches(['.', ',']).count() == 1 => {
                Dec::parse_strict(&text.replace(',', "."), '.')
            }
            // With several marks, only one of the two can read it.
            Self::Comma => Dec::parse_strict(text, ',')
                .or_else(|error| Dec::parse_strict(text, '.').map_err(|_| error)),
        };
        read.map_err(|error| match error {
            DecError::AmbiguousNumber { .. } => {
                let separators = [',', '.', ' ', '_', '\''];
                let instead = match (self, text.matches(separators).count()) {
                    (Self::Point, 1) => text.replace(separators, "."),
                    (Self::Point, _) => "it like 1234.50".to_string(),
                    (Self::Comma, _) => "it like 1234,50".to_string(),
                };
                format!("`{text}` could be two different numbers; write {instead}")
            }
            _ => format!("`{text}` is not a number"),
        })
    }
}

/// The mark of each commodity in some books.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    declared: HashMap<String, Mark>,
    /// The `D` commodity, which a bare number takes.
    default_commodity: Option<String>,
    directive: Option<Mark>,
    /// As its amounts are written, for a commodity not declared.
    seen: HashMap<String, Mark>,
    others: Mark,
}

impl Marks {
    /// The marks `journal` writes.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let declared: HashMap<String, Mark> = journal
            .commodity_styles
            .iter()
            .filter_map(|(c, style)| Some((c.0.clone(), Mark::of(style.decimal_mark?))))
            .collect();
        let mut seen: HashMap<String, Mark> = HashMap::new();
        let amounts = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|p| p.generated.is_none())
            .flat_map(|p| {
                let asserted = p.balance_assertion.iter().map(|a| &a.amount);
                p.amounts.iter().chain(asserted)
            });
        for amount in amounts {
            let commodity = &amount.commodity.0;
            if let Some(mark) = shown_mark(amount)
                && !declared.contains_key(commodity)
                && !seen.contains_key(commodity)
            {
                seen.insert(commodity.clone(), mark);
            }
        }
        let mut all = declared.values().chain(seen.values()).peekable();
        let others = if all.peek().is_some() && all.all(|mark| *mark == Mark::Comma) {
            Mark::Comma
        } else {
            Mark::Point
        };
        Self {
            declared,
            default_commodity: journal.default_commodity.as_ref().map(|c| c.0.clone()),
            directive: journal.decimal_mark.map(Mark::of),
            seen,
            others,
        }
    }

    /// The mark amounts in `commodity` are written with (none or empty: a
    /// bare number).
    #[must_use]
    pub fn of_commodity(&self, commodity: Option<&str>) -> Mark {
        let commodity = commodity
            .filter(|c| !c.is_empty())
            .or(self.default_commodity.as_deref())
            .unwrap_or_default();
        self.declared
            .get(commodity)
            .copied()
            .or(self.directive)
            .or_else(|| self.seen.get(commodity).copied())
            .unwrap_or(self.others)
    }
}

/// The mark `amount` shows. The parser gives a commodity written only in
/// whole numbers a point, which says nothing.
fn shown_mark(amount: &Amount) -> Option<Mark> {
    let mark = Mark::of(amount.style.decimal_mark?);
    (mark == Mark::Comma || amount.quantity.places > 0).then_some(mark)
}

/// `word`'s leading number as typed (`3,1` of `3,1km`) and the rest of it.
/// Whether it can be read is [`Mark::read`]'s to say.
pub(super) fn leading(word: &str) -> Option<(&str, &str)> {
    let signed = word.strip_prefix(['-', '+']).unwrap_or(word);
    let rest = signed.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ','));
    let (number, rest) = word.split_at(word.len() - rest.len());
    number
        .contains(|c: char| c.is_ascii_digit())
        .then_some((number, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_each_mark_reads() {
        let table = [
            // typed, books with a point, books with a comma
            ("3", Some("3"), Some("3")),
            ("3.1", Some("3.1"), Some("3.1")),
            ("3,1", None, Some("3.1")),
            ("-4,50", None, Some("-4.50")),
            ("+4.50", Some("4.50"), Some("4.50")),
            (",5", None, Some("0.5")),
            ("1.250", Some("1.250"), Some("1.250")),
            ("1,250", Some("1250"), Some("1.250")),
            ("1,234.50", Some("1234.50"), Some("1234.50")),
            ("1.234,50", None, Some("1234.50")),
            ("1 234,50", None, Some("1234.50")),
            ("1 234.50", Some("1234.50"), Some("1234.50")),
            ("1.234.567", None, Some("1234567")),
            ("1,234,567", Some("1234567"), Some("1234567")),
            ("1,2,3", None, None),
            ("1.2.3", None, None),
            ("12,34.5", None, None),
            ("x", None, None),
            ("", None, None),
        ];
        for (typed, point, comma) in table {
            for (mark, expected) in [(Mark::Point, point), (Mark::Comma, comma)] {
                let read = mark.read(typed).ok().map(super::super::entry::plain);
                assert_eq!(read.as_deref(), expected, "{typed} by {mark:?}");
            }
        }
    }

    #[test]
    fn a_refusal_says_what_to_write() {
        for (mark, typed, says) in [
            (Mark::Point, "2,5", "write 2.5"),
            (Mark::Point, "1.234,50", "write it like 1234.50"),
            (Mark::Comma, "1,2,3", "write it like 1234,50"),
            (Mark::Comma, "x", "`x` is not a number"),
        ] {
            let error = mark.read(typed).expect_err(typed);
            assert!(error.contains(says), "{typed}: {error}");
        }
    }

    #[test]
    fn a_words_leading_number() {
        assert_eq!(leading("3,1km"), Some(("3,1", "km")));
        assert_eq!(leading("-2.5"), Some(("-2.5", "")));
        assert_eq!(leading("1h30m"), Some(("1", "h30m")));
        for word in ["km", "-", ".", "a1", ""] {
            assert_eq!(leading(word), None, "{word}");
        }
    }
}
