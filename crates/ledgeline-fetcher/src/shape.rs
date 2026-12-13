//! Records to rows.
//!
//! - Nested objects are dotted paths (`card_holder.department_name`).
//! - Lists of scalars are joined with `;`; lists of objects are dropped
//!   unless `--explode`, `--group`, `--slots` or `--json` says otherwise.
//! - `null` and missing values are empty; numbers print as JSON prints them;
//!   booleans are `true`/`false`.
//! - The header comes from `--columns` (plus any `--json` path no column
//!   names), never from the data, because hledger's `fields` is positional.
//! - A path that misses on the record is tried again under `detail`, so a
//!   recipe can name detail fields without the prefix.
//! - `LIST[].FIELD` (`labels[].name`) is the list of each element's FIELD,
//!   a list of scalars like any other; a missing FIELD is `null`.
//!
//! Element columns: under `--explode=LIST` or `--slots=LIST:…`, a column
//! whose path is `LIST` or starts with `LIST.` reads the current element
//! (`files.filename`); every other column reads the record. An element's
//! own list projects too: `line_items.tags[].name`.
//!
//! A column whose source has a `${...}` placeholder is a template over the
//! recipe's `--var`s only (`repo=${repo}`), the same in every row: record
//! fields are columns of their own, so the two can never be confused.
//!
//! Column functions, kept deliberately tiny:
//! - `ext(PATH)`: the file extension, matching repo-journal's rules
//!   (lower-case, `noext` without one, `.gitignore` → `gitignore`).
//! - `sub(A,B)`: `A − B`, integers when both are (missing counts as 0).
//! - `first_line(PATH)`: the text up to the first line break, trimmed
//!   (a commit subject from its message).
//! - `day(PATH)`: the `YYYY-MM-DD` a date or timestamp starts with, as
//!   written, with no time zone applied (Ramp's invoice and due dates are
//!   midnight UTC timestamps); empty when it doesn't start with a date.
//! - `date(PATH)`: the calendar date of a timestamp in `--tz`, read as
//!   `--date` reads one (unix seconds or milliseconds, RFC 3339); empty
//!   for `null` or anything that isn't a date. Stripe's `due_date` and
//!   `status_transitions.finalized_at` are unix seconds.
//! - `join(ARG, SEP)`: a list's non-empty items joined with SEP; ARG is a
//!   path or another function. `labels=join(labels[].name, ", label:")`
//!   gives `bug, label:ui`, which a rules file writes as `label:%labels`:
//!   repeated tags from one cell.
//! - `trailers(PATH, KEY)`: the values of `KEY:` trailers (key case
//!   ignored) in the commit message at PATH, in order, as a list for
//!   `join`. A `Name <email>` value gives the name (the address when there
//!   is no name), as repo-journal tags co-authors.
//! - `replace(ARG, FROM, TO)`: every FROM in ARG's text becomes TO; ARG is
//!   a path or another function, as for `join`.
//!   `subject=replace(first_line(commit.message), ";", ",")` keeps hledger
//!   from ending a description at a `;`. Missing stays missing and other
//!   scalars are read as text, as `first_line` does; a list has each scalar
//!   item replaced and stays a list, so `join` can follow.
//! - `tag(ARG)`: ARG's text as a tag value, cleaned exactly as
//!   repo-journal cleans its tag values: `;` becomes `,`, runs of
//!   whitespace (line breaks too) one space, then `,` becomes `-` (a comma
//!   would end the tag) and `[`/`]` are dropped (hledger reads `[…]` in a
//!   comment as a date), trimmed. A list has each item cleaned, so
//!   `join(tag(labels[].name), ", label:")` gives one tag per label.
//! - `upper(ARG)`, `lower(ARG)`: ARG's text in upper or lower case (all
//!   of Unicode, not just ASCII). ARG, missing values, other scalars and
//!   lists are as for `replace`: `currency=upper(currency)` turns Stripe's
//!   `usd` into `USD`.
//! - `minor(PATH, N)`: an integer amount in minor units (cents) as a
//!   decimal with N places: `minor(amount, 2)` turns `-1234` into
//!   `-12.34`, since a rules file can't divide.
//!   `minor(PATH, CURRENCY_PATH)` takes the places from the ISO 4217
//!   currency code at CURRENCY_PATH (any case; JPY 0, KWD 3, unknown codes
//!   2), and `minor(PATH, CURRENCY_PATH, stripe)` from Stripe's list,
//!   which differs for ISK and UGX (two places) and MGA (none). Anything
//!   but an integer, or a missing currency, gives an empty cell.
//!
//! An argument may be double-quoted, to keep `,`, `(`, `)` and its edge
//! spaces: inside the quotes `\"` is a quote and `\\` a backslash. Quoting
//! is the only escape, and only SEP, KEY, FROM and TO take a quoted
//! argument.
//!
//! `--drop-empty` drops list elements whose numeric element columns are all
//! zero or missing before anything else, so files with no line counts
//! (binary files, pure renames) take no row or slot.
//!
//! Folding, used by `--group-max`, `--slots` and `--group` with `--slots`:
//! - A row's size is the sum of the absolute values of its numeric element
//!   columns, so a deletion-heavy file counts as much as an addition-heavy
//!   one.
//! - Rows folded together sum their numeric element columns; every other
//!   element column reads `other`. Record columns are unchanged. A
//!   `minor()` column counts as numeric: its decimals sum exactly, at the
//!   most places any of them has.
//! - Aggregating by the slots KEY sums numeric element columns of elements
//!   with the same key; other element columns keep their value when all
//!   agree and are empty otherwise.
//!
//! Modes:
//! - neither: one row per record.
//! - `--explode`: one row per element, in list order.
//! - `--explode` + `--group`: as explode, with `nrows,group` first; with
//!   `--group-max=K` a group over K rows keeps its K−1 largest rows (in list
//!   order) and folds the rest into a last `other` row.
//! - `--slots=LIST:KEY:N`: one row per record; element columns repeat N
//!   times (`ext1,added1,…,ext2,…`) at the first element column's place.
//!   Elements are aggregated by KEY and ordered by size (largest first, ties
//!   by key); past N, slot N becomes `other`.
//! - `--slots` + `--group`: one row per KEY (aggregated and ordered as for
//!   slots) with `nrows,group` first, capped at `--group-max` if given,
//!   else N, with an `other` row past the cap.
//!
//! An empty or missing list still yields one row with empty element
//! columns, so a record is never silently dropped.
//!
//! Personal-data guard, for data the recipe didn't name: keys whose name
//! looks like a secret or account number (`token`, `api_key`, `ssn`, …;
//! case, `_` and `-` ignored) are stripped from `--json` cells, zipped names
//! like that are dropped unless a column asks for them, and `flatten` shows
//! their samples as [`HIDDEN`]. Anything the recipe names itself (a column,
//! a `--json` path, `--id`, `--group`) is written: the user gets what they
//! ask for.

use std::cmp::Ordering;

use serde_json::{Number, Value};

use crate::config::{Column, JsonPath, Shape, Template};
use crate::error::{Error, Result};
use crate::jsonpath;
use crate::template;
use crate::zone::Zone;

/// One CSV row, in header order.
pub type Row = Vec<String>;

/// Header names that group mode puts first.
pub const NROWS: &str = "nrows";
pub const GROUP: &str = "group";

/// Last path segments that are only written when the recipe names them,
/// compared with case, `_` and `-` ignored.
const BLOCKED: &[&str] = &[
    "token",
    "secret",
    "password",
    "access_token",
    "refresh_token",
    "api_key",
    "apikey",
    "account_number",
    "routing_number",
    "ssn",
    "card_number",
    "pan",
    "cvv",
];

const OTHER: &str = "other";

/// The sample `flatten` shows for a blocked field, so it can still be found
/// and asked for by name.
pub const HIDDEN: &str = "[hidden]";

/// A missing value is `None`; `Some(Null)` is a present JSON null.
type Cell = Option<Value>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Path(String),
    Ext(String),
    Sub(String, String),
    FirstLine(String),
    /// `day(PATH)`: the calendar date a date or timestamp starts with.
    Day(String),
    /// `date(PATH)`: a timestamp's calendar date in `--tz`.
    Date(String),
    Join(Box<Expr>, String),
    Trailers(String, String),
    /// `replace(ARG, FROM, TO)`; FROM is never empty.
    Replace(Box<Expr>, String, String),
    /// `tag(ARG)`: [`tag_value`] of each text.
    Tag(Box<Expr>),
    /// `upper(ARG)` or `lower(ARG)`.
    Case(Box<Expr>, Case),
    /// `minor(PATH, PLACES)`: minor units as a decimal.
    Minor(String, Places),
    /// Rendered per record before the row is built; see [`rows_with_vars`].
    Template(Template),
}

impl Expr {
    fn parse(text: &str) -> Result<Expr> {
        let text = text.trim();
        let template = Template(text.to_string());
        if !template.is_plain()? {
            return Ok(Expr::Template(template));
        }
        match text.split_once('(') {
            Some((func, rest)) if text.ends_with(')') && is_ident(func) => {
                let args = split_top_level(&rest[..rest.len() - 1])
                    .iter()
                    .map(|a| Arg::parse(a, text))
                    .collect::<Result<Vec<_>>>()?;
                let bad = || Error::Recipe(format!("`{text}`: wrong arguments for {func}()"));
                let path = |a: &str| (!a.is_empty()).then(|| norm(a).to_string());
                match (func, args.as_slice()) {
                    ("ext", [Arg::Bare(a)]) => path(a).map(Expr::Ext).ok_or_else(bad),
                    ("first_line", [Arg::Bare(a)]) => path(a).map(Expr::FirstLine).ok_or_else(bad),
                    ("day", [Arg::Bare(a)]) => path(a).map(Expr::Day).ok_or_else(bad),
                    ("date", [Arg::Bare(a)]) => path(a).map(Expr::Date).ok_or_else(bad),
                    ("sub", [Arg::Bare(a), Arg::Bare(b)]) => path(a)
                        .zip(path(b))
                        .map(|(a, b)| Expr::Sub(a, b))
                        .ok_or_else(bad),
                    // A `${...}` anywhere made the whole column a template,
                    // so the list here is never one.
                    ("join", [Arg::Bare(list), sep]) if !list.is_empty() => Expr::parse(list)
                        .map(|inner| Expr::Join(Box::new(inner), sep.text().to_string())),
                    ("trailers", [Arg::Bare(a), key]) if !key.text().is_empty() => path(a)
                        .map(|a| Expr::Trailers(a, key.text().to_string()))
                        .ok_or_else(bad),
                    ("replace", [Arg::Bare(arg), from, to])
                        if !arg.is_empty() && !from.text().is_empty() =>
                    {
                        Expr::parse(arg).map(|inner| {
                            Expr::Replace(
                                Box::new(inner),
                                from.text().to_string(),
                                to.text().to_string(),
                            )
                        })
                    }
                    ("tag", [Arg::Bare(arg)]) if !arg.is_empty() => {
                        Expr::parse(arg).map(|inner| Expr::Tag(Box::new(inner)))
                    }
                    ("upper" | "lower", [Arg::Bare(arg)]) if !arg.is_empty() => {
                        let case = if func == "upper" {
                            Case::Upper
                        } else {
                            Case::Lower
                        };
                        Expr::parse(arg).map(|inner| Expr::Case(Box::new(inner), case))
                    }
                    ("minor", [Arg::Bare(a), Arg::Bare(places)]) => path(a)
                        .zip(Places::parse(places, None))
                        .map(|(a, p)| Expr::Minor(a, p))
                        .ok_or_else(bad),
                    ("minor", [Arg::Bare(a), Arg::Bare(currency), Arg::Bare(table)]) => path(a)
                        .zip(Places::parse(currency, Some(table)))
                        .map(|(a, p)| Expr::Minor(a, p))
                        .ok_or_else(bad),
                    (
                        "ext" | "sub" | "first_line" | "day" | "date" | "join" | "trailers"
                        | "replace" | "tag" | "upper" | "lower" | "minor",
                        _,
                    ) => Err(bad()),
                    _ => Err(Error::Recipe(format!(
                        "`{text}`: unknown function {func}() \
                         (known: ext, sub, first_line, day, date, join, trailers, replace, tag, upper, \
                         lower, minor)"
                    ))),
                }
            }
            _ => Ok(Expr::Path(norm(text).to_string())),
        }
    }

    fn paths(&self) -> Vec<&str> {
        match self {
            Expr::Path(p)
            | Expr::Ext(p)
            | Expr::FirstLine(p)
            | Expr::Day(p)
            | Expr::Date(p)
            | Expr::Trailers(p, _) => vec![p],
            Expr::Sub(a, b) | Expr::Minor(a, Places::Currency { path: b, .. }) => vec![a, b],
            Expr::Minor(a, Places::Fixed(_)) => vec![a],
            Expr::Join(inner, _)
            | Expr::Replace(inner, _, _)
            | Expr::Tag(inner)
            | Expr::Case(inner, _) => inner.paths(),
            Expr::Template(_) => Vec::new(),
        }
    }

    fn is_function(&self) -> bool {
        !matches!(self, Expr::Path(_))
    }
}

/// Which way `upper()`/`lower()` turns a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
}

/// A function argument: bare (trimmed) or double-quoted (kept exactly).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Arg {
    Bare(String),
    Quoted(String),
}

impl Arg {
    fn parse(raw: &str, expr: &str) -> Result<Arg> {
        let raw = raw.trim();
        let Some(body) = raw.strip_prefix('"') else {
            return Ok(Arg::Bare(raw.to_string()));
        };
        let bad = || Error::Recipe(format!("`{expr}`: bad quoted argument {raw}"));
        // (text so far, escaping, closed); nothing may follow the close.
        let (text, escaping, closed) = body
            .chars()
            .try_fold(
                (String::new(), false, false),
                |(mut text, escaping, closed), c| match (closed, escaping, c) {
                    (true, _, _) => None,
                    (false, false, '\\') => Some((text, true, false)),
                    (false, false, '"') => Some((text, false, true)),
                    (false, _, c) => {
                        text.push(c);
                        Some((text, false, false))
                    }
                },
            )
            .ok_or_else(bad)?;
        if closed && !escaping {
            Ok(Arg::Quoted(text))
        } else {
            Err(bad())
        }
    }

    fn text(&self) -> &str {
        match self {
            Arg::Bare(t) | Arg::Quoted(t) => t,
        }
    }
}

/// Split at commas outside parentheses and double quotes, so a column
/// function's arguments (`sub(a,b)`, `join(x, ", label:")`) stay whole.
/// Inside quotes a backslash keeps the next character from closing them.
pub(crate) fn split_top_level(v: &str) -> Vec<String> {
    #[derive(Default)]
    struct State {
        parts: Vec<String>,
        cur: String,
        depth: i32,
        quoted: bool,
        escaping: bool,
    }
    let end = v.chars().fold(State::default(), |mut s, c| {
        match (s.quoted, s.escaping, c) {
            (true, true, _) => s.escaping = false,
            (true, false, '\\') => s.escaping = true,
            (true, false, '"') | (false, _, '"') => s.quoted = !s.quoted,
            (false, _, '(') => s.depth += 1,
            (false, _, ')') => s.depth -= 1,
            (false, _, ',') if s.depth == 0 => {
                s.parts.push(std::mem::take(&mut s.cur));
                return s;
            }
            _ => {}
        }
        s.cur.push(c);
        s
    });
    end.parts.into_iter().chain([end.cur]).collect()
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A path without its optional `$.`/`$` root.
fn norm(path: &str) -> &str {
    let p = path.strip_prefix('$').unwrap_or(path);
    p.strip_prefix('.').unwrap_or(p)
}

/// True when the path's last segment is a secret-looking name.
pub fn is_blocked(path: &str) -> bool {
    let last = norm(path).rsplit('.').next().unwrap_or("");
    let last = last.split('[').next().unwrap_or(last);
    is_blocked_key(last)
}

fn is_blocked_key(key: &str) -> bool {
    let squash = |s: &str| {
        s.chars()
            .filter(|c| *c != '_' && *c != '-')
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let key = squash(key);
    BLOCKED.iter().any(|b| squash(b) == key)
}

/// The account-safe extension of a file path, as repo-journal derives it:
/// the lower-cased extension of the final name, a pure dot-file's own name,
/// `noext` otherwise; characters other than ASCII alphanumerics, `-` and `_`
/// are dropped.
pub fn ext_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let bare = name.trim_start_matches('.');
    let raw = match bare.rsplit_once('.') {
        Some((_, ext)) => ext,
        None if bare.len() < name.len() => bare,
        None => "",
    };
    let ext: String = raw
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if ext.is_empty() {
        "noext".to_string()
    } else {
        ext
    }
}

// ---------------------------------------------------------------- planning

#[derive(Debug, Clone)]
struct Col {
    name: String,
    expr: Expr,
    /// `--json`: the raw compact JSON instead of the flattened text.
    raw: bool,
    /// Reads the current list element rather than the record.
    element: bool,
}

#[derive(Debug, Clone)]
enum Mode {
    Flat,
    Explode {
        list: String,
    },
    Slots {
        list: String,
        key: usize,
        count: usize,
    },
    GroupExplode {
        list: String,
        max: Option<usize>,
    },
    GroupSlots {
        list: String,
        key: usize,
        cap: usize,
    },
}

#[derive(Debug, Clone)]
struct Plan<'a> {
    cols: Vec<Col>,
    mode: Mode,
    group: Option<&'a Template>,
    drop_empty: bool,
}

/// `LIST` or `LIST.field`; `LIST[0].field` still reads the record's list.
fn is_element_path(path: &str, list: &str) -> bool {
    path.strip_prefix(list)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn list_path(shape: &Shape) -> Option<String> {
    shape
        .explode
        .as_ref()
        .or(shape.slots.as_ref().map(|s| &s.list))
        .map(|p| norm(&p.0).to_string())
}

fn plan(shape: &Shape) -> Result<Plan<'_>> {
    if shape.explode.is_some() && shape.slots.is_some() {
        return Err(Error::Recipe(
            "--explode and --slots both name a list; use one".to_string(),
        ));
    }
    if shape.group.is_some() && shape.explode.is_none() && shape.slots.is_none() {
        return Err(Error::Recipe(
            "--group needs --explode or --slots to name the list it expands".to_string(),
        ));
    }
    if shape.group_max.is_some() && shape.group.is_none() {
        return Err(Error::Recipe("--group-max needs --group".to_string()));
    }
    if shape.group_max == Some(0) {
        return Err(Error::Recipe("--group-max must be at least 1".to_string()));
    }
    let list = list_path(shape);
    let named = shape
        .columns
        .iter()
        .map(|c| column(c, list.as_deref()))
        .collect::<Result<Vec<_>>>()?;
    let json_paths: Vec<String> = shape.json.iter().map(|p| norm(&p.0).to_string()).collect();
    // A `--json` path some column already reads makes that column raw; any
    // other is appended under its own path.
    let marked: Vec<Col> = named
        .into_iter()
        .map(|c| {
            let raw = matches!(&c.expr, Expr::Path(p) if json_paths.contains(p));
            Col { raw, ..c }
        })
        .collect();
    let extra: Vec<Col> = json_paths
        .iter()
        .filter(|p| !marked.iter().any(|c| c.expr == Expr::Path((*p).clone())))
        .map(|p| Col {
            name: p.clone(),
            expr: Expr::Path(p.clone()),
            raw: true,
            element: list.as_deref().is_some_and(|l| is_element_path(p, l)),
        })
        .collect();
    let cols: Vec<Col> = marked.into_iter().chain(extra).collect();
    check_names(&cols, shape.group.is_some())?;
    let mode = mode(shape, &cols, list)?;
    Ok(Plan {
        cols,
        mode,
        group: shape.group.as_ref(),
        drop_empty: shape.drop_empty,
    })
}

fn column(c: &Column, list: Option<&str>) -> Result<Col> {
    let expr = Expr::parse(&c.path.0)?;
    if expr.is_function() && c.name.trim() == c.path.0.trim() {
        return Err(Error::Recipe(format!(
            "column `{}` needs a name, as in `name={}`",
            c.path.0, c.path.0
        )));
    }
    let element = list.is_some_and(|l| expr.paths().iter().any(|p| is_element_path(p, l)));
    Ok(Col {
        name: c.name.clone(),
        expr,
        raw: false,
        element,
    })
}

fn check_names(cols: &[Col], grouped: bool) -> Result<()> {
    let reserved: &[&str] = if grouped { &[NROWS, GROUP] } else { &[] };
    let names: Vec<&str> = reserved
        .iter()
        .copied()
        .chain(cols.iter().map(|c| c.name.as_str()))
        .collect();
    match names
        .iter()
        .enumerate()
        .find(|(i, n)| n.is_empty() || names[..*i].contains(n))
    {
        Some((_, &"")) => Err(Error::Recipe("a column has no name".to_string())),
        Some((_, n)) => Err(Error::Recipe(format!("column `{n}` appears twice"))),
        None => Ok(()),
    }
}

fn mode(shape: &Shape, cols: &[Col], list: Option<String>) -> Result<Mode> {
    let key_index = |key: &str| {
        cols.iter()
            .position(|c| c.name == key && c.element)
            .ok_or_else(|| {
                Error::Recipe(format!(
                    "--slots key `{key}` must name a --columns entry read from the list"
                ))
            })
    };
    match (&shape.slots, &shape.group, list) {
        (Some(s), _, _) if s.count == 0 => Err(Error::Recipe(
            "--slots needs a count of at least 1".to_string(),
        )),
        (Some(s), Some(_), Some(list)) => Ok(Mode::GroupSlots {
            list,
            key: key_index(&s.key)?,
            cap: shape.group_max.unwrap_or(s.count) as usize,
        }),
        (Some(s), None, Some(list)) => Ok(Mode::Slots {
            list,
            key: key_index(&s.key)?,
            count: s.count as usize,
        }),
        (None, Some(_), Some(list)) => Ok(Mode::GroupExplode {
            list,
            max: shape.group_max.map(|m| m as usize),
        }),
        (None, None, Some(list)) => Ok(Mode::Explode { list }),
        _ => Ok(Mode::Flat),
    }
}

/// Check a shape without data: column syntax, names and how the list
/// options combine.
pub fn validate(shape: &Shape) -> Result<()> {
    plan(shape).map(|_| ())
}

// ------------------------------------------------------------------ header

/// The CSV header for a shape.
pub fn header(shape: &Shape) -> Result<Vec<String>> {
    plan(shape).map(|p| header_of(&p))
}

fn header_of(plan: &Plan) -> Vec<String> {
    let prefix: Vec<String> = match plan.mode {
        Mode::GroupExplode { .. } | Mode::GroupSlots { .. } => {
            vec![NROWS.to_string(), GROUP.to_string()]
        }
        _ => Vec::new(),
    };
    let body: Vec<String> = match plan.mode {
        Mode::Slots { count, .. } => slot_layout(&plan.cols, count, |i, slot| {
            let name = &plan.cols[i].name;
            slot.map_or_else(|| name.clone(), |s| format!("{name}{s}"))
        }),
        _ => plan.cols.iter().map(|c| c.name.clone()).collect(),
    };
    prefix.into_iter().chain(body).collect()
}

/// Record columns in place; the element columns repeated `count` times at
/// the first element column's position. `f` gets the column's index and,
/// for element columns, the slot number (1-based).
fn slot_layout<T>(cols: &[Col], count: usize, f: impl Fn(usize, Option<usize>) -> T) -> Vec<T> {
    let elements: Vec<usize> = (0..cols.len()).filter(|&i| cols[i].element).collect();
    let first = elements.first().copied();
    (0..cols.len())
        .flat_map(|i| -> Vec<T> {
            match (cols[i].element, Some(i) == first) {
                (false, _) => vec![f(i, None)],
                (true, false) => Vec::new(),
                (true, true) => (1..=count)
                    .flat_map(|slot| {
                        elements
                            .iter()
                            .map(|&e| f(e, Some(slot)))
                            .collect::<Vec<_>>()
                    })
                    .collect(),
            }
        })
        .collect()
}

// -------------------------------------------------------------------- rows

/// The rows for one record. `extra` holds values the engine computes
/// (`date` already converted, `id`); a column with that name takes the
/// value instead of reading its path, and `--group` templates can use them.
pub fn rows(shape: &Shape, record: &Value, extra: &[(String, String)]) -> Result<Vec<Row>> {
    rows_with_vars(shape, record, extra, &[])
}

/// [`rows`], with the recipe's `--var`s for template columns and `--group`.
/// `date()` columns are read in UTC; see [`rows_in_zone`].
pub fn rows_with_vars(
    shape: &Shape,
    record: &Value,
    extra: &[(String, String)],
    vars: &[(String, String)],
) -> Result<Vec<Row>> {
    rows_in_zone(shape, record, extra, vars, Zone::Utc)
}

/// [`rows_with_vars`], with `date()` columns read in `zone` (the recipe's
/// `--tz`, as the engine passes it).
pub fn rows_in_zone(
    shape: &Shape,
    record: &Value,
    extra: &[(String, String)],
    vars: &[(String, String)],
    zone: Zone,
) -> Result<Vec<Row>> {
    if shape.columns.is_empty() && shape.json.is_empty() {
        return Err(Error::Shape(
            "no --columns: the CSV header must be pinned (see the `columns` command)".to_string(),
        ));
    }
    let plan = plan(shape)?;
    let record = with_zip(shape, &plan, record);
    // Template columns become named values, like the engine's own.
    let rendered = plan
        .cols
        .iter()
        .filter_map(|c| match &c.expr {
            Expr::Template(t) => Some(
                t.render(&template::lookup(None, vars, None))
                    .map(|v| (c.name.clone(), v)),
            ),
            _ => None,
        })
        .collect::<Result<Vec<_>>>()?;
    let extra: Vec<(String, String)> = extra.iter().cloned().chain(rendered).collect();
    let ctx = Ctx {
        plan: &plan,
        record: &record,
        extra: &extra,
        vars,
        zone,
    };
    match &plan.mode {
        Mode::Flat => Ok(vec![ctx.render(&ctx.eval(None))]),
        Mode::Explode { list } => Ok(ctx
            .element_rows(list)
            .iter()
            .map(|r| ctx.render(r))
            .collect()),
        Mode::GroupExplode { list, max } => {
            let rows = ctx.element_rows(list);
            let rows = match max {
                Some(cap) => ctx.fold(rows, *cap, true),
                None => rows,
            };
            ctx.grouped(&rows)
        }
        Mode::GroupSlots { list, key, cap } => {
            let rows = ctx.aggregate(ctx.element_rows(list), *key);
            ctx.grouped(&ctx.fold(rows, *cap, false))
        }
        Mode::Slots { list, key, count } => {
            let rows = ctx.fold(ctx.aggregate(ctx.element_rows(list), *key), *count, false);
            Ok(vec![ctx.slotted(&rows, *count)])
        }
    }
}

struct Ctx<'a> {
    plan: &'a Plan<'a>,
    record: &'a Value,
    extra: &'a [(String, String)],
    vars: &'a [(String, String)],
    zone: Zone,
}

impl Ctx<'_> {
    /// Every column's cell, reading `element` for element columns.
    fn eval(&self, element: Option<&Value>) -> Vec<Cell> {
        self.plan
            .cols
            .iter()
            .map(|c| {
                self.extra
                    .iter()
                    .find(|(n, _)| *n == c.name)
                    .map(|(_, v)| Some(Value::String(v.clone())))
                    .unwrap_or_else(|| self.eval_expr(&c.expr, c.element.then_some(element)))
            })
            .collect()
    }

    /// `element` is `Some` for element columns (itself `None` when the list
    /// is empty).
    fn eval_expr(&self, expr: &Expr, element: Option<Option<&Value>>) -> Cell {
        let read = |p: &str| self.read(p, element);
        match expr {
            Expr::Path(p) => read(p),
            Expr::Ext(p) => read(p)
                .map(|v| template::value_text(&v))
                .filter(|t| !t.is_empty())
                .map(|t| Value::String(ext_of(&t))),
            Expr::Sub(a, b) => sub(read(a), read(b)),
            // Already in `extra` under the column's name.
            Expr::Template(_) => None,
            Expr::FirstLine(p) => read(p).map(|v| {
                Value::String(
                    template::value_text(&v)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                )
            }),
            Expr::Day(p) => read(p)
                .map(|v| template::value_text(&v))
                .and_then(|t| day_of(&t))
                .map(Value::String),
            Expr::Date(p) => read(p)
                .and_then(|v| self.zone.date_of(&v))
                .map(|d| Value::String(d.format("%Y-%m-%d").to_string())),
            Expr::Join(inner, sep) => self.eval_expr(inner, element).map(|v| {
                let items = match v {
                    Value::Array(items) => items,
                    one => vec![one],
                };
                Value::String(
                    items
                        .iter()
                        .filter(|i| is_scalar(i))
                        .map(template::value_text)
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>()
                        .join(sep),
                )
            }),
            Expr::Replace(inner, from, to) => self
                .eval_expr(inner, element)
                .map(|v| map_text(v, |t| t.replace(from, to))),
            Expr::Tag(inner) => self
                .eval_expr(inner, element)
                .map(|v| map_text(v, |t| tag_value(&t))),
            Expr::Case(inner, case) => self.eval_expr(inner, element).map(|v| {
                map_text(v, |t| match case {
                    Case::Upper => t.to_uppercase(),
                    Case::Lower => t.to_lowercase(),
                })
            }),
            Expr::Minor(p, places) => {
                let places = match places {
                    Places::Fixed(n) => Some(*n),
                    Places::Currency { path, table } => read(path)
                        .map(|v| template::value_text(&v))
                        .filter(|c| !c.trim().is_empty())
                        .map(|c| currency_places(&c, *table)),
                };
                places
                    .zip(read(p).as_ref().and_then(units_of))
                    .map(|(places, units)| Value::String(decimal(units, places)))
            }
            Expr::Trailers(p, key) => read(p).map(|v| {
                Value::Array(
                    trailers(&template::value_text(&v), key)
                        .into_iter()
                        .map(Value::String)
                        .collect(),
                )
            }),
        }
    }

    fn read(&self, path: &str, element: Option<Option<&Value>>) -> Cell {
        let list = self.list();
        match (element, list) {
            (Some(el), Some(list)) if is_element_path(path, list) => {
                let rest = &path[list.len()..];
                match projection(rest) {
                    // `LIST.inner[].FIELD`: each FIELD of the element's list.
                    Some((inner, field)) => el.and_then(|e| {
                        project(e, inner, |item| {
                            jsonpath::get(item, &JsonPath(field.to_string()))
                        })
                        .map(Value::Array)
                    }),
                    None => el
                        .and_then(|e| jsonpath::get(e, &JsonPath(rest.to_string())))
                        .cloned(),
                }
            }
            _ => match projection(path) {
                Some((list, field)) => project(self.record, list, |item| {
                    jsonpath::get(item, &JsonPath(field.to_string()))
                })
                .map(Value::Array),
                None => resolve(self.record, path).cloned(),
            },
        }
    }

    fn list(&self) -> Option<&str> {
        match &self.plan.mode {
            Mode::Flat => None,
            Mode::Explode { list }
            | Mode::Slots { list, .. }
            | Mode::GroupExplode { list, .. }
            | Mode::GroupSlots { list, .. } => Some(list),
        }
    }

    /// One cell row per element; one row of empty element cells when the
    /// list is empty or missing.
    fn element_rows(&self, list: &str) -> Vec<Vec<Cell>> {
        let items: Vec<&Value> = resolve(self.record, list)
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let rows: Vec<Vec<Cell>> = items
            .into_iter()
            .map(|e| self.eval(Some(e)))
            .filter(|row| !self.plan.drop_empty || self.size(row) > 0.0)
            .collect();
        if rows.is_empty() {
            vec![self.eval(None)]
        } else {
            rows
        }
    }

    fn element_indexes(&self) -> Vec<usize> {
        self.plan
            .cols
            .iter()
            .enumerate()
            .filter(|(_, c)| c.element)
            .map(|(i, _)| i)
            .collect()
    }

    fn size(&self, row: &[Cell]) -> f64 {
        self.element_indexes()
            .iter()
            .filter_map(|&i| match &row[i] {
                Some(Value::String(t)) if self.is_decimal(i) => {
                    parse_decimal(t).map(|(units, places)| units as f64 / 10f64.powi(places as i32))
                }
                cell => cell.as_ref().and_then(Value::as_f64),
            })
            .map(f64::abs)
            .sum()
    }

    /// Whether column `i` is a `minor()` amount, whose decimal text counts
    /// and sums as a number.
    fn is_decimal(&self, i: usize) -> bool {
        matches!(self.plan.cols[i].expr, Expr::Minor(..))
    }

    /// Merge rows with the same key cell, ordered largest first, ties by key.
    fn aggregate(&self, rows: Vec<Vec<Cell>>, key: usize) -> Vec<Vec<Cell>> {
        let keyed: Vec<(String, Vec<Vec<Cell>>)> = rows.into_iter().fold(Vec::new(), |acc, row| {
            let k = cell_text(&row[key], false);
            let (mut hit, miss): (Vec<_>, Vec<_>) =
                acc.into_iter().partition(|(name, _)| *name == k);
            match hit.pop() {
                Some((name, members)) => miss
                    .into_iter()
                    .chain([(name, members.into_iter().chain([row]).collect())])
                    .collect(),
                None => miss.into_iter().chain([(k, vec![row])]).collect(),
            }
        });
        let merged: Vec<(String, Vec<Cell>)> = keyed
            .into_iter()
            .map(|(k, members)| (k, self.merge(&members, None)))
            .collect();
        let sorted = sort_by_size(merged, |(_, r)| self.size(r), |(a, _), (b, _)| a.cmp(b));
        sorted.into_iter().map(|(_, r)| r).collect()
    }

    /// Combine rows: numeric element columns summed; other element columns
    /// become `other_text` when given, else keep a value all rows agree on.
    fn merge(&self, rows: &[Vec<Cell>], other_text: Option<&str>) -> Vec<Cell> {
        let elements = self.element_indexes();
        let first = rows.first().cloned().unwrap_or_default();
        first
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                if !elements.contains(&i) {
                    return cell.clone();
                }
                let column: Vec<&Cell> = rows.iter().map(|r| &r[i]).collect();
                let total = if self.is_decimal(i) {
                    sum_decimal(&column)
                } else {
                    sum(&column)
                };
                match (total, other_text) {
                    (Some(total), _) => Some(total),
                    (None, Some(other)) => Some(Value::String(other.to_string())),
                    (None, None) if column.iter().all(|c| *c == cell) => cell.clone(),
                    (None, None) => None,
                }
            })
            .collect()
    }

    /// At most `cap` rows: the `cap − 1` largest, then one `other` row.
    /// `keep_order` keeps the survivors in their original order; otherwise
    /// the input is assumed already ordered by size.
    fn fold(&self, rows: Vec<Vec<Cell>>, cap: usize, keep_order: bool) -> Vec<Vec<Cell>> {
        if rows.len() <= cap {
            return rows;
        }
        let keep = cap.saturating_sub(1);
        let ranked: Vec<usize> = if keep_order {
            sort_by_size(
                (0..rows.len()).collect(),
                |i| self.size(&rows[*i]),
                |a, b| a.cmp(b),
            )
        } else {
            (0..rows.len()).collect()
        };
        let kept: Vec<usize> = {
            let top: Vec<usize> = ranked.iter().take(keep).copied().collect();
            if keep_order {
                (0..rows.len()).filter(|i| top.contains(i)).collect()
            } else {
                top
            }
        };
        let rest: Vec<Vec<Cell>> = ranked.iter().skip(keep).map(|&i| rows[i].clone()).collect();
        let other = self.merge(&rest, Some(OTHER));
        kept.into_iter()
            .map(|i| rows[i].clone())
            .chain([other])
            .collect()
    }

    fn render(&self, row: &[Cell]) -> Row {
        row.iter()
            .zip(&self.plan.cols)
            .map(|(cell, col)| cell_text(cell, col.raw))
            .collect()
    }

    fn grouped(&self, rows: &[Vec<Cell>]) -> Result<Vec<Row>> {
        let key = self.group_key()?;
        let n = rows.len().to_string();
        Ok(rows
            .iter()
            .map(|r| {
                [n.clone(), key.clone()]
                    .into_iter()
                    .chain(self.render(r))
                    .collect()
            })
            .collect())
    }

    fn group_key(&self) -> Result<String> {
        let render = |t: &Template| template::render_record(t, self.extra, self.vars, self.record);
        match self.plan.group {
            Some(t) if t.is_plain()? => render(&Template(format!("${{{}}}", t.0.trim()))),
            Some(t) => render(t),
            None => Ok(String::new()),
        }
    }

    fn slotted(&self, rows: &[Vec<Cell>], count: usize) -> Row {
        let base = rows.first().cloned().unwrap_or_else(|| self.eval(None));
        let cols = &self.plan.cols;
        slot_layout(cols, count, |i, slot| match slot {
            None => cell_text(&base[i], cols[i].raw),
            Some(s) => rows
                .get(s - 1)
                .map(|r| cell_text(&r[i], cols[i].raw))
                .unwrap_or_default(),
        })
    }
}

/// How many decimal places `minor()` gives an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Places {
    Fixed(u32),
    /// From the currency code at `path`.
    Currency {
        path: String,
        table: CurrencyTable,
    },
}

/// Whose minor units a currency code means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyTable {
    /// ISO 4217 (Ramp, and most APIs).
    Iso,
    /// Stripe's, which keeps ISK and UGX at two places and MGA at none.
    Stripe,
}

/// The most places `minor(PATH, N)` takes.
const MAX_PLACES: u32 = 18;

impl Places {
    /// `N`, or a currency path with an optional table name.
    fn parse(arg: &str, table: Option<&str>) -> Option<Places> {
        let table = match table {
            None => CurrencyTable::Iso,
            Some("iso") => CurrencyTable::Iso,
            Some("stripe") => CurrencyTable::Stripe,
            Some(_) => return None,
        };
        match arg.parse::<u32>() {
            Ok(n) if n <= MAX_PLACES && table == CurrencyTable::Iso => Some(Places::Fixed(n)),
            Ok(_) => None,
            Err(_) if !arg.is_empty() => Some(Places::Currency {
                path: norm(arg).to_string(),
                table,
            }),
            Err(_) => None,
        }
    }
}

/// Decimal places of a currency's minor unit. ISO 4217's list, which
/// Ramp follows; Stripe's differs for three codes (its currency docs:
/// ISK and UGX are sent as two-decimal values ending in `00`, MGA is
/// zero-decimal). Anything not listed has two.
fn currency_places(code: &str, table: CurrencyTable) -> u32 {
    let code = code.trim().to_ascii_uppercase();
    match (table, code.as_str()) {
        (CurrencyTable::Stripe, "ISK" | "UGX") => 2,
        (CurrencyTable::Stripe, "MGA") => 0,
        (
            _,
            "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
            | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF",
        ) => 0,
        (_, "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND") => 3,
        (_, "CLF" | "UYW") => 4,
        _ => 2,
    }
}

/// A whole number of minor units, from a JSON integer or integer text.
fn integer_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A whole number of minor units, or a list's whole numbers summed (an
/// empty list is zero; one item that isn't whole spoils the sum).
fn units_of(v: &Value) -> Option<i64> {
    match v {
        Value::Array(items) => items
            .iter()
            .try_fold(0i64, |acc, item| acc.checked_add(integer_of(item)?)),
        one => integer_of(one),
    }
}

/// `units` with `places` decimals: `decimal(-1234, 2)` is `-12.34`.
fn decimal(units: i64, places: u32) -> String {
    if places == 0 {
        return units.to_string();
    }
    let sign = if units < 0 { "-" } else { "" };
    let abs = u128::from(units.unsigned_abs());
    let scale = 10u128.pow(places);
    let width = places as usize;
    format!("{sign}{}.{:0width$}", abs / scale, abs % scale)
}

/// `f` over a value's text; a list has each scalar item mapped and stays a
/// list.
fn map_text(v: Value, f: impl Fn(String) -> String) -> Value {
    let one = |v: &Value| Value::String(f(template::value_text(v)));
    match v {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|i| if is_scalar(i) { one(i) } else { i.clone() })
                .collect(),
        ),
        other => one(&other),
    }
}

/// A tag value as `ledgeline-repo-journal` writes one: `;` → `,`,
/// whitespace collapsed, then `,` → `-` and no `[` or `]`, trimmed.
#[must_use]
pub fn tag_value(s: &str) -> String {
    s.replace(';', ",")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(',', "-")
        .replace(['[', ']'], "")
        .trim()
        .to_string()
}

/// Stable sort, largest first, ties broken by `tie`.
fn sort_by_size<T>(
    items: Vec<T>,
    size: impl Fn(&T) -> f64,
    tie: impl Fn(&T, &T) -> Ordering,
) -> Vec<T> {
    let mut sized: Vec<(f64, T)> = items.into_iter().map(|t| (size(&t), t)).collect();
    sized.sort_by(|(sa, a), (sb, b)| sb.total_cmp(sa).then_with(|| tie(a, b)));
    sized.into_iter().map(|(_, t)| t).collect()
}

/// The sum when every present cell is a number (at least one); integers
/// stay integers.
fn sum(cells: &[&Cell]) -> Option<Value> {
    let present: Vec<&Value> = cells
        .iter()
        .filter_map(|c| c.as_ref())
        .filter(|v| !v.is_null())
        .collect();
    if present.is_empty() || !present.iter().all(|v| v.is_number()) {
        return None;
    }
    let ints: Option<i64> = present
        .iter()
        .try_fold(0i64, |acc, v| v.as_i64().and_then(|n| acc.checked_add(n)));
    Some(match ints {
        Some(n) => Value::from(n),
        None => float(present.iter().filter_map(|v| v.as_f64()).sum()),
    })
}

/// The exact sum of `minor()` amounts (decimal text such as `-12.30`), at
/// the most places any of them has, when every present cell is one.
fn sum_decimal(cells: &[&Cell]) -> Option<Value> {
    let parsed: Vec<(i128, u32)> = cells
        .iter()
        .filter_map(|c| c.as_ref())
        .filter(|v| !v.is_null())
        .map(|v| v.as_str().and_then(parse_decimal))
        .collect::<Option<_>>()?;
    let places = parsed.iter().map(|(_, p)| *p).max()?;
    let units = parsed.iter().try_fold(0i128, |acc, (u, p)| {
        acc.checked_add(u.checked_mul(10i128.checked_pow(places - p)?)?)
    })?;
    Some(Value::String(decimal(i64::try_from(units).ok()?, places)))
}

/// `-12.30` as (−1230, 2); `5000` as (5000, 0). Anything else is `None`.
fn parse_decimal(text: &str) -> Option<(i128, u32)> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text),
    };
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let ok = |d: &str| d.chars().all(|c| c.is_ascii_digit());
    if whole.is_empty() || !ok(whole) || !ok(frac) || (digits.contains('.') && frac.is_empty()) {
        return None;
    }
    let places = u32::try_from(frac.len())
        .ok()
        .filter(|p| *p <= MAX_PLACES)?;
    let units: i128 = format!("{whole}{frac}").parse().ok()?;
    Some((sign * units, places))
}

/// The `YYYY-MM-DD` a date or timestamp starts with, as written (no time
/// zone is applied: Ramp sends an invoice date as midnight UTC, and
/// converting it would move it a day back in the Americas).
fn day_of(text: &str) -> Option<String> {
    let day = text.trim().get(..10)?;
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .map(|_| day.to_string())
}

fn float(x: f64) -> Value {
    Number::from_f64(x).map_or(Value::Null, Value::Number)
}

fn number_of(cell: &Cell) -> Option<Value> {
    match cell {
        Some(Value::Number(n)) => Some(Value::Number(n.clone())),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(float)),
        _ => None,
    }
}

fn sub(a: Cell, b: Cell) -> Cell {
    match (number_of(&a), number_of(&b)) {
        (None, None) => None,
        (x, y) => {
            let x = x.unwrap_or(Value::from(0));
            let y = y.unwrap_or(Value::from(0));
            match (x.as_i64(), y.as_i64()) {
                (Some(i), Some(j)) => i.checked_sub(j).map(Value::from),
                _ => Some(float(
                    x.as_f64().unwrap_or_default() - y.as_f64().unwrap_or_default(),
                )),
            }
        }
    }
}

/// The value at `path`, falling back to the merged `detail` object.
pub(crate) fn resolve<'v>(record: &'v Value, path: &str) -> Option<&'v Value> {
    let p = JsonPath(path.to_string());
    jsonpath::get(record, &p).or_else(|| record.get("detail").and_then(|d| jsonpath::get(d, &p)))
}

/// The CSV text of a cell.
fn cell_text(cell: &Cell, raw: bool) -> String {
    match (cell, raw) {
        (None, _) => String::new(),
        (Some(v), true) => scrub(v).to_string(),
        (Some(Value::Array(items)), false) if items.iter().all(is_scalar) => items
            .iter()
            .map(template::value_text)
            .collect::<Vec<_>>()
            .join(";"),
        (Some(Value::Array(_) | Value::Object(_)), false) => String::new(),
        (Some(v), false) => template::value_text(v),
    }
}

fn is_scalar(v: &Value) -> bool {
    !matches!(v, Value::Array(_) | Value::Object(_))
}

/// A copy without secret-looking keys, at any depth.
fn scrub(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !is_blocked_key(k))
                .map(|(k, v)| (k.clone(), scrub(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(scrub).collect()),
        other => other.clone(),
    }
}

// --------------------------------------------------------------------- zip

/// The record with `--zip` pairs added as top-level fields (zipped names
/// win over fields of the same name). A secret-looking name is only added
/// when a column reads it.
fn with_zip(shape: &Shape, plan: &Plan<'_>, record: &Value) -> Value {
    match (&shape.zip, record) {
        (Some((names, values)), Value::Object(map)) => {
            let names = zip_items(record, &names.0, "name");
            let values = zip_items(record, &values.0, "value");
            let mut out = map.clone();
            names
                .into_iter()
                .zip(values)
                .filter_map(|(n, v)| match n {
                    Value::String(s)
                        if !s.is_empty() && (!is_blocked_key(&s) || reads_field(plan, &s)) =>
                    {
                        Some((s, v))
                    }
                    _ => None,
                })
                .for_each(|(n, v)| {
                    out.insert(n, v);
                });
            Value::Object(out)
        }
        _ => record.clone(),
    }
}

/// Whether some column reads the top-level field `name` or a path under it.
fn reads_field(plan: &Plan<'_>, name: &str) -> bool {
    plan.cols
        .iter()
        .flat_map(|c| c.expr.paths())
        .any(|p| p.split(['.', '[']).next() == Some(name))
}

/// `LIST[].FIELD` split at its `[]` into `LIST` and `FIELD` (empty for the
/// elements themselves).
fn projection(path: &str) -> Option<(&str, &str)> {
    norm(path).split_once("[]").map(|(l, f)| (l, norm(f)))
}

/// `pick` of each element of the list at `list` (`null` where it misses),
/// or `None` when there is no list there.
fn project<'v>(
    record: &'v Value,
    list: &str,
    pick: impl Fn(&'v Value) -> Option<&'v Value>,
) -> Option<Vec<Value>> {
    resolve(record, list)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| pick(item).cloned().unwrap_or(Value::Null))
                .collect()
        })
}

/// The items of a zip list. `list[].field` (GA4's `metricHeaders[].name`)
/// takes `field` of each element; a plain path takes the elements, using
/// `default_field` of any that are objects.
fn zip_items(record: &Value, spec: &str, default_field: &str) -> Vec<Value> {
    let spec = norm(spec);
    let (list, field) = projection(spec).unwrap_or((spec, ""));
    project(record, list, |item| {
        if field.is_empty() {
            match item {
                Value::Object(_) => item.get(default_field),
                _ => Some(item),
            }
        } else {
            jsonpath::get(item, &JsonPath(field.to_string()))
        }
    })
    .unwrap_or_default()
}

// ---------------------------------------------------------------- trailers

/// The values of `key:` trailers in a commit message, in order, as git's
/// `%(trailers:key=…,valueonly)` finds them: only in the last paragraph,
/// never the subject's, and only when that paragraph is a trailer block.
/// Trailing `#` comment lines are left out first, as git does: a merge
/// commit's `# Conflicts:` list follows its trailers.
/// A `Name <email>` value gives the name; `<email>` alone the address.
pub fn trailers(message: &str, key: &str) -> Vec<String> {
    let lines: Vec<&str> = message
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    let kept = lines
        .iter()
        .rposition(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map_or(0, |last| last + 1);
    let paragraphs: Vec<Vec<&str>> = lines[..kept]
        .split(|l| l.trim().is_empty())
        .filter(|p| !p.is_empty())
        .map(<[&str]>::to_vec)
        .collect();
    let block = match paragraphs.as_slice() {
        [_, .., last] if is_trailer_block(last) => last.as_slice(),
        _ => &[],
    };
    block
        .iter()
        .filter_map(|l| trailer_line(l))
        .filter(|(k, _)| k.eq_ignore_ascii_case(key.trim()))
        .map(|(_, v)| trailer_name(v))
        .filter(|v| !v.is_empty())
        .collect()
}

/// `Token: value`, with the token made of letters, digits and `-`.
fn trailer_line(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(':')?;
    let k = k.trim_end();
    (!k.is_empty() && !line.starts_with(char::is_whitespace))
        .then_some(())
        .filter(|_| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .map(|_| (k, v.trim()))
}

/// git's rule: every line a trailer (or an indented continuation), or at
/// least a quarter of them with a git-written `Signed-off-by`, so prose
/// that happens to hold a `Key:` line isn't read as trailers.
fn is_trailer_block(lines: &[&str]) -> bool {
    let counted: Vec<&&str> = lines
        .iter()
        .filter(|l| !l.starts_with(char::is_whitespace))
        .collect();
    let found: Vec<(&str, &str)> = counted.iter().filter_map(|l| trailer_line(l)).collect();
    found.len() == counted.len()
        || (found.len() * 4 >= counted.len()
            && found
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("Signed-off-by")))
}

/// The name in a `Name <email>` value, else the address without its
/// brackets, as repo-journal reads co-authors.
fn trailer_name(value: &str) -> String {
    let name = value.split('<').next().unwrap_or(value).trim();
    if name.is_empty() {
        value.trim().trim_matches(['<', '>']).to_string()
    } else {
        name.to_string()
    }
}

// ----------------------------------------------------------------- flatten

/// Every scalar path in a record with a sample value, for choosing
/// `--columns`. Lists of scalars are one path (joined with `;`); fields of
/// objects inside a list are listed as `list.field`, the form element
/// columns use, sampled from the first element that has them. Secret-looking
/// keys are listed with the sample [`HIDDEN`].
pub fn flatten(record: &Value) -> Vec<(String, String)> {
    walk("", record, false).into_iter().fold(
        Vec::new(),
        |acc: Vec<(String, String)>, (path, sample)| match acc.iter().position(|(p, _)| *p == path)
        {
            Some(i) if acc[i].1.is_empty() && !sample.is_empty() => acc
                .into_iter()
                .enumerate()
                .map(|(j, e)| {
                    if j == i {
                        (path.clone(), sample.clone())
                    } else {
                        e
                    }
                })
                .collect(),
            Some(_) => acc,
            None => acc.into_iter().chain([(path, sample)]).collect(),
        },
    )
}

/// `hidden`: under a secret-looking key, so samples show as [`HIDDEN`].
fn walk(prefix: &str, value: &Value, hidden: bool) -> Vec<(String, String)> {
    let join = |k: &str| {
        if prefix.is_empty() {
            k.to_string()
        } else {
            format!("{prefix}.{k}")
        }
    };
    match value {
        Value::Object(map) => map
            .iter()
            .flat_map(|(k, v)| walk(&join(k), v, hidden || is_blocked_key(k)))
            .collect(),
        Value::Array(items) if items.iter().all(is_scalar) => {
            vec![(
                prefix.to_string(),
                sample(hidden, || cell_text(&Some(value.clone()), false)),
            )]
        }
        Value::Array(items) => items
            .iter()
            .filter(|i| i.is_object())
            .flat_map(|i| walk(prefix, i, hidden))
            .collect(),
        scalar => vec![(
            prefix.to_string(),
            sample(hidden, || template::value_text(scalar)),
        )],
    }
}

/// A sample, or [`HIDDEN`] for a non-empty one under a secret-looking key
/// (an empty one stays empty, so `columns` shows no sample at all).
fn sample(hidden: bool, text: impl FnOnce() -> String) -> String {
    match (hidden, text()) {
        (true, t) if !t.is_empty() => HIDDEN.to_string(),
        (_, t) => t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Slots;
    use serde_json::json;

    fn cols(spec: &[&str]) -> Vec<Column> {
        spec.iter()
            .map(|s| match s.split_once('=') {
                Some((n, p)) => Column {
                    name: n.to_string(),
                    path: JsonPath(p.to_string()),
                },
                None => Column {
                    name: s.to_string(),
                    path: JsonPath(s.to_string()),
                },
            })
            .collect()
    }

    fn shape(spec: &[&str]) -> Shape {
        Shape {
            columns: cols(spec),
            ..Shape::default()
        }
    }

    fn p(s: &str) -> JsonPath {
        JsonPath(s.to_string())
    }

    fn row(xs: &[&str]) -> Row {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn extensions_match_repo_journal() {
        assert_eq!(ext_of("src/main.rs"), "rs");
        assert_eq!(ext_of("web/App.SVELTE"), "svelte");
        assert_eq!(ext_of("archive.tar.gz"), "gz");
        assert_eq!(ext_of("Makefile"), "noext");
        assert_eq!(ext_of("bin/run"), "noext");
        assert_eq!(ext_of(".gitignore"), "gitignore");
        assert_eq!(ext_of("web/.prettierrc"), "prettierrc");
        assert_eq!(ext_of(".eslintrc.json"), "json");
        assert_eq!(ext_of("trailing."), "noext");
        assert_eq!(ext_of("odd.c++"), "c");
        assert_eq!(ext_of("odd.a b"), "ab");
        assert_eq!(ext_of("x.ü"), "noext");
        assert_eq!(ext_of("dir.d/file"), "noext");
    }

    #[test]
    fn blocklist() {
        for bad in [
            "token",
            "user.access_token",
            "accessToken",
            "x.API-KEY",
            "cards[0].card_number",
            "$.ssn",
            "pan",
            "CVV",
            "auth.refreshToken",
        ] {
            assert!(is_blocked(bad), "{bad}");
        }
        for ok in ["next_page_token", "tokens", "pane", "user.name", "panel"] {
            assert!(!is_blocked(ok), "{ok}");
        }
    }

    #[test]
    fn flat_rows_format_scalars() {
        let s = shape(&[
            "id",
            "who=card_holder.department_name",
            "amount",
            "big",
            "ok",
            "gone",
            "missing",
            "tags",
            "items",
            "obj",
        ]);
        let rec = json!({
            "id": "t1",
            "card_holder": {"department_name": "Ops"},
            "amount": 12.50, "big": 12345678901234i64, "ok": false, "gone": null,
            "tags": ["a", 2, null, true], "items": [{"x": 1}], "obj": {"a": 1}
        });
        assert_eq!(
            header(&s).unwrap(),
            row(&[
                "id", "who", "amount", "big", "ok", "gone", "missing", "tags", "items", "obj"
            ])
        );
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "t1",
                "Ops",
                "12.5",
                "12345678901234",
                "false",
                "",
                "",
                "a;2;;true",
                "",
                ""
            ])]
        );
    }

    #[test]
    fn template_columns_read_vars_and_fields() {
        let s = shape(&[
            "number",
            "repo=${repo}",
            "url=https://github.com/${owner}/${repo}",
        ]);
        let rec = json!({"number": 7});
        let vars = vec![
            ("owner".to_string(), "acme".to_string()),
            ("repo".to_string(), "w".to_string()),
        ];
        assert_eq!(
            rows_with_vars(&s, &rec, &[], &vars).unwrap(),
            vec![row(&["7", "w", "https://github.com/acme/w"])]
        );
        // Record fields named like a var don't matter: only vars are read.
        let fork = json!({"number": 7, "owner": {"login": "dave"}});
        assert_eq!(
            rows_with_vars(&s, &fork, &[], &vars).unwrap(),
            vec![row(&["7", "w", "https://github.com/acme/w"])]
        );
        // A field placeholder is unknown.
        assert!(rows_with_vars(&shape(&["n=${number}"]), &rec, &[], &vars).is_err());
        // A template column needs its own name.
        assert!(validate(&shape(&["${repo}"])).is_err());
    }

    #[test]
    fn extras_override_and_detail_fallback() {
        let s = shape(&["date", "id", "msg=commit.message", "n=stats.total"]);
        let rec = json!({
            "date": "2026-12-07T03:00:00Z",
            "commit": {"message": "hi"},
            "detail": {"stats": {"total": 4}}
        });
        let extra = vec![
            ("date".to_string(), "2026-12-06".to_string()),
            ("id".to_string(), "abc".to_string()),
        ];
        assert_eq!(
            rows(&s, &rec, &extra).unwrap(),
            vec![row(&["2026-12-06", "abc", "hi", "4"])]
        );
    }

    #[test]
    fn explode_repeats_parent() {
        let s = Shape {
            explode: Some(p("$.line_items")),
            ..shape(&[
                "id",
                "sku=line_items.sku",
                "amt=line_items.amount",
                "first=line_items[0].sku",
            ])
        };
        let rec = json!({"id": "b1", "line_items": [{"sku": "A", "amount": 1}, {"sku": "B", "amount": 2.5}]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["b1", "A", "1", "A"]), row(&["b1", "B", "2.5", "A"])]
        );
        let empty = json!({"id": "b2", "line_items": []});
        assert_eq!(
            rows(&s, &empty, &[]).unwrap(),
            vec![row(&["b2", "", "", ""])]
        );
        let missing = json!({"id": "b3"});
        assert_eq!(
            rows(&s, &missing, &[]).unwrap(),
            vec![row(&["b3", "", "", ""])]
        );
    }

    #[test]
    fn explode_scalar_list() {
        let s = Shape {
            explode: Some(p("labels")),
            ..shape(&["id", "label=labels"])
        };
        let rec = json!({"id": 7, "labels": ["x", "y"]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["7", "x"]), row(&["7", "y"])]
        );
    }

    fn files_record() -> Value {
        json!({
            "sha": "fbe5a8",
            "files": [
                {"filename": "a.rs", "additions": 10, "deletions": 1},
                {"filename": "b.ts", "additions": 1, "deletions": 1},
                {"filename": "c.md", "additions": 3, "deletions": 0},
                {"filename": "d.nix", "additions": 0, "deletions": 9},
                {"filename": "e.rs", "additions": 2, "deletions": 2}
            ]
        })
    }

    #[test]
    fn group_explode_with_max_keeps_order_and_folds() {
        let s = Shape {
            explode: Some(p("files")),
            group: Some(Template("sha".to_string())),
            group_max: Some(3),
            ..shape(&[
                "sha",
                "f=files.filename",
                "add=files.additions",
                "del=files.deletions",
            ])
        };
        assert_eq!(
            header(&s).unwrap(),
            row(&["nrows", "group", "sha", "f", "add", "del"])
        );
        // Sizes: a=11, b=2, c=3, d=9, e=4 → keep a and d, in list order.
        assert_eq!(
            rows(&s, &files_record(), &[]).unwrap(),
            vec![
                row(&["3", "fbe5a8", "fbe5a8", "a.rs", "10", "1"]),
                row(&["3", "fbe5a8", "fbe5a8", "d.nix", "0", "9"]),
                row(&["3", "fbe5a8", "fbe5a8", "other", "6", "3"]),
            ]
        );
        let unfolded = Shape {
            group_max: None,
            group: Some(Template("${sha}-x".to_string())),
            ..s
        };
        let got = rows(&unfolded, &files_record(), &[]).unwrap();
        assert_eq!(got.len(), 5);
        assert!(got.iter().all(|r| r[0] == "5" && r[1] == "fbe5a8-x"));
    }

    #[test]
    fn slots_aggregate_and_overflow() {
        let s = Shape {
            slots: Some(Slots {
                list: p("files"),
                key: "ext".to_string(),
                count: 2,
            }),
            ..shape(&[
                "sha",
                "ext=ext(files.filename)",
                "added=files.additions",
                "net=sub(files.additions,files.deletions)",
                "n=files.missing",
            ])
        };
        assert_eq!(
            header(&s).unwrap(),
            row(&[
                "sha", "ext1", "added1", "net1", "n1", "ext2", "added2", "net2", "n2"
            ])
        );
        // rs: 12 added, net 9 (size 21+3=... largest); then other.
        assert_eq!(
            rows(&s, &files_record(), &[]).unwrap(),
            vec![row(&[
                "fbe5a8", "rs", "12", "9", "", "other", "4", "-6", "other"
            ])]
        );
        let roomy = Shape {
            slots: Some(Slots {
                list: p("files"),
                key: "ext".to_string(),
                count: 6,
            }),
            ..s.clone()
        };
        let got = rows(&roomy, &files_record(), &[]).unwrap();
        assert_eq!(got[0].len(), 1 + 4 * 6);
        assert_eq!(got[0][1..5], row(&["rs", "12", "9", ""])[..]);
        assert_eq!(got[0][5..9], row(&["nix", "0", "-9", ""])[..]);
        assert_eq!(got[0][17..], row(&["", "", "", "", "", "", "", ""])[..]);
    }

    #[test]
    fn named_columns_are_written_even_when_blocked() {
        let s = shape(&["id", "key=user.api_key", "token"]);
        let rec = json!({"id": 1, "user": {"api_key": "k"}, "token": "t"});
        assert_eq!(rows(&s, &rec, &[]).unwrap(), vec![row(&["1", "k", "t"])]);
    }

    #[test]
    fn json_cells_are_raw_and_scrubbed() {
        let s = Shape {
            json: vec![p("meta"), p("$.user")],
            ..shape(&["id", "user"])
        };
        assert_eq!(header(&s).unwrap(), row(&["id", "user", "meta"]));
        let rec = json!({"id": 1, "user": {"name": "a", "api_key": "k", "x": [{"token": "t"}]},
                          "meta": [1, "b"]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["1", r#"{"name":"a","x":[{}]}"#, r#"[1,"b"]"#])]
        );
    }

    #[test]
    fn zip_pairs_lists() {
        let s = Shape {
            zip: Some((p("metricHeaders[].name"), p("metricValues[].value"))),
            ..shape(&[
                "day=dimensionValues[0].value",
                "sessions",
                "activeUsers",
                "absent",
            ])
        };
        let rec = json!({
            "dimensionValues": [{"value": "20261201"}],
            "metricHeaders": [{"name": "sessions"}, {"name": "activeUsers"}],
            "metricValues": [{"value": "12"}, {"value": "5"}]
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["20261201", "12", "5", ""])]
        );
        // A secret-looking zipped name is written when a column asks for
        // it, and left out of the record otherwise.
        let asked = Shape {
            zip: Some((p("names"), p("values"))),
            ..shape(&["a", "b", "token"])
        };
        let rec = json!({"names": ["a", "b", "token"], "values": [1, 2, "s"]});
        assert_eq!(
            rows(&asked, &rec, &[]).unwrap(),
            vec![row(&["1", "2", "s"])]
        );
        let plain = Shape {
            zip: Some((p("names"), p("values"))),
            ..shape(&["a", "b"])
        };
        let zipped = with_zip(&plain, &plan(&plain).unwrap(), &rec);
        assert_eq!(zipped.get("a"), Some(&json!(1)));
        assert_eq!(zipped.get("token"), None);
    }

    #[test]
    fn validation_errors() {
        let bad = |s: Shape, needle: &str| {
            let err = validate(&s).unwrap_err().to_string();
            assert!(err.contains(needle), "{err} lacks {needle}");
        };
        bad(shape(&["ext(files.filename)"]), "needs a name");
        bad(shape(&["e=extension(f)"]), "unknown function");
        bad(shape(&["e=sub(a)"]), "wrong arguments");
        bad(shape(&["a", "a"]), "appears twice");
        bad(
            Shape {
                group: Some(Template("sha".to_string())),
                ..shape(&["a"])
            },
            "--group needs",
        );
        bad(
            Shape {
                group_max: Some(3),
                explode: Some(p("x")),
                ..shape(&["a"])
            },
            "--group-max needs --group",
        );
        bad(
            Shape {
                explode: Some(p("files")),
                group: Some(Template("sha".to_string())),
                ..shape(&["nrows"])
            },
            "appears twice",
        );
        bad(
            Shape {
                slots: Some(Slots {
                    list: p("files"),
                    key: "sha".to_string(),
                    count: 3,
                }),
                ..shape(&["sha", "f=files.filename"])
            },
            "--slots key",
        );
        bad(
            Shape {
                explode: Some(p("a")),
                slots: Some(Slots {
                    list: p("files"),
                    key: "f".to_string(),
                    count: 3,
                }),
                ..shape(&["f=files.filename"])
            },
            "use one",
        );
        assert!(rows(&Shape::default(), &json!({}), &[]).is_err());
    }

    #[test]
    fn flatten_lists_paths() {
        let rec = json!({
            "sha": "abc",
            "commit": {"author": {"date": "2026-12-01"}, "message": "m"},
            "author": {"login": "zmre"},
            "parents": [],
            "labels": ["a", "b"],
            "token": "nope",
            "files": [
                {"filename": "a.rs", "patch": null},
                {"filename": "b.rs", "patch": "@@", "secret": "x"}
            ]
        });
        let got = flatten(&rec);
        let get = |k: &str| got.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
        assert_eq!(get("sha"), Some("abc"));
        assert_eq!(get("commit.author.date"), Some("2026-12-01"));
        assert_eq!(get("labels"), Some("a;b"));
        assert_eq!(get("parents"), Some(""));
        assert_eq!(get("files.filename"), Some("a.rs"));
        assert_eq!(get("files.patch"), Some("@@"));
        assert_eq!(get("token"), Some(HIDDEN));
        assert_eq!(get("files.secret"), Some(HIDDEN));
        assert_eq!(got.iter().filter(|(p, _)| p == "files.filename").count(), 1);
    }

    #[test]
    fn sub_handles_missing_and_floats() {
        assert_eq!(sub(Some(json!(5)), Some(json!(7))), Some(json!(-2)));
        assert_eq!(sub(Some(json!(5)), None), Some(json!(5)));
        assert_eq!(sub(None, None), None);
        assert_eq!(sub(Some(json!("2.5")), Some(json!(1))), Some(json!(1.5)));
    }

    #[test]
    fn list_projection_is_a_scalar_list() {
        let s = shape(&[
            "names=labels[].name",
            "first=labels[0].name",
            "none=nope[].name",
        ]);
        let rec = json!({"labels": [{"name": "bug"}, {"id": 2}, {"name": "ui"}]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["bug;;ui", "bug", ""])]
        );
        // Under the detail fallback too.
        let rec = json!({"detail": {"labels": [{"name": "a"}]}});
        assert_eq!(rows(&s, &rec, &[]).unwrap(), vec![row(&["a", "a", ""])]);
    }

    #[test]
    fn join_with_a_separator() {
        let s = shape(&[
            r#"labels=join(labels[].name, ", label:")"#,
            "plain=join(tags, -)",
            r#"odd=join(tags, "\"\\(,)")"#,
            r#"one=join(title, "x")"#,
        ]);
        let rec = json!({
            "labels": [{"name": "dependencies"}, {"name": ""}, {"name": "github_actions"}],
            "tags": ["a", null, "b"],
            "title": "t"
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "dependencies, label:github_actions",
                "a-b",
                r#"a"\(,)b"#,
                "t"
            ])]
        );
        let empty = json!({"labels": [], "tags": []});
        assert_eq!(rows(&s, &empty, &[]).unwrap(), vec![row(&["", "", "", ""])]);
    }

    #[test]
    fn arguments_parse_quoted_and_bare() {
        assert_eq!(
            Expr::parse(r#"join(a[].b, " , x\"y\\")"#).unwrap(),
            Expr::Join(Box::new(Expr::Path("a[].b".into())), r#" , x"y\"#.into())
        );
        assert_eq!(
            Expr::parse("join(trailers(commit.message, Co-authored-by), \", coauthor:\")").unwrap(),
            Expr::Join(
                Box::new(Expr::Trailers(
                    "commit.message".into(),
                    "Co-authored-by".into()
                )),
                ", coauthor:".into()
            )
        );
        for bad in [
            r#"join(a, "x)"#,
            r#"join(a, "x"y)"#,
            r#"join(a, "x\")"#,
            r#"join("a", x)"#,
            "join(a)",
            r#"ext("a")"#,
            "trailers(m)",
            r#"trailers(m, "")"#,
        ] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn replace_text_and_nested() {
        let s = shape(&[
            r#"subject=replace(first_line(m), ";", ",")"#,
            r#"title=replace(title, ";", ",")"#,
            r#"quoted=replace(title, "\"", "\\")"#,
            "num=replace(n, 1, 9)",
            r#"gone=replace(nope, ";", ",")"#,
            r#"tags=join(replace(tags, ",", -), ", label:")"#,
            r#"twice=replace(replace(title, a, b), b, "c d")"#,
        ]);
        let rec = json!({
            "m": "Fix a; b;c\n\nbody; more",
            "title": "a\";b;",
            "n": 101,
            "tags": ["x,y", null, "z"]
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "Fix a, b,c",
                "a\",b,",
                r#"a\;b;"#,
                "909",
                "",
                "x-y, label:z",
                r#"c d";c d;"#,
            ])]
        );
        // A present null is empty, as for first_line.
        let rec = json!({"m": null, "title": null, "n": null, "tags": null});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["", "", "", "", "", "", ""])]
        );
    }

    #[test]
    fn replace_arguments() {
        assert_eq!(
            Expr::parse(r#"replace(first_line(commit.message), ";", ",")"#).unwrap(),
            Expr::Replace(
                Box::new(Expr::FirstLine("commit.message".into())),
                ";".into(),
                ",".into()
            )
        );
        assert_eq!(
            Expr::parse(r#"replace(a, x, "")"#).unwrap(),
            Expr::Replace(Box::new(Expr::Path("a".into())), "x".into(), String::new())
        );
        for bad in [
            r#"replace(a, "", x)"#,
            "replace(a, , x)",
            "replace(a, x)",
            r#"replace("a", x, y)"#,
            "replace(, x, y)",
            "replace(a, x, y, z)",
        ] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
        // Element columns see through it.
        let s = Shape {
            explode: Some(p("files")),
            ..shape(&["n=replace(files.filename, ., _)"])
        };
        let rec = json!({"files": [{"filename": "a.rs"}, {"filename": "b.md"}]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["a_rs"]), row(&["b_md"])]
        );
    }

    #[test]
    fn tag_values_match_repo_journal() {
        // repo-journal's own cases (render.rs `sanitizing`).
        assert_eq!(tag_value("area, ui"), "area- ui");
        assert_eq!(tag_value("x;y"), "x-y");
        assert_eq!(tag_value("[bot]\nname"), "bot name");
        assert_eq!(tag_value("  [a]  "), "a");
        let s = shape(&[
            r#"labels=join(tag(labels[].name), ", label:")"#,
            r#"co=join(tag(trailers(m, Co-authored-by)), ", coauthor:")"#,
            "one=tag(title)",
            "n=tag(n)",
            "gone=tag(nope)",
        ]);
        let rec = json!({
            "labels": [{"name": "area, ui"}, {"name": "[wip]"}, {"name": "x;y"}, {"name": "[]"}],
            "m": "Subject\n\nCo-authored-by: Doe, Jane <j@x.test>\nCo-authored-by: A [B] <a@x.test>",
            "title": " a\n b ",
            "n": 7
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "area- ui, label:wip, label:x-y",
                "Doe- Jane, coauthor:A B",
                "a b",
                "7",
                ""
            ])]
        );
        assert_eq!(
            Expr::parse("tag(join(a, x))").unwrap(),
            Expr::Tag(Box::new(Expr::Join(
                Box::new(Expr::Path("a".into())),
                "x".into()
            )))
        );
        for bad in ["tag()", "tag(a, b)", r#"tag("a")"#] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn upper_and_lower_case() {
        let s = shape(&[
            "cur=upper(currency)",
            "low=lower(title)",
            "n=upper(n)",
            "gone=upper(nope)",
            "null=lower(nothing)",
            r#"tags=join(upper(tags), ", ")"#,
            r#"nested=lower(replace(upper(title), É, e))"#,
        ]);
        let rec = json!({
            "currency": "usd",
            "title": "Café Ü",
            "n": 1.5,
            "nothing": null,
            "tags": ["a", null, "ß", {"x": 1}]
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["USD", "café ü", "1.5", "", "", "A, SS", "cafe ü"])]
        );
        // Element columns see through it.
        let s = Shape {
            explode: Some(p("files")),
            ..shape(&["n=upper(files.filename)"])
        };
        let rec = json!({"files": [{"filename": "a.rs"}, {"filename": "b.md"}]});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["A.RS"]), row(&["B.MD"])]
        );
        assert_eq!(
            Expr::parse("lower(first_line(m))").unwrap(),
            Expr::Case(Box::new(Expr::FirstLine("m".into())), Case::Lower)
        );
        for bad in ["upper()", "lower(a, b)", r#"upper("a")"#, "upper(, a)"] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn minor_units_become_decimals() {
        assert_eq!(decimal(-1234, 2), "-12.34");
        assert_eq!(decimal(5, 2), "0.05");
        assert_eq!(decimal(-5, 2), "-0.05");
        assert_eq!(decimal(0, 2), "0.00");
        assert_eq!(decimal(1234, 0), "1234");
        assert_eq!(decimal(1230, 3), "1.230");
        assert_eq!(decimal(i64::MIN, 2), "-92233720368547758.08");
        assert_eq!(currency_places("usd", CurrencyTable::Iso), 2);
        assert_eq!(currency_places("JPY", CurrencyTable::Stripe), 0);
        assert_eq!(currency_places("kwd", CurrencyTable::Stripe), 3);
        assert_eq!(currency_places("isk", CurrencyTable::Iso), 0);
        assert_eq!(currency_places("isk", CurrencyTable::Stripe), 2);
        assert_eq!(currency_places("ugx", CurrencyTable::Stripe), 2);
        assert_eq!(currency_places("MGA", CurrencyTable::Iso), 2);
        assert_eq!(currency_places("mga", CurrencyTable::Stripe), 0);
        assert_eq!(currency_places("xyz", CurrencyTable::Iso), 2);

        let s = shape(&[
            "usd=minor(amount, currency, stripe)",
            "jpy=minor(yen, yen_currency, stripe)",
            "fixed=minor(amount, 2)",
            "three=minor(amount, 3)",
            "ramp=minor(entity_amount.value, entity_amount.currency)",
            "text=minor(text_amount, 2)",
            "float=minor(float_amount, 2)",
            "nocur=minor(amount, missing)",
            "gone=minor(missing, 2)",
            "summed=minor(items[].cents, 2)",
            "none=minor(empty[].cents, 2)",
            "spoilt=minor(mixed[].cents, 2)",
        ]);
        let rec = json!({
            "amount": -1234,
            "currency": "usd",
            "yen": 500,
            "yen_currency": "jpy",
            "entity_amount": {"value": 120_034, "currency": "USD"},
            "text_amount": " 99 ",
            "float_amount": 12.5,
            "items": [{"cents": 3000}, {"cents": "2005"}],
            "empty": [],
            "mixed": [{"cents": 100}, {"cents": 1.5}]
        });
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "-12.34", "500", "-12.34", "-1.234", "1200.34", "0.99", "", "", "", "50.05",
                "0.00", ""
            ])]
        );
        for bad in [
            "minor(a)",
            "minor(a, 19)",
            "minor(a, 2, stripe)",
            "minor(a, c, ledger)",
            "minor(, 2)",
            r#"minor(a, "c")"#,
            "minor(a, c, stripe, x)",
        ] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn split_top_level_respects_quotes() {
        assert_eq!(
            split_top_level(r#"a,l=join(x, ", (y"),b=sub(c,d),q="\",""#),
            vec!["a", r#"l=join(x, ", (y")"#, "b=sub(c,d)", r#"q="\",""#]
        );
    }

    #[test]
    fn trailers_as_git_reads_them() {
        let msg = "Fix it\n\nBody with Note: not a trailer.\n\n\
                   Co-authored-by: Claude <noreply@anthropic.com>\n\
                   co-authored-by: Bob Smith <bob@x.test>\r\n\
                   Signed-off-by: Al <al@x.test>\n\
                   CO-AUTHORED-BY: <only@mail>\n\
                   Co-authored-by: Claude <noreply@anthropic.com>\n";
        assert_eq!(
            trailers(msg, "Co-authored-by"),
            vec!["Claude", "Bob Smith", "only@mail", "Claude"]
        );
        assert_eq!(trailers(msg, "signed-off-by"), vec!["Al"]);
        // A merge's conflict list comes after its trailers.
        let merge = "Merge x\n\nCo-Authored-By: C <c@x>\n\n# Conflicts:\n#\ta.rs\n";
        assert_eq!(trailers(merge, "Co-authored-by"), vec!["C"]);
        // Only the last paragraph, never the subject.
        assert!(trailers("Co-authored-by: A <a@x>", "Co-authored-by").is_empty());
        assert!(trailers("s\n\nCo-authored-by: A <a@x>\n\nthanks", "Co-authored-by").is_empty());
        // Prose with one `Key:` line isn't a trailer block, unless git's own
        // Signed-off-by makes a quarter of it enough.
        let prose = "s\n\nSee the notes\nCo-authored-by: A <a@x>";
        assert!(trailers(prose, "Co-authored-by").is_empty());
        let signed = "s\n\nSee the notes\nSigned-off-by: B <b@x>\nCo-authored-by: A <a@x>";
        assert_eq!(trailers(signed, "Co-authored-by"), vec!["A"]);
        // As a column, joined for repeated tags.
        let s = shape(&[r#"co=join(trailers(commit.message, Co-authored-by), ", coauthor:")"#]);
        let rec = json!({"commit": {"message": msg}});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&[
                "Claude, coauthor:Bob Smith, coauthor:only@mail, coauthor:Claude"
            ])]
        );
    }

    #[test]
    fn minor_amounts_fold_as_numbers() {
        let s = Shape {
            explode: Some(p("lines")),
            group: Some(Template("id".to_string())),
            group_max: Some(2),
            ..shape(&[
                "id",
                "memo=lines.memo",
                "amt=minor(lines.amount, cur)",
                "tags=join(lines.tags[].name, \"|\")",
            ])
        };
        let rec = json!({
            "id": "b1", "cur": "USD",
            "lines": [
                {"memo": "small", "amount": 105, "tags": [{"name": "x"}]},
                {"memo": "big", "amount": 90000, "tags": [{"name": "a"}, {"name": "b"}]},
                {"memo": "tiny", "amount": -5, "tags": []}
            ]
        });
        // The largest line is kept; the two others fold, summed exactly.
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![
                row(&["2", "b1", "b1", "big", "900.00", "a|b"]),
                row(&["2", "b1", "b1", "other", "1.00", "other"]),
            ]
        );
        assert_eq!(parse_decimal("-12.30"), Some((-1230, 2)));
        assert_eq!(parse_decimal("5000"), Some((5000, 0)));
        assert_eq!(parse_decimal("1."), None);
        assert_eq!(parse_decimal("rs"), None);
        let a = Some(json!("1.5"));
        let b = Some(json!("-0.25"));
        assert_eq!(sum_decimal(&[&a, &b, &None]), Some(json!("1.25")));
        assert_eq!(sum_decimal(&[&a, &Some(json!("x"))]), None);
    }

    #[test]
    fn day_is_the_date_as_written() {
        let s = shape(&["a=day(a)", "b=day(b)", "c=day(c)", "d=day(d)"]);
        let rec = json!({"a": "2026-01-03T00:00:00+00:00", "b": "2026-02-10", "c": "soon"});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["2026-01-03", "2026-02-10", "", ""])]
        );
    }

    #[test]
    fn date_reads_timestamps_in_the_zone() {
        let s = shape(&["a=date(a)", "b=date(b)", "c=date(c)", "d=date(d)"]);
        // 2026-01-05 03:00 UTC, as unix seconds and RFC 3339; a null; none.
        let rec = json!({"a": 1_767_582_000, "b": "2026-01-05T03:00:00Z", "c": null});
        assert_eq!(
            rows(&s, &rec, &[]).unwrap(),
            vec![row(&["2026-01-05", "2026-01-05", "", ""])]
        );
        let west = Zone::parse(Some("-07:00")).unwrap();
        assert_eq!(
            rows_in_zone(&s, &rec, &[], &[], west).unwrap(),
            vec![row(&["2026-01-04", "2026-01-04", "", ""])]
        );
        assert!(validate(&shape(&["a=date(a, b)"])).is_err());
    }
}
