//! The block renderer: a [`DataTable`] and a display
//! block's options → SVG (or HTML for tables), the same in the app, the CLI,
//! snapshots, PDF and, later, iOS. Pure Rust: no fonts, no files, no clock.
//!
//! ```text
//! Display (type + options) ──Options::parse──▶ typed options ─┐
//! DataTable ──Frame::build (commodity, invert, series)────────┼──▶ kind ──▶ Canvas ──assemble──▶ <svg>
//! RenderContext (width, theme, today, account hints) ─────────┘
//! ```
//!
//! Each kind also hands back its picture as data ([`figure`]), from the same
//! values, for a native widget to draw ([`figures`]).
//!
//! # What every SVG carries
//!
//! - A root `<svg role="group" tabindex="0">` with a `<title>` and a `<desc>`
//!   (the alt text), ids prefixed by [`RenderContext::id`] (the block id).
//! - **Marks** (a bar, a point, a slice, a calendar day): `<g class="mark"
//!   role="img" tabindex="-1" aria-label=…>` with `data-series`, `data-x`
//!   (an ISO date or a column label), `data-value` (exact, plain decimal)
//!   and `data-label` (formatted). The app's widget adds hover and arrow-key
//!   focus over them; each holds a transparent `.hit`
//!   area bigger than the mark.
//! - A `<style>` of only the colour classes used (see [`theme`]); no
//!   `url()`, no script, no external reference, no event attribute.
//! - Deterministic bytes: the same input gives the same SVG.
//!
//! # Kinds
//!
//! Each [`KindId`] has its typed options in [`options`] and its drawing in
//! `kinds/`. The rules that aren't obvious from a picture:
//!
//! - **Streak**: a period is *done* when its value isn't zero (`of=nonzero`)
//!   or meets its `~` goal (`of=goal`, where periods with no goal are rest
//!   periods: skipped, never breaking a streak). The period holding today
//!   counts when done and is skipped when not ("not yet"). Periods between
//!   the table's last column and today are missed; periods after today are
//!   left out. `score=yes` is Loop
//!   Habit Tracker's habit strength: `s ← s·m + v·(1−m)` per counted period,
//!   `m = 0.5^(1/13)` (a 13-period half-life), `v` = 1 when done, else 0;
//!   with `of=goal`, `v = min(actual ÷ goal, 1)` (partial credit). Rest
//!   periods and today-not-yet leave `s` unchanged. For a `better: down`
//!   account the goal is a limit: done at or under it, and a period with
//!   nothing logged is a rest.
//! - **ActualVsGoal**: per account, the period holding today (else the
//!   last); with `span=all`, every column summed (actuals all, goals where
//!   there are any; a row with none is left out) and paced over the whole
//!   range, first day to last, with no tick once it is past. The track runs to `max(actual, 1.25 × goal)` like Ledgeline's
//!   budget bars; the goal marker is an ink bar, and the pace tick sits at
//!   `goal × elapsed ÷ period length` (days, today included). Colour comes
//!   from the account's direction: `better=down` (spending) is good while at
//!   or under pace, warning ahead of pace, bad over the goal; `better=up`
//!   (earning, training) is good when on or ahead of pace and info (calm,
//!   never red) when behind.
//! - **Value, ValueChange, Average, Top `by=last`, Line and Calendar** leave
//!   out the periods at the table's end that start after today and hold
//!   nothing ([`data::Frame::drop_empty_ahead`]). Bar and the totals keep
//!   every period.
//! - **Calendar**: one column per week (Monday first unless
//!   `week-start=sunday`), `weeks=` columns ending with the week holding
//!   today, or the last day after it with something on it. With a goal a day is full colour when it meets it and lighter in
//!   three steps below (above, for a `better: down` account's limit);
//!   without one, the non-zero days are split into quartiles.

pub mod chart;
pub mod data;
pub mod dates;
pub mod figure;
#[cfg(test)]
mod figure_tests;
pub mod hints;
mod kinds;
pub mod metrics;
pub mod options;
pub mod scale;
pub mod svg;
#[cfg(test)]
pub(crate) mod tests;
pub mod theme;

use std::collections::BTreeMap;

use ledgeline_core::Dec;
use ledgeline_core::reports::AccountType;

use crate::Warning;
use crate::blocks::{KindId, TABLE};
use crate::grammar::{BlockBody, Display};
use crate::table::DataTable;
pub use figure::Figure;
pub use hints::account_hints;
pub(crate) use kinds::meter_state;
pub use options::{Better, Options};

/// Where the SVG will be shown, which decides how it is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    /// Inlined in the app's page: colours are the theme's CSS variables
    /// (`var(--chart-1, …)`), so a theme switch recolours it.
    #[default]
    Live,
    /// A snapshot (`<img>` in markdown): built-in colours, light with a
    /// `prefers-color-scheme: dark` block.
    Snapshot,
}

/// What an account's tags say about it (`better:`, `target:`, `type:`), from
/// the journal's `account` directives. Subaccounts inherit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountHint {
    /// The account the tags are on.
    pub account: String,
    /// `better: up|down`.
    pub better: Option<Better>,
    /// `target: N` (a level's goal).
    pub target: Option<Dec>,
    /// Its type, as the reports read it.
    pub kind: Option<AccountType>,
}

/// Everything a render needs besides the table and the options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderContext {
    /// The block id (`lr-…`): prefixes the SVG's ids.
    pub id: String,
    /// The width to lay out for, in px (the SVG scales through its viewBox).
    pub width: u32,
    /// A height hint, in px; `height=` wins, else each kind's default.
    pub height: Option<u32>,
    /// Live or snapshot colours.
    pub theme: ThemeMode,
    /// Today, `YYYY-MM-DD` (streaks, pace, calendars). `None`: the table's
    /// last day stands in.
    pub today: Option<String>,
    /// Account tags (`better:`, `target:`, `type:`).
    pub hints: Vec<AccountHint>,
    /// Template blocks' sources by `file=` as written: the
    /// text, or why it couldn't be read. The caller reads them (through
    /// [`crate::ReportRoot::template_source`]); rendering reads no file. A
    /// `Template` display whose file is missing here shows its table with a
    /// warning.
    pub templates: BTreeMap<String, Result<String, String>>,
}

/// The default layout width.
pub const DEFAULT_WIDTH: u32 = 640;

impl RenderContext {
    /// A live-theme context for block `id`, at the default width.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            width: DEFAULT_WIDTH,
            height: None,
            theme: ThemeMode::Live,
            today: None,
            hints: Vec::new(),
            templates: BTreeMap::new(),
        }
    }

    /// The width as pixels, kept sane (200–2400).
    fn width_px(&self) -> f64 {
        f64::from(self.width.clamp(200, 2400))
    }

    /// Today as a day number.
    fn today(&self) -> Option<dates::Day> {
        self.today.as_deref().and_then(dates::Day::parse)
    }

    /// The hint for `account`: its own, else its nearest tagged parent's.
    #[must_use]
    pub fn hint(&self, account: &str) -> Option<&AccountHint> {
        self.hints
            .iter()
            .filter(|h| {
                account == h.account
                    || account
                        .strip_prefix(h.account.as_str())
                        .is_some_and(|rest| rest.starts_with(':'))
            })
            .max_by_key(|h| h.account.len())
    }
}

/// One display rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// Which kind drew it.
    pub kind: KindId,
    /// The chart (`None` for a table).
    pub svg: Option<String>,
    /// HTML (a table, a template), when the display is not a chart.
    pub html: Option<String>,
    /// What the chart shows, in words (also the SVG's `<desc>`).
    pub alt_text: String,
    /// Things the author should know (another commodity to choose, …).
    pub warnings: Vec<Warning>,
    /// What the chart leaves out with nothing to fix in the block: shown
    /// quietly, in the block's expanded view and the editor.
    pub note: Option<String>,
    /// The SVG's width in px (0 without one).
    pub width: u32,
    /// The SVG's height in px (0 without one).
    pub height: u32,
    /// Whether Excel can draw it too ([`sheet_charts`]).
    pub in_excel: bool,
}

/// A block's displays rendered, and their charts stacked into one SVG (a
/// snapshot has one image per block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRender {
    /// Each display, in order (a block with none is one table).
    pub parts: Vec<Rendered>,
    /// The charts stacked top to bottom; `None` when no display is a chart.
    pub svg: Option<String>,
    /// The parts' alt texts joined.
    pub alt_text: String,
}

impl BlockRender {
    /// The parts' notes ([`Rendered::note`]), each once.
    #[must_use]
    pub fn notes(&self) -> Vec<&str> {
        self.parts
            .iter()
            .filter_map(|p| p.note.as_deref())
            .fold(Vec::new(), |mut seen, note| {
                if !seen.contains(&note) {
                    seen.push(note);
                }
                seen
            })
    }
}

/// What a kind draws.
pub(crate) struct Drawn {
    pub canvas: Option<svg::Canvas>,
    /// The same as data, or in words why there is none (a table, no data).
    pub figure: Result<figure::Shape, String>,
    /// The same as a spreadsheet chart, for the kinds a spreadsheet has.
    pub chart: Option<chart::Chart>,
    pub html: Option<String>,
    pub title: String,
    pub alt: String,
}

/// Render one display block (`None`: the table) over `table`.
#[must_use]
pub fn render(display: Option<&Display>, table: &DataTable, ctx: &RenderContext) -> Rendered {
    render_part(display, table, ctx).0
}

fn draw(
    display: Option<&Display>,
    table: &DataTable,
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> (Drawn, Options) {
    let kind = display.and_then(|d| d.kind).unwrap_or(TABLE);
    let options = Options::parse(kind, display, warnings);
    let drawn = kinds::draw(kind.id, &options, display, table, ctx, warnings);
    (drawn, options)
}

/// `body`'s displays (`None`: a block with none is one table).
fn displays(body: &BlockBody) -> Vec<Option<&Display>> {
    if body.displays.is_empty() {
        vec![None]
    } else {
        body.displays.iter().map(Some).collect()
    }
}

/// What `display` draws as.
fn kind_of(display: Option<&Display>) -> KindId {
    display.and_then(|d| d.kind).unwrap_or(TABLE).id
}

/// Every display of `body` that a native widget can draw, in order, as data:
/// each a [`Figure`], or in words why there is nothing to draw ("No data").
/// The kinds with no figure ([`figure::why_not`]) are left out.
#[must_use]
pub fn figures(
    body: &BlockBody,
    table: &DataTable,
    ctx: &RenderContext,
) -> Vec<Result<Figure, String>> {
    displays(body)
        .into_iter()
        .filter(|display| figure::why_not(kind_of(*display)).is_none())
        .map(|display| {
            let (drawn, _) = draw(display, table, ctx, &mut Vec::new());
            drawn.figure.map(|shape| Figure {
                shape,
                title: drawn.title,
                alt: drawn.alt,
            })
        })
        .collect()
}

/// A display for a workbook.
#[derive(Debug, Clone)]
pub struct SheetChart {
    /// The chart; `None` for a display Excel has no chart for, or one with
    /// nothing to draw.
    pub chart: Option<chart::Chart>,
    /// What a reader of the chart should know: another commodity it doesn't
    /// show, a slice it leaves out, why there is none.
    pub said: Vec<String>,
}

/// Every display of `body` as a spreadsheet chart, in order.
#[must_use]
pub fn sheet_charts(body: &BlockBody, table: &DataTable, ctx: &RenderContext) -> Vec<SheetChart> {
    displays(body)
        .into_iter()
        .filter(|display| {
            matches!(
                kind_of(*display),
                KindId::Bar | KindId::Line | KindId::Pie | KindId::Top
            )
        })
        .map(|display| {
            let mut warnings = Vec::new();
            let (drawn, options) = draw(display, table, ctx, &mut warnings);
            let said = warnings
                .into_iter()
                .map(|w| w.message)
                .chain(data::left_out(table, &options.common))
                .collect();
            SheetChart {
                chart: drawn.chart.map(|chart| chart::Chart {
                    alt: drawn.alt,
                    ..chart
                }),
                said,
            }
        })
        .collect()
}

fn render_part(
    display: Option<&Display>,
    table: &DataTable,
    ctx: &RenderContext,
) -> (Rendered, Option<(svg::Canvas, String)>) {
    let kind = display.and_then(|d| d.kind).unwrap_or(TABLE);
    let mut warnings = Vec::new();
    let (drawn, options) = draw(display, table, ctx, &mut warnings);
    let line = display.map(|d| d.line);
    for w in &mut warnings {
        if w.line.is_none() {
            w.line = line;
        }
    }
    let svg = drawn
        .canvas
        .as_ref()
        .map(|c| svg::assemble(&[c], &drawn.title, &drawn.alt, ctx, kind.name));
    let note = match kind.id {
        // They show, or can reach, every commodity.
        KindId::Table | KindId::Template => None,
        // Each bar is read in its goal's commodity, converted or not.
        KindId::ActualVsGoal if goals_in_unconverted(table) => None,
        _ => data::left_out(table, &options.common),
    };
    let (width, height) = drawn.canvas.as_ref().map_or((0, 0), |c| {
        // Canvas sizes are small positive pixel counts.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (c.width.round() as u32, c.height.round() as u32)
    });
    let rendered = Rendered {
        in_excel: drawn.chart.is_some(),
        kind: kind.id,
        svg,
        html: drawn.html,
        alt_text: drawn.alt,
        warnings,
        note,
        width,
        height,
    };
    let canvas = drawn.canvas.map(|c| (c, drawn.title));
    (rendered, canvas)
}

/// Whether a goal is written in a commodity a report at cost or market value
/// couldn't convert.
fn goals_in_unconverted(table: &DataTable) -> bool {
    let unconverted = table.unconverted();
    table
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .filter_map(|cell| cell.goal.as_ref())
        .flat_map(|goal| goal.commodities())
        .any(|c| unconverted.contains(&c))
}

/// Render every display of a block over its table.
#[must_use]
pub fn render_block(body: &BlockBody, table: &DataTable, ctx: &RenderContext) -> BlockRender {
    let mut parts = Vec::new();
    let mut canvases = Vec::new();
    for display in displays(body) {
        let (rendered, canvas) = render_part(display, table, ctx);
        parts.push(rendered);
        if let Some(c) = canvas {
            canvases.push(c);
        }
    }
    let alt_text = parts
        .iter()
        .map(|p| p.alt_text.as_str())
        .filter(|a| !a.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let svg = match canvases.as_slice() {
        [] => None,
        [_] => parts.iter().find_map(|p| p.svg.clone()),
        many => {
            let refs: Vec<&svg::Canvas> = many.iter().map(|(c, _)| c).collect();
            let title = many
                .iter()
                .map(|(_, t)| t.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            let kinds = parts
                .iter()
                .filter(|p| p.svg.is_some())
                .map(|p| format!("{:?}", p.kind))
                .collect::<Vec<_>>()
                .join(" ");
            Some(svg::assemble(&refs, &title, &alt_text, ctx, &kinds))
        }
    };
    BlockRender {
        parts,
        svg,
        alt_text,
    }
}

/// The table `body`'s first `Table group=` display groups, for
/// a snapshot's markdown to show what the display shows; `None` when no
/// table display groups, or the table can't be grouped (the display warns).
#[must_use]
pub fn grouped_table(body: &BlockBody, table: &DataTable) -> Option<DataTable> {
    let group = body
        .displays
        .iter()
        .filter(|d| d.kind.is_some_and(|k| k.id == KindId::Table))
        .find_map(|d| d.option("group"))?;
    table.grouped(group).ok()
}
