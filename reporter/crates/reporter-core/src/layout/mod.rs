//! The dashboard layout editor's model (plan 58 E): a report's
//! `grid-template` (and `grid-gap`) as a drawable grid, and back.
//!
//! - [`GridLayout`]: columns and rows (1–12 each) with their sizes (`fr`,
//!   `auto`, `px`, `rem`), named **rectangular** areas that never overlap,
//!   empty cells (`.`), and an optional gap.
//! - [`parse`]: a template (from a report file, so untrusted) into a layout,
//!   or [`Undrawable`] with the reason: `repeat()`, `minmax()`, line names,
//!   other sizes, areas that aren't one rectangle, anything MD1 refuses.
//! - [`to_template`]: the most compact equivalent template (see
//!   [`emit`] for the rules), always within MD1's grammar.
//! - [`assign`]: which sections need an explicit `--- {area=x}`, given
//!   MBR's first-appearance rule.
//! - [`apply`]: the Revision-checked edit's text side: read a report's
//!   layout and sections, and write a layout back with minimal edits.

pub mod apply;
pub mod assign;
mod emit;
mod parse;

#[cfg(test)]
mod tests;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use apply::{
    LayoutEditError, LayoutRead, SectionInfo, TitleSource, apply_layout, apply_raw, read_layout,
};
pub use assign::{AUTO, explicit_areas, mbr_areas};
pub use emit::{gap_text, to_template};
pub use parse::{check_md1, parse, parse_gap, template_areas};

/// The most columns or rows the editor draws.
pub const MAX_TRACKS: usize = 12;

/// The largest number a size may have (in its unit).
const MAX_NUMBER: u32 = 100_000;

/// Why a template can't be drawn (or a layout isn't valid): one sentence
/// for the user, naming the problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Undrawable(pub String);

impl Undrawable {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// A non-negative decimal with up to three places, held exactly as
/// thousandths (`1.5` is 1500), so layouts compare and merge exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Milli(pub u32);

impl Milli {
    /// One whole unit.
    pub const ONE: Self = Self(1000);

    /// Parse `12`, `1.5`, `.25` (no sign, no exponent, at most three
    /// places, at most [`MAX_NUMBER`]).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
        if (whole.is_empty() && frac.is_empty())
            || frac.len() > 3
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || !frac.bytes().all(|b| b.is_ascii_digit())
            || (text.contains('.') && frac.is_empty())
            || whole.len() > 6
        {
            return None;
        }
        let whole: u32 = if whole.is_empty() {
            0
        } else {
            whole.parse().ok()?
        };
        if whole > MAX_NUMBER {
            return None;
        }
        let mut thousandths: u32 = 0;
        for (i, b) in frac.bytes().enumerate() {
            thousandths += u32::from(b - b'0') * [100, 10, 1][i];
        }
        Some(Self(whole * 1000 + thousandths))
    }
}

impl fmt::Display for Milli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (whole, frac) = (self.0 / 1000, self.0 % 1000);
        if frac == 0 {
            write!(f, "{whole}")
        } else {
            let digits = format!("{frac:03}");
            write!(f, "{whole}.{}", digits.trim_end_matches('0'))
        }
    }
}

/// A column's width or a row's height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Track {
    /// A share of the free space (`1fr`).
    Fr(Milli),
    /// Sized to its content (`auto`); a row's default.
    Auto,
    /// Fixed pixels.
    Px(Milli),
    /// Fixed root ems.
    Rem(Milli),
}

impl Track {
    /// One `fr`, a column's default.
    pub const FR: Self = Self::Fr(Milli::ONE);

    /// Parse one size: `auto`, or a positive number with `fr`, `px` or
    /// `rem`.
    ///
    /// # Errors
    /// [`Undrawable`] naming the size.
    pub fn parse(word: &str) -> Result<Self, Undrawable> {
        let lower = word.to_ascii_lowercase();
        if lower == "auto" {
            return Ok(Self::Auto);
        }
        let split = lower
            .find(|c: char| c.is_ascii_alphabetic() || c == '%')
            .unwrap_or(lower.len());
        let (number, unit) = lower.split_at(split);
        let make: fn(Milli) -> Self = match unit {
            "fr" => Self::Fr,
            "px" => Self::Px,
            "rem" => Self::Rem,
            _ => {
                return Err(Undrawable::new(format!(
                    "the size `{word}` can't be drawn: the editor uses fr, auto, px and rem"
                )));
            }
        };
        match Milli::parse(number) {
            Some(n) if n.0 > 0 => Ok(make(n)),
            _ => Err(Undrawable::new(format!(
                "the size `{word}` should be a number above zero (at most three decimals)"
            ))),
        }
    }

    /// Two adjacent tracks as one, when they are the same kind: `fr`, `px`
    /// and `rem` add up, two `auto`s stay `auto`.
    #[must_use]
    pub fn merged(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Fr(a), Self::Fr(b)) => Some(Self::Fr(Milli(a.0.checked_add(b.0)?))),
            (Self::Px(a), Self::Px(b)) => Some(Self::Px(Milli(a.0.checked_add(b.0)?))),
            (Self::Rem(a), Self::Rem(b)) => Some(Self::Rem(Milli(a.0.checked_add(b.0)?))),
            (Self::Auto, Self::Auto) => Some(Self::Auto),
            _ => None,
        }
    }
}

impl fmt::Display for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fr(n) => write!(f, "{n}fr"),
            Self::Auto => f.write_str("auto"),
            Self::Px(n) => write!(f, "{n}px"),
            Self::Rem(n) => write!(f, "{n}rem"),
        }
    }
}

impl TryFrom<String> for Track {
    type Error = Undrawable;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value.trim())
    }
}

impl From<Track> for String {
    fn from(track: Track) -> Self {
        track.to_string()
    }
}

/// One gap length: `0`, or a number with `px`, `rem`, `em` or `%`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Length {
    Zero,
    Px(Milli),
    Rem(Milli),
    Em(Milli),
    Percent(Milli),
}

impl Length {
    fn parse(word: &str) -> Option<Self> {
        if word == "0" {
            return Some(Self::Zero);
        }
        let lower = word.to_ascii_lowercase();
        let split = lower.find(|c: char| c.is_ascii_alphabetic() || c == '%')?;
        let (number, unit) = lower.split_at(split);
        let n = Milli::parse(number)?;
        Some(match unit {
            "px" => Self::Px(n),
            "rem" => Self::Rem(n),
            "em" => Self::Em(n),
            "%" => Self::Percent(n),
            _ => return None,
        })
    }
}

impl fmt::Display for Length {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero => f.write_str("0"),
            Self::Px(n) => write!(f, "{n}px"),
            Self::Rem(n) => write!(f, "{n}rem"),
            Self::Em(n) => write!(f, "{n}em"),
            Self::Percent(n) => write!(f, "{n}%"),
        }
    }
}

/// The space between rows and between columns (`grid-gap: 1rem 2rem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Gap {
    pub row: Length,
    pub column: Length,
}

impl TryFrom<String> for Gap {
    type Error = Undrawable;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        parse_gap(&value)
    }
}

impl From<Gap> for String {
    fn from(gap: Gap) -> Self {
        gap_text(&gap)
    }
}

/// A named area: a rectangle of cells, 0-based.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Area {
    /// Its name in the template (a CSS ident, see [`is_area_name`]).
    pub name: String,
    /// Its top row.
    pub row: usize,
    /// Its left column.
    pub column: usize,
    /// How many rows it spans (at least one).
    pub rows: usize,
    /// How many columns it spans (at least one).
    pub columns: usize,
}

impl Area {
    /// Whether cell (`row`, `column`) is in it.
    #[must_use]
    pub fn contains(&self, row: usize, column: usize) -> bool {
        (self.row..self.row + self.rows).contains(&row)
            && (self.column..self.column + self.columns).contains(&column)
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.row < other.row + other.rows
            && other.row < self.row + self.rows
            && self.column < other.column + other.columns
            && other.column < self.column + self.columns
    }
}

/// A drawable grid: tracks, non-overlapping rectangular areas in
/// first-appearance order (top-left corner, row by row), and a gap.
///
/// Built only through [`GridLayout::new`] (or deserialised through it), so
/// every value is valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawLayout", rename_all = "camelCase")]
pub struct GridLayout {
    columns: Vec<Track>,
    rows: Vec<Track>,
    areas: Vec<Area>,
    gap: Option<Gap>,
}

/// A layout as the client sends it, before it is checked.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawLayout {
    columns: Vec<Track>,
    rows: Vec<Track>,
    areas: Vec<Area>,
    #[serde(default)]
    gap: Option<Gap>,
}

impl TryFrom<RawLayout> for GridLayout {
    type Error = Undrawable;
    fn try_from(raw: RawLayout) -> Result<Self, Self::Error> {
        Self::new(raw.columns, raw.rows, raw.areas, raw.gap)
    }
}

impl GridLayout {
    /// A checked layout.
    ///
    /// # Errors
    /// [`Undrawable`] when there are no or too many tracks, an area is
    /// outside the grid, empty, badly named, named twice, or overlaps
    /// another.
    pub fn new(
        columns: Vec<Track>,
        rows: Vec<Track>,
        mut areas: Vec<Area>,
        gap: Option<Gap>,
    ) -> Result<Self, Undrawable> {
        for (what, count) in [("columns", columns.len()), ("rows", rows.len())] {
            if count == 0 || count > MAX_TRACKS {
                return Err(Undrawable::new(format!(
                    "{count} {what}: the editor draws 1 to {MAX_TRACKS}"
                )));
            }
        }
        for (i, area) in areas.iter().enumerate() {
            if !is_area_name(&area.name) {
                return Err(Undrawable::new(format!(
                    "`{}` can't name an area: use letters, digits, `-` and `_`, starting with a letter",
                    area.name
                )));
            }
            if area.rows == 0
                || area.columns == 0
                || area.row + area.rows > rows.len()
                || area.column + area.columns > columns.len()
            {
                return Err(Undrawable::new(format!(
                    "area `{}` is outside the grid",
                    area.name
                )));
            }
            if let Some(other) = areas[..i].iter().find(|o| o.name == area.name) {
                return Err(Undrawable::new(format!(
                    "two areas are named `{}`",
                    other.name
                )));
            }
            if let Some(other) = areas[..i].iter().find(|o| o.overlaps(area)) {
                return Err(Undrawable::new(format!(
                    "areas `{}` and `{}` overlap",
                    other.name, area.name
                )));
            }
        }
        areas.sort_by_key(|a| (a.row, a.column));
        Ok(Self {
            columns,
            rows,
            areas,
            gap,
        })
    }

    /// The column widths, left to right.
    #[must_use]
    pub fn columns(&self) -> &[Track] {
        &self.columns
    }

    /// The row heights, top to bottom.
    #[must_use]
    pub fn rows(&self) -> &[Track] {
        &self.rows
    }

    /// The areas, in first-appearance order (MBR's order for sections).
    #[must_use]
    pub fn areas(&self) -> &[Area] {
        &self.areas
    }

    /// The gap, if set.
    #[must_use]
    pub fn gap(&self) -> Option<&Gap> {
        self.gap.as_ref()
    }

    /// The area names, in first-appearance order.
    #[must_use]
    pub fn area_names(&self) -> Vec<String> {
        self.areas.iter().map(|a| a.name.clone()).collect()
    }

    /// Each cell's area name (`None` for `.`), row by row.
    #[must_use]
    pub fn cells(&self) -> Vec<Vec<Option<&str>>> {
        let mut cells = vec![vec![None; self.columns.len()]; self.rows.len()];
        for area in &self.areas {
            for row in cells.iter_mut().skip(area.row).take(area.rows) {
                for cell in row.iter_mut().skip(area.column).take(area.columns) {
                    *cell = Some(area.name.as_str());
                }
            }
        }
        cells
    }
}

/// Names CSS reserves in `grid-area` (a keyword there, not an area).
const RESERVED: [&str; 9] = [
    "auto",
    "span",
    "none",
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
    "default",
];

/// Whether `name` may name an area: MBR's rule (ASCII letters, digits, `-`
/// and `_`, not starting with a digit or `--`, at most 128 bytes) less the
/// CSS keywords `grid-area` would read as keywords (`auto`, `span`…).
#[must_use]
pub fn is_area_name(name: &str) -> bool {
    mbr_area_name(name) && !RESERVED.contains(&name.to_ascii_lowercase().as_str())
}

/// MBR's `is_area_name` (mbr-core 0.9 `grid.rs`), which decides whether a
/// section's `--- {area=x}` counts.
#[must_use]
pub fn mbr_area_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && name.len() <= 128
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        && !bytes[0].is_ascii_digit()
        && !name.starts_with("--")
        && !(bytes[0] == b'-' && bytes.get(1).is_some_and(u8::is_ascii_digit))
}
