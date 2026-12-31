//! From a [`DataTable`] to what a chart draws: one commodity's series over
//! the x points, with exact values for labels and decisions and the
//! journal's commodity style for text.
//!
//! Every decision (which rows rank first, whether a period met its goal,
//! which slice folds into "(other)") is made on exact [`Dec`] values; `f64`
//! is only for pixels (`Dec::floating_point`'s contract).

use ledgeline_core::Dec;
use ledgeline_core::display::{MAX_QUANTITY_DECIMALS, display_places, format_amount};
use ledgeline_core::model::{AmountStyle, CommoditySide};
use ledgeline_core::view::wire::plain_decimal;

use super::dates::{Day, month_name};
use super::options::{Better, ColorChoice, Common, NumberFormat};
use super::scale::decimals_for;
use super::theme;
use crate::Warning;
use crate::table::number_format;
use crate::table::{Conversion, DataTable, Detail, Quantity, Row, TableKind};
use crate::text::shell_quote;

/// The label of the folded tail (Ledgeline's `OTHER_LABEL`).
pub const OTHER: &str = "(other)";

/// `a + b`, keeping `a` on overflow (a display total is not worth failing a
/// report over, as [`crate::table::Mixed::new`] does).
#[must_use]
pub fn add(a: Dec, b: Dec) -> Dec {
    a.add(b).unwrap_or(a)
}

/// `a - b`, keeping `a` on overflow.
#[must_use]
pub fn sub(a: Dec, b: Dec) -> Dec {
    a.sub(b).unwrap_or(a)
}

/// `-a`.
#[must_use]
pub fn neg(a: Dec) -> Dec {
    a.neg().unwrap_or(a)
}

/// `|a|`.
#[must_use]
pub fn abs(a: Dec) -> Dec {
    a.abs().unwrap_or(a)
}

/// `value`, read the way up `goal` is. A negative goal is hledger's way of
/// writing one for income or a liability (`~ monthly  income:pay  $-4000`):
/// its entries are negative too, and reaching it means going further below
/// zero, so everything measured against it is turned over (`goal` itself
/// included). Never the magnitude: a value on the other side of zero from
/// its goal is no way toward it.
#[must_use]
pub fn toward(value: Dec, goal: Dec) -> Dec {
    if goal < Dec::zero() {
        neg(value)
    } else {
        value
    }
}

/// Whether `value` meets `goal`: at or past it, or, when less is better, at
/// or under it (see [`toward`]).
#[must_use]
pub fn meets(value: Dec, goal: Dec, better: Option<Better>) -> bool {
    let (value, goal) = (toward(value, goal), toward(goal, goal));
    match better {
        Some(Better::Down) => value <= goal,
        _ => value >= goal,
    }
}

/// `part ÷ whole × 100`, exact (to six places); `None` for a zero whole.
#[must_use]
pub fn percentage(part: Dec, whole: Dec) -> Option<Dec> {
    if whole.is_zero() {
        return None;
    }
    let (ratio, _) = part.div(whole, 8).ok()?;
    ratio.mul(Dec::new(100, 0)).ok()
}

/// [`percentage`], rounded to `places` decimals.
#[must_use]
pub fn percent(part: Dec, whole: Dec, places: u32) -> Option<Dec> {
    let pct = percentage(part, whole)?;
    Some(pct.rounded(places).unwrap_or(pct).normalized())
}

/// The sum of `values`.
#[must_use]
pub fn sum(values: &[Dec]) -> Dec {
    values.iter().fold(Dec::zero(), |acc, v| add(acc, *v))
}

/// The mean of `values`, exact to six more places than the inputs.
#[must_use]
pub fn mean(values: &[Dec]) -> Option<Dec> {
    let count = u32::try_from(values.len()).ok().filter(|c| *c > 0)?;
    let total = sum(values);
    let places = values.iter().map(|v| v.places).max().unwrap_or(0) + 6;
    total
        .div(Dec::new(i128::from(count), 0), places)
        .ok()
        .map(|(q, _)| q.normalized())
}

/// A value for pixels.
#[must_use]
pub fn px(value: Dec) -> f64 {
    value.floating_point()
}

/// How regular the x points are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    /// One day each.
    Day,
    /// Seven days each.
    Week,
    /// Calendar months.
    Month,
    /// Calendar quarters.
    Quarter,
    /// Calendar years.
    Year,
    /// Dated rows of a detail report (register): irregular.
    Dated,
    /// Named columns, or periods of no fixed length.
    Other,
}

impl Grain {
    /// The period after the one starting at `start`, for a regular grain.
    #[must_use]
    pub fn next(self, start: Day) -> Option<Day> {
        match self {
            Self::Day => Some(start.plus(1)),
            Self::Week => Some(start.plus(7)),
            Self::Month => Some(start.next_month()),
            Self::Quarter => Some(start.next_month().next_month().next_month()),
            Self::Year => {
                let (y, m, d) = start.ymd();
                Some(Day::from_ymd(y + 1, m, d))
            }
            Self::Dated | Self::Other => None,
        }
    }

    /// The unit, singular and plural (`day`/`days`).
    #[must_use]
    pub fn unit(self) -> (&'static str, &'static str) {
        match self {
            Self::Day => ("day", "days"),
            Self::Week => ("week", "weeks"),
            Self::Month => ("month", "months"),
            Self::Quarter => ("quarter", "quarters"),
            Self::Year => ("year", "years"),
            Self::Dated => ("reading", "readings"),
            Self::Other => ("period", "periods"),
        }
    }
}

/// One x position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    /// The stable key (`data-x`): the period's start date, else the label.
    pub key: String,
    /// The short axis label (`Sep`, `Nov 27`).
    pub tick: String,
    /// The full label, for screen readers and alt text (`Sep 2026`).
    pub label: String,
    /// The first day, when dated.
    pub start: Option<Day>,
    /// The day after the last, when dated.
    pub end: Option<Day>,
}

/// One series: a row (or a section, or the readings of a register).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    /// The full name (`data-series`).
    pub name: String,
    /// The display name (shared account prefix dropped).
    pub label: String,
    /// One value per point.
    pub values: Vec<Dec>,
    /// One goal per point (budget tables), `None` where there is none.
    pub goals: Vec<Option<Dec>>,
    /// The row total: hledger's when it gave one, else the sum.
    pub total: Dec,
    /// The fill class (`c3`, `ot`).
    pub color: String,
}

impl Series {
    /// The value at the last point.
    #[must_use]
    pub fn last(&self) -> Dec {
        self.values.last().copied().unwrap_or_else(Dec::zero)
    }
}

/// A table as a chart reads it.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The commodity shown.
    pub commodity: String,
    /// The x points.
    pub points: Vec<Point>,
    /// The series, in table order.
    pub series: Vec<Series>,
    /// The per-point totals (the table's totals row, else the sum).
    pub totals: Vec<Dec>,
    /// The per-point total goals (budget tables).
    pub total_goals: Vec<Option<Dec>>,
    /// The total over the points: the totals row's own, else the series'.
    /// Not the sum of `totals`, which for balances (`-H`, a register's
    /// running total) is no amount at all.
    pub total: Dec,
    /// How regular the points are.
    pub grain: Grain,
    /// Whether the values are balances and not each period's change
    /// ([`Show::balances`](crate::table::Show::balances)).
    pub balances: bool,
    /// The value formatter.
    pub fmt: Fmt,
}

impl Frame {
    /// Read `table` for a chart. Warnings: other commodities to choose from,
    /// a `commodity=` the table doesn't have.
    #[must_use]
    pub fn build(table: &DataTable, common: &Common, warnings: &mut Vec<Warning>) -> Self {
        let commodity = choose_commodity(table, common, warnings);
        let (points, mut series, totals_row) = match table.kind {
            TableKind::Register
            | TableKind::Aregister
            | TableKind::Transactions
            | TableKind::OpenItems
            | TableKind::Ledger => detail_series(table, &commodity),
            TableKind::Compound => {
                let points = column_points(table);
                let series = table
                    .sections
                    .iter()
                    .map(|s| row_series(&s.totals, &s.title, &commodity))
                    .collect();
                let totals = table
                    .totals
                    .as_ref()
                    .map(|t| row_series(t, "Net", &commodity));
                (points, series, totals)
            }
            TableKind::Balance | TableKind::Periodic | TableKind::Budget | TableKind::Summary => {
                let points = column_points(table);
                // A row holding only other commodities isn't in this chart
                // (the warning names them); a row of zeros is.
                let series: Vec<Series> = table
                    .rows
                    .iter()
                    .filter(|r| !only_other_commodities(r, &commodity))
                    .map(|r| row_series(r, &r.name, &commodity))
                    .collect();
                // Only a tree's parents include their children: in a flat
                // table a listed parent is its own postings already, and
                // subtracting would give it a negative "(other)".
                let series = if table.show.tree {
                    own_shares(series)
                } else {
                    series
                };
                let totals = table
                    .totals
                    .as_ref()
                    .map(|t| row_series(t, "Total", &commodity));
                (points, series, totals)
            }
        };
        let grain = if table.kind.is_detail() {
            Grain::Dated
        } else {
            grain_of(&points)
        };
        let points = label_points(points, grain);
        let width = points.len();
        let (mut totals, mut total_goals, mut total) = match totals_row {
            Some(t) if t.values.len() == width => (t.values, t.goals, t.total),
            _ => (
                (0..width)
                    .map(|i| sum(&series.iter().map(|s| s.values[i]).collect::<Vec<_>>()))
                    .collect(),
                (0..width)
                    .map(|i| {
                        series
                            .iter()
                            .filter_map(|s| s.goals[i])
                            .fold(None, |acc: Option<Dec>, g| {
                                Some(add(acc.unwrap_or_else(Dec::zero), g))
                            })
                    })
                    .collect(),
                sum(&series.iter().map(|s| s.total).collect::<Vec<_>>()),
            ),
        };
        if common.invert {
            for s in &mut series {
                invert_series(s);
            }
            totals = totals.into_iter().map(neg).collect();
            total_goals = total_goals.into_iter().map(|g| g.map(neg)).collect();
            total = neg(total);
        }
        share_labels(&mut series);
        for (index, s) in series.iter_mut().enumerate() {
            s.color = theme::slot_fill(index);
        }
        let fmt = Fmt::new(table, &commodity, common);
        Self {
            commodity,
            points,
            series,
            totals,
            total_goals,
            total,
            grain,
            balances: table.show.balances,
            fmt,
        }
    }

    /// Leave out the periods at the end that start after `today` and hold
    /// nothing: `-p "this year"` has a column for every month, and the last
    /// one isn't the latest until it comes. A period with a forecast in it
    /// stays, and so does every period before it.
    ///
    /// A table of balances keeps them all, as a zero there is what is left
    /// (a loan the forecast pays off); so do dated readings, and a table
    /// none of whose periods has begun or holds anything.
    pub fn drop_empty_ahead(&mut self, today: Option<Day>) {
        let Some(today) = today.filter(|_| !self.balances && self.grain != Grain::Dated) else {
            return;
        };
        let last = (0..self.points.len()).rev().find(|&i| {
            self.points[i].start.is_none_or(|start| start <= today)
                || !self.totals[i].is_zero()
                || self.series.iter().any(|s| !s.values[i].is_zero())
        });
        let Some(keep) = last.map(|i| i + 1) else {
            return;
        };
        self.points.truncate(keep);
        self.totals.truncate(keep);
        self.total_goals.truncate(keep);
        for s in &mut self.series {
            s.values.truncate(keep);
            s.goals.truncate(keep);
        }
    }

    /// A `register`'s or `aregister`'s transactions as series, each adding up
    /// its rows: what ranking such a report ranks, where [`Self::series`] has
    /// the running total by day. `None` for any other table.
    #[must_use]
    pub fn transactions(&self, table: &DataTable, common: &Common) -> Option<Vec<Series>> {
        if !matches!(table.kind, TableKind::Register | TableKind::Aregister) {
            return None;
        }
        let mut found: Vec<(&Detail, Dec)> = Vec::new();
        for row in &table.rows {
            let Some(detail) = &row.detail else { continue };
            // The first column is the row's own amount, the last the running one.
            let Some(amount) = row.cell(0).map(|c| &c.value) else {
                continue;
            };
            if !amount.quantities().is_empty() && !amount.commodities().any(|c| c == self.commodity)
            {
                continue;
            }
            let value = amount.get(&self.commodity);
            match found.last_mut() {
                Some((last, sum)) if last.transaction == detail.transaction => {
                    *sum = add(*sum, value);
                }
                _ => found.push((detail, value)),
            }
        }
        let year = |detail: &Detail| Day::parse(&detail.date).map(|day| day.ymd().0);
        let one_year = found.windows(2).all(|w| year(w[0].0) == year(w[1].0));
        let series = found.into_iter().map(|(detail, sum)| {
            let day = Day::parse(&detail.date).map_or_else(
                || detail.date.clone(),
                |day| {
                    let (y, m, d) = day.ymd();
                    let mon = month_name(m);
                    if one_year {
                        format!("{mon} {d}")
                    } else {
                        format!("{mon} {d}, {y}")
                    }
                },
            );
            let total = if common.invert { neg(sum) } else { sum };
            Series {
                name: format!("{} {}", detail.date, detail.description)
                    .trim_end()
                    .to_string(),
                label: format!("{day} {}", detail.description)
                    .trim_end()
                    .to_string(),
                values: vec![total],
                goals: vec![None],
                total,
                color: String::new(),
            }
        });
        Some(series.collect())
    }

    /// The first day and the day after the last, as far as they are known.
    #[must_use]
    pub fn span(&self) -> (Option<Day>, Option<Day>) {
        (
            self.points.first().and_then(|p| p.start),
            self.points.last().and_then(|p| p.end),
        )
    }

    /// Whether there is nothing to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() || (self.series.is_empty() && self.totals.is_empty())
    }

    /// Apply `colors=` to the series in their displayed order.
    pub fn apply_colors(series: &mut [Series], colors: &[ColorChoice]) {
        for (s, choice) in series.iter_mut().zip(colors) {
            s.color = match choice {
                ColorChoice::Slot(i) => theme::slot_fill(*i),
                ColorChoice::Named(name) => (*name).to_string(),
            };
        }
    }

    /// The totals as one series (for single-number displays).
    #[must_use]
    pub fn total_series(&self) -> Series {
        let name = match self.series.as_slice() {
            [only] => only.name.clone(),
            _ => "Total".to_string(),
        };
        let label = match self.series.as_slice() {
            [only] => only.label.clone(),
            _ => "Total".to_string(),
        };
        Series {
            total: self.total,
            values: self.totals.clone(),
            goals: self.total_goals.clone(),
            name,
            label,
            color: theme::slot_fill(0),
        }
    }
}

/// Keep the `keep` series that rank highest by `|rank(s)|` (ties: table
/// order), in table order unless `sorted`, and fold the rest into one
/// "(other)" series in the muted tail colour.
#[must_use]
pub fn fold(
    series: Vec<Series>,
    keep: usize,
    sorted: bool,
    rank: impl Fn(&Series) -> Dec,
) -> Vec<Series> {
    if series.len() <= keep {
        let mut series = series;
        if sorted {
            series.sort_by_key(|s| std::cmp::Reverse(abs(rank(s))));
        }
        return series;
    }
    let mut order: Vec<usize> = (0..series.len()).collect();
    order.sort_by(|&a, &b| {
        abs(rank(&series[b]))
            .cmp(&abs(rank(&series[a])))
            .then(a.cmp(&b))
    });
    let kept: Vec<usize> = if sorted {
        order[..keep].to_vec()
    } else {
        let mut k = order[..keep].to_vec();
        k.sort_unstable();
        k
    };
    let width = series.first().map_or(0, |s| s.values.len());
    let mut other = Series {
        name: OTHER.to_string(),
        label: OTHER.to_string(),
        values: vec![Dec::zero(); width],
        goals: vec![None; width],
        total: Dec::zero(),
        color: "ot".to_string(),
    };
    for (i, s) in series.iter().enumerate() {
        if kept.contains(&i) {
            continue;
        }
        for (slot, v) in other.values.iter_mut().zip(&s.values) {
            *slot = add(*slot, *v);
        }
        for (slot, g) in other.goals.iter_mut().zip(&s.goals) {
            if let Some(g) = g {
                *slot = Some(add(slot.unwrap_or_else(Dec::zero), *g));
            }
        }
        other.total = add(other.total, s.total);
    }
    let mut out: Vec<Series> = kept.iter().map(|&i| series[i].clone()).collect();
    out.push(other);
    out
}

fn invert_series(s: &mut Series) {
    s.values = s.values.iter().map(|v| neg(*v)).collect();
    s.goals = s.goals.iter().map(|g| g.map(neg)).collect();
    s.total = neg(s.total);
}

/// The commodity to show: `commodity=` when the table has it, else the
/// table's default. Warns when there was a choice to make: other commodities
/// that aren't shown, but for the amounts a report at cost or market value
/// couldn't convert ([`left_out`] says those).
fn choose_commodity(table: &DataTable, common: &Common, warnings: &mut Vec<Warning>) -> String {
    let all = table.commodities();
    let fallback = table.default_commodity().unwrap_or("").to_string();
    let wanted = common.commodity.as_deref();
    if let Some(wanted) = wanted.filter(|w| all.contains(w)) {
        return wanted.to_string();
    }
    let others: Vec<&str> = all
        .iter()
        .copied()
        .filter(|c| *c != fallback && table.is_shown_commodity(c))
        .collect();
    let showing = shown(&fallback);
    if let Some(wanted) = wanted.filter(|_| !all.is_empty()) {
        let also = if others.is_empty() {
            String::new()
        } else {
            format!("; it also has {}", list(&others))
        };
        warnings.push(Warning::new(
            None,
            format!(
                "`commodity={wanted}`: the data has no {wanted}, so this shows {showing}{also}"
            ),
        ));
    } else if !others.is_empty() {
        let unpriced = table
            .converted
            .as_ref()
            .filter(|c| c.into.is_empty())
            .and_then(|c| c.target.as_deref())
            .map(|target| format!("nothing here has a price in {target}; "))
            .unwrap_or_default();
        // The bare number can't be typed as a `commodity=`.
        let choices = std::iter::once(fallback.as_str())
            .chain(others.iter().copied())
            .filter(|c| !c.is_empty())
            .take(2)
            .map(|c| format!("`commodity={}`", shell_quote(c, false)))
            .collect::<Vec<_>>()
            .join(" or ");
        warnings.push(Warning::new(
            None,
            format!(
                "{unpriced}this shows only {showing}, and the data also has {}; to choose, add \
                 {choices}",
                list(&others)
            ),
        ));
    }
    fallback
}

/// What a chart of a report at cost or market value leaves out: the amounts
/// with no cost or price to convert, unless `commodity=` asks for them.
/// `None` when it leaves out none.
///
/// Not a warning, since there is nothing to choose; but a total without them
/// is short, so the block's expanded view and the editor say so.
#[must_use]
pub fn left_out(table: &DataTable, common: &Common) -> Option<String> {
    let converted = table.converted.as_ref()?;
    let missing = table.unconverted();
    if missing.is_empty()
        || common
            .commodity
            .as_deref()
            .is_some_and(|wanted| missing.contains(&wanted))
    {
        return None;
    }
    let lacks = match converted.by {
        Conversion::Cost => "cost",
        Conversion::Value => "market price",
        Conversion::CostThenValue => "cost or market price",
    };
    let target = converted
        .target
        .as_ref()
        .map(|target| format!(" in {target}"))
        .unwrap_or_default();
    Some(format!(
        "Not included: amounts in {} with no {lacks}{target}.",
        list(&missing)
    ))
}

/// Commodities for a message: `$`, `$ and EUR`, `$, EUR and mi`.
fn list(commodities: &[&str]) -> String {
    let names: Vec<String> = commodities.iter().map(|c| shown(c)).collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// A commodity for a message: the bare number is "plain numbers".
fn shown(commodity: &str) -> String {
    if commodity.is_empty() {
        "plain numbers".to_string()
    } else {
        commodity.to_string()
    }
}

fn only_other_commodities(row: &Row, commodity: &str) -> bool {
    let mut seen = row.cells.iter().flat_map(|c| c.value.commodities());
    let mut any = false;
    let mine = seen.any(|c| {
        any = true;
        c == commodity
    });
    any && !mine
}

/// In tree mode (`bal -t`, or a depth-clipped tree) hledger lists parents
/// with amounts that already include their children, so stacking, pie slices
/// and "Top" would count them twice. Each parent keeps only its own share
/// (its amount minus its nearest listed children's), labelled
/// `parent (other)` as Ledgeline's outlines do, and is dropped when
/// that share is zero throughout. Called for tree tables only
/// ([`Show::tree`](crate::table::Show::tree)): a flat table's parent row is
/// already its own share.
const OWN_SHARE: &str = " (other)";

fn own_shares(series: Vec<Series>) -> Vec<Series> {
    let names: Vec<&str> = series.iter().map(|s| s.name.as_str()).collect();
    // A row's parent: the longest other listed name it extends with `:`.
    let parent_of = |name: &str| -> Option<usize> {
        names
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                name.len() > p.len() && name.starts_with(*p) && name[p.len()..].starts_with(':')
            })
            .max_by_key(|(_, p)| p.len())
            .map(|(i, _)| i)
    };
    let parents: Vec<Option<usize>> = names.iter().map(|n| parent_of(n)).collect();
    if parents.iter().all(Option::is_none) {
        return series;
    }
    let mut own: Vec<Series> = series.clone();
    for (child, parent) in parents.iter().enumerate() {
        let Some(parent) = *parent else { continue };
        let kid = &series[child];
        let mine = &mut own[parent];
        for (v, k) in mine.values.iter_mut().zip(&kid.values) {
            *v = sub(*v, *k);
        }
        for (g, k) in mine.goals.iter_mut().zip(&kid.goals) {
            if let (Some(g), Some(k)) = (g.as_mut(), k) {
                *g = sub(*g, *k);
            }
        }
        mine.total = sub(mine.total, kid.total);
    }
    let has_children: Vec<bool> = (0..series.len())
        .map(|i| parents.contains(&Some(i)))
        .collect();
    own.into_iter()
        .zip(has_children)
        .filter_map(|(mut s, parent)| {
            if !parent {
                return Some(s);
            }
            let empty = s.values.iter().all(Dec::is_zero)
                && s.goals.iter().all(|g| g.is_none_or(|g| g.is_zero()));
            if empty {
                return None;
            }
            s.label = format!("{}{OWN_SHARE}", s.label);
            Some(s)
        })
        .collect()
}

fn row_series(row: &Row, name: &str, commodity: &str) -> Series {
    let values = row.series(commodity);
    let total = row
        .total
        .as_ref()
        .map_or_else(|| sum(&values), |c| c.value.get(commodity));
    // A goal in another commodity is no goal for this one; an empty goal
    // (hledger's `0` on a rest day) is a zero goal.
    let goals = row
        .cells
        .iter()
        .map(|c| {
            c.goal
                .as_ref()
                .filter(|g| g.quantities().is_empty() || g.commodities().any(|x| x == commodity))
                .map(|g| g.get(commodity))
        })
        .collect();
    Series {
        name: name.to_string(),
        label: name.to_string(),
        goals,
        values,
        total,
        color: String::new(),
    }
}

fn column_points(table: &DataTable) -> Vec<Point> {
    table
        .columns
        .iter()
        .map(|c| {
            let start = c
                .period
                .as_ref()
                .and_then(|p| p.start.as_deref())
                .and_then(Day::parse);
            let end = c
                .period
                .as_ref()
                .and_then(|p| p.end.as_deref())
                .and_then(Day::parse);
            Point {
                key: start.map_or_else(|| c.label.clone(), Day::iso),
                tick: c.label.clone(),
                label: c.label.clone(),
                start,
                end,
            }
        })
        .collect()
}

/// Register, aregister, print and Reporter's detail tables: one point per
/// date. A register's running total (an aregister's or a ledger's balance)
/// is the level on that date, so the last row of a date wins; print's
/// amounts and open items' open balances add up per date. (A ledger of
/// several accounts runs a balance per account: chart one account, or use a
/// table.)
fn detail_series(table: &DataTable, commodity: &str) -> (Vec<Point>, Vec<Series>, Option<Series>) {
    let column = match table.kind {
        TableKind::Register | TableKind::Aregister | TableKind::Ledger | TableKind::OpenItems => {
            table.columns.len().saturating_sub(1)
        }
        _ => 0,
    };
    let summing = matches!(table.kind, TableKind::Transactions | TableKind::OpenItems);
    let mut points: Vec<Point> = Vec::new();
    let mut values: Vec<Dec> = Vec::new();
    for row in &table.rows {
        let Some(detail) = &row.detail else { continue };
        let Some(day) = Day::parse(&detail.date) else {
            continue;
        };
        let value = row
            .cell(column)
            .map_or_else(Dec::zero, |c| c.value.get(commodity));
        if points.last().and_then(|p| p.start) == Some(day) {
            if let Some(last) = values.last_mut() {
                *last = if summing { add(*last, value) } else { value };
            }
        } else {
            points.push(Point {
                key: day.iso(),
                tick: day.iso(),
                label: day.iso(),
                start: Some(day),
                end: Some(day.plus(1)),
            });
            values.push(value);
        }
    }
    let mut names: Vec<&str> = table.rows.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let name = match names.as_slice() {
        [only] => (*only).to_string(),
        _ => table.row_header.clone(),
    };
    let total = if summing {
        sum(&values)
    } else {
        values.last().copied().unwrap_or_else(Dec::zero)
    };
    let width = values.len();
    let series = Series {
        label: name.clone(),
        name,
        goals: vec![None; width],
        values,
        total,
        color: String::new(),
    };
    let series = if points.is_empty() {
        Vec::new()
    } else {
        vec![series]
    };
    (points, series, None)
}

fn grain_of(points: &[Point]) -> Grain {
    let spans: Option<Vec<(Day, Day)>> = points.iter().map(|p| Some((p.start?, p.end?))).collect();
    let Some(spans) = spans.filter(|s| !s.is_empty()) else {
        return Grain::Other;
    };
    let all = |f: &dyn Fn(Day, Day) -> bool| spans.iter().all(|&(s, e)| f(s, e));
    if all(&|s, e| e.0 - s.0 == 1) {
        Grain::Day
    } else if all(&|s, e| e.0 - s.0 == 7) {
        Grain::Week
    } else if all(&|s, e| s.ymd().2 == 1 && e == s.next_month()) {
        Grain::Month
    } else if all(&|s, e| {
        s.ymd().2 == 1 && (s.ymd().1 - 1) % 3 == 0 && Grain::Quarter.next(s) == Some(e)
    }) {
        Grain::Quarter
    } else if all(&|s, e| s.ymd().1 == 1 && s.ymd().2 == 1 && Grain::Year.next(s) == Some(e)) {
        Grain::Year
    } else {
        Grain::Other
    }
}

/// Short and full labels for dated points.
fn label_points(points: Vec<Point>, grain: Grain) -> Vec<Point> {
    let years: Vec<i64> = points
        .iter()
        .filter_map(|p| p.start.map(|d| d.ymd().0))
        .collect();
    let one_year = years.windows(2).all(|w| w[0] == w[1]);
    points
        .into_iter()
        .map(|mut p| {
            let Some(start) = p.start else { return p };
            let (y, m, d) = start.ymd();
            let mon = month_name(m);
            let (tick, label) = match grain {
                Grain::Day | Grain::Dated => (format!("{mon} {d}"), format!("{mon} {d}, {y}")),
                Grain::Week => (format!("{mon} {d}"), format!("week of {mon} {d}, {y}")),
                Grain::Month if one_year => (mon.to_string(), format!("{mon} {y}")),
                Grain::Month => (
                    format!("{mon} ’{:02}", y.rem_euclid(100)),
                    format!("{mon} {y}"),
                ),
                Grain::Quarter => {
                    let q = format!("Q{} {y}", (m - 1) / 3 + 1);
                    (q.clone(), q)
                }
                Grain::Year => (y.to_string(), y.to_string()),
                Grain::Other => (p.tick.clone(), p.label.clone()),
            };
            p.tick = tick;
            p.label = label;
            p
        })
        .collect()
}

/// Drop the account segments every series shares (`expenses:food`,
/// `expenses:rent` → `food`, `rent`). The full name stays in `name`.
fn share_labels(series: &mut [Series]) {
    let names: Vec<&str> = series.iter().map(|s| s.name.as_str()).collect();
    let labels = short_labels(&names);
    for (s, label) in series.iter_mut().zip(labels) {
        // A tree parent's own share keeps its `(other)` mark.
        let own = s.label.ends_with(OWN_SHARE);
        s.label = if own {
            format!("{label}{OWN_SHARE}")
        } else {
            label
        };
    }
}

/// Names without the leading account segments they all share; unchanged
/// for fewer than two names or nothing shared.
#[must_use]
pub fn short_labels(names: &[&str]) -> Vec<String> {
    let split: Vec<Vec<&str>> = names.iter().map(|n| n.split(':').collect()).collect();
    let shortest = split.iter().map(Vec::len).min().unwrap_or(0);
    let shared = if names.len() < 2 {
        0
    } else {
        (0..shortest.saturating_sub(1))
            .take_while(|&i| split.iter().all(|parts| parts[i] == split[0][i]))
            .count()
    };
    split
        .iter()
        .map(|parts| parts[shared..].join(":"))
        .collect()
}

/// Formats values as the journal writes them, adjusted by `format=`,
/// `precision=` and `unit=`.
#[derive(Debug, Clone)]
pub struct Fmt {
    commodity: String,
    style: AmountStyle,
    format: NumberFormat,
    precision: Option<u32>,
    unit: Option<String>,
}

impl Fmt {
    /// The formatter for `commodity` in `table`.
    #[must_use]
    pub fn new(table: &DataTable, commodity: &str, common: &Common) -> Self {
        let places = table
            .rows
            .iter()
            .flat_map(|r| &r.cells)
            .map(|c| c.value.get(commodity).places)
            .max()
            .unwrap_or(0);
        let style = table
            .styles
            .get(commodity)
            .cloned()
            .unwrap_or_else(|| plain_style(commodity, places));
        Self {
            commodity: commodity.to_string(),
            style,
            format: common.format,
            precision: common.precision,
            unit: common.unit.clone(),
        }
    }

    /// The exact value as plain decimal text (`data-value`).
    #[must_use]
    pub fn plain(value: Dec) -> String {
        plain_decimal(value.normalized())
    }

    /// An exact value as a label (`$1,234.56`, `3.1 mi`, `1h 30m`).
    #[must_use]
    pub fn exact(&self, value: Dec) -> String {
        match self.format {
            NumberFormat::Duration => duration(value),
            NumberFormat::Percent => {
                let places = self.precision.unwrap_or(value.places.min(1));
                format!("{}%", plain_decimal(value.rounded_even(places)))
            }
            NumberFormat::Number => {
                let mut style = self.style.clone();
                let max = match self.precision {
                    Some(p) => {
                        style.precision = p;
                        p
                    }
                    None => MAX_QUANTITY_DECIMALS,
                };
                // A word after the number (`unit=`, else a word commodity
                // such as `visitor`) agrees with it: "1 visitor", "33 visitors".
                // `unit=` replaces the journal's commodity in the label.
                match self.word() {
                    Some(word) => {
                        let number = format_amount("", value, &style, max);
                        format!("{} {}", number.trim(), unit_word(word, value))
                    }
                    None => format_amount(&self.commodity, value, &style, max),
                }
            }
        }
    }

    /// A computed value (a mean, a percentile) at the style's precision.
    #[must_use]
    pub fn approx(&self, value: f64) -> String {
        let places = self.precision.unwrap_or(self.style.precision).min(8);
        let scaled = (value * 10f64.powi(i32::try_from(places).unwrap_or(0))).round();
        // Bounded by the table's own values, which fit an i128.
        #[allow(clippy::cast_possible_truncation)]
        let mantissa = scaled as i128;
        self.exact(Dec::new(mantissa, places))
    }

    /// An axis tick: full under 10,000 and compact (`12K`, `1.5M`) when the
    /// axis reaches it (dataviz), with the commodity where the journal puts it.
    #[must_use]
    pub fn tick(&self, value: f64, step: f64, compact: bool) -> String {
        match self.format {
            NumberFormat::Duration => {
                return format!("{}h", trim_number(value, decimals_for(step)));
            }
            NumberFormat::Percent => {
                return format!("{}%", trim_number(value, decimals_for(step)));
            }
            NumberFormat::Number => {}
        }
        let (scaled, suffix, step) = if compact {
            let a = value.abs().max(step.abs());
            if a >= 1e9 {
                (value / 1e9, "B", step / 1e9)
            } else if a >= 1e6 {
                (value / 1e6, "M", step / 1e6)
            } else if a >= 1e3 {
                (value / 1e3, "K", step / 1e3)
            } else {
                (value, "", step)
            }
        } else {
            (value, "", step)
        };
        let decimals = decimals_for(step).min(4);
        let mut number = format!("{:.*}", decimals, scaled.abs());
        let mark = self.style.decimal_mark.unwrap_or('.');
        if mark != '.' {
            number = number.replace('.', &mark.to_string());
        }
        if suffix.is_empty()
            && let Some(groups) = &self.style.digit_groups
        {
            number = group_digits(&number, mark, groups.mark);
        }
        let sign = if scaled < 0.0 && number.chars().any(|c| c.is_ascii_digit() && c != '0') {
            "-"
        } else {
            ""
        };
        let number = format!("{sign}{number}{suffix}");
        // The same word as the labels (`unit=`, or a word commodity), agreeing
        // with the tick: "1 clone", "20 clones".
        if let Some(word) = self.word() {
            let one = (value.abs() - 1.0).abs() < 1e-9 && suffix.is_empty();
            let count = if one { Dec::new(1, 0) } else { Dec::new(2, 0) };
            return format!("{number} {}", unit_word(word, count));
        }
        if self.commodity.is_empty() {
            return number;
        }
        let space = if self.style.spaced { " " } else { "" };
        match self.style.side {
            CommoditySide::Left => format!("{}{space}{number}", self.commodity),
            CommoditySide::Right => format!("{number}{space}{}", self.commodity),
        }
    }

    /// An Excel number format that writes a value as [`Fmt::exact`] does, at
    /// `places` decimals: the journal's side and spacing, `unit=`'s word, a
    /// percent sign, or hours.
    #[must_use]
    pub fn excel(&self, places: u32) -> String {
        match self.format {
            NumberFormat::Duration => number_format("h", CommoditySide::Right, false, places),
            NumberFormat::Percent => number_format("%", CommoditySide::Right, false, places),
            NumberFormat::Number => match self.word() {
                Some(word) => {
                    let word = unit_word(word, Dec::new(2, 0));
                    number_format(&word, CommoditySide::Right, true, places)
                }
                None => number_format(&self.commodity, self.style.side, self.style.spaced, places),
            },
        }
    }

    /// The decimals a value is written with: `precision=`, else the
    /// commodity's.
    #[must_use]
    pub fn places(&self, value: Dec) -> u32 {
        match (self.format, self.precision) {
            (_, Some(places)) => places,
            (NumberFormat::Number, None) => {
                display_places(value, self.style.precision, MAX_QUANTITY_DECIMALS)
            }
            // Hours and percents aren't written in the commodity's style.
            (NumberFormat::Duration | NumberFormat::Percent, None) => {
                value.normalized().places.min(1)
            }
        }
    }

    /// The word after a number: `unit=`, else a word commodity written
    /// after the amount (`visitor`); `None` for a symbol or code (`$`, `USD`).
    fn word(&self) -> Option<&str> {
        self.unit.as_deref().or_else(|| {
            (self.style.side == CommoditySide::Right && is_word(&self.commodity))
                .then_some(self.commodity.as_str())
        })
    }
}

/// Unit abbreviations that never take an `s` (`3 mi`, `2 kcal`).
const ABBREVIATIONS: &[&str] = &[
    "mi", "km", "m", "cm", "mm", "ft", "in", "yd", "lb", "lbs", "kg", "g", "mg", "oz", "l", "ml",
    "kcal", "cal", "kj", "h", "hr", "hrs", "min", "mins", "s", "sec", "secs", "ms", "pts", "pt",
    "mph", "kph", "bpm", "kwh", "wh", "kw", "w", "gb", "mb", "kb", "tb", "loc",
];

/// Whether `commodity` reads as a word that agrees with its number: letters
/// only, three or more, and not a unit abbreviation (`mi`, `kcal`, `USD` —
/// upper case is a code, not a word).
fn is_word(commodity: &str) -> bool {
    commodity.chars().count() >= 3
        && commodity.chars().all(|c| c.is_alphabetic())
        && commodity.chars().any(char::is_lowercase)
        && !ABBREVIATIONS.contains(&commodity.to_ascii_lowercase().as_str())
}

/// `word` agreeing with `value`: singular for exactly one, else plural
/// (`pluralizer`, the npm `pluralize` rules: `issue`→`issues`,
/// `person`→`people`). Abbreviations and non-words are left alone.
fn unit_word(word: &str, value: Dec) -> String {
    if !word
        .chars()
        .all(|c| c.is_alphabetic() || c == ' ' || c == '-')
        || ABBREVIATIONS.contains(&word.to_ascii_lowercase().as_str())
        || word.chars().count() < 3
    {
        return word.to_string();
    }
    let one = matches!(plain_decimal(value.normalized()).as_str(), "1" | "-1");
    pluralizer::pluralize(word, if one { 1 } else { 2 }, false)
}

/// A quantity outside any table, as words. A symbol goes where money's does
/// (`$12.50`, in the books' `style` when they declare one); any other unit
/// after the number as the books write it, agreeing with it when it is a word
/// (`3.5 mi`, `1 page`), its thousands grouped when the books' are
/// (`8,421 steps`).
pub(crate) fn quantity_text(value: Dec, unit: &str, style: Option<&AmountStyle>) -> String {
    let symbol = plain_style(unit, value.places);
    if symbol.side == CommoditySide::Left {
        return format_amount(unit, value, style.unwrap_or(&symbol), MAX_QUANTITY_DECIMALS);
    }
    let plain = plain_decimal(value);
    let grouped = style.and_then(|style| {
        let groups = style.digit_groups.as_ref()?;
        let mark = style.decimal_mark.unwrap_or('.');
        if groups.sizes[..] != [3] || groups.mark == mark {
            return None;
        }
        let number = plain.replace('.', &mark.to_string());
        let (sign, digits) = match number.strip_prefix('-') {
            Some(digits) => ("-", digits),
            None => ("", number.as_str()),
        };
        Some(format!("{sign}{}", group_digits(digits, mark, groups.mark)))
    });
    let number = grouped.unwrap_or(plain);
    match unit {
        "" => number,
        word if is_word(word) => format!("{number} {}", unit_word(word, value)),
        unit => format!("{number} {unit}"),
    }
}

/// Hours as `1h 30m` (`45m`, `2h`), rounded to the minute.
pub(crate) fn duration(hours: Dec) -> String {
    let minutes = hours
        .mul(Dec::new(60, 0))
        .ok()
        .map_or(0, |m| m.rounded_even(0).mantissa);
    let sign = if minutes < 0 { "-" } else { "" };
    let minutes = minutes.unsigned_abs();
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => format!("{sign}{m}m"),
        (h, 0) => format!("{sign}{h}h"),
        (h, m) => format!("{sign}{h}h {m}m"),
    }
}

fn trim_number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.starts_with('-') && text[1..].chars().all(|c| c == '0' || c == '.') {
        text[1..].to_string()
    } else {
        text
    }
}

/// Group the integer digits of `number` (already with `mark` as its decimal
/// mark) in threes with `group`.
fn group_digits(number: &str, mark: char, group: char) -> String {
    let (whole, fraction) = match number.split_once(mark) {
        Some((w, f)) => (w, Some(f)),
        None => (number, None),
    };
    let digits: Vec<char> = whole.chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(group);
        }
        out.push(*c);
    }
    if let Some(f) = fraction {
        out.push(mark);
        out.push_str(f);
    }
    out
}

/// The style for a commodity hledger reported none for (as the table's own
/// fallback): a one-character symbol on the left, anything else on the right.
fn plain_style(commodity: &str, places: u32) -> AmountStyle {
    let symbol = commodity.chars().count() == 1 && !commodity.chars().all(char::is_alphanumeric);
    AmountStyle {
        side: if symbol {
            CommoditySide::Left
        } else {
            CommoditySide::Right
        },
        spaced: !symbol,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: places,
    }
}

/// One exact quantity of `commodity` (for building test tables and labels).
#[must_use]
pub fn quantity(commodity: &str, value: Dec) -> Quantity {
    Quantity {
        commodity: commodity.to_string(),
        value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(Dec::new(15, 1)), "1h 30m");
        assert_eq!(duration(Dec::new(75, 2)), "45m");
        assert_eq!(duration(Dec::new(2, 0)), "2h");
        assert_eq!(duration(Dec::new(-5, 1)), "-30m");
    }

    #[test]
    fn thousands_are_grouped_as_the_books_group_them() {
        use ledgeline_core::model::DigitGroups;
        let with = |mark, decimal| AmountStyle {
            digit_groups: Some(std::sync::Arc::new(DigitGroups {
                mark,
                sizes: vec![3],
            })),
            decimal_mark: Some(decimal),
            ..plain_style("steps", 0)
        };
        let q = |m, p, style: &AmountStyle| quantity_text(Dec::new(m, p), "steps", Some(style));
        assert_eq!(q(8421, 0, &with(',', '.')), "8,421 steps");
        assert_eq!(q(-123, 0, &with(',', '.')), "-123 steps");
        assert_eq!(q(-12_345_675, 2, &with('.', ',')), "-123.456,75 steps");
        assert_eq!(q(8421, 0, &plain_style("steps", 0)), "8421 steps");
    }

    #[test]
    fn quantities_read_as_words() {
        let q = |m, p, unit| quantity_text(Dec::new(m, p), unit, None);
        assert_eq!(q(35, 1, "mi"), "3.5 mi");
        assert_eq!(q(1, 0, "page"), "1 page");
        assert_eq!(q(2, 0, "page"), "2 pages");
        assert_eq!(q(2, 0, "USD"), "2 USD");
        assert_eq!(q(3, 0, ""), "3");
        assert_eq!(q(-1250, 2, "$"), "$-12.50");
    }

    #[test]
    fn grouping() {
        assert_eq!(group_digits("1234567.5", '.', ','), "1,234,567.5");
        assert_eq!(group_digits("999", '.', ','), "999");
    }

    #[test]
    fn mean_is_exact() {
        let m = mean(&[Dec::new(1, 0), Dec::new(2, 0)]).unwrap();
        assert_eq!(plain_decimal(m), "1.5");
        assert!(mean(&[]).is_none());
    }
}

#[cfg(test)]
mod own_share_tests {
    use super::*;

    fn s(name: &str, values: &[i128]) -> Series {
        Series {
            name: name.to_string(),
            label: name.to_string(),
            values: values.iter().map(|v| Dec::new(*v, 0)).collect(),
            goals: vec![None; values.len()],
            total: Dec::new(values.iter().sum(), 0),
            color: String::new(),
        }
    }

    #[test]
    fn tree_parents_keep_only_their_own_share() {
        let out = own_shares(vec![
            s("expenses", &[300, 40]),
            s("expenses:food", &[100, 10]),
            s("expenses:food:dining", &[60, 0]),
            s("expenses:rent", &[150, 30]),
        ]);
        let got: Vec<(&str, Vec<Dec>)> = out
            .iter()
            .map(|s| (s.label.as_str(), s.values.clone()))
            .collect();
        assert_eq!(
            got,
            [
                ("expenses (other)", vec![Dec::new(50, 0), Dec::new(0, 0)]),
                (
                    "expenses:food (other)",
                    vec![Dec::new(40, 0), Dec::new(10, 0)]
                ),
                (
                    "expenses:food:dining",
                    vec![Dec::new(60, 0), Dec::new(0, 0)]
                ),
                ("expenses:rent", vec![Dec::new(150, 0), Dec::new(30, 0)]),
            ]
        );
        // The shares add back up to the parent: nothing counted twice.
        let first: Dec = sum(&out.iter().map(|s| s.values[0]).collect::<Vec<_>>());
        assert_eq!(first, Dec::new(300, 0));
    }

    #[test]
    fn a_parent_with_no_own_postings_disappears_and_flat_tables_are_untouched() {
        let out = own_shares(vec![s("a", &[3]), s("a:b", &[1]), s("a:c", &[2])]);
        assert_eq!(
            out.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["a:b", "a:c"]
        );
        let flat = vec![s("food", &[1]), s("rent", &[2])];
        assert_eq!(own_shares(flat.clone()), flat);
    }

    #[test]
    fn shortened_labels_keep_the_other_mark() {
        let mut series = own_shares(vec![s("expenses", &[3]), s("expenses:food", &[1])]);
        share_labels(&mut series);
        assert!(
            series[0].label.ends_with(OWN_SHARE),
            "{:?}",
            series[0].label
        );
    }
}
