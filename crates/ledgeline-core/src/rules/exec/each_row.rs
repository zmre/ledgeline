//! `each row`: postings generated from each row of a record group.
//!
//! The block is on hledger's csv-merge-rules branch, not yet in a release;
//! this follows that branch's manual and its `csv-merge.test` cases, and
//! what its binary was seen to do:
//!
//! - One `each row` block per rules file (counting included files), at top
//!   level, its rules indented below it. Its rules are `account`, `amount`,
//!   `amount-in`, `amount-out`, `balance`, `comment` and `currency`, plus
//!   `if`, `ifs` and `posting`; a numbered name or any other rule is an
//!   error.
//! - Indentation shows nesting: a `posting` block or `if` rule contains the
//!   lines below it indented more than it is (a tab counts as one space); an
//!   `if` rule's further matchers are the lines below it indented as much as
//!   it. An `ifs` table runs to the next empty line. Empty and comment lines
//!   don't end the block.
//! - A `posting` block can't contain another (even through an `if`); an
//!   `if` can't contain another `if` or an `ifs` table, nor both posting
//!   fields and `posting` blocks.
//! - With no `posting` block anywhere, the block's rules make one posting
//!   per row. With any, each `posting` block (each one inside a matching
//!   `if`) makes one, in the order written, and the block's own rules are
//!   defaults: a posting's own value for a field wins, `amount`, `amount-in`
//!   and `amount-out` counting as one field, and an empty value still wins.
//!   A row matching no `posting` block makes nothing.
//! - Within one level, as at top level: an `if` rule's or table row's value
//!   beats the unconditional one whatever their order, the last of several
//!   wins, and an unconditional value's `\N` reads the matching blocks'
//!   groups. A posting block doesn't see the groups of an `if` around it, or
//!   of the block's own `if` rules.
//! - `%FIELD` is the current row's field, `%FIELD_N` row N's (`_1` the
//!   first row's); a whole-record matcher sees the current row.
//! - The currency is the posting's, else the block's, else the top-level
//!   `currency` rule's.
//! - Amounts, accounts and balances work as for a numbered posting, without
//!   the unnumbered `amount`'s special cases (no negated copy, no cost
//!   conversion).
//! - Postings from numbered rules come first, then each row's in turn.
//!
//! Not run here, and refused as unsupported: a `%{...}` reference to an
//! hledger field inside the block. The branch reads `amount`, `balance`,
//! `comment` and `currency` there as the posting's own fields, but a posting
//! block's references don't see the block's defaults, nor `currency` the
//! top-level rule, and the other fields are empty: too many special cases to
//! reproduce without a test for each.

use std::path::Path;
use std::sync::Arc;

use super::ExecError;
use super::eval::{Formats, Group, Values, block_matches};
use super::program::{
    self, Assignment, Block, Column, Loc, Matcher, Program, err, loc, matcher_into, split_word,
};
use crate::rules::{self, HledgerField, NumberedField};

/// The fields an `each row` block can set.
const FIELDS: [&str; 7] = [
    "account",
    "amount",
    "amount-in",
    "amount-out",
    "balance",
    "comment",
    "currency",
];

/// The amount fields, which a posting overrides as one.
const AMOUNTS: [&str; 3] = ["amount", "amount-in", "amount-out"];

/// One level's rules: unconditional assignments, and `if` rules and table
/// rows holding more.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub top: Vec<Assignment>,
    pub blocks: Vec<Block>,
}

impl Rules {
    fn is_empty(&self) -> bool {
        self.top.is_empty() && self.blocks.is_empty()
    }
}

/// A `posting` block.
#[derive(Debug, Clone)]
pub struct RowPosting {
    /// The `if` rule around it: its matchers, in a block with no rules.
    pub when: Option<Block>,
    pub rules: Rules,
    pub loc: Loc,
}

/// An `each row` block.
#[derive(Debug, Clone)]
pub struct EachRow {
    /// The block's own rules: each row's posting, or the defaults of its
    /// `posting` blocks.
    pub rules: Rules,
    /// The `posting` blocks, in the order written. Empty for the short form.
    pub postings: Vec<RowPosting>,
    pub loc: Loc,
}

/// One line of the block.
struct Line<'t> {
    number: u32,
    /// Leading spaces and tabs, a tab counting as one.
    indent: usize,
    /// The text after the indentation, trailing spaces removed.
    text: &'t str,
}

impl Line<'_> {
    fn is_blank(&self) -> bool {
        self.text.is_empty()
    }
}

/// Where a run of rules sits, for what it may contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    Block,
    Posting,
    /// An `if` rule's body, inside a posting block or not.
    If {
        in_posting: bool,
    },
}

impl Within {
    fn in_posting(self) -> bool {
        matches!(self, Self::Posting | Self::If { in_posting: true })
    }
}

/// What one run of rules held.
#[derive(Default)]
struct Run {
    rules: Rules,
    postings: Vec<RowPosting>,
    any: bool,
}

/// Read an `each row` block: `lines` are its header and body, the header on
/// line `first_line` of `file`.
///
/// # Errors
///
/// An [`ExecError`] at the first line hledger's csv-merge-rules branch
/// refuses, or one this engine doesn't run.
pub fn parse(lines: &[&str], file: &Arc<Path>, first_line: u32) -> Result<EachRow, ExecError> {
    let mut body = Vec::new();
    for (i, raw) in lines.iter().enumerate().skip(1) {
        let number = first_line + u32::try_from(i).unwrap_or(0);
        let content = raw.trim_end_matches([' ', '\t', '\r']);
        let text = content.trim_start_matches([' ', '\t']);
        if text.starts_with('*') {
            return Err(err(
                &loc(file, number),
                "a line beginning with `*` is not a comment",
            ));
        }
        if program::is_comment(text) {
            continue;
        }
        body.push(Line {
            number,
            indent: content.len() - text.len(),
            text,
        });
    }
    let mut parser = Parser {
        lines: body,
        at: 0,
        file: Arc::clone(file),
    };
    let header = loc(file, first_line);
    let run = parser.rules(0, Within::Block)?;
    if !run.any {
        return Err(err(
            &header,
            "start of each row block found, but no rules afterward\n\
             (the rules in an each row block should be indented)",
        ));
    }
    let each = EachRow {
        rules: run.rules,
        postings: run.postings,
        loc: header,
    };
    refuse_hledger_references(&each)?;
    Ok(each)
}

/// Refuse a `%{...}` reference to an hledger field anywhere in the block
/// (see the module docs).
fn refuse_hledger_references(each: &EachRow) -> Result<(), ExecError> {
    let levels =
        std::iter::once(&each.rules).chain(each.postings.iter().map(|posting| &posting.rules));
    for rules in levels {
        let all = rules
            .top
            .iter()
            .chain(rules.blocks.iter().flat_map(|b| b.assignments.iter()));
        for assignment in all {
            if let Some(name) = assignment.template.hledger_refs().first() {
                return Err(err(
                    &assignment.loc,
                    format!(
                        "`%{{{name}}}` in an each row block is not supported here; refer to CSV \
                         fields instead"
                    ),
                )
                .unsupported());
            }
        }
    }
    Ok(())
}

struct Parser<'t> {
    lines: Vec<Line<'t>>,
    at: usize,
    file: Arc<Path>,
}

impl Parser<'_> {
    fn loc(&self, line: &Line<'_>) -> Loc {
        loc(&self.file, line.number)
    }

    /// The rules indented more than `parent`, from the current line on.
    fn rules(&mut self, parent: usize, within: Within) -> Result<Run, ExecError> {
        let mut run = Run::default();
        while let Some(line) = self.lines.get(self.at) {
            if line.is_blank() {
                self.at += 1;
                continue;
            }
            if line.indent <= parent {
                break;
            }
            let at = self.loc(line);
            let indent = line.indent;
            let text = line.text;
            let (word, rest) = split_word(text);
            if word == "posting" && rest.trim().is_empty() {
                if within.in_posting() {
                    return Err(err(
                        &at,
                        "a posting block can't contain another posting block",
                    ));
                }
                self.at += 1;
                let inner = self.rules(indent, Within::Posting)?;
                if !inner.any {
                    return Err(err(
                        &at,
                        "start of posting block found, but no rules afterward\n\
                         (the rules in a posting block should be indented more than posting)",
                    ));
                }
                run.postings.push(RowPosting {
                    when: None,
                    rules: inner.rules,
                    loc: at,
                });
            } else if is_table(text) {
                if matches!(within, Within::If { .. }) {
                    return Err(nested_if(&at));
                }
                let rows = self.table()?;
                run.rules.blocks.extend(rows);
            } else if word == "if" {
                if matches!(within, Within::If { .. }) {
                    return Err(nested_if(&at));
                }
                self.conditional(indent, within, &mut run)?;
            } else {
                run.rules.top.push(assignment(word, rest, &at)?);
                self.at += 1;
            }
            run.any = true;
        }
        Ok(run)
    }

    /// An `if` rule at `indent`, starting at the current line.
    fn conditional(
        &mut self,
        indent: usize,
        within: Within,
        run: &mut Run,
    ) -> Result<(), ExecError> {
        let header = &self.lines[self.at];
        let at = self.loc(header);
        let mut groups: Vec<Vec<Matcher>> = Vec::new();
        if let Some((matcher, _)) = rules::header_matcher(header.text, 0) {
            matcher_into(&mut groups, matcher, false, &at)?;
        }
        self.at += 1;
        while let Some(line) = self.lines.get(self.at)
            && !line.is_blank()
            && line.indent == indent
        {
            let line_at = self.loc(line);
            matcher_into(&mut groups, line.text, true, &line_at)?;
            self.at += 1;
        }
        if groups.is_empty() {
            return Err(err(&at, "an `if` rule needs at least one matcher"));
        }
        let body = self.rules(
            indent,
            Within::If {
                in_posting: within.in_posting(),
            },
        )?;
        if !body.any {
            return Err(err(
                &at,
                "start of if rule found, but no rules afterward\n\
                 (the rules in an if rule should be indented more than \"if\")",
            ));
        }
        let when = Block {
            groups,
            assignments: Vec::new(),
            skip: None,
            end: false,
            merge: None,
            loc: at.clone(),
        };
        if body.postings.is_empty() {
            run.rules.blocks.push(Block {
                assignments: body.rules.top,
                ..when
            });
        } else if !body.rules.is_empty() {
            return Err(err(
                &at,
                "this if rule contains both posting fields and posting blocks; split it in two",
            ));
        } else {
            run.postings
                .extend(body.postings.into_iter().map(|posting| RowPosting {
                    when: Some(when.clone()),
                    ..posting
                }));
        }
        Ok(())
    }

    /// An `ifs` table starting at the current line: its rows run to the next
    /// empty line.
    fn table(&mut self) -> Result<Vec<Block>, ExecError> {
        let mut lines = vec![(self.lines[self.at].number, self.lines[self.at].text)];
        self.at += 1;
        while let Some(line) = self.lines.get(self.at)
            && !line.is_blank()
        {
            lines.push((line.number, line.text));
            self.at += 1;
        }
        program::table_rows(&lines, &self.file, |name, at| {
            check_field(name, at).map(|()| Column::Field(name.to_string()))
        })
    }
}

/// Whether `text` starts an `ifs` table (or the older `if,` spelling).
fn is_table(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("if") else {
        return false;
    };
    match rest.strip_prefix('s') {
        Some(after) => after.chars().next().is_none_or(|c| !c.is_alphanumeric()),
        None => rest
            .chars()
            .next()
            .is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace()),
    }
}

fn nested_if(at: &Loc) -> ExecError {
    err(
        at,
        "an if rule in an each row block can't contain another if rule or ifs table",
    )
}

/// Refuse a name that isn't one of the block's fields.
fn check_field(name: &str, at: &Loc) -> Result<(), ExecError> {
    if FIELDS.contains(&name) {
        return Ok(());
    }
    if let Some(HledgerField::Numbered { base, .. }) = rules::hledger_field(name) {
        let plain = match base {
            NumberedField::Account => "account",
            NumberedField::Amount => "amount",
            NumberedField::AmountIn => "amount-in",
            NumberedField::AmountOut => "amount-out",
            NumberedField::Balance => "balance",
            NumberedField::Comment => "comment",
            NumberedField::Currency => "currency",
        };
        return Err(err(
            at,
            format!("{name} can't be used in an each row block; use {plain}"),
        ));
    }
    if name == "each" {
        return Err(err(at, "each row must be at top level"));
    }
    Err(err(
        at,
        format!(
            "{name} can't be used in an each row block. The rules allowed there are account, \
             amount, amount-in, amount-out, balance, comment, currency, if, ifs and posting"
        ),
    ))
}

/// A field assignment inside the block: `word` and the text after it.
fn assignment(word: &str, rest: &str, at: &Loc) -> Result<Assignment, ExecError> {
    check_field(word, at)?;
    let rest = rest.trim_start_matches([' ', '\t']);
    let value = rest
        .strip_prefix(':')
        .map_or(rest, |after| after.trim_start_matches([' ', '\t']));
    Ok(Assignment {
        field: word.to_string(),
        template: program::template(value, at)?,
        loc: at.clone(),
    })
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

/// One posting's field values, from its own rules over the block's.
pub struct PostingValues<'v, 'a> {
    own: Option<&'v mut Values<'a>>,
    defaults: &'v mut Values<'a>,
    /// The top-level `currency` rule's value.
    currency: Option<String>,
}

impl PostingValues<'_, '_> {
    /// `field`'s value: the posting's own when it assigns it (or, for an
    /// amount, any amount field), else the block's.
    ///
    /// # Errors
    ///
    /// As [`Values::get`].
    pub fn get(&mut self, field: &str) -> Result<Option<String>, ExecError> {
        let own_has = |own: &Values<'_>| {
            if AMOUNTS.contains(&field) {
                AMOUNTS.iter().any(|f| own.is_assigned(f))
            } else {
                own.is_assigned(field)
            }
        };
        match self.own.as_deref_mut() {
            Some(own) if own_has(own) => own.get(field),
            _ => self.defaults.get(field),
        }
    }

    /// The currency: the posting's, the block's, or the top-level rule's,
    /// whichever is first not empty.
    ///
    /// # Errors
    ///
    /// As [`Values::get`].
    pub fn currency(&mut self) -> Result<Option<String>, ExecError> {
        if let Some(own) = self.own.as_deref_mut()
            && let Some(value) = own.get("currency")?.filter(|c| !c.trim().is_empty())
        {
            return Ok(Some(value));
        }
        if let Some(value) = self
            .defaults
            .get("currency")?
            .filter(|c| !c.trim().is_empty())
        {
            return Ok(Some(value));
        }
        Ok(self.currency.clone())
    }

    /// Where `field`'s value was assigned, for messages.
    pub fn assignment(&self, field: &str) -> Option<&Assignment> {
        self.own
            .as_deref()
            .and_then(|own| own.assignment(field))
            .or_else(|| self.defaults.assignment(field))
    }
}

/// Make each row's postings with `make`, which gets the posting's values,
/// its 1-based number among the row's postings, and the 1-based row.
///
/// # Errors
///
/// An [`ExecError`] from a matcher or from `make`.
pub fn postings(
    program: &Program,
    formats: &Formats,
    each: &EachRow,
    group: &Group<'_>,
    currency: Option<String>,
    make: &mut dyn FnMut(&mut PostingValues<'_, '_>, usize, usize) -> Result<(), ExecError>,
) -> Result<(), ExecError> {
    for row in 0..group.rows.len() {
        let scoped = group.at_row(row);
        let mut defaults = Values::with_rules(
            program,
            formats,
            &scoped,
            &each.rules.top,
            &each.rules.blocks,
        )?;
        if each.postings.is_empty() {
            let mut values = PostingValues {
                own: None,
                defaults: &mut defaults,
                currency: currency.clone(),
            };
            make(&mut values, 1, row + 1)?;
            continue;
        }
        let mut number = 0;
        for posting in &each.postings {
            number += 1;
            if let Some(when) = &posting.when
                && block_matches(program, formats, when, &scoped, false)?.is_none()
            {
                continue;
            }
            let mut own = Values::with_rules(
                program,
                formats,
                &scoped,
                &posting.rules.top,
                &posting.rules.blocks,
            )?;
            let mut values = PostingValues {
                own: Some(&mut own),
                defaults: &mut defaults,
                currency: currency.clone(),
            };
            make(&mut values, number, row + 1)?;
        }
    }
    Ok(())
}
