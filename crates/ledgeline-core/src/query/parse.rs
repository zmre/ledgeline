//! Reading a query: its words, each word's term (hledger's
//! `parseQueryTerm`), and the boolean queries of `expr:`, `any:` and `all:`
//! (hledger's `parseBooleanQuery`).

use regex::Regex;
use std::cmp::Ordering;
use std::collections::BTreeSet;

use super::REGEX_SIZE_LIMIT;
use super::tree::{
    AmountTest, Node, Term, TypeMask, combine_by_type, filter_query, has_term, simplify,
};
use crate::decimal::Dec;
use crate::model::Status;

/// One word of a query.
pub(crate) struct Word<'q> {
    /// As written, quotes and all.
    pub(crate) written: &'q str,
    /// As hledger reads it: its quotes dropped.
    pub(crate) read: String,
    /// It starts with a quote (after its prefix) that nothing closes, which
    /// hledger reads as part of the word.
    pub(crate) unclosed: bool,
}

/// A query's words, as hledger splits them (its `words''`), and the text it
/// leaves unread.
///
/// Words are separated by spaces. Single or double quotes group words only
/// around a whole term or right after its prefix (`'desc:team lunch'`,
/// `desc:"team lunch"`, `not:'team lunch'`); anywhere else a quote is a
/// character like any other (`desc:O'Brien`), and so is one nothing closes.
/// Text right after a closing quote ends the query: hledger drops it and
/// everything after it.
pub(crate) fn words(raw: &str) -> (Vec<Word<'_>>, &str) {
    let mut words = Vec::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        let (word, after) = first_word(rest);
        words.push(word);
        rest = after.trim_start_matches(is_space);
        if rest.len() == after.len() {
            break;
        }
    }
    (words, rest)
}

/// The words of a query, as hledger reads each ([`words`]).
pub(crate) fn tokens(raw: &str) -> Vec<String> {
    words(raw).0.into_iter().map(|word| word.read).collect()
}

/// The word `text` starts with, and the text after it.
fn first_word(text: &str) -> (Word<'_>, &str) {
    let negated = text.strip_prefix("not:").unwrap_or(text);
    let value = PREFIXES
        .iter()
        .find_map(|prefix| negated.strip_prefix(prefix))
        .unwrap_or(negated);
    let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'));
    if let Some(quote) = quote
        && let Some(close) = value[1..].find(quote)
    {
        let prefix = &text[..text.len() - value.len()];
        let (written, after) = text.split_at(prefix.len() + close + 2);
        let word = Word {
            written,
            read: format!("{prefix}{}", strip_quotes(&value[1..=close])),
            unclosed: false,
        };
        return (word, after);
    }
    let end = text.find([' ', '\n', '\r']).unwrap_or(text.len());
    let (written, after) = text.split_at(end);
    let word = Word {
        written,
        read: written.to_string(),
        unclosed: quote.is_some(),
    };
    (word, after)
}

/// How many following terms [`with_quote_hint`] tries joining back on.
const QUOTE_HINT_REACH: usize = 16;

/// `why`, plus the quoted spelling of the term when `failed[0]` only failed
/// because whitespace split it: `acct:^(1200 Accounts Receivable|4000 Sales)`
/// reads as four terms, the first an unclosed group, exactly as in hledger
/// (which refuses the whole file over it). Joining `failed[0]` back to the
/// shortest run of following terms that reads gives the pattern meant.
pub(super) fn with_quote_hint(why: String, failed: &[String]) -> String {
    let joined = (2..=failed.len().min(QUOTE_HINT_REACH))
        .map(|count| failed[..count].join(" "))
        .find(|joined| term(joined, Reader::default()).is_ok());
    match joined {
        Some(joined) => format!(
            "{why} (a pattern with spaces in it needs quotes: `{}`)",
            quoted(&joined)
        ),
        None => why,
    }
}

/// `term` as written in a query, its value quoted: `acct:"a b"`,
/// `not:desc:"a b"`, or the whole term for a bare account pattern.
fn quoted(term: &str) -> String {
    let quote = if term.contains('"') { '\'' } else { '"' };
    let mut rest = term;
    let mut nots = String::new();
    while let Some(after) = rest.strip_prefix("not:") {
        nots.push_str("not:");
        rest = after;
    }
    match rest.split_once(':') {
        Some((prefix, value))
            if ["acct", "desc", "payee", "note", "code", "cur", "tag"].contains(&prefix) =>
        {
            format!("{nots}{prefix}:{quote}{value}{quote}")
        }
        _ => format!("{nots}{quote}{rest}{quote}"),
    }
}

/// The commodities a bare word names, by its pattern.
pub(crate) type Names<'a> = &'a dyn Fn(&Regex) -> BTreeSet<String>;

/// What a query is read against, beyond its own text.
#[derive(Clone, Copy, Default)]
pub(super) struct Reader<'a> {
    /// The day that places a `find:` period relative to it; without one, such
    /// a period is refused.
    pub(super) today: Option<&'a str>,
    /// What a bare word names besides accounts: nothing, unless it is given.
    pub(super) names: Option<Names<'a>>,
}

impl Reader<'_> {
    /// A bare word: an account pattern, and any commodities it names.
    fn bare(self, word: &str) -> Result<Term, String> {
        let account = pattern(word)?;
        let commodities = self.names.map(|names| names(&account)).unwrap_or_default();
        Ok(if commodities.is_empty() {
            Term::Acct(account)
        } else {
            Term::Named(account, commodities)
        })
    }
}

/// One query term (hledger's `parseQueryTerm`): its `not:` prefixes, then
/// its prefix and value, or a bare word ([`Reader::bare`]).
pub(super) fn term(token: &str, reader: Reader<'_>) -> Result<Node, String> {
    let today = reader.today;
    if let Some(rest) = token.strip_prefix("not:") {
        return term(rest, reader).map(|node| Node::Not(Box::new(node)));
    }
    if let Some(value) = token.strip_prefix("::") {
        // hledger 2's short form of `find:`, not an account name.
        return find(value, today).map(Node::Term);
    }
    if token.is_empty() {
        return Ok(Node::Any);
    }
    let (prefix, value) = token.split_once(':').unwrap_or(("", token));
    let term = match prefix {
        "acct" => Term::Acct(pattern(value)?),
        "desc" => Term::Desc(pattern(value)?),
        "payee" => Term::Payee(pattern(value)?),
        "note" => Term::Note(pattern(value)?),
        "code" => Term::Code(pattern(value)?),
        // Not grouped, as in hledger: `cur:EU|\$` reads as `^EU` or `\$$`.
        "cur" => Term::Cur(pattern(&format!("^{value}$"))?),
        "tag" => match value.split_once('=') {
            // hledger reads `tag:payee=X` as `payee:X`, and `tag:note=X` as
            // `note:X`: the description's parts, not a tag.
            Some(("payee", tag_value)) => Term::Payee(pattern(tag_value)?),
            Some(("note", tag_value)) => Term::Note(pattern(tag_value)?),
            Some((name, tag_value)) => Term::Tag(pattern(name)?, Some(pattern(tag_value)?)),
            None => Term::Tag(pattern(value)?, None),
        },
        "amt" => Term::Amt(amount_test(prefix, value)?),
        "change" => Term::Change(amount_test(prefix, value)?),
        "balance" => Term::Balance(amount_test(prefix, value)?),
        "status" => Term::Status(match value {
            "" => Status::Unmarked,
            "!" => Status::Pending,
            "*" => Status::Cleared,
            other => return Err(format!("`status:{other}` is not a status hledger knows")),
        }),
        // hledger's parseBool: only `1` or nothing is true; `yes`, `true`
        // and every other spelling mean virtual.
        "real" => Term::Real(matches!(value, "" | "1")),
        "depth" => Term::Depth(
            value
                .parse()
                .map_err(|_| format!("`depth:{value}` is not a depth this engine reads"))?,
        ),
        "date" => {
            let (start, end) = crate::parse::date_query_bounds(value)
                .ok_or_else(|| format!("`date:{value}` is not a period this engine reads"))?;
            Term::Date(start, end)
        }
        "date2" => {
            let (start, end) = crate::parse::date_query_bounds(value)
                .ok_or_else(|| format!("`date2:{value}` is not a period this engine reads"))?;
            Term::Date2(start, end)
        }
        "type" => Term::Type(TypeMask::parse(value).ok_or_else(|| {
            format!("`type:{value}` is not a set of account type letters (ALERXCVGUM)")
        })?),
        "expr" => return boolean(value, reader),
        "any" => return Ok(Node::AnyPosting(vec![boolean(value, reader)?])),
        "all" => return Ok(Node::AllPostings(vec![boolean(value, reader)?])),
        "find" => find(value, today)?,
        // hledger reads these as options for its web and terminal UIs'
        // account register, not as filters: they match everything, and
        // negated, nothing. Not an account name either.
        "inacct" | "inacctonly" => {
            return Err(format!("`{prefix}:` is not supported yet"));
        }
        // Not a query prefix: an account name with colons in it, which is the
        // common case (`expenses:people-costs`).
        _ => reader.bare(token)?,
    };
    Ok(Node::Term(term))
}

/// A `find:` (or `::`) term: hledger's `parseFindQuery`. Its value is a
/// pattern (case-insensitive, matching anywhere), and, when it also reads as
/// a period with a start or an end, that period's dates match too: `::2024`
/// finds what happened in 2024 as well as the text `2024`. It narrows what
/// a report shows, not its dates.
fn find(value: &str, today: Option<&str>) -> Result<Term, String> {
    let span_on = |today: &str| {
        crate::report_options::dates::period_expression(value, today)
            .ok()
            .filter(|parts| parts.begin.is_some() || parts.end.is_some())
            .map(|parts| (parts.begin, parts.end))
    };
    let span = match today {
        Some(today) => span_on(today),
        None => {
            // A period read on two different days is the same period only
            // when it doesn't depend on the day.
            let span = span_on("2000-01-15");
            if span != span_on("2001-07-20") {
                return Err(format!(
                    "`find:{value}` names a period relative to today, which isn't known here"
                ));
            }
            span
        }
    };
    Ok(Term::Find(pattern(value)?, span))
}

/// hledger's query prefixes, as its boolean queries read a term's prefix
/// (`queryprefixes`, in its order: `date:` before `date2:` is harmless,
/// each has its colon).
pub(crate) const PREFIXES: [&str; 23] = [
    "inacctonly:",
    "inacct:",
    "amt:",
    "change:",
    "balance:",
    "code:",
    "desc:",
    "payee:",
    "note:",
    "acct:",
    "date:",
    "date2:",
    "status:",
    "cur:",
    "real:",
    "depth:",
    "tag:",
    "type:",
    "expr:",
    "any:",
    "all:",
    "find:",
    "::",
];

/// An `expr:` (or `any:`, `all:`) value: hledger's `parseBooleanQuery`.
/// Terms joined by `and` and `or` (in any case, `not` binding tightest, then
/// `and`, then `or`), grouped by parentheses; terms side by side are joined
/// as a query's words are ([`combine_by_type`]). A period inside one isn't
/// read yet: hledger also reads it as the report's dates.
fn boolean(value: &str, reader: Reader<'_>) -> Result<Node, String> {
    let mut parser = Boolean {
        text: value,
        at: 0,
        reader,
    };
    let node = parser
        .spaced()
        .map_err(|why| format!("`{value}` is not a boolean query this engine reads: {why}"))?;
    if has_term(&node, &|term| {
        matches!(term, Term::Date(..) | Term::Date2(..) | Term::Depth(_))
    }) {
        return Err(
            "`date:`, `date2:` and `depth:` inside `expr:`, `any:` or `all:` are not supported yet"
                .to_string(),
        );
    }
    Ok(node)
}

/// A boolean query being read, as hledger's parser reads one. A part that
/// isn't there, with nothing consumed, is `Ok(None)`, and its caller tries
/// something else; once text is consumed, a failure is an error. Text left
/// over at the end is ignored.
struct Boolean<'a> {
    text: &'a str,
    at: usize,
    reader: Reader<'a>,
}

/// hledger's `isNonNewlineSpace`.
fn is_space(c: char) -> bool {
    c.is_whitespace() && c != '\n'
}

/// hledger's `textStripQuotes`: one pair of matching outer quotes off.
fn strip_quotes(text: &str) -> &str {
    ['\'', '"']
        .iter()
        .find_map(|quote| {
            text.strip_prefix(*quote)
                .and_then(|inner| inner.strip_suffix(*quote))
        })
        .unwrap_or(text)
}

impl<'a> Boolean<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    /// Spaces (not newlines): how many bytes were skipped.
    fn spaces(&mut self) -> usize {
        let rest = self.rest();
        let skipped = rest.len() - rest.trim_start_matches(is_space).len();
        self.at += skipped;
        skipped
    }

    /// Spaces, `word` in any case, then one or more spaces; nothing
    /// consumed when it isn't there.
    fn keyword(&mut self, word: &str) -> bool {
        let start = self.at;
        self.spaces();
        let found = self
            .rest()
            .get(..word.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(word));
        if found {
            self.at += word.len();
            if self.spaces() > 0 {
                return true;
            }
        }
        self.at = start;
        false
    }

    /// Or-expressions separated by spaces, combined as a query's words are.
    fn spaced(&mut self) -> Result<Node, String> {
        let mut nodes = vec![self.or_exprs()?];
        while self.spaces() > 0 {
            nodes.push(self.or_exprs()?);
        }
        Ok(match nodes.len() {
            1 => simplify(nodes.remove(0)),
            _ => combine_by_type(nodes),
        })
    }

    /// And-expressions separated by `or`. hledger refuses a period in one
    /// of several: they could make disjoint report periods.
    fn or_exprs(&mut self) -> Result<Node, String> {
        let mut nodes = vec![self.and_exprs()?];
        while self.keyword("or") {
            nodes.push(self.and_exprs()?);
        }
        if nodes.len() > 1
            && nodes.iter().any(|node| {
                filter_query(node, &|q| {
                    matches!(q, Node::Term(Term::Date(..) | Term::Date2(..)))
                }) != Node::Any
            })
        {
            return Err("sorry, using date: in OR expressions is not supported.".to_string());
        }
        Ok(match nodes.len() {
            1 => simplify(nodes.remove(0)),
            _ => simplify(Node::Or(nodes)),
        })
    }

    /// Possibly negated terms separated by `and`; none at all matches
    /// everything.
    fn and_exprs(&mut self) -> Result<Node, String> {
        let Some(first) = self.maybe_not()? else {
            return Ok(Node::Any);
        };
        let mut nodes = vec![first];
        while self.keyword("and") {
            nodes.push(self.maybe_not()?.ok_or_else(|| self.expected())?);
        }
        Ok(match nodes.len() {
            1 => simplify(nodes.remove(0)),
            _ => simplify(Node::And(nodes)),
        })
    }

    /// The error for a term that isn't where one must be.
    fn expected(&self) -> String {
        let rest = self.rest().trim_end();
        if rest.is_empty() {
            "it ends where a query term should be".to_string()
        } else {
            format!("expected a query term, not `{rest}`")
        }
    }

    /// `not` (any case, then spaces; `not:` is a term's prefix), then a
    /// term or a parenthesised expression.
    fn maybe_not(&mut self) -> Result<Option<Node>, String> {
        let start = self.at;
        let rest = self.rest();
        let negated = rest
            .get(..3)
            .is_some_and(|head| head.eq_ignore_ascii_case("not"))
            && !rest[3..].starts_with(':')
            && {
                self.at += 3;
                self.spaces() > 0
            };
        if !negated {
            self.at = start;
            return self.term_or_group();
        }
        let node = self.term_or_group()?.ok_or_else(|| self.expected())?;
        Ok(Some(Node::Not(Box::new(node))))
    }

    fn term_or_group(&mut self) -> Result<Option<Node>, String> {
        let Some(after) = self.rest().strip_prefix('(') else {
            return self.query_term();
        };
        self.at = self.text.len() - after.len();
        self.spaces();
        let node = self.spaced()?;
        self.spaces();
        match self.rest().strip_prefix(')') {
            Some(after) => {
                self.at = self.text.len() - after.len();
                Ok(Some(node))
            }
            None => Err("a parenthesis is never closed".to_string()),
        }
    }

    /// One term: its prefixes (`not:`s, then one of hledger's), then its
    /// value, quoted or running to the next space or `)` (and not one of
    /// the words `not`, `and`, `or` then a space).
    fn query_term(&mut self) -> Result<Option<Node>, String> {
        match self.query_word()? {
            Some(word) => term(&word, self.reader).map(Some),
            None => Ok(None),
        }
    }

    /// The text of one term ([`Self::query_term`]), its value unquoted.
    fn query_word(&mut self) -> Result<Option<String>, String> {
        let start = self.at;
        let mut prefix = String::new();
        loop {
            let rest = self.rest();
            if rest.starts_with("not:") {
                prefix.push_str("not:");
                self.at += 4;
                continue;
            }
            if let Some(found) = PREFIXES.iter().find(|p| rest.starts_with(**p)) {
                prefix.push_str(found);
                self.at += found.len();
            }
            break;
        }
        let rest = self.rest();
        let quoted = rest.chars().next().and_then(|quote| {
            let inside = rest.strip_prefix(['\'', '"'])?;
            let close = inside.find(quote)?;
            Some((&inside[..close], close + 2))
        });
        let value = match quoted {
            Some((value, used)) => {
                self.at += used;
                strip_quotes(value)
            }
            None => {
                let lower = rest.to_ascii_lowercase();
                if ["not ", "and ", "or "].iter().any(|k| lower.starts_with(k)) {
                    if self.at == start {
                        return Ok(None);
                    }
                    return Err(self.expected());
                }
                let end = rest.find([')', ' ', '\n', '\r']).unwrap_or(rest.len());
                self.at += end;
                &rest[..end]
            }
        };
        Ok(Some(format!("{prefix}{value}")))
    }
}

/// A term that belongs to the report rather than to what it counts: its
/// dates, its detail, a test of its totals, or the account it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportTerm {
    Date,
    Date2,
    Depth,
    Change,
    Balance,
    InAcct,
    InAcctOnly,
}

impl ReportTerm {
    const ALL: [Self; 7] = [
        Self::Date,
        Self::Date2,
        Self::Depth,
        Self::Change,
        Self::Balance,
        Self::InAcct,
        Self::InAcctOnly,
    ];

    /// The prefix it is written with.
    pub(crate) fn prefix(self) -> &'static str {
        match self {
            Self::Date => "date:",
            Self::Date2 => "date2:",
            Self::Depth => "depth:",
            Self::Change => "change:",
            Self::Balance => "balance:",
            Self::InAcct => "inacct:",
            Self::InAcctOnly => "inacctonly:",
        }
    }

    /// The one `word` is, negated or not.
    fn of(word: &str) -> Option<Self> {
        let word = without_nots(word);
        Self::ALL
            .into_iter()
            .find(|term| word.starts_with(term.prefix()))
    }
}

/// `word` without its `not:` prefixes.
fn without_nots(word: &str) -> &str {
    let mut rest = word;
    while let Some(after) = rest.strip_prefix("not:") {
        rest = after;
    }
    rest
}

/// The first [`ReportTerm`] in the query `raw`, inside a boolean query too,
/// whether or not the rest of it can be read.
pub(crate) fn report_term(raw: &str) -> Option<ReportTerm> {
    tokens(raw).iter().find_map(|word| {
        let boolean = ["expr:", "any:", "all:"]
            .iter()
            .find_map(|prefix| without_nots(word).strip_prefix(prefix));
        match boolean {
            Some(value) => boolean_words(value).find_map(|word| ReportTerm::of(&word)),
            None => ReportTerm::of(word),
        }
    })
}

/// The terms of a boolean query, in order, whatever joins or groups them.
fn boolean_words(value: &str) -> impl Iterator<Item = String> + '_ {
    let mut parser = Boolean {
        text: value,
        at: 0,
        reader: Reader::default(),
    };
    std::iter::from_fn(move || {
        loop {
            let rest = parser.rest();
            let term = rest.trim_start_matches(|c: char| c.is_whitespace() || "()".contains(c));
            parser.at += rest.len() - term.len();
            if term.is_empty() {
                return None;
            }
            let start = parser.at;
            if let Ok(Some(word)) = parser.query_word() {
                return Some(word);
            }
            // `and`, `or` or `not`, or a prefix with one of them after it.
            if parser.at == start {
                parser.at += term.find(char::is_whitespace).unwrap_or(term.len());
            }
        }
    })
}

/// `amt:` — `[<|<=|>|>=|=]AMOUNT`, signed when the number is written with a
/// sign or is zero. AMOUNT is a number with an optional commodity symbol
/// before or after it, spaced or not, the sign on either side of a leading
/// symbol (`$50`, `-$50`, `$-50`, `50 EUR`, `EUR-4`, `"A B" 7`). The number
/// has a `.` decimal mark and no digit groups, as hledger requires.
pub(super) fn amount_test(prefix: &str, value: &str) -> Result<AmountTest, String> {
    let (operator, amount) = ["<=", ">=", "<", ">", "="]
        .iter()
        .find_map(|op| value.strip_prefix(op).map(|rest| (*op, rest)))
        .unwrap_or(("=", value));
    let unreadable = || format!("`{prefix}:{value}` is not an amount this engine reads");
    let (number, commodity) = split_amount(amount.trim()).ok_or_else(unreadable)?;
    let n = Dec::parse(&number, '.').map_err(|_| unreadable())?;
    let signed = number.starts_with(['+', '-']) || n == Dec::new(0, 0);
    let accept = match operator {
        "<" => (Ordering::Less, None),
        ">" => (Ordering::Greater, None),
        "<=" => (Ordering::Less, Some(Ordering::Equal)),
        ">=" => (Ordering::Greater, Some(Ordering::Equal)),
        _ => (Ordering::Equal, None),
    };
    Ok(AmountTest {
        accept,
        signed,
        n,
        commodity,
    })
}

/// Split an `amt:` amount into its signed number and its commodity symbol,
/// or `None` when it isn't one number with at most one symbol and one sign.
fn split_amount(text: &str) -> Option<(String, Option<String>)> {
    fn sign(text: &str) -> (Option<char>, &str) {
        match text.chars().next() {
            Some(c @ ('+' | '-')) => (Some(c), text[1..].trim_start()),
            _ => (None, text),
        }
    }
    fn symbol(text: &str) -> Option<(String, &str)> {
        if let Some(quoted) = text.strip_prefix('"') {
            let (inside, rest) = quoted.split_once('"')?;
            return (!inside.is_empty()).then(|| (inside.to_string(), rest.trim_start()));
        }
        let end = text
            .find(|c: char| {
                c.is_ascii_digit() || c.is_whitespace() || "-+.,;@*\"{}=()[]<>".contains(c)
            })
            .unwrap_or(text.len());
        (end > 0).then(|| (text[..end].to_string(), text[end..].trim_start()))
    }
    let (sign_before, rest) = sign(text);
    let (prefix, rest) = match symbol(rest) {
        Some((symbol, rest)) => (Some(symbol), rest),
        None => (None, rest),
    };
    let (sign_after, rest) = sign(rest);
    let sign = match (sign_before, sign_after) {
        (Some(_), Some(_)) => return None,
        (a, b) => a.or(b),
    };
    let digits = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    if digits == 0 {
        return None;
    }
    let (number, rest) = (&rest[..digits], rest[digits..].trim_start());
    let suffix = match (rest.is_empty(), &prefix) {
        (true, _) => None,
        (false, Some(_)) => return None,
        (false, None) => {
            let (symbol, rest) = symbol(rest)?;
            if !rest.is_empty() {
                return None;
            }
            Some(symbol)
        }
    };
    let number = sign.map_or_else(|| number.to_string(), |s| format!("{s}{number}"));
    Some((number, prefix.or(suffix)))
}

/// A case-insensitive infix regex in hledger's dialect, as every hledger
/// query pattern is.
pub(crate) fn pattern(text: &str) -> Result<Regex, String> {
    crate::rules::exec::regex::matcher(text, REGEX_SIZE_LIMIT)
        .map_err(|_| format!("`{text}` is not a regular expression this engine reads"))
}
