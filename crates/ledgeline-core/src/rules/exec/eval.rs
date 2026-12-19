//! Running the rules over the records: which records are read, which blocks
//! match each one, and what each hledger field's value comes to.
//!
//! The order is the one hledger's manual gives and its output shows:
//!
//! 1. A top-level `end` reads nothing.
//! 2. For each record, the first matching block with a `skip` or `end` acts
//!    on it: `skip N` passes over this record and the next N-1, `end` over
//!    all the rest.
//! 3. Otherwise the `merge` rule in effect (the last matching block's, else
//!    the last top-level one) joins records that are not themselves skipped:
//!    the next N (`merge N`), the following ones with the same key (`merge by`;
//!    none when this record's key is all empty), or the following ones while
//!    each matches on its own (`merge while`). Matchers see only the first
//!    row at this point.
//! 4. Every block is matched against the record (or merged group), and each
//!    hledger field takes its assignments in order: the top-level ones, then
//!    those of each matching block. The last one gives the value; inside it,
//!    the field's own name in `%{...}` is the value before it, and another
//!    field's name is that field's final value.
//!
//! Match groups: every matcher of a matching block that matched (and is not
//! negated) contributes its groups, in the order written, whichever OR branch
//! it is in. A block's own assignments see its groups; an unconditional
//! assignment sees those of every matching block, one after another.
//!
//! An `each row` block's rules are evaluated the same way for each row of
//! the group in turn ([`Group::row`]): `%FIELD` is that row's, and a
//! whole-record matcher sees only that row.

use std::collections::HashMap;

use super::ExecError;
use super::dates::{self, DateFormat};
use super::program::{Assignment, Block, Matcher, Merge, Op, Program, Test};
use super::reader::Record;
use super::template::{self, Arg, Expr, FieldRef, Part, Template};
use crate::Dec;

/// One record, or a record and the ones merged into it.
#[derive(Debug, Clone)]
pub struct Group<'r> {
    pub rows: Vec<&'r Record>,
    /// 1-based position of the first row among all records read.
    pub number: usize,
    /// The row an `each row` block is being evaluated for (0-based): its
    /// fields are what `%FIELD` and a whole-record matcher see. `None` for
    /// the transaction's own rules, which see the first row's fields and
    /// the whole group.
    pub row: Option<usize>,
}

impl<'r> Group<'r> {
    /// One record on its own.
    pub fn single(record: &'r Record, number: usize) -> Self {
        Self {
            rows: vec![record],
            number,
            row: None,
        }
    }

    /// This group, as row `row`'s `each row` rules see it.
    #[must_use]
    pub fn at_row(&self, row: usize) -> Self {
        Self {
            rows: self.rows.clone(),
            number: self.number,
            row: Some(row),
        }
    }

    /// The record as a whole-record matcher sees it: values joined by
    /// commas, rows one after another (or just the current row's).
    fn whole(&self) -> String {
        match self.row.and_then(|row| self.rows.get(row)) {
            Some(row) => row.fields.join(","),
            None => self
                .rows
                .iter()
                .map(|row| row.fields.join(","))
                .collect::<Vec<_>>()
                .join(","),
        }
    }
}

/// Split the records into the groups that become transactions.
///
/// # Errors
///
/// An [`ExecError`] when a matcher can't be evaluated.
pub fn groups<'r>(
    program: &Program,
    formats: &Formats,
    records: &'r [Record],
) -> Result<Vec<Group<'r>>, ExecError> {
    let mut out = Vec::new();
    if program.end {
        return Ok(out);
    }
    let control = |record: &'r Record, number: usize| -> Result<Option<&Block>, ExecError> {
        let single = Group::single(record, number);
        for block in program.blocks.iter().filter(|b| b.controls()) {
            if block_matches(program, formats, block, &single, false)?.is_some() {
                return Ok(Some(block));
            }
        }
        Ok(None)
    };
    let mut i = 0;
    while i < records.len() {
        if let Some(block) = control(&records[i], i + 1)? {
            if block.end {
                break;
            }
            i += block.skip.unwrap_or(1).max(1);
            continue;
        }
        let first = Group::single(&records[i], i + 1);
        // A matching block's merge rule beats the top-level one, and of
        // several, the last one written wins.
        let mut merge = program.merge.as_ref();
        for block in program.blocks.iter().filter(|b| b.merge.is_some()) {
            if block_matches(program, formats, block, &first, false)?.is_some() {
                merge = block.merge.as_ref();
            }
        }
        let key = match merge {
            Some(Merge::By(refs)) => merge_key(program, formats, refs, &first)?,
            _ => None,
        };
        let mut group = first;
        let mut ended = false;
        let mut j = i + 1;
        while j < records.len() {
            let more = match merge {
                None => false,
                Some(Merge::Count(n)) => group.rows.len() < n + 1,
                // A first record whose key is all empty joins nothing.
                Some(Merge::By(_)) => key.is_some(),
                Some(Merge::While(_)) => true,
            };
            if !more {
                break;
            }
            if let Some(block) = control(&records[j], j + 1)? {
                if block.end {
                    ended = true;
                    break;
                }
                j += block.skip.unwrap_or(1).max(1);
                continue;
            }
            let next = Group::single(&records[j], j + 1);
            let joins = match merge {
                Some(Merge::By(refs)) => merge_key(program, formats, refs, &next)? == key,
                Some(Merge::While(matchers)) => {
                    let mut all = true;
                    for matcher in matchers {
                        let (hit, _) =
                            test(program, formats, matcher, &next, &next.whole(), false)?;
                        all &= hit != matcher.negated;
                    }
                    all
                }
                _ => true,
            };
            if !joins {
                break;
            }
            group.rows.push(&records[j]);
            j += 1;
        }
        out.push(group);
        if ended {
            break;
        }
        i = j;
    }
    Ok(out)
}

/// A record's `merge by` key: its values for `refs`, or `None` when they are
/// all empty.
fn merge_key(
    program: &Program,
    formats: &Formats,
    refs: &[Template],
    record: &Group<'_>,
) -> Result<Option<Vec<String>>, ExecError> {
    let mut values = Values::with_rules(program, formats, record, &[], &[])?;
    let at = super::program::Loc {
        file: std::sync::Arc::from(program.path.as_path()),
        line: 0,
    };
    let key = refs
        .iter()
        .map(|template| values.render(template, &at))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(key.iter().any(|value| !value.is_empty()).then_some(key))
}

/// The compiled `date-format`, shared by the date fields and date matchers.
pub struct Formats {
    pub date: Option<DateFormat>,
    pub decimal_mark: Option<char>,
}

impl Formats {
    /// Read a date the way the `date` field is read.
    pub fn date(&self, value: &str) -> Option<(i32, u32, u32)> {
        match &self.date {
            Some(format) => format.parse(value),
            None => dates::parse_default(value),
        }
    }
}

/// The value of CSV field `field` in `group`, outer whitespace removed.
pub fn csv_value<'g>(program: &Program, group: &'g Group<'_>, field: &FieldRef) -> &'g str {
    raw_value(program, group, field).trim()
}

fn raw_value<'g>(program: &Program, group: &'g Group<'_>, field: &FieldRef) -> &'g str {
    let current = group.row.unwrap_or(0);
    let cell = |row: usize, column: usize| -> &'g str {
        group
            .rows
            .get(row)
            .and_then(|r| r.fields.get(column))
            .map_or("", String::as_str)
    };
    let column_of = |name: &str| -> Option<usize> {
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
            return name.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        }
        program.fields.iter().position(|declared| declared == name)
    };
    if let Some(column) = column_of(&field.name) {
        return cell(current, column);
    }
    // `_1` is the first row on hledger's csv-merge-rules branch; hledger 2.0
    // reads it as no field.
    let first_row = if program.branch_rules { 1 } else { 2 };
    if let Some((base, row)) = field.name.rsplit_once('_')
        && let Ok(row) = row.parse::<usize>()
        && row >= first_row
        && let Some(column) = column_of(base)
    {
        return cell(row - 1, column);
    }
    ""
}

/// Whether `block` matches `group`; when it does, its match groups (only
/// computed when `want_groups`).
///
/// # Errors
///
/// An [`ExecError`] when a regular expression is too complex to match.
pub fn block_matches(
    program: &Program,
    formats: &Formats,
    block: &Block,
    group: &Group<'_>,
    want_groups: bool,
) -> Result<Option<Vec<Option<String>>>, ExecError> {
    let whole = group.whole();
    let mut captures = Vec::new();
    let mut any = false;
    for and_group in &block.groups {
        let mut all = true;
        for matcher in and_group {
            let (hit, groups) = test(program, formats, matcher, group, &whole, want_groups)?;
            if hit && !matcher.negated {
                captures.extend(groups);
            }
            if hit == matcher.negated {
                all = false;
            }
        }
        any |= all;
    }
    Ok(any.then_some(captures))
}

fn test(
    program: &Program,
    formats: &Formats,
    matcher: &Matcher,
    group: &Group<'_>,
    whole: &str,
    want_groups: bool,
) -> Result<(bool, Vec<Option<String>>), ExecError> {
    let text = match &matcher.field {
        Some(field) => csv_value(program, group, field),
        None => whole,
    };
    Ok(match &matcher.test {
        Test::Regex(regex) => {
            if !want_groups || regex.group_count() == 0 {
                (regex.is_match(text), Vec::new())
            } else {
                match regex
                    .captures(text)
                    .map_err(|e| ExecError::at_rule(&matcher.loc, e.to_string()).unsupported())?
                {
                    None => (false, Vec::new()),
                    Some(spans) => (
                        true,
                        spans[1..]
                            .iter()
                            .map(|span| span.map(|(s, e)| text[s..e].to_string()))
                            .collect(),
                    ),
                }
            }
        }
        Test::Number {
            op,
            value,
            magnitude,
        } => {
            let hit = number_in(text, formats.decimal_mark).is_some_and(|found| {
                let found = if *magnitude { abs(found) } else { found };
                compare(found.cmp(value), *op)
            });
            (hit, Vec::new())
        }
        Test::Date { op, date } => {
            let hit = formats
                .date(text)
                .is_some_and(|found| compare(found.cmp(date), *op));
            (hit, Vec::new())
        }
        Test::Day(first, last) => (
            formats
                .date(text)
                .is_some_and(|(_, _, day)| in_range(day, *first, *last)),
            Vec::new(),
        ),
        Test::Month(first, last) => (
            formats
                .date(text)
                .is_some_and(|(_, month, _)| in_range(month, *first, *last)),
            Vec::new(),
        ),
    })
}

fn abs(value: Dec) -> Dec {
    value.abs().unwrap_or(value)
}

fn in_range(value: u32, first: u32, last: u32) -> bool {
    if first <= last {
        (first..=last).contains(&value)
    } else {
        value >= first || value <= last
    }
}

fn compare(ordering: std::cmp::Ordering, op: Op) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    matches!(
        (op, ordering),
        (Op::Lt, Less)
            | (Op::Le, Less | Equal)
            | (Op::Gt, Greater)
            | (Op::Ge, Greater | Equal)
            | (Op::Eq, Equal)
    )
}

/// A field's value read as a number, as the amount field reads it: signs
/// and parentheses as amounts have them, any commodity symbol ignored.
fn number_in(text: &str, decimal_mark: Option<char>) -> Option<Dec> {
    let simplified = super::build::simplify_sign(text)?;
    let (amount, _) = crate::parse::read_standalone_amount(&simplified, decimal_mark).ok()?;
    Some(amount.quantity)
}

// ---------------------------------------------------------------------------
// Field values
// ---------------------------------------------------------------------------

/// The hledger field values of one record.
pub struct Values<'a> {
    program: &'a Program,
    group: &'a Group<'a>,
    /// Each field's assignments in order, with the match groups of the block
    /// each came from.
    assigned: HashMap<&'a str, Vec<(&'a Assignment, usize)>>,
    captures: Vec<Vec<Option<String>>>,
    finals: HashMap<String, String>,
}

impl<'a> Values<'a> {
    /// Collect the assignments that apply to `group`.
    ///
    /// # Errors
    ///
    /// An [`ExecError`] when a matcher can't be evaluated.
    pub fn new(
        program: &'a Program,
        formats: &Formats,
        group: &'a Group<'a>,
    ) -> Result<Self, ExecError> {
        Self::with_rules(program, formats, group, &program.top, &program.blocks)
    }

    /// The values of the fields `top` and `blocks` assign, for `group`: the
    /// transaction's own rules, or one level of an `each row` block's.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn with_rules(
        program: &'a Program,
        formats: &Formats,
        group: &'a Group<'a>,
        top: &'a [Assignment],
        blocks: &'a [Block],
    ) -> Result<Self, ExecError> {
        let mut assigned: HashMap<&'a str, Vec<(&'a Assignment, usize)>> = HashMap::new();
        let mut captures = vec![Vec::new()];
        for assignment in top {
            assigned
                .entry(assignment.field.as_str())
                .or_default()
                .push((assignment, 0));
        }
        // An unconditional value's `\N` reads the groups of every matching
        // block, in order (as hledger does).
        let top_groups = top.iter().any(|a| a.template.uses_groups());
        for block in blocks {
            if block.assignments.is_empty() && !top_groups {
                continue;
            }
            let want = top_groups || block.assignments.iter().any(|a| a.template.uses_groups());
            if let Some(groups) = block_matches(program, formats, block, group, want)? {
                if top_groups {
                    captures[0].extend(groups.iter().cloned());
                }
                captures.push(groups);
                let index = captures.len() - 1;
                for assignment in &block.assignments {
                    assigned
                        .entry(assignment.field.as_str())
                        .or_default()
                        .push((assignment, index));
                }
            }
        }
        Ok(Self {
            program,
            group,
            assigned,
            captures,
            finals: HashMap::new(),
        })
    }

    /// The record (or group) these are the values of.
    pub fn group(&self) -> &'a Group<'a> {
        self.group
    }

    /// Whether any rule assigns `field` for this record.
    pub fn is_assigned(&self, field: &str) -> bool {
        self.assigned.contains_key(field)
    }

    /// The last assignment to `field`, for error messages.
    pub fn assignment(&self, field: &str) -> Option<&'a Assignment> {
        self.assigned
            .get(field)
            .and_then(|list| list.last())
            .map(|(a, _)| *a)
    }

    /// `field`'s final value, `None` when nothing assigns it.
    ///
    /// # Errors
    ///
    /// An [`ExecError`] from a function in a `%{...}` expression.
    pub fn get(&mut self, field: &str) -> Result<Option<String>, ExecError> {
        if let Some(value) = self.finals.get(field) {
            return Ok(Some(value.clone()));
        }
        let Some(count) = self.assigned.get(field).map(Vec::len) else {
            return Ok(None);
        };
        let value = self.nth(field, count - 1)?;
        self.finals.insert(field.to_string(), value.clone());
        Ok(Some(value))
    }

    /// The value of the `index`th assignment to `field`.
    fn nth(&mut self, field: &str, index: usize) -> Result<String, ExecError> {
        let (assignment, captures) = self.assigned[field][index];
        let mut out = String::new();
        for part in &assignment.template.parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Csv(field_ref) => {
                    out.push_str(csv_value(self.program, self.group, field_ref))
                }
                Part::Group(n) => out.push_str(self.group_text(captures, *n)),
                Part::Expr(expr) => {
                    let value = self.expr(expr, field, index, captures, &assignment.loc)?;
                    out.push_str(value.text.trim());
                }
            }
        }
        Ok(out)
    }

    fn group_text(&self, captures: usize, n: usize) -> &str {
        n.checked_sub(1)
            .and_then(|i| self.captures[captures].get(i))
            .and_then(Option::as_deref)
            .unwrap_or("")
    }

    fn expr(
        &mut self,
        expr: &Expr,
        field: &str,
        index: usize,
        captures: usize,
        at: &super::program::Loc,
    ) -> Result<Arg, ExecError> {
        Ok(match expr {
            Expr::Str(text) => Arg {
                text: text.clone(),
                number: None,
            },
            Expr::Num(n) => Arg {
                text: n.to_string(),
                number: Some(*n),
            },
            Expr::Csv(field_ref) => Arg {
                text: csv_value(self.program, self.group, field_ref).to_string(),
                number: None,
            },
            Expr::Group(n) => Arg {
                text: self.group_text(captures, *n).to_string(),
                number: None,
            },
            Expr::Hledger(name) => {
                let text = if name == field {
                    match index.checked_sub(1) {
                        Some(previous) => self.nth(field, previous)?,
                        None => String::new(),
                    }
                } else {
                    self.get(name)?.unwrap_or_default()
                };
                Arg { text, number: None }
            }
            Expr::Call(func, args) => {
                let args = args
                    .iter()
                    .map(|arg| self.expr(arg, field, index, captures, at))
                    .collect::<Result<Vec<_>, _>>()?;
                let text = template::apply(func, &args).map_err(|message| {
                    let unsupported = super::regex::is_regex_message(&message);
                    ExecError::at_rule(at, message).unsupported_if(unsupported)
                })?;
                Arg {
                    text: text.trim().to_string(),
                    number: None,
                }
            }
        })
    }

    /// Render a template outside any assignment (a `dedup uid` key).
    ///
    /// # Errors
    ///
    /// As [`Self::get`].
    pub fn render(
        &mut self,
        template: &Template,
        at: &super::program::Loc,
    ) -> Result<String, ExecError> {
        let mut out = String::new();
        for part in &template.parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Csv(field_ref) => {
                    out.push_str(csv_value(self.program, self.group, field_ref))
                }
                Part::Group(_) => {}
                Part::Expr(expr) => {
                    let value = self.expr(expr, "", 0, 0, at)?;
                    out.push_str(value.text.trim());
                }
            }
        }
        Ok(out)
    }
}
