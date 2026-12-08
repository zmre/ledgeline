//! A report's `grid-template` (untrusted text) into a [`GridLayout`], and
//! the MD1 grammar every template and gap is held to.

use super::{Area, Gap, GridLayout, Length, MAX_TRACKS, Track, Undrawable, is_area_name};

/// The longest `grid-template` or `grid-gap` MBR accepts, in bytes.
pub const MAX_VALUE_BYTES: usize = 2048;

/// The functions MD1's grammar allows (the editor draws none of them).
const MD1_FUNCTIONS: [&str; 8] = [
    "repeat",
    "minmax",
    "fit-content",
    "calc",
    "min",
    "max",
    "clamp",
    "var",
];

/// Folds whitespace runs (YAML block scalars bring newlines) into one
/// space, as MBR does before it checks a value.
fn normalize(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Hold `value` (already whitespace-normalised or not) to MD1's grammar:
/// the check mbr-core 0.9 (`grid.rs`, `check_value`) makes before a value
/// may reach a `style` attribute. `strings`: whether area strings may
/// appear (`grid-template`, not `grid-gap`). The server's tests hold this
/// to mbr-core's own check.
///
/// # Errors
/// [`Undrawable`] naming the problem, in MBR's words.
pub fn check_md1(key: &str, value: &str, strings: bool) -> Result<(), Undrawable> {
    let value = normalize(value);
    let refuse = |what: &str| Err(Undrawable::new(format!("`{key}` may not contain {what}")));
    if value.is_empty() {
        return Err(Undrawable::new(format!("`{key}` is empty")));
    }
    if value.len() > MAX_VALUE_BYTES {
        return Err(Undrawable::new(format!(
            "`{key}` is longer than {MAX_VALUE_BYTES} bytes"
        )));
    }
    if value.contains("/*") || value.contains("*/") {
        return refuse("a comment");
    }
    let unbalanced = |what: &str| Err(Undrawable::new(format!("`{key}` has unbalanced {what}")));
    let mut chars = value.char_indices();
    let mut parens: usize = 0;
    let mut in_brackets = false;
    let mut word = String::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' | '\'' => {
                if !strings {
                    return Err(Undrawable::new(format!(
                        "`{key}` may not contain area strings"
                    )));
                }
                if parens > 0 || in_brackets {
                    return refuse("a string inside a function or line names");
                }
                if !value[at + 1..].contains(c) {
                    return unbalanced("quotes");
                }
                let body: String = chars
                    .by_ref()
                    .map(|(_, d)| d)
                    .take_while(|&d| d != c)
                    .collect();
                let valid = body
                    .split_whitespace()
                    .all(|name| name.chars().all(|c| c == '.') || super::mbr_area_name(name));
                if !valid {
                    return Err(Undrawable::new(format!(
                        "`{key}` has an area string with something other than names and `.`: {body:?}"
                    )));
                }
                word.clear();
            }
            '(' => {
                let name = word.to_ascii_lowercase();
                if !MD1_FUNCTIONS.contains(&name.as_str()) {
                    return Err(Undrawable::new(format!(
                        "`{key}` calls `{name}()`, which is not a grid function"
                    )));
                }
                parens += 1;
                word.clear();
            }
            ')' => {
                let Some(less) = parens.checked_sub(1) else {
                    return unbalanced("parentheses");
                };
                parens = less;
                word.clear();
            }
            '[' => {
                if in_brackets {
                    return unbalanced("brackets");
                }
                in_brackets = true;
                word.clear();
            }
            ']' => {
                if !in_brackets {
                    return unbalanced("brackets");
                }
                in_brackets = false;
                word.clear();
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '%') => word.push(c),
            ' ' | '/' | ',' | '+' | '*' => word.clear(),
            ';' => return refuse("`;`"),
            '{' | '}' => return refuse("braces"),
            '\\' => return refuse("`\\`"),
            '!' => return refuse("`!`"),
            '<' | '>' => return refuse("`<` or `>`"),
            other => return refuse(&format!("{other:?}")),
        }
    }
    if parens != 0 {
        return unbalanced("parentheses");
    }
    if in_brackets {
        return unbalanced("brackets");
    }
    Ok(())
}

/// The area names in a template's strings, in first-appearance order: the
/// order MBR hands them to sections. (No check; pair with [`check_md1`].)
#[must_use]
pub fn template_areas(template: &str) -> Vec<String> {
    let mut areas: Vec<String> = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find(['"', '\'']) {
        let quote = rest[open..].chars().next().unwrap_or('"');
        let after = &rest[open + 1..];
        let Some(close) = after.find(quote) else {
            break;
        };
        for name in after[..close].split_whitespace() {
            if !name.chars().all(|c| c == '.') && !areas.iter().any(|a| a == name) {
                areas.push(name.to_string());
            }
        }
        rest = &after[close + 1..];
    }
    areas
}

/// One token of a template.
enum Token {
    /// An area string's cells.
    Cells(Vec<String>),
    /// A size (or any other word).
    Word(String),
    Slash,
}

fn tokens(value: &str) -> Result<Vec<Token>, Undrawable> {
    let mut out = Vec::new();
    let mut chars = value.chars().peekable();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<Token>| {
        if !word.is_empty() {
            out.push(Token::Word(std::mem::take(word)));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' => {
                flush(&mut word, &mut out);
                let body: String = chars.by_ref().take_while(|&d| d != c).collect();
                out.push(Token::Cells(
                    body.split_whitespace().map(str::to_string).collect(),
                ));
            }
            '(' => {
                let reason = match word.to_ascii_lowercase().as_str() {
                    "repeat" => "it uses `repeat()`".to_string(),
                    "minmax" => "it uses `minmax()`".to_string(),
                    other => format!("it uses `{other}()`"),
                };
                return Err(Undrawable::new(reason));
            }
            '[' => return Err(Undrawable::new("it names grid lines (`[…]`)")),
            '/' => {
                flush(&mut word, &mut out);
                out.push(Token::Slash);
            }
            c if c.is_whitespace() => flush(&mut word, &mut out),
            c => word.push(c),
        }
    }
    flush(&mut word, &mut out);
    Ok(out)
}

/// A report's `grid-template` as a drawable layout (no gap; see
/// [`parse_gap`]).
///
/// # Errors
/// [`Undrawable`] with the reason: MD1 refuses it; it uses a function or
/// line names; it has no area strings; rows of different lengths; more
/// than [`MAX_TRACKS`] tracks; a size other than `fr`/`auto`/`px`/`rem`; an
/// area that isn't one rectangle; a name CSS reserves.
pub fn parse(grid_template: &str) -> Result<GridLayout, Undrawable> {
    check_md1("grid-template", grid_template, true)?;
    let value = normalize(grid_template);
    let tokens = tokens(&value)?;
    let mut parts = tokens.split(|t| matches!(t, Token::Slash));
    let row_part = parts.next().unwrap_or_default();
    let column_part = parts.next();
    if parts.next().is_some() {
        return Err(Undrawable::new("it has more than one `/`"));
    }
    if !row_part.iter().any(|t| matches!(t, Token::Cells(_))) {
        return Err(Undrawable::new("it has no area strings"));
    }
    // Rows: an area string, then at most one size.
    let mut cells: Vec<Vec<String>> = Vec::new();
    let mut rows: Vec<Option<Track>> = Vec::new();
    for token in row_part {
        match token {
            Token::Cells(names) => {
                cells.push(names.clone());
                rows.push(None);
            }
            Token::Word(word) => match rows.last_mut() {
                Some(size @ None) => *size = Some(Track::parse(word)?),
                Some(Some(_)) => {
                    return Err(Undrawable::new(format!("a row has two sizes (`{word}`)")));
                }
                None => {
                    return Err(Undrawable::new(format!(
                        "it sizes a row (`{word}`) before its area string"
                    )));
                }
            },
            Token::Slash => {}
        }
    }
    let width = cells[0].len();
    if width == 0 {
        return Err(Undrawable::new("it has an empty area string"));
    }
    if cells.iter().any(|row| row.len() != width) {
        return Err(Undrawable::new("its rows have different numbers of cells"));
    }
    let columns: Vec<Track> = match column_part {
        None => vec![Track::Auto; width],
        Some(words) => words
            .iter()
            .map(|t| match t {
                Token::Word(word) => Track::parse(word),
                _ => Err(Undrawable::new("it has an area string after `/`")),
            })
            .collect::<Result<_, _>>()?,
    };
    if columns.len() != width {
        return Err(Undrawable::new(format!(
            "it has {width} cells per row but {} column sizes",
            columns.len()
        )));
    }
    if width > MAX_TRACKS || cells.len() > MAX_TRACKS {
        return Err(Undrawable::new(format!(
            "it has {width} columns and {} rows: the editor draws up to {MAX_TRACKS} of each",
            cells.len()
        )));
    }
    let areas = areas_of(&cells)?;
    let rows = rows.into_iter().map(|r| r.unwrap_or(Track::Auto)).collect();
    GridLayout::new(columns, rows, areas, None)
}

/// The rectangles the cells name; refuses a name that isn't one.
fn areas_of(cells: &[Vec<String>]) -> Result<Vec<Area>, Undrawable> {
    let mut areas: Vec<Area> = Vec::new();
    for (r, row) in cells.iter().enumerate() {
        for (c, name) in row.iter().enumerate() {
            if name.chars().all(|ch| ch == '.') || areas.iter().any(|a| &a.name == name) {
                continue;
            }
            if !is_area_name(name) {
                return Err(Undrawable::new(format!("`{name}` can't name an area here")));
            }
            let mut bottom = r;
            let mut right = c;
            for (r2, row2) in cells.iter().enumerate().skip(r) {
                for (c2, n2) in row2.iter().enumerate() {
                    if n2 == name {
                        if c2 < c {
                            return Err(not_rectangle(name));
                        }
                        bottom = bottom.max(r2);
                        right = right.max(c2);
                    }
                }
            }
            let complete = cells[r..=bottom]
                .iter()
                .all(|row| row[c..=right].iter().all(|n| n == name));
            if !complete {
                return Err(not_rectangle(name));
            }
            areas.push(Area {
                name: name.clone(),
                row: r,
                column: c,
                rows: bottom - r + 1,
                columns: right - c + 1,
            });
        }
    }
    Ok(areas)
}

fn not_rectangle(name: &str) -> Undrawable {
    Undrawable::new(format!(
        "area `{name}` isn't one rectangle (CSS grid areas must be)"
    ))
}

/// A `grid-gap`: one length for both, or row then column.
///
/// # Errors
/// [`Undrawable`] when MD1 refuses it, or it isn't one or two lengths of
/// `0`, `px`, `rem`, `em` or `%`.
pub fn parse_gap(value: &str) -> Result<Gap, Undrawable> {
    check_md1("grid-gap", value, false)?;
    let words: Vec<&str> = value.split_whitespace().collect();
    let lengths: Option<Vec<Length>> = words.iter().map(|w| Length::parse(w)).collect();
    match (lengths.as_deref(), words.len()) {
        (Some([both]), 1) => Ok(Gap {
            row: *both,
            column: *both,
        }),
        (Some([row, column]), 2) => Ok(Gap {
            row: *row,
            column: *column,
        }),
        _ => Err(Undrawable::new(format!(
            "the gap `{}` should be one or two lengths (px, rem, em or %)",
            normalize(value)
        ))),
    }
}
