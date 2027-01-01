//! Outside text (a payee, a memo, a check number, a category name) made safe
//! to write into a journal, so that both Ledgeline and hledger read back what
//! was meant.
//!
//! hledger's journal format has no escapes. A `(` at the start of a payee
//! opens a transaction code, `[12/31]` in a posting's comment moves the
//! posting to another day, `8841: X` is a tag, and `Food:` is an account name
//! it refuses. Every importer writes someone else's text, so the rules for
//! each place text can go live here, once:
//!
//! | Written as              | Function         |
//! |-------------------------|------------------|
//! | a description           | [`description`]  |
//! | a transaction code      | [`code`]         |
//! | free text in a comment  | [`comment`]      |
//! | a tag's value           | [`tag_value`]    |
//! | an account name         | [`account_name`] |
//!
//! They are for text nobody wrote *as journal syntax*. What a person types
//! into a comment may well be a tag or a date, and is left alone.
//!
//! A description beginning with `(`, `*` or `!` needs nothing here: the writer
//! puts an empty code in front of it ([`empty_code_needed`]), so the text
//! itself is unchanged.
//!
//! Each function is idempotent. Checked against hledger 2.0.99 and 1.52.4.

use crate::model::Status;
use crate::parse::{self, is_bracket_date, parse_tags};

/// `text` on one line, with nothing that starts a comment: a line break
/// becomes a space and `;` a comma, neither of which can be written literally
/// in a description, a comment line or an account name.
///
/// Everything else inside the text stays as it is. A re-import compares
/// descriptions with the ones already written, so this can't tidy more than it
/// has to.
#[must_use]
pub fn single_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ").replace(';', ",")
}

/// `text` as a transaction's description.
#[must_use]
pub fn description(text: &str) -> String {
    single_line(text).trim().to_string()
}

/// `text` as a transaction's code, without its brackets: a code ends at the
/// first `)`. Empty when there is nothing to write.
#[must_use]
pub fn code(text: &str) -> String {
    single_line(text).replace(['(', ')'], "").trim().to_string()
}

/// `text` as free text in a comment: no part of it is read as a tag, or as a
/// posting date.
///
/// - A `:` touching the word before it gets a space there (`8841 : STORE`),
///   which is how hledger writes "not a tag". A web address keeps its colon:
///   as the tag `https` it does no harm, and split up it is no use.
/// - `[12/31]` becomes `[ 12/31]`. In a posting's comment the brackets would
///   set its date.
#[must_use]
pub fn comment(text: &str) -> String {
    undated(untagged(&plain(text)).trim())
}

/// `text` as the value of a tag: a comma would end it, so commas become
/// spaces and runs of spaces collapse (`Acme, Inc.` is `Acme Inc.`).
#[must_use]
pub fn tag_value(text: &str) -> String {
    undated(&spaced(&plain(text).replace(',', " ")))
}

/// `raw` as an account name. Each `:`-separated part is cleaned on its own:
///
/// - control characters and runs of spaces become one space (two spaces end
///   an account name in a posting), and `;` a comma;
/// - an empty part goes (`Food:`, `A::B`), as hledger 2 refuses it;
/// - a final part in braces loses them (`Food:{x}`): hledger 2 reads it as a
///   lot, and refuses it when it isn't one;
/// - a leading `(` or `[` goes with its partner, and so does a leading `*` or
///   `!`: they make a posting virtual, or marked.
///
/// Empty when nothing is left.
#[must_use]
pub fn account_name(raw: &str) -> String {
    let mut name = whole_parts(raw);
    // Taking one mark off can uncover another (`{(x)}`), and each pass that
    // changes the name shortens it.
    loop {
        let next = whole_parts(&without_lot(&without_mark(&name)));
        if next == name {
            return name;
        }
        name = next;
    }
}

/// The posting date and secondary date `comment` sets on a posting of a
/// transaction dated `txn_date`: its `date:`/`date2:` tags, or `[DATE=DATE2]`.
/// Neither when the comment sets none, or one that can't be read (writing it
/// is then refused with what is wrong).
///
/// For a comment written as journal syntax, by a person or by hledger, whose
/// dates are meant: the editor refuses a posting date nobody asked for.
#[must_use]
pub fn posting_dates(comment: &str, txn_date: &str) -> (Option<String>, Option<String>) {
    let tags: Vec<_> = comment.lines().flat_map(parse_tags).collect();
    parse::posting_dates(comment, &tags, parse::iso_year(txn_date)).unwrap_or_default()
}

/// Whether a header needs an empty code (`()`) before `description`, which
/// would otherwise be read as a code or a status mark: `() (K.17)STORE`,
/// `() * STORE`. hledger reads back an empty code and the description exactly.
#[must_use]
pub fn empty_code_needed(status: Status, description: &str) -> bool {
    description.starts_with('(')
        || (status == Status::Unmarked && description.starts_with(['*', '!']))
}

/// `text` with no tag in it, web addresses aside: every `:` that touches the
/// text before it gets a space there. hledger counts a comma as part of a
/// tag's name (`,:x`), so this looks at the character, not the word.
fn untagged(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // A tag's value runs to the next comma, so nothing after an address's own
    // colon is another tag until then.
    let mut in_address = false;
    for (at, c) in text.char_indices() {
        if c == ',' {
            in_address = false;
        } else if c == ':' && !in_address && out.ends_with(|p: char| p != ':' && !p.is_whitespace())
        {
            in_address = text[at..].starts_with("://") && ends_with_scheme(&out);
            if !in_address {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

/// Whether `text` ends in what can begin a web address. With nothing there,
/// `,://:` is the tag `,` to hledger and `//` to Ledgeline, and `date://` would
/// set the posting's date.
fn ends_with_scheme(text: &str) -> bool {
    let other = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.');
    let scheme = text.rsplit(other).next().unwrap_or_default();
    !scheme.is_empty() && !["date", "date2"].contains(&scheme.to_ascii_lowercase().as_str())
}

/// `text` with no `[…]` group hledger would read as a posting's date.
fn undated(text: &str) -> String {
    let mut groups = text.split('[');
    let mut out = groups.next().unwrap_or_default().to_string();
    for group in groups {
        out.push('[');
        if group
            .split_once(']')
            .is_some_and(|(inside, _)| is_bracket_date(inside))
        {
            out.push(' ');
        }
        out.push_str(group);
    }
    out
}

/// [`single_line`], with every other control character or unusual space as a
/// plain one: Ledgeline and hledger disagree on which of those are spaces.
fn plain(text: &str) -> String {
    single_line(text).replace(|c: char| c.is_control() || c.is_whitespace(), " ")
}

/// `text`'s words, one space apart.
fn spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `name` with each part's text on one line, tidily spaced, and no empty part.
fn whole_parts(name: &str) -> String {
    plain(name)
        .split(':')
        .map(spaced)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(":")
}

/// `name` without a leading mark that means something in a posting.
fn without_mark(name: &str) -> String {
    let Some(mark) = name.chars().next() else {
        return String::new();
    };
    let rest = &name[mark.len_utf8()..];
    let partner = match mark {
        '(' => ')',
        '[' => ']',
        '*' | '!' => return rest.to_string(),
        _ => return name.to_string(),
    };
    rest.replacen(partner, "", 1)
}

/// `name` without the braces of a final part in braces.
fn without_lot(name: &str) -> String {
    let (parent, last) = match name.rsplit_once(':') {
        Some((parent, last)) => (Some(parent), last),
        None => (None, name),
    };
    match (
        parent,
        last.strip_prefix('{').and_then(|l| l.strip_suffix('}')),
    ) {
        (Some(parent), Some(inside)) => format!("{parent}:{inside}"),
        (None, Some(inside)) => inside.to_string(),
        (_, None) => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_is_one_line_with_no_comment_mark() {
        assert_eq!(description("Reed; Vale LLP"), "Reed, Vale LLP");
        assert_eq!(description(" Harbor\r\nMarket\n"), "Harbor  Market");
        assert_eq!(description("(K.17)HARBOR"), "(K.17)HARBOR");
        // hledger keeps these at the ends of a description; Ledgeline doesn't.
        assert_eq!(description("\u{85}Harbor\u{2028}"), "Harbor");
    }

    #[test]
    fn a_code_never_closes_early() {
        assert_eq!(code("10(4)1"), "1041");
        assert_eq!(code(" a;b "), "a,b");
        assert_eq!(code("()"), "");
    }

    #[test]
    fn a_comment_holds_no_tag() {
        for (raw, written) in [
            ("8841: HARBOR", "8841 : HARBOR"),
            ("8841 : HARBOR", "8841 : HARBOR"),
            ("a: b:c, d:e", "a : b :c, d :e"),
            ("a : b:c", "a : b :c"),
            ("date: Friday", "date : Friday"),
            ("::x", "::x"),
            (",:x", ", :x"),
            ("plain, words", "plain, words"),
        ] {
            assert_eq!(comment(raw), written, "{raw:?}");
            assert_eq!(parse_tags(&comment(raw)), [], "{raw:?}");
        }
    }

    #[test]
    fn a_comment_keeps_a_web_address_whole() {
        assert_eq!(
            comment("see https://shop.example/a:b, ref: 7"),
            "see https://shop.example/a:b, ref : 7"
        );
        assert_eq!(comment("ref: https://a.example"), "ref : https://a.example");
    }

    #[test]
    fn brackets_never_set_a_date() {
        for (raw, written) in [
            ("due [12/31]", "due [ 12/31]"),
            ("[2/30] [=1-2] [1.5]", "[ 2/30] [ =1-2] [ 1.5]"),
            ("[[12/31]]", "[[ 12/31]]"),
            // Not dates to hledger either.
            (
                "item [2], [paid], [=], [12/31",
                "item [2], [paid], [=], [12/31",
            ),
        ] {
            assert_eq!(comment(raw), written, "{raw:?}");
        }
        assert_eq!(tag_value("Acme, Inc. [1/2]"), "Acme Inc. [ 1/2]");
    }

    #[test]
    fn a_comment_s_own_dates_are_read_as_the_parser_reads_them() {
        let some = |date: &str| Some(date.to_string());
        for (comment, dates) in [
            ("paid [1/7]\n", (some("2026-01-07"), None)),
            (
                "a\ndate: 2026-02-01, date2: 3/4\n",
                (some("2026-02-01"), some("2026-03-04")),
            ),
            ("item [2]\n", (None, None)),
            ("[2/30]\n", (None, None)),
        ] {
            assert_eq!(posting_dates(comment, "2026-01-05"), dates, "{comment:?}");
        }
    }

    #[test]
    fn an_account_name_is_one_hledger_accepts() {
        for (raw, written) in [
            ("Food:", "Food"),
            (":Food::Out", "Food:Out"),
            ("Food:{x}", "Food:x"),
            ("Food:{}", "Food"),
            ("Food:{ {x} }", "Food:x"),
            ("Food:{x}b:{y}:z", "Food:{x}b:{y}:z"),
            ("Pets  and\tgarden", "Pets and garden"),
            ("Pets\u{a0}\u{a0}garden", "Pets garden"),
            ("Tax; state", "Tax, state"),
            ("(Old) Card", "Old Card"),
            ("[Old Card]", "Old Card"),
            ("* ! Food", "Food"),
            ("{(x)}", "x"),
            ("No. 5 #2 = @x", "No. 5 #2 = @x"),
            (" : ;", ","),
            ("::", ""),
        ] {
            assert_eq!(account_name(raw), written, "{raw:?}");
            assert_eq!(account_name(written), written, "{raw:?} again");
        }
    }

    #[test]
    fn an_empty_code_protects_only_what_needs_it() {
        use Status::{Cleared, Unmarked};
        assert!(empty_code_needed(Unmarked, "(x) y"));
        assert!(empty_code_needed(Cleared, "(x"));
        assert!(empty_code_needed(Unmarked, "* y"));
        assert!(!empty_code_needed(Cleared, "* y"));
        assert!(!empty_code_needed(Unmarked, "y (x)"));
        assert!(!empty_code_needed(Unmarked, ""));
    }
}
