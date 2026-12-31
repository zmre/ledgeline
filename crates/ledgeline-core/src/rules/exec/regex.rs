//! The regular expressions of a rules file, read the way hledger reads them.
//!
//! hledger compiles rules-file patterns with regex-tdfa: POSIX extended
//! regular expressions plus the GNU word boundaries (`\b`, `\B`, `\<`, `\>`),
//! case-insensitive, with `^`/`$` matching at line breaks and `.` not
//! matching one, and **leftmost-longest** matching. Rust's `regex` crate is
//! leftmost-first and reads a different escape syntax, so a pattern is never
//! handed to it as written. Instead [`HRegex::compile`] parses the POSIX
//! pattern into a small tree, and then:
//!
//! - renders the tree in Rust's syntax for the yes/no question a matcher asks
//!   (whether a pattern matches somewhere does not depend on leftmost-first
//!   versus leftmost-longest, only *what* it matched does);
//! - runs the tree itself, with POSIX disambiguation, whenever the text a
//!   match covered is needed: the `\1` match groups an `if` block's values
//!   use, and `replace()` in a `%{...}` expression.
//!
//! What hledger was seen to do, and this module does too:
//!
//! - An escaped ordinary character is that character: `\d` is `d`, `\n` is
//!   `n`, `\1` is `1`. Inside brackets a backslash is literal: `[\d]` is a
//!   backslash or a `d`.
//! - A `{` that no digit follows (`x{,2}`, `{gift`) is literal. One that a
//!   digit follows must open a well-formed bound: hledger refuses `x{2`.
//! - Captures follow the POSIX rule: the whole match is the longest at the
//!   leftmost position, then each group and each repetition in order takes the
//!   earliest start and the longest text left to it. `^(a|ab)` on `ab` captures
//!   `ab`, and `0*([0-9]+)` on `0012` captures `12`.
//!
//! Queries and depth options are read the same way ([`matcher`]).
//!
//! What is refused, because hledger rejects it or reads it in a way this
//! module does not reproduce: `(?` groups (`(?i)`, `(?:`), a quantifier
//! following another (`x**`, `x+?`), a quantifier with nothing to repeat, an
//! empty alternative (`a|`), unbalanced parentheses, a trailing backslash,
//! and the collating forms `[.x.]` and `[=x=]`.

use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

/// A pattern this module will not run, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexError {
    /// The pattern as written.
    pub pattern: String,
    /// What is wrong with it.
    pub reason: String,
}

impl std::fmt::Display for RegexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{REGEX_MESSAGE}`{}` can't be used: {}",
            self.pattern, self.reason
        )
    }
}

/// How a [`RegexError`]'s message begins.
const REGEX_MESSAGE: &str = "the regular expression ";

/// Whether `message` is a [`RegexError`]'s, passed on as text (through a
/// `%{...}` expression's error, say).
#[must_use]
pub fn is_regex_message(message: &str) -> bool {
    message.starts_with(REGEX_MESSAGE)
}

/// The most match attempts [`HRegex::captures`] makes for one match before
/// giving up. Rules-file patterns are short and so are CSV fields; a pattern
/// that needs more than this is refused rather than left to run.
const MAX_STEPS: usize = 200_000;

/// The deepest `(` may be nested in a pattern.
const MAX_NESTING: usize = 100;

/// A compiled rules-file regular expression.
#[derive(Debug, Clone)]
pub struct HRegex {
    source: String,
    rust: regex::Regex,
    tree: Node,
    /// Which of the spans the matcher keeps is each match group's.
    groups: Vec<usize>,
    /// How many it keeps.
    spans: usize,
}

/// A captured span, as byte offsets into the searched text.
pub type Span = Option<(usize, usize)>;

/// `pattern`, read as [`HRegex::compile`] reads it, as a plain
/// [`regex::Regex`] for callers that only ask whether it matches: the terms of
/// a query, a depth option. Its text is a rendering, not `pattern`.
///
/// # Errors
///
/// As [`HRegex::compile`], and for a pattern whose program is larger than
/// `size_limit` bytes.
pub fn matcher(pattern: &str, size_limit: usize) -> Result<regex::Regex, RegexError> {
    parsed(pattern).and_then(|(tree, _)| compiled(pattern, &tree, Some(size_limit)))
}

/// `pattern`'s tree, and how many match groups it has.
fn parsed(pattern: &str) -> Result<(Node, usize), RegexError> {
    let mut parser = Parser {
        chars: pattern.chars().collect(),
        at: 0,
        groups: 0,
        nesting: 0,
    };
    let tree = parser
        .alternation()
        .map_err(|reason| refused(pattern, &reason))?;
    if parser.at < parser.chars.len() {
        return Err(refused(pattern, "a `)` has no `(` to close"));
    }
    Ok((tree, parser.groups))
}

/// `tree`, which `pattern` was read as, compiled by the `regex` crate.
fn compiled(
    pattern: &str,
    tree: &Node,
    size_limit: Option<usize>,
) -> Result<regex::Regex, RegexError> {
    let mut rust = String::new();
    render(tree, &mut rust);
    let mut builder = regex::RegexBuilder::new(&rust);
    builder.case_insensitive(true).multi_line(true);
    if let Some(limit) = size_limit {
        builder.size_limit(limit);
    }
    builder.build().map_err(|_| {
        refused(
            pattern,
            "it is not a regular expression this engine can run",
        )
    })
}

fn refused(pattern: &str, reason: &str) -> RegexError {
    RegexError {
        pattern: pattern.to_string(),
        reason: reason.to_string(),
    }
}

impl HRegex {
    /// Compile a pattern as hledger reads it in a rules file.
    ///
    /// # Errors
    ///
    /// A [`RegexError`] for a pattern hledger refuses or one whose meaning this
    /// module does not reproduce (see the module docs).
    pub fn compile(pattern: &str) -> Result<Self, RegexError> {
        let (mut tree, groups) = parsed(pattern)?;
        let mut slots = Slots {
            groups: vec![0; groups],
            next: 1,
        };
        slots.number(&mut tree);
        Ok(Self {
            source: pattern.to_string(),
            rust: compiled(pattern, &tree, None)?,
            tree,
            groups: slots.groups,
            spans: slots.next,
        })
    }

    /// The pattern as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// How many match groups the pattern has.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// Whether the pattern matches anywhere in `text`.
    #[must_use]
    pub fn is_match(&self, text: &str) -> bool {
        self.rust.is_match(text)
    }

    /// The POSIX match in `text` starting at or after byte `from`: element 0
    /// is the whole match, then one entry per group (`None` for a group that
    /// took no part).
    ///
    /// # Errors
    ///
    /// A [`RegexError`] when the match needs more than [`MAX_STEPS`] attempts.
    pub fn captures_from(&self, text: &str, from: usize) -> Result<Option<Vec<Span>>, RegexError> {
        let Some(found) = self.rust.find_at(text, from) else {
            return Ok(None);
        };
        let start = found.start();
        let mut matcher = Matcher { text, steps: 0 };
        let ends = matcher.ends(&self.tree, start, &vec![None; self.spans]);
        if matcher.exhausted() {
            return Err(RegexError {
                pattern: self.source.clone(),
                reason: "it is too complex to match".into(),
            });
        }
        // The Rust engine found a match starting here, so the tree finds one
        // too; if it somehow did not, report no match rather than invent one.
        Ok(ends.by_end.last_key_value().map(|(&end, caps)| {
            let groups = self.groups.iter().map(|&slot| caps[slot]);
            std::iter::once(Some((start, end))).chain(groups).collect()
        }))
    }

    /// [`Self::captures_from`] from the start of `text`.
    ///
    /// # Errors
    ///
    /// As [`Self::captures_from`].
    pub fn captures(&self, text: &str) -> Result<Option<Vec<Span>>, RegexError> {
        self.captures_from(text, 0)
    }

    /// `text` with every match replaced by `replacement`, in which `\N` is
    /// the match's group N (`\0` the whole match). Matches are found left to
    /// right, each leftmost-longest, and an empty match moves on by one
    /// character.
    ///
    /// # Errors
    ///
    /// As [`Self::captures_from`].
    pub fn replace_all(&self, text: &str, replacement: &str) -> Result<String, RegexError> {
        let mut out = String::new();
        let mut at = 0;
        while at <= text.len() {
            let Some(caps) = self.captures_from(text, at)? else {
                break;
            };
            let Some((start, end)) = caps[0] else { break };
            out.push_str(&text[at..start]);
            out.push_str(&expand_groups(replacement, text, &caps));
            if end == start {
                match text[end..].chars().next() {
                    Some(c) => {
                        out.push(c);
                        at = end + c.len_utf8();
                    }
                    None => {
                        at = end + 1;
                        break;
                    }
                }
            } else {
                at = end;
            }
        }
        if at <= text.len() {
            out.push_str(&text[at..]);
        }
        Ok(out)
    }
}

/// `template` with each `\N` (one digit) replaced by group N of `caps` over
/// `text`; a group that took no part, or does not exist, gives nothing.
#[must_use]
pub fn expand_groups(template: &str, text: &str, caps: &[Span]) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(digit) = chars.peek().and_then(|d| d.to_digit(10))
        {
            chars.next();
            if let Some(Some((s, e))) = caps.get(digit as usize) {
                out.push_str(&text[*s..*e]);
            }
            continue;
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------------------
// The tree
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Empty,
    Char(char),
    Any,
    Class(Class),
    LineStart,
    LineEnd,
    WordBoundary,
    NotWordBoundary,
    WordStart,
    WordEnd,
    /// Which match group it is, from 0, and the span the matcher keeps for it.
    Group {
        index: usize,
        slot: usize,
        node: Box<Node>,
    },
    Concat(Vec<Node>),
    Alternation(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        /// The span the matcher keeps for it.
        slot: usize,
    },
}

/// Gives each match group and each repetition a span to keep, in the order they
/// begin in the pattern: what the POSIX rule compares two matches by. Span 0 is
/// the whole match.
struct Slots {
    groups: Vec<usize>,
    next: usize,
}

impl Slots {
    fn number(&mut self, node: &mut Node) {
        match node {
            Node::Group { index, slot, node } => {
                *slot = self.take();
                self.groups[*index] = *slot;
                self.number(node);
            }
            Node::Repeat { node, slot, .. } => {
                *slot = self.take();
                self.number(node);
            }
            Node::Concat(nodes) | Node::Alternation(nodes) => {
                nodes.iter_mut().for_each(|node| self.number(node));
            }
            _ => {}
        }
    }

    fn take(&mut self) -> usize {
        let slot = self.next;
        self.next += 1;
        slot
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Class {
    negated: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Named(&'static str),
}

/// The POSIX character class names a bracket expression may use.
const CLASS_NAMES: [&str; 12] = [
    "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space",
    "upper", "xdigit",
];

struct Parser {
    chars: Vec<char>,
    at: usize,
    groups: usize,
    /// How many groups are open.
    nesting: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn alternation(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.at += 1;
            branches.push(self.concat()?);
        }
        if branches.len() > 1 && branches.contains(&Node::Empty) {
            return Err("an alternative is empty".into());
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alternation(branches)
        })
    }

    fn concat(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            let atom = self.quantified(atom)?;
            items.push(atom);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.remove(0),
            _ => Node::Concat(items),
        })
    }

    fn atom(&mut self) -> Result<Node, String> {
        let c = self.peek().ok_or("unexpected end")?;
        self.at += 1;
        Ok(match c {
            '(' => {
                if self.peek() == Some('?') {
                    return Err("`(?` groups such as `(?i)` are not POSIX".into());
                }
                let index = self.groups;
                self.groups += 1;
                self.nesting += 1;
                if self.nesting > MAX_NESTING {
                    return Err("its groups are nested too deeply".into());
                }
                let inner = self.alternation()?;
                self.nesting -= 1;
                if self.peek() != Some(')') {
                    return Err("a `(` is never closed".into());
                }
                self.at += 1;
                Node::Group {
                    index,
                    slot: 0,
                    node: Box::new(inner),
                }
            }
            '[' => Node::Class(self.bracket()?),
            '.' => Node::Any,
            '^' => Node::LineStart,
            '$' => Node::LineEnd,
            '*' | '+' | '?' => return Err(format!("`{c}` has nothing to repeat")),
            '{' if self.digit_ahead() => {
                return Err("a `{` bound has nothing to repeat".into());
            }
            '\\' => {
                let next = self.peek().ok_or("it ends with a backslash")?;
                self.at += 1;
                match next {
                    'b' => Node::WordBoundary,
                    'B' => Node::NotWordBoundary,
                    '<' => Node::WordStart,
                    '>' => Node::WordEnd,
                    other => Node::Char(other),
                }
            }
            other => Node::Char(other),
        })
    }

    /// A digit is at the cursor. After a `{`, that makes it a bound.
    fn digit_ahead(&self) -> bool {
        self.peek().is_some_and(|c| c.is_ascii_digit())
    }

    /// A well-formed `{n}`, `{n,}` or `{n,m}` at the cursor (just after the
    /// `{`): its bounds and its length.
    fn bound_ahead(&self) -> Option<(u32, Option<u32>, usize)> {
        let rest: String = self.chars[self.at..].iter().collect();
        let close = rest.find('}')?;
        let inside = &rest[..close];
        let (min, max) = match inside.split_once(',') {
            None => {
                let n = digits(inside)?;
                (n, Some(n))
            }
            Some((a, "")) => (digits(a)?, None),
            Some((a, b)) => (digits(a)?, Some(digits(b)?)),
        };
        if max.is_some_and(|max| max < min) {
            return None;
        }
        Some((min, max, inside.chars().count() + 1))
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, String> {
        let mut node = atom;
        let mut quantified = false;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => {
                    self.at += 1;
                    (0, None)
                }
                Some('+') => {
                    self.at += 1;
                    (1, None)
                }
                Some('?') => {
                    self.at += 1;
                    (0, Some(1))
                }
                Some('{') => {
                    let saved = self.at;
                    self.at += 1;
                    match self.bound_ahead() {
                        Some((min, max, len)) => {
                            self.at += len;
                            (min, max)
                        }
                        None if self.digit_ahead() => {
                            return Err("a `{` bound is not `{n}`, `{n,}` or `{n,m}`".into());
                        }
                        None => {
                            self.at = saved;
                            break;
                        }
                    }
                }
                _ => break,
            };
            if quantified {
                return Err("a repetition follows another repetition".into());
            }
            if matches!(
                node,
                Node::LineStart
                    | Node::LineEnd
                    | Node::WordBoundary
                    | Node::NotWordBoundary
                    | Node::WordStart
                    | Node::WordEnd
            ) {
                return Err("an anchor can't be repeated".into());
            }
            quantified = true;
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
                slot: 0,
            };
        }
        Ok(node)
    }

    fn bracket(&mut self) -> Result<Class, String> {
        let mut negated = false;
        if self.peek() == Some('^') {
            negated = true;
            self.at += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or("a `[` is never closed")?;
            self.at += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' {
                match self.peek() {
                    Some(':') => {
                        let rest: String = self.chars[self.at + 1..].iter().collect();
                        let end = rest.find(":]").ok_or("a `[:` class is never closed")?;
                        let name = &rest[..end];
                        let known = CLASS_NAMES
                            .iter()
                            .find(|known| **known == name)
                            .ok_or_else(|| format!("`[:{name}:]` is not a character class"))?;
                        items.push(ClassItem::Named(known));
                        self.at += 1 + name.chars().count() + 2;
                        continue;
                    }
                    Some('.' | '=') => {
                        return Err(
                            "collating elements (`[.x.]`, `[=x=]`) are not supported".into()
                        );
                    }
                    _ => {}
                }
            }
            if self.peek() == Some('-')
                && self.chars.get(self.at + 1).is_some_and(|next| *next != ']')
            {
                let hi = self.chars[self.at + 1];
                self.at += 2;
                if hi < c {
                    return Err(format!("the range `{c}-{hi}` is backwards"));
                }
                items.push(ClassItem::Range(c, hi));
            } else {
                items.push(ClassItem::Char(c));
            }
        }
        Ok(Class { negated, items })
    }
}

fn digits(text: &str) -> Option<u32> {
    (!text.is_empty() && text.chars().all(|c| c.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

// ---------------------------------------------------------------------------
// Rendering for the Rust engine
// ---------------------------------------------------------------------------

fn render(node: &Node, out: &mut String) {
    match node {
        Node::Empty => out.push_str("(?:)"),
        Node::Char(c) => out.push_str(&regex::escape(&c.to_string())),
        Node::Any => out.push('.'),
        Node::Class(class) => render_class(class, out),
        Node::LineStart => out.push('^'),
        Node::LineEnd => out.push('$'),
        Node::WordBoundary => out.push_str(r"\b"),
        Node::NotWordBoundary => out.push_str(r"\B"),
        Node::WordStart => out.push_str(r"\b{start}"),
        Node::WordEnd => out.push_str(r"\b{end}"),
        Node::Group { node: inner, .. } => {
            out.push('(');
            render(inner, out);
            out.push(')');
        }
        Node::Concat(items) => {
            for item in items {
                out.push_str("(?:");
                render(item, out);
                out.push(')');
            }
        }
        Node::Alternation(branches) => {
            out.push_str("(?:");
            for (i, branch) in branches.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                render(branch, out);
            }
            out.push(')');
        }
        Node::Repeat { node, min, max, .. } => {
            out.push_str("(?:");
            render(node, out);
            out.push(')');
            match max {
                Some(max) => {
                    let _ = write!(out, "{{{min},{max}}}");
                }
                None => {
                    let _ = write!(out, "{{{min},}}");
                }
            }
        }
    }
}

fn render_class(class: &Class, out: &mut String) {
    out.push('[');
    if class.negated {
        out.push('^');
    }
    for item in &class.items {
        match item {
            ClassItem::Char(c) => push_class_char(*c, out),
            ClassItem::Range(lo, hi) => {
                push_class_char(*lo, out);
                out.push('-');
                push_class_char(*hi, out);
            }
            ClassItem::Named(name) => {
                let _ = write!(out, "[:{name}:]");
            }
        }
    }
    out.push(']');
}

fn push_class_char(c: char, out: &mut String) {
    if c.is_ascii_punctuation() || c.is_whitespace() {
        out.push('\\');
    }
    if c.is_whitespace() && c != ' ' {
        // `\` before a non-space whitespace char is not an escape Rust knows.
        out.pop();
        let _ = write!(out, "\\x{{{:x}}}", u32::from(c));
        return;
    }
    out.push(c);
}

// ---------------------------------------------------------------------------
// The POSIX matcher, for captures
// ---------------------------------------------------------------------------

/// The ways a node can match from one place: for each end, the captures the
/// POSIX rule prefers.
///
/// The others can be dropped at once. Whatever follows is the same for all that
/// end in one place, and it leaves the spans they differ in as they are.
#[derive(Debug, Default)]
struct Ends {
    by_end: BTreeMap<usize, Vec<Span>>,
}

impl Ends {
    fn one(end: usize, caps: Vec<Span>) -> Self {
        Self {
            by_end: BTreeMap::from([(end, caps)]),
        }
    }

    fn add(&mut self, end: usize, caps: Vec<Span>) {
        match self.by_end.entry(end) {
            Entry::Vacant(place) => {
                place.insert(caps);
            }
            Entry::Occupied(mut best) => {
                if better(&caps, best.get()) {
                    best.insert(caps);
                }
            }
        }
    }

    fn extend(&mut self, others: Self) {
        for (end, caps) in others.by_end {
            self.add(end, caps);
        }
    }
}

struct Matcher<'t> {
    text: &'t str,
    steps: usize,
}

impl Matcher<'_> {
    fn exhausted(&self) -> bool {
        self.steps > MAX_STEPS
    }

    /// How `node` can match at `at`, with `caps` taken before it.
    fn ends(&mut self, node: &Node, at: usize, caps: &[Span]) -> Ends {
        self.steps += 1;
        if self.exhausted() {
            return Ends::default();
        }
        let text = self.text;
        let next_char = text[at..].chars().next();
        let when = |matches: bool| {
            if matches {
                Ends::one(at, caps.to_vec())
            } else {
                Ends::default()
            }
        };
        let after = |next: Option<char>| {
            next.map_or_else(Ends::default, |next| {
                Ends::one(at + next.len_utf8(), caps.to_vec())
            })
        };
        match node {
            Node::Empty => when(true),
            Node::Char(c) => after(next_char.filter(|next| same_char(*c, *next))),
            Node::Any => after(next_char.filter(|next| *next != '\n')),
            Node::Class(class) => after(next_char.filter(|next| class_matches(class, *next))),
            Node::LineStart => when(at == 0 || text[..at].ends_with('\n')),
            Node::LineEnd => when(at == text.len() || text[at..].starts_with('\n')),
            Node::WordBoundary | Node::NotWordBoundary | Node::WordStart | Node::WordEnd => {
                let before = text[..at].chars().next_back().is_some_and(is_word);
                let after = next_char.is_some_and(is_word);
                when(match node {
                    Node::WordBoundary => before != after,
                    Node::NotWordBoundary => before == after,
                    Node::WordStart => !before && after,
                    _ => before && !after,
                })
            }
            Node::Group { slot, node, .. } => {
                let mut inside = self.ends(node, at, caps);
                for (end, caps) in &mut inside.by_end {
                    caps[*slot] = Some((at, *end));
                }
                inside
            }
            Node::Concat(items) => items.iter().fold(when(true), |so_far, item| {
                let mut next = Ends::default();
                for (at, caps) in so_far.by_end {
                    next.extend(self.ends(item, at, &caps));
                }
                next
            }),
            Node::Alternation(branches) => {
                let mut all = Ends::default();
                for branch in branches {
                    all.extend(self.ends(branch, at, caps));
                }
                all
            }
            Node::Repeat {
                node: inner,
                min,
                max,
                slot,
            } => self.repeat(inner, (*min, *max), *slot, at, caps),
        }
    }

    /// `inner` repeated. An iteration that matches nothing is not repeated once
    /// the minimum is met: it could go on forever and changes nothing.
    ///
    /// Two ways to have come as far are both followed when they differ in what
    /// the groups inside took: the next iteration can take some of that again.
    fn repeat(
        &mut self,
        inner: &Node,
        (min, max): (u32, Option<u32>),
        slot: usize,
        start: usize,
        caps: &[Span],
    ) -> Ends {
        let mut all = Ends::default();
        let mut seen: HashSet<(u32, usize, Vec<Span>)> = HashSet::new();
        let mut pending = vec![(0u32, start, caps.to_vec())];
        while let Some((done, at, mut caps)) = pending.pop() {
            if self.exhausted() {
                break;
            }
            if max.is_none_or(|max| done < max) {
                for (end, caps) in self.ends(inner, at, &caps).by_end {
                    if end == at && done >= min {
                        continue;
                    }
                    // Without a most, how many there were stops mattering.
                    let done = if max.is_none() {
                        min.min(done + 1)
                    } else {
                        done + 1
                    };
                    let state = (done, end, caps);
                    if !seen.contains(&state) {
                        seen.insert(state.clone());
                        pending.push(state);
                    }
                }
            }
            if done >= min {
                caps[slot] = Some((start, at));
                all.add(at, caps);
            }
        }
        all
    }
}

/// Whether captures `a` beat `b`, which end in the same place, under the POSIX
/// rule: for each group in order the earlier start, then the longer span; a
/// group that took part beats one that did not.
fn better(a: &[Span], b: &[Span]) -> bool {
    let differ = a.iter().zip(b).find(|(x, y)| x != y);
    match differ {
        Some((Some((from, to)), Some((other_from, other_to)))) => {
            (from, Reverse(to)) < (other_from, Reverse(other_to))
        }
        Some((taken, _)) => taken.is_some(),
        None => false,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Case-insensitive equality, as hledger's rules regexes compare.
fn same_char(pattern: char, c: char) -> bool {
    pattern == c || folded(pattern) == folded(c)
}

fn folded(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn class_matches(class: &Class, c: char) -> bool {
    let lower = folded(c);
    let upper = c.to_uppercase().next().unwrap_or(c);
    let hit = [c, lower, upper]
        .iter()
        .any(|&c| class.items.iter().any(|item| item_matches(item, c)));
    hit != class.negated
}

fn item_matches(item: &ClassItem, c: char) -> bool {
    match item {
        ClassItem::Char(x) => *x == c,
        ClassItem::Range(lo, hi) => (*lo..=*hi).contains(&c),
        ClassItem::Named(name) => {
            c.is_ascii()
                && match *name {
                    "alnum" => c.is_ascii_alphanumeric(),
                    "alpha" => c.is_ascii_alphabetic(),
                    "blank" => c == ' ' || c == '\t',
                    "cntrl" => c.is_ascii_control(),
                    "digit" => c.is_ascii_digit(),
                    "graph" => c.is_ascii_graphic(),
                    "lower" => c.is_ascii_lowercase(),
                    "print" => c.is_ascii_graphic() || c == ' ',
                    "punct" => c.is_ascii_punctuation(),
                    "space" => c.is_ascii_whitespace() || c == '\x0b',
                    "upper" => c.is_ascii_uppercase(),
                    _ => c.is_ascii_hexdigit(),
                }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(pattern: &str, text: &str) -> Vec<Option<String>> {
        let re = HRegex::compile(pattern).unwrap();
        re.captures(text)
            .unwrap()
            .unwrap()
            .iter()
            .map(|span| span.map(|(s, e)| text[s..e].to_string()))
            .collect()
    }

    fn matches(pattern: &str, text: &str) -> bool {
        HRegex::compile(pattern).unwrap().is_match(text)
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert!(matches("coffee", "COFFEE HOUSE"));
        assert!(matches("[a-c]x", "BX"));
    }

    #[test]
    fn captures_are_leftmost_longest() {
        assert_eq!(caps("^(a|ab)", "ab")[1].as_deref(), Some("ab"));
        assert_eq!(caps("^(x|xy)(z?)", "xyz")[1].as_deref(), Some("xy"));
        assert_eq!(caps("^(x|xy)(z?)", "xyz")[2].as_deref(), Some("z"));
        assert_eq!(caps("q(.*)(.*)", "qhello")[1].as_deref(), Some("hello"));
        assert_eq!(caps("q(.*)(.*)", "qhello")[2].as_deref(), Some(""));
        assert_eq!(caps("(a|ab)(c|bcd)", "abcd")[1].as_deref(), Some("a"));
        assert_eq!(caps("(a|ab)(c|bcd)", "abcd")[2].as_deref(), Some("bcd"));
        assert_eq!(caps("x(a*)(ab)?b", "xaab")[1].as_deref(), Some("aa"));
        assert_eq!(caps("x(a*)(ab)?b", "xaab")[2], None);
        assert_eq!(
            caps("(....-..)", "2024-01 SUB")[1].as_deref(),
            Some("2024-01")
        );
    }

    #[test]
    fn a_repetition_outside_the_groups_takes_its_text_first() {
        assert_eq!(
            caps("^CHECK 0*([0-9]+)$", "CHECK 0001234")[1].as_deref(),
            Some("1234")
        );
        assert_eq!(caps("a*(a*)", "aaa")[1].as_deref(), Some(""));
        assert_eq!(caps("a*(a+)b?(b*)", "aabb")[1].as_deref(), Some("a"));
        assert_eq!(caps("a*(a+)b?(b*)", "aabb")[2].as_deref(), Some("b"));
        assert_eq!(caps(".*([0-9]+)", "ref 1234")[1].as_deref(), Some("4"));
    }

    /// What a rules file does to a bank's long memo.
    #[test]
    fn several_wide_groups_match_a_long_field() {
        let memo = "WEB PMT 0042 ".repeat(16);
        let memo = &memo[1..memo.len() - 1];
        let last = |pattern: &str| {
            let found = caps(pattern, memo);
            found.last().cloned().flatten()
        };
        for pattern in [
            "^(.* .*) (.*) (.*)$",
            "^(.*) (.*) (.*) (.*) (.*)$",
            "^.* .* .* .* .* ([0-9]+)$",
            "^(.*) ?(.*) ?(.*) ?([0-9]+)$",
        ] {
            assert!(last(pattern).is_some(), "{pattern}");
        }
        assert_eq!(memo.len(), 206);
        assert_eq!(last("^(.* .*) (.*) (.*)$").as_deref(), Some("0042"));
    }

    #[test]
    fn escapes_read_as_hledger_reads_them() {
        assert!(matches(r"\d", "d"));
        assert!(!matches(r"\d", "5"));
        assert!(matches(r"\w", "w"));
        assert!(matches(r"[\d]", r"\"));
        assert!(matches(r"[a\]", r"\"));
        assert!(!matches(r"x{,2}$", "xx"));
        assert!(matches(r"x{,2}", "x{,2}"));
        assert!(matches("{gift", "{gift} card"));
        assert!(matches("x{y", "x{y"));
        assert!(matches("x{", "x{"));
        assert!(matches(r"\<bar\>", "food bar"));
        assert!(!matches(r"\bfoo\b", "food bar"));
        assert!(matches("[[:digit:]]", "9"));
        assert!(matches("()", "anything"));
    }

    #[test]
    fn line_anchors_and_dot_stop_at_line_breaks() {
        assert!(matches("^second", "first\nsecond"));
        assert!(matches("first$", "first\nsecond"));
        assert!(!matches("t.s", "first\nsecond"));
    }

    #[test]
    fn what_hledger_refuses_is_refused() {
        for bad in [
            "(?i)x", "x**", "x+?", "a|", "*x", "(x", "x)", "x\\", "[[.a.]]", "x{2", "x{2y}",
            "x{3,2}", "{2}",
        ] {
            assert!(HRegex::compile(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn replace_uses_its_own_groups() {
        let re = HRegex::compile(" *ref#([0-9]+)").unwrap();
        assert_eq!(
            re.replace_all("Card REF#123 at Cafe", "").unwrap(),
            "Card at Cafe"
        );
        let re = HRegex::compile(".*ref#([0-9]+).*").unwrap();
        assert_eq!(re.replace_all("a ref#42 b", r"\1").unwrap(), "42");
        let re = HRegex::compile("u").unwrap();
        assert_eq!(re.replace_all("fuel", "oo").unwrap(), "fooel");
    }

    /// Neither a long field nor a long or deeply nested pattern overflows
    /// the stack: run on a 1 MB thread (half a tokio blocking thread's stack;
    /// a debug build's frames are large).
    #[test]
    fn long_fields_and_patterns_do_not_overflow_the_stack() {
        let run = |pattern: String, text: String| -> Result<Option<Span>, String> {
            std::thread::Builder::new()
                .stack_size(1024 * 1024)
                .spawn(move || {
                    let regex = HRegex::compile(&pattern).map_err(|e| e.reason)?;
                    let caps = regex.captures(&text).map_err(|e| e.reason)?;
                    Ok(caps.map(|caps| caps[1]))
                })
                .expect("thread")
                .join()
                .expect("no overflow")
        };
        let long = "a".repeat(20_000);
        assert_eq!(
            run("(.*)".into(), long.clone()),
            Ok(Some(Some((0, 20_000))))
        );
        assert_eq!(
            run("(a|b)+".into(), long.clone()),
            Ok(Some(Some((19_999, 20_000))))
        );
        assert_eq!(
            run("(.*)".into(), "a".repeat(300_000)),
            Err("it is too complex to match".into())
        );
        assert_eq!(
            run(format!("({})", "a".repeat(2_000)), "a".repeat(2_000)),
            Ok(Some(Some((0, 2_000))))
        );
        assert_eq!(
            run(
                format!("{}a{}", "(".repeat(20_000), ")".repeat(20_000)),
                long
            ),
            Err("its groups are nested too deeply".into())
        );
        let nested = format!("{}a{}", "(".repeat(50), ")".repeat(50));
        assert_eq!(run(nested, "a".into()), Ok(Some(Some((0, 1)))));
    }
}
