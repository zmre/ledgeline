//! A rules file read for running: [`Program`].
//!
//! The file is split into items by [`RulesDoc::parse`], the same reading the
//! editor uses, so the two never disagree about where a construct starts and
//! ends. Directives, `fields` lists and top-level assignments come from the
//! typed items. Conditional blocks and tables are read here from each item's
//! lines, with the same line-level helpers `rules.rs` uses, because running a
//! block needs the constructs the editor keeps opaque: `!` negation, match
//! groups, comparisons, `skip N`, `merge` and tables.
//!
//! What hledger was seen to do, and this module does too:
//!
//! - Directives: the last one written wins, except `skip`, where the first
//!   wins, and `source`, which may appear once (counting included files).
//! - `include` inlines another rules file at that point, relative to the
//!   including file's folder; a missing file and a cycle are errors at the
//!   `include` line.
//! - Inside a block, `;` and `#` lines are comments among the matchers (the
//!   matcher on the `if` line itself may begin with either) and, indented,
//!   among the assignments; blank lines among the assignments do not end it.
//! - A line beginning `*` is not a comment in hledger 2: it is refused.
//! - A table's header names hledger fields (or `skip`, `end`, `merge`)
//!   between delimiters; each row has exactly as many cells; a blank cell
//!   assigns nothing; the delimiter does not split inside `%{...}`.
//! - `merge` takes a count (`merge`, `merge 2`), `by REFS` (`%field`s and
//!   `%{...}`s, each whole, separated by spaces) or `while MATCHER` (one
//!   line, `&&` and `!` as in an `if` rule), at top level, in an `if` block
//!   or in a table's `merge` column. A malformed one is an error at its line.
//! - One `each row` block, at top level (see [`super::each_row`]). In a file
//!   with one, `amount`, `amount-in`, `amount-out` and `balance` are that
//!   block's: a `fields` list naming a column after one of them just names
//!   it, and a rule setting one anywhere else is an error at the first such
//!   line.
//!
//! `merge by`, `merge while` and `each row` came after hledger 2.0, and so
//! did reading `%FIELD_1` as the first row's field (2.0 reads it as no field).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::ExecError;
use super::regex::HRegex;
use super::template::{FieldRef, Template, TemplateError};
use crate::rules::{
    self, BalanceType, DirectiveName, DirectiveValue, HledgerField, ItemKind, RulesDoc, Separator,
};

/// Where a rule was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loc {
    /// The rules file.
    pub file: Arc<Path>,
    /// The 1-based line.
    pub line: u32,
}

impl std::fmt::Display for Loc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

/// How `hledger import` recognises records it has already imported.
#[derive(Debug, Clone)]
pub enum DedupMode {
    /// By date: `.latest.NAME` (the default).
    Date,
    /// By a key rendered from each record: `.seen.NAME`.
    Uid(Template),
    /// By the whole record, hashed.
    Record,
    /// Not at all.
    None,
}

/// The directives' combined effect.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub separator: Option<char>,
    pub encoding: Option<String>,
    pub skip: Option<usize>,
    pub date_format: Option<(String, Loc)>,
    pub decimal_mark: Option<char>,
    pub newest_first: bool,
    pub intra_day_reversed: bool,
    pub balance_type: Option<BalanceType>,
    pub dedup: Option<(DedupMode, Loc)>,
    pub source: Option<(String, Loc)>,
    pub timezone: Option<(String, Loc)>,
}

/// One field assignment.
#[derive(Debug, Clone)]
pub struct Assignment {
    /// The hledger field, canonical (`balance` reads as `balance1`).
    pub field: String,
    pub template: Template,
    pub loc: Loc,
    /// Written as `amount`, `amount-in`, `amount-out` or `balance`, which set
    /// postings 1 and 2 unless the file has an `each row` block.
    pub unnumbered_amount: bool,
}

impl Assignment {
    fn new(field: HledgerField, template: Template, loc: &Loc) -> Self {
        Self {
            field: canonical(field),
            template,
            loc: loc.clone(),
            unnumbered_amount: is_unnumbered_amount(field),
        }
    }
}

/// `amount`, `amount-in`, `amount-out` or `balance`.
fn is_unnumbered_amount(field: HledgerField) -> bool {
    matches!(
        field,
        HledgerField::Amount
            | HledgerField::AmountIn
            | HledgerField::AmountOut
            | HledgerField::Balance
    )
}

/// What a matcher tests.
#[derive(Debug, Clone)]
pub enum Test {
    Regex(Box<HRegex>),
    /// A numeric comparison. `magnitude` when the number had no sign and
    /// was not zero: then the field's size is compared, ignoring its sign.
    Number {
        op: Op,
        value: crate::Dec,
        magnitude: bool,
    },
    Date {
        op: Op,
        date: (i32, u32, u32),
    },
    Day(u32, u32),
    Month(u32, u32),
}

/// A comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

/// One matcher.
#[derive(Debug, Clone)]
pub struct Matcher {
    pub negated: bool,
    /// `None` for a whole-record matcher.
    pub field: Option<FieldRef>,
    pub test: Test,
    pub loc: Loc,
}

/// Which records a `merge` rule joins to the one it applies to.
#[derive(Debug, Clone)]
pub enum Merge {
    /// `merge [N]`: the next N records.
    Count(usize),
    /// `merge by REFS`: the following records whose values for REFS are the
    /// same as this one's. A record whose values are all empty joins none.
    By {
        refs: Vec<Template>,
        /// The rule's value as written (`by %id`), for hledger's warning.
        written: String,
    },
    /// `merge while MATCHER`: the following records while each, on its own,
    /// matches all of these.
    While {
        matchers: Vec<Matcher>,
        /// The rule's value as written (`while %id ^$`).
        written: String,
    },
}

impl Merge {
    /// The value of a `merge by` or `merge while` rule as written; `None` for
    /// `merge N`, whose rows were counted in the rules.
    pub fn variable(&self) -> Option<&str> {
        match self {
            Self::Count(_) => None,
            Self::By { written, .. } | Self::While { written, .. } => Some(written),
        }
    }
}

/// A conditional block, or one row of a table.
#[derive(Debug, Clone)]
pub struct Block {
    /// OR-ed groups of AND-ed matchers.
    pub groups: Vec<Vec<Matcher>>,
    pub assignments: Vec<Assignment>,
    pub skip: Option<usize>,
    pub end: bool,
    pub merge: Option<Merge>,
    pub loc: Loc,
}

impl Block {
    /// Whether the block changes which records are read.
    pub fn controls(&self) -> bool {
        self.skip.is_some() || self.end
    }
}

/// A rules file, ready to run.
#[derive(Debug, Clone)]
pub struct Program {
    /// The rules file named on the command line.
    pub path: PathBuf,
    pub settings: Settings,
    /// The `fields` names, lowercased, in column order.
    pub fields: Vec<String>,
    /// Top-level assignments, in order, including the ones a `fields` list
    /// makes.
    pub top: Vec<Assignment>,
    /// The last top-level `merge` rule.
    pub merge: Option<Merge>,
    /// A top-level `end`.
    pub end: bool,
    pub blocks: Vec<Block>,
    /// The `each row` block.
    pub each_row: Option<super::each_row::EachRow>,
    /// What hledger warns about these rules, without the file name.
    pub warnings: Vec<String>,
}

/// Reads a file's text. Called for the rules file and each `include`.
pub type ReadFile<'r> = dyn FnMut(&Path) -> std::io::Result<String> + 'r;

/// Where the files a rules file `include`s come from.
pub trait RulesFiles {
    /// The file `target` names, as an `include` in the rules file `from`
    /// writes it: the name it is known by from here on, and its text.
    /// `depth` is how many rules files are open above it.
    ///
    /// # Errors
    /// Why it can't be read.
    fn include(
        &mut self,
        from: &Path,
        target: &str,
        depth: usize,
    ) -> Result<(PathBuf, String), String>;

    /// Whether two names [`Self::include`] gave are one file.
    fn same_file(&self, a: &Path, b: &Path) -> bool;
}

/// Rules files on disk, or wherever a [`ReadFile`] finds them: a path is
/// relative to the including file's folder.
struct Reading<'r, 'f>(&'r mut ReadFile<'f>);

impl RulesFiles for Reading<'_, '_> {
    fn include(
        &mut self,
        from: &Path,
        target: &str,
        _depth: usize,
    ) -> Result<(PathBuf, String), String> {
        let path = if Path::new(target).is_absolute() {
            PathBuf::from(target)
        } else {
            from.parent().unwrap_or(Path::new(".")).join(target)
        };
        let text = (self.0)(&path).map_err(|e| e.to_string())?;
        Ok((path, text))
    }

    fn same_file(&self, a: &Path, b: &Path) -> bool {
        a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
    }
}

/// Load a rules file and everything it includes.
///
/// # Errors
///
/// An [`ExecError`] naming the file and line of the first rule hledger would
/// refuse, or one this engine does not run.
pub fn load(path: &Path, read: &mut ReadFile<'_>) -> Result<Program, ExecError> {
    let text = read(path).map_err(|e| ExecError::at_file(path, format!("can't read it: {e}")))?;
    load_text(path, &text, &mut Reading(read))
}

/// [`load`] with the rules file's `text` in hand (named `path`) and its
/// includes read through `files`.
///
/// # Errors
///
/// As [`load`].
pub fn load_text(
    path: &Path,
    text: &str,
    files: &mut dyn RulesFiles,
) -> Result<Program, ExecError> {
    let mut program = Program {
        path: path.to_path_buf(),
        settings: Settings::default(),
        fields: Vec::new(),
        top: Vec::new(),
        merge: None,
        end: false,
        blocks: Vec::new(),
        each_row: None,
        warnings: Vec::new(),
    };
    let mut loader = Loader {
        program: &mut program,
        stack: Vec::new(),
        files,
        while_refs: Vec::new(),
        written_amounts: Vec::new(),
    };
    loader.file(path, text)?;
    let Loader {
        while_refs,
        written_amounts,
        ..
    } = loader;
    if program.each_row.is_some() {
        if let Some(first) = written_amounts.iter().min_by_key(|a| a.loc.line) {
            return Err(amount_outside_each_row(first));
        }
        program.top.retain(|a| !a.unnumbered_amount);
    }
    check(&program)?;
    program.warnings = warnings(&program, &while_refs);
    Ok(program)
}

struct Loader<'p, 'r> {
    program: &'p mut Program,
    stack: Vec<PathBuf>,
    files: &'r mut dyn RulesFiles,
    /// The fields `merge while` matchers test, in the order written: a later
    /// row's (`%id_2`) can never match, and hledger warns.
    while_refs: Vec<FieldRef>,
    /// The `amount`, `amount-in`, `amount-out` and `balance` rules written
    /// outside an `each row` block (not made by a `fields` list).
    written_amounts: Vec<Assignment>,
}

/// A rule's location within one file.
pub(super) fn loc(file: &Arc<Path>, line: u32) -> Loc {
    Loc {
        file: Arc::clone(file),
        line,
    }
}

pub(super) fn err(at: &Loc, message: impl Into<String>) -> ExecError {
    ExecError::at_rule(at, message)
}

impl Loader<'_, '_> {
    fn file(&mut self, path: &Path, text: &str) -> Result<(), ExecError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let file: Arc<Path> = Arc::from(path);
        self.stack.push(path.to_path_buf());
        let doc = RulesDoc::parse(text);
        for item in doc.items() {
            let at = loc(&file, item.line);
            let body = &doc.text()[item.body.clone()];
            match &item.kind {
                ItemKind::Trivia => {
                    if let Some(offset) = star_line(&doc.text()[item.span.clone()]) {
                        let line = loc(&file, line_of(doc.text(), item.span.start) + offset);
                        return Err(err(&line, "a line beginning with `*` is not a comment"));
                    }
                }
                ItemKind::Directive(directive) => {
                    self.directive(directive.name, &directive.value, &at)?;
                }
                ItemKind::Include(include) => self.include(&include.target, path, &at)?,
                ItemKind::Fields(fields) => {
                    let tail = &doc.text()[fields.tail_span.clone()];
                    if tail.starts_with([' ', '\t']) && !tail.trim().is_empty() {
                        return Err(err(&at, "a `fields` list can't be followed by other text"));
                    }
                    if fields.names.len() < 2 {
                        return Err(err(&at, "a `fields` list needs at least two names"));
                    }
                    self.fields(&fields.names, &at);
                }
                ItemKind::Assignment(assignment) => {
                    let value = &doc.text()[assignment.value_span.clone()];
                    self.top_assignment(assignment.field, value, &at)?;
                }
                ItemKind::IfBlock(_) | ItemKind::Opaque(_) => {
                    self.opaque(body, &file, item.line, &item.kind)?;
                }
            }
        }
        // A blank-line-led `*` run at the very end is trivia too, and was
        // checked above with the rest.
        self.stack.pop();
        Ok(())
    }

    fn directive(
        &mut self,
        name: DirectiveName,
        value: &DirectiveValue,
        at: &Loc,
    ) -> Result<(), ExecError> {
        let settings = &mut self.program.settings;
        match (name, value) {
            (DirectiveName::Source, DirectiveValue::Source { raw, .. }) => {
                if settings.source.is_some() {
                    return Err(err(at, "only one `source` rule is allowed"));
                }
                settings.source = Some((raw.trim().to_string(), at.clone()));
            }
            (DirectiveName::Archive, _) => {}
            (DirectiveName::NewestFirst, _) => settings.newest_first = true,
            (DirectiveName::IntraDayReversed, _) => settings.intra_day_reversed = true,
            (DirectiveName::Encoding, DirectiveValue::Text(text)) => {
                settings.encoding = Some(text.trim().to_string());
            }
            (DirectiveName::DateFormat, DirectiveValue::Text(text)) => {
                settings.date_format = Some((text.clone(), at.clone()));
            }
            (DirectiveName::Timezone, DirectiveValue::Text(text)) => {
                settings.timezone = Some((text.trim().to_string(), at.clone()));
            }
            (DirectiveName::Separator, DirectiveValue::Separator(separator)) => {
                settings.separator = Some(match separator {
                    Separator::Char(c) => *c,
                    Separator::Tab { .. } => '\t',
                    Separator::Space { .. } => ' ',
                });
            }
            (DirectiveName::DecimalMark, DirectiveValue::DecimalMark(mark)) => {
                settings.decimal_mark = Some(*mark);
            }
            (DirectiveName::BalanceType, DirectiveValue::BalanceType(kind)) => {
                settings.balance_type = Some(*kind);
            }
            (DirectiveName::Skip, DirectiveValue::Skip(count)) => {
                if settings.skip.is_none() {
                    settings.skip = Some(*count as usize);
                }
            }
            (DirectiveName::Dedup, DirectiveValue::Text(text)) => {
                settings.dedup = Some((dedup_mode(text, at)?, at.clone()));
            }
            _ => return Err(err(at, "this directive's value can't be read")),
        }
        Ok(())
    }

    fn include(&mut self, target: &str, from: &Path, at: &Loc) -> Result<(), ExecError> {
        let target = target.trim();
        let (path, text) = self
            .files
            .include(from, target, self.stack.len())
            .map_err(|e| err(at, format!("can't read the included file {target}: {e}")))?;
        if self
            .stack
            .iter()
            .any(|open| self.files.same_file(open, &path))
        {
            return Err(err(at, format!("including {target} forms a cycle")));
        }
        self.file(&path, &text)
    }

    fn fields(&mut self, names: &[String], at: &Loc) {
        let names: Vec<String> = names.iter().map(|n| n.trim().to_lowercase()).collect();
        for (index, name) in names.iter().enumerate() {
            match rules::hledger_field(name) {
                Some(HledgerField::Control(_)) | None => {}
                Some(field) => self.program.top.push(Assignment::new(
                    field,
                    Template {
                        parts: vec![super::template::Part::Csv(FieldRef::new(
                            &(index + 1).to_string(),
                        ))],
                    },
                    at,
                )),
            }
        }
        self.program.fields = names;
    }

    fn top_assignment(
        &mut self,
        field: HledgerField,
        value: &str,
        at: &Loc,
    ) -> Result<(), ExecError> {
        match field {
            HledgerField::Control(rules::ControlField::End) => {
                self.program.end = true;
                Ok(())
            }
            HledgerField::Control(rules::ControlField::Skip) => {
                Err(err(at, "a top-level `skip` must be a number of lines"))
            }
            field => {
                let assignment = assignment(field, value, at)?;
                self.note_written(std::slice::from_ref(&assignment));
                self.program.top.push(assignment);
                Ok(())
            }
        }
    }

    fn note_merge(&mut self, merge: Option<&Merge>) {
        if let Some(Merge::While { matchers, .. }) = merge {
            self.while_refs
                .extend(matchers.iter().filter_map(|m| m.field.clone()));
        }
    }

    fn note_written(&mut self, assignments: &[Assignment]) {
        self.written_amounts
            .extend(assignments.iter().filter(|a| a.unnumbered_amount).cloned());
    }

    /// A block, a table, or a line the editor could not classify.
    fn opaque(
        &mut self,
        body: &str,
        file: &Arc<Path>,
        first_line: u32,
        kind: &ItemKind,
    ) -> Result<(), ExecError> {
        let lines: Vec<&str> = body
            .split_inclusive('\n')
            .map(|l| {
                l.strip_suffix('\n')
                    .map_or(l, |l| l.strip_suffix('\r').unwrap_or(l))
            })
            .collect();
        let at = loc(file, first_line);
        let header = lines.first().copied().unwrap_or("");
        if matches!(kind, ItemKind::Opaque(o) if o.reason == rules::OpaqueReason::EachRow) {
            if self.program.each_row.is_some() {
                return Err(err(
                    &at,
                    "only one each row block is allowed; use posting blocks inside it",
                ));
            }
            self.program.each_row = Some(super::each_row::parse(&lines, file, first_line)?);
            return Ok(());
        }
        let is_table =
            matches!(kind, ItemKind::Opaque(o) if o.reason == rules::OpaqueReason::IfTable);
        if is_table {
            let rows = table(&lines, file, first_line)?;
            for row in &rows {
                self.note_merge(row.merge.as_ref());
                self.note_written(&row.assignments);
            }
            self.program.blocks.extend(rows);
            return Ok(());
        }
        if header == "if" || header.starts_with("if ") || header.starts_with("if\t") {
            let block = block(&lines, file, first_line)?;
            self.note_merge(block.merge.as_ref());
            self.note_written(&block.assignments);
            self.program.blocks.push(block);
            return Ok(());
        }
        // A line: `merge` at top level is the only construct left that the
        // editor does not type.
        let trimmed = header.trim_end();
        if let Some(rest) = trimmed.strip_prefix("merge")
            && (rest.is_empty() || rest.starts_with([' ', '\t', ':']))
        {
            let merge = merge_rule(rest, &at)?;
            self.note_merge(Some(&merge));
            self.program.merge = Some(merge);
            return Ok(());
        }
        if rules::classify_directive(header, 0).is_some() {
            return Err(err(&at, "this directive's value can't be read"));
        }
        Err(err(
            &at,
            format!(
                "this line is not a rule hledger reads: `{}`",
                rules::sanitize_display(header, 60)
            ),
        ))
    }
}

/// The 1-based line `offset` falls on.
fn line_of(text: &str, offset: usize) -> u32 {
    u32::try_from(text[..offset].matches('\n').count() + 1).unwrap_or(u32::MAX)
}

/// The 0-based line within `text` of a line beginning (after spaces) with
/// `*`, if any.
fn star_line(text: &str) -> Option<u32> {
    text.lines()
        .position(|line| line.trim_start().starts_with('*'))
        .and_then(|i| u32::try_from(i).ok())
}

fn canonical(field: HledgerField) -> String {
    let name = rules::field_name_text(field);
    if name == "balance" {
        "balance1".into()
    } else {
        name
    }
}

pub(super) fn template(value: &str, at: &Loc) -> Result<Template, ExecError> {
    Template::parse(value).map_err(|TemplateError { column, message }| {
        let unsupported = super::regex::is_regex_message(&message);
        err(at, format!("{message} (column {})", column + 1)).unsupported_if(unsupported)
    })
}

fn assignment(field: HledgerField, value: &str, at: &Loc) -> Result<Assignment, ExecError> {
    Ok(Assignment::new(field, template(value, at)?, at))
}

/// hledger's error for an `amount` (etc.) rule outside the `each row` block
/// of a file that has one.
fn amount_outside_each_row(assignment: &Assignment) -> ExecError {
    let (name, numbered) = match assignment.field.as_str() {
        "balance1" => ("balance", "balance1"),
        "amount-in" => ("amount-in", "amount1-in"),
        "amount-out" => ("amount-out", "amount1-out"),
        _ => ("amount", "amount1"),
    };
    err(
        &assignment.loc,
        format!(
            "{name} can't be used outside the each row block, in a rules file which has one\n\
             (there, {name} is for each row's postings); move it into the each row block, or \
             use a numbered name like {numbered}"
        ),
    )
}

fn dedup_mode(text: &str, at: &Loc) -> Result<DedupMode, ExecError> {
    let text = text.trim();
    let (word, rest) = text.split_once([' ', '\t']).unwrap_or((text, ""));
    Ok(match word {
        "date" => DedupMode::Date,
        "uid" => DedupMode::Uid(template(rest.trim(), at)?),
        "record" => DedupMode::Record,
        "none" => DedupMode::None,
        _ => return Err(err(at, "`dedup` takes date, uid TEMPLATE, record or none")),
    })
}

/// A `merge` rule's value: a count, `by REFS` or `while MATCHER`.
fn merge_rule(rest: &str, at: &Loc) -> Result<Merge, ExecError> {
    let value = rest.trim_start_matches(':').trim();
    let (word, tail) = value.split_once([' ', '\t']).unwrap_or((value, ""));
    match word {
        "by" => merge_by(tail.trim(), at).map(|refs| Merge::By {
            refs,
            written: value.to_string(),
        }),
        "while" => merge_while(tail.trim(), at).map(|matchers| Merge::While {
            matchers,
            written: value.to_string(),
        }),
        _ => merge_count(value, at).map(Merge::Count),
    }
}

fn merge_count(value: &str, at: &Loc) -> Result<usize, ExecError> {
    if value.is_empty() {
        return Ok(1);
    }
    match value.parse::<usize>() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(err(
            at,
            format!("a merge value must be a positive number, not {value}"),
        )),
    }
}

fn merge_by(refs: &str, at: &Loc) -> Result<Vec<Template>, ExecError> {
    if refs.is_empty() {
        return Err(err(
            at,
            "merge by needs one or more CSV field references, eg: merge by %id",
        ));
    }
    let malformed = || {
        err(
            at,
            format!(
                "merge by should be followed by CSV field references (%name or %{{...}}) \
                 separated by spaces, not: {refs}"
            ),
        )
    };
    let references = template(refs, at)?
        .as_references()
        .filter(|refs| !refs.is_empty())
        .ok_or_else(malformed)?;
    // A `%{...}` reading an hledger field would need that field's value for
    // the record on its own, before merging; not run here.
    if references.iter().any(Template::reads_beyond_csv) {
        return Err(err(
            at,
            "a merge by reference that reads an hledger field or a match group is not supported \
             here; use CSV fields",
        )
        .unsupported());
    }
    Ok(references)
}

fn merge_while(matcher: &str, at: &Loc) -> Result<Vec<Matcher>, ExecError> {
    if matcher.is_empty() {
        return Err(err(
            at,
            "merge while needs a matcher, eg: merge while %id ^$",
        ));
    }
    let matchers = matcher_line(matcher, at).map_err(|mut e| {
        if !e.unsupported {
            e.message = format!("could not parse merge while's matcher: {}", e.message);
        }
        e
    })?;
    Ok(matchers)
}

fn skip_count(rest: &str, at: &Loc) -> Result<usize, ExecError> {
    let value = rest.trim_start_matches(':').trim();
    if value.is_empty() {
        return Ok(1);
    }
    value
        .parse::<usize>()
        .map_err(|_| err(at, format!("a skip value must be a number, not {value}")))
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

pub(super) fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with([';', '#'])
}

fn block(lines: &[&str], file: &Arc<Path>, first_line: u32) -> Result<Block, ExecError> {
    let mut groups: Vec<Vec<Matcher>> = Vec::new();
    let mut matcher_lines: Vec<(usize, &str)> = Vec::new();
    let line_loc = |i: usize| loc(file, first_line + u32::try_from(i).unwrap_or(0));
    if let Some((text, _)) = rules::header_matcher(lines[0], 0) {
        matcher_lines.push((0, text));
    }
    let mut i = 1;
    while i < lines.len() {
        let line = lines[i];
        if line.is_empty() || line.starts_with([' ', '\t']) {
            break;
        }
        if !is_comment(line) {
            matcher_lines.push((i, rules::token(line)));
        }
        i += 1;
    }
    for (index, text) in matcher_lines {
        matcher_into(&mut groups, text, index > 0, &line_loc(index))?;
    }
    if groups.is_empty() {
        return Err(err(&line_loc(0), "an `if` rule needs at least one matcher"));
    }
    let mut assignments = Vec::new();
    let (mut skip, mut end, mut merge) = (None, false, None);
    let mut any_rule = false;
    for (offset, line) in lines.iter().enumerate().skip(i) {
        let at = line_loc(offset);
        let content = line.trim();
        if content.is_empty() || is_comment(line) {
            continue;
        }
        if !line.starts_with([' ', '\t']) {
            return Err(err(&at, "the rules in an `if` block must be indented"));
        }
        any_rule = true;
        let (word, rest) = split_word(content);
        match word {
            "skip" => skip = Some(skip_count(rest, &at)?),
            "end" => end = true,
            "merge" => merge = Some(merge_rule(rest, &at)?),
            // Any line starting with the word, so a malformed `each rows`
            // gets this error too.
            "each" => {
                return Err(err(
                    &at,
                    "each row must be at top level, not inside an if rule",
                ));
            }
            _ => {
                let indent = rules::leading_space(line);
                let parsed = rules::assignment_at(line, 0, indent).ok_or_else(|| {
                    err(
                        &at,
                        format!(
                            "`{}` is not a field assignment",
                            rules::sanitize_display(content, 60)
                        ),
                    )
                })?;
                let value = &line[parsed.value_span.clone()];
                assignments.push(assignment(parsed.field, value, &at)?);
            }
        }
    }
    if !any_rule {
        return Err(err(
            &line_loc(0),
            "an `if` rule has no rules after it (they must be indented)",
        ));
    }
    Ok(Block {
        groups,
        assignments,
        skip,
        end,
        merge,
        loc: line_loc(0),
    })
}

/// Add one matcher line of an `if` rule to its OR-ed groups: a line beginning
/// `&` or `&&` (after the first line) continues the group above.
pub(super) fn matcher_into(
    groups: &mut Vec<Vec<Matcher>>,
    text: &str,
    later_line: bool,
    at: &Loc,
) -> Result<(), ExecError> {
    let (continues, text) = match text.strip_prefix("&&").or_else(|| text.strip_prefix('&')) {
        Some(rest) if later_line || !groups.is_empty() => (true, rest.trim()),
        Some(rest) => (false, rest.trim()),
        None => (false, text),
    };
    let matchers = matcher_line(text, at)?;
    match groups.last_mut().filter(|_| continues) {
        Some(group) => group.extend(matchers),
        None => groups.push(matchers),
    }
    Ok(())
}

/// The first word of `content` and what follows it.
pub(super) fn split_word(content: &str) -> (&str, &str) {
    let end = content
        .find(|c: char| c.is_whitespace() || c == ':')
        .unwrap_or(content.len());
    (&content[..end], &content[end..])
}

/// One matcher line: its `&&`-joined pieces, each maybe negated.
fn matcher_line(text: &str, at: &Loc) -> Result<Vec<Matcher>, ExecError> {
    text.split("&&")
        .map(str::trim)
        .map(|piece| {
            if piece.is_empty() {
                return Err(err(at, "a matcher is empty"));
            }
            matcher(piece, at)
        })
        .collect()
}

fn matcher(piece: &str, at: &Loc) -> Result<Matcher, ExecError> {
    let (negated, text) = match piece.strip_prefix('!') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, piece),
    };
    if let Some((name, pattern_at)) = rules::field_scope(text) {
        let pattern = text[pattern_at..].trim();
        return Ok(Matcher {
            negated,
            field: Some(FieldRef::new(name)),
            test: field_test(pattern, at)?,
            loc: at.clone(),
        });
    }
    let regex = HRegex::compile(text).map_err(|e| err(at, e.to_string()).unsupported())?;
    Ok(Matcher {
        negated,
        field: None,
        test: Test::Regex(Box::new(regex)),
        loc: at.clone(),
    })
}

fn field_test(pattern: &str, at: &Loc) -> Result<Test, ExecError> {
    if pattern.starts_with(['<', '>', '=']) {
        return comparison(pattern, at);
    }
    for (word, is_day) in [("day", true), ("month", false)] {
        if let Some(rest) = pattern.strip_prefix(word)
            && rest.starts_with([' ', '\t'])
            && rest.trim_start().starts_with(|c: char| c.is_ascii_digit())
        {
            return day_or_month(rest.trim(), is_day, at);
        }
    }
    let regex = HRegex::compile(pattern).map_err(|e| err(at, e.to_string()).unsupported())?;
    Ok(Test::Regex(Box::new(regex)))
}

fn comparison(pattern: &str, at: &Loc) -> Result<Test, ExecError> {
    let (op, rest) = [
        ("<=", Op::Le),
        (">=", Op::Ge),
        ("<", Op::Lt),
        (">", Op::Gt),
        ("=", Op::Eq),
    ]
    .iter()
    .find_map(|(text, op)| pattern.strip_prefix(text).map(|rest| (*op, rest.trim())))
    .unwrap_or((Op::Eq, pattern));
    let invalid = || {
        err(
            at,
            format!(
                "`{pattern}` is a comparison, and its value must be a plain number (like 1000 or \
                 -12.50) or a date in YYYY-MM-DD format; to match text beginning with `<`, `>` or \
                 `=`, put that character in brackets"
            ),
        )
    };
    if let Some(date) = iso_date(rest) {
        return Ok(Test::Date { op, date });
    }
    if rest.len() >= 8 && rest.contains(['-', '/']) && !rest.starts_with(['-', '+']) {
        return Err(err(
            at,
            format!("`{rest}` is not a valid date. It should be a date in YYYY-MM-DD format"),
        ));
    }
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let unsigned = rest.strip_prefix(['+', '-']).unwrap_or(rest);
    let plain = match unsigned.split_once('.') {
        Some((int, frac)) => digits(int) && digits(frac),
        None => digits(unsigned),
    };
    if !plain {
        return Err(invalid());
    }
    let value = crate::Dec::parse(rest.trim_start_matches('+'), '.').map_err(|_| invalid())?;
    let signed = rest.starts_with(['+', '-']);
    Ok(Test::Number {
        op,
        magnitude: !signed && !value.is_zero(),
        value,
    })
}

fn iso_date(text: &str) -> Option<(i32, u32, u32)> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let date = super::dates::parse_default(text)?;
    Some(date)
}

fn day_or_month(text: &str, is_day: bool, at: &Loc) -> Result<Test, ExecError> {
    let (max, what) = if is_day {
        (31, "a day of month (1 to 31)")
    } else {
        (12, "a month (1 to 12)")
    };
    let invalid = || {
        err(
            at,
            format!(
                "`{text}` is not valid here. It should be {what}, or a range of them like 1..5"
            ),
        )
    };
    let number = |t: &str| -> Option<u32> {
        let n: u32 = t.parse().ok()?;
        (t.bytes().all(|b| b.is_ascii_digit()) && (1..=max).contains(&n)).then_some(n)
    };
    let (first, last) = match text.split_once("..") {
        Some((a, b)) => (
            number(a).ok_or_else(invalid)?,
            number(b).ok_or_else(invalid)?,
        ),
        None => {
            let n = number(text).ok_or_else(invalid)?;
            (n, n)
        }
    };
    Ok(if is_day {
        Test::Day(first, last)
    } else {
        Test::Month(first, last)
    })
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

/// A table column: an hledger field, or one of the record controls.
pub(super) enum Column {
    Field {
        field: String,
        unnumbered_amount: bool,
    },
    Skip,
    End,
    Merge,
}

fn table(lines: &[&str], file: &Arc<Path>, first_line: u32) -> Result<Vec<Block>, ExecError> {
    let numbered: Vec<(u32, &str)> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| (first_line + u32::try_from(i).unwrap_or(0), *line))
        .collect();
    table_rows(&numbered, file, |name, at| match name {
        "skip" => Ok(Column::Skip),
        "end" => Ok(Column::End),
        "merge" => Ok(Column::Merge),
        _ => match rules::hledger_field(name) {
            Some(HledgerField::Control(_)) | None => {
                Err(err(at, format!("`{name}` is not an hledger field name")))
            }
            Some(field) => Ok(Column::Field {
                field: canonical(field),
                unnumbered_amount: is_unnumbered_amount(field),
            }),
        },
    })
}

/// A table's rows as blocks: `lines` (each with its line number) are the
/// header and the rows, and `column` reads each header name, lowercased.
pub(super) fn table_rows(
    lines: &[(u32, &str)],
    file: &Arc<Path>,
    column: impl Fn(&str, &Loc) -> Result<Column, ExecError>,
) -> Result<Vec<Block>, ExecError> {
    let line_loc = |i: usize| loc(file, lines[i].0);
    let header = lines[0].1.trim_start_matches([' ', '\t']);
    let at = line_loc(0);
    let after = header
        .strip_prefix("ifs")
        .map(str::trim_start)
        .or_else(|| header.strip_prefix("if"))
        .unwrap_or("");
    let delimiter = after
        .chars()
        .next()
        .filter(|c| !c.is_alphanumeric() && !c.is_whitespace())
        .ok_or_else(|| {
            err(
                &at,
                "an `ifs` table needs a delimiter (a punctuation character) after `ifs`",
            )
        })?;
    let columns: Vec<Column> = split_cells(&after[delimiter.len_utf8()..], delimiter)
        .into_iter()
        .map(|name| column(&name.trim().to_lowercase(), &at))
        .collect::<Result<_, _>>()?;
    let mut blocks = Vec::new();
    for (index, (_, line)) in lines.iter().enumerate().skip(1) {
        let at = line_loc(index);
        if line.trim().is_empty() || is_comment(line) {
            continue;
        }
        let cells = split_cells(line, delimiter);
        if cells.len() != columns.len() + 1 {
            return Err(err(
                &at,
                format!(
                    "a line of this table should have {} values, but this one has {}",
                    columns.len(),
                    cells.len() - 1
                ),
            ));
        }
        let matchers = matcher_line(cells[0].trim(), &at)?;
        let mut block = Block {
            groups: vec![matchers],
            assignments: Vec::new(),
            skip: None,
            end: false,
            merge: None,
            loc: at.clone(),
        };
        for (column, cell) in columns.iter().zip(&cells[1..]) {
            let value = cell.trim();
            if value.is_empty() {
                continue;
            }
            match column {
                Column::Field {
                    field,
                    unnumbered_amount,
                } => block.assignments.push(Assignment {
                    field: field.clone(),
                    template: template(value, &at)?,
                    loc: at.clone(),
                    unnumbered_amount: *unnumbered_amount,
                }),
                Column::Skip => block.skip = Some(skip_count(value, &at)?),
                Column::End => block.end = true,
                Column::Merge => block.merge = Some(merge_rule(value, &at)?),
            }
        }
        blocks.push(block);
    }
    if blocks.is_empty() {
        return Err(err(&at, "an `ifs` table needs at least one row"));
    }
    Ok(blocks)
}

/// `line` split at `delimiter`, except inside `%{...}`.
fn split_cells(line: &str, delimiter: char) -> Vec<&str> {
    let mut cells = Vec::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut start = 0;
    let mut prev = '\0';
    for (at, c) in line.char_indices() {
        if depth > 0 {
            match c {
                '"' if prev != '\\' => quoted = !quoted,
                '{' if !quoted => depth += 1,
                '}' if !quoted => depth -= 1,
                _ => {}
            }
        } else if c == '{' && prev == '%' {
            depth = 1;
        } else if c == delimiter {
            cells.push(&line[start..at]);
            start = at + c.len_utf8();
        }
        prev = c;
    }
    cells.push(&line[start..]);
    cells
}

// ---------------------------------------------------------------------------
// Whole-program checks
// ---------------------------------------------------------------------------

/// The references among `fields` to a later row (`%NAME_N`, N at least 2),
/// as written.
fn later_row_refs<'f>(
    program: &Program,
    fields: impl Iterator<Item = &'f FieldRef>,
) -> Vec<String> {
    fields
        .filter(|field| field.row(&program.fields) >= 2)
        .map(|field| format!("%{}", field.written))
        .collect()
}

/// hledger's warnings about the rules: matchers that test a later row's
/// field where only one row is there to test.
fn warnings(program: &Program, while_refs: &[FieldRef]) -> Vec<String> {
    let mut out = Vec::new();
    let in_merge_blocks = later_row_refs(
        program,
        program
            .blocks
            .iter()
            .filter(|b| b.merge.is_some())
            .flat_map(|b| b.groups.iter().flatten())
            .filter_map(|m| m.field.as_ref()),
    );
    if !in_merge_blocks.is_empty() {
        out.push(format!(
            "an if block containing a merge rule matches on a later row's field ({}); this can \
             not trigger a merge, since these fields are empty until after merging",
            in_merge_blocks.join(", ")
        ));
    }
    let while_refs = later_row_refs(program, while_refs.iter());
    if !while_refs.is_empty() {
        out.push(format!(
            "a merge while rule matches on a later row's field ({}); this never matches, since \
             merge while tests each record on its own",
            while_refs.join(", ")
        ));
    }
    out
}

impl Program {
    /// The last row of a merged record the rules read, by `%FIELD_N` in
    /// their values (`merge` rules' included) and their `if` rules'
    /// matchers; 1 when they read no later row. (`each row` reads every row,
    /// and is not counted.)
    pub fn last_row_read(&self) -> usize {
        let values = self
            .top
            .iter()
            .chain(self.blocks.iter().flat_map(|b| b.assignments.iter()))
            .flat_map(|a| a.template.csv_refs());
        let matchers = self
            .blocks
            .iter()
            .flat_map(|b| b.groups.iter().flatten())
            .filter_map(|m| m.field.as_ref());
        let merges = self
            .merge
            .iter()
            .chain(self.blocks.iter().filter_map(|b| b.merge.as_ref()))
            .flat_map(|merge| -> Vec<&FieldRef> {
                match merge {
                    Merge::Count(_) => Vec::new(),
                    Merge::By { refs, .. } => refs.iter().flat_map(Template::csv_refs).collect(),
                    Merge::While { matchers, .. } => {
                        matchers.iter().filter_map(|m| m.field.as_ref()).collect()
                    }
                }
            });
        values
            .chain(matchers)
            .chain(merges)
            .map(|field| field.row(&self.fields))
            .max()
            .unwrap_or(1)
            .max(1)
    }
}

fn check(program: &Program) -> Result<(), ExecError> {
    if !program.top.iter().any(|a| a.field == "date") {
        return Err(ExecError::at_file(
            &program.path,
            "the date field must be assigned at top level (eg `date %1`, or a `fields` list naming `date`)",
        ));
    }
    if let Some((_, at)) = &program.settings.timezone {
        return Err(err(
            at,
            "the `timezone` rule is not supported here: hledger converts such date-times to the \
             computer's own time zone",
        )
        .unsupported());
    }
    loops(program)
}

/// Refuse hledger fields whose `%{...}` references form a loop.
fn loops(program: &Program) -> Result<(), ExecError> {
    use std::collections::{BTreeMap, BTreeSet};
    let all = program
        .top
        .iter()
        .chain(program.blocks.iter().flat_map(|b| b.assignments.iter()));
    let mut deps: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut first_at: BTreeMap<&str, &Loc> = BTreeMap::new();
    for assignment in all {
        let refs = assignment.template.hledger_refs();
        let entry = deps.entry(assignment.field.as_str()).or_default();
        for name in refs {
            if name != assignment.field {
                entry.insert(name);
                first_at
                    .entry(assignment.field.as_str())
                    .or_insert(&assignment.loc);
            }
        }
    }
    fn visit<'a>(
        field: &'a str,
        deps: &'a std::collections::BTreeMap<&str, std::collections::BTreeSet<String>>,
        path: &mut Vec<&'a str>,
        done: &mut std::collections::BTreeSet<&'a str>,
    ) -> Option<Vec<&'a str>> {
        if let Some(start) = path.iter().position(|p| *p == field) {
            return Some(path[start..].to_vec());
        }
        if done.contains(field) {
            return None;
        }
        path.push(field);
        if let Some(next) = deps.get(field) {
            for dep in next {
                if let Some(cycle) = visit(dep.as_str(), deps, path, done) {
                    return Some(cycle);
                }
            }
        }
        path.pop();
        done.insert(field);
        None
    }
    let mut done = BTreeSet::new();
    for field in deps.keys() {
        let mut path = Vec::new();
        if let Some(mut cycle) = visit(field, &deps, &mut path, &mut done) {
            let at = cycle
                .iter()
                .rev()
                .find_map(|f| first_at.get(f))
                .copied()
                .cloned()
                .unwrap_or_else(|| Loc {
                    file: Arc::from(program.path.as_path()),
                    line: 0,
                });
            cycle.sort_unstable();
            return Err(err(
                &at,
                format!(
                    "these hledger fields depend on each other in a loop: {}",
                    cycle.join(", ")
                ),
            ));
        }
    }
    Ok(())
}
