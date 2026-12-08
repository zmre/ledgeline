//! A [`GridLayout`] as the most compact equivalent `grid-template`.
//!
//! The rules, in order:
//!
//! 1. **Merge identical adjacent tracks.** Two neighbouring columns merge
//!    when every row has the same cell in both (the same area, or both
//!    empty) and their sizes are the same kind: `fr`, `px` and `rem` add up,
//!    two `auto`s stay `auto`. Rows likewise. Twelve `1fr` columns drawn as
//!    3 / 6 / 3 become `3fr 6fr 3fr`.
//! 2. **Drop empty `auto` tracks.** A row (or column) with no area and an
//!    `auto` size has nothing to size it; it goes (at least one track stays).
//! 3. **Reduce `fr`s.** When an axis's `fr` sizes add up to at least 1,
//!    they're divided by their greatest common divisor (`3fr 6fr 3fr` →
//!    `1fr 2fr 1fr`); the shares are the same.
//! 4. **Write it short.** Each row is its string, then its size unless it is
//!    `auto` (the shorthand's default); then ` / ` and the column sizes.
//!    Empty cells are `.`; names are separated by one space.
//!
//! Merging changes how many gaps a span crosses, so "equivalent" means the
//! same areas in the same proportions, which is what the editor draws.

use super::{Gap, GridLayout, Milli, Track};

/// The template for `layout` (rules in the module docs). Always within
/// MD1's grammar: it holds only area strings of names and `.`, numbers with
/// units, `auto`, spaces and one `/`.
#[must_use]
pub fn to_template(layout: &GridLayout) -> String {
    let cells = layout.cells();
    // Empty `auto` tracks first, so the tracks either side can then merge.
    let mut rows: Vec<(Track, Vec<Option<&str>>)> =
        layout.rows().iter().copied().zip(cells).collect();
    drop_empty(&mut rows);
    let mut columns: Vec<(Track, Vec<Option<&str>>)> = (0..layout.columns().len())
        .map(|c| {
            (
                layout.columns()[c],
                rows.iter().map(|(_, row)| row[c]).collect(),
            )
        })
        .collect();
    drop_empty(&mut columns);
    merge(&mut columns);
    // Rows again from the merged columns (merging columns never makes rows
    // differ, and merging rows never makes columns differ: one pass each).
    let mut rows: Vec<(Track, Vec<Option<&str>>)> = rows
        .iter()
        .enumerate()
        .map(|(r, (track, _))| {
            (
                *track,
                columns.iter().map(|(_, column)| column[r]).collect(),
            )
        })
        .collect();
    merge(&mut rows);
    let mut column_tracks: Vec<Track> = columns.iter().map(|(t, _)| *t).collect();
    let mut row_tracks: Vec<Track> = rows.iter().map(|(t, _)| *t).collect();
    reduce_fr(&mut column_tracks);
    reduce_fr(&mut row_tracks);

    let mut out = String::new();
    for ((_, row), track) in rows.iter().zip(&row_tracks) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push('"');
        let names: Vec<&str> = row.iter().map(|cell| cell.unwrap_or(".")).collect();
        out.push_str(&names.join(" "));
        out.push('"');
        if *track != Track::Auto {
            out.push(' ');
            out.push_str(&track.to_string());
        }
    }
    out.push_str(" / ");
    let sizes: Vec<String> = column_tracks.iter().map(Track::to_string).collect();
    out.push_str(&sizes.join(" "));
    out
}

/// A `grid-gap` value: one length when both are the same.
#[must_use]
pub fn gap_text(gap: &Gap) -> String {
    if gap.row == gap.column {
        gap.row.to_string()
    } else {
        format!("{} {}", gap.row, gap.column)
    }
}

/// Merge each track into the one before it while their cells match and
/// their sizes are the same kind.
fn merge(tracks: &mut Vec<(Track, Vec<Option<&str>>)>) {
    let mut out: Vec<(Track, Vec<Option<&str>>)> = Vec::with_capacity(tracks.len());
    for (track, cells) in tracks.drain(..) {
        if let Some((last, last_cells)) = out.last_mut()
            && *last_cells == cells
            && let Some(merged) = last.merged(track)
        {
            *last = merged;
            continue;
        }
        out.push((track, cells));
    }
    *tracks = out;
}

/// Drop tracks with no area and an `auto` size, keeping at least one.
fn drop_empty(rows: &mut Vec<(Track, Vec<Option<&str>>)>) {
    let empty = |(track, cells): &(Track, Vec<Option<&str>>)| {
        *track == Track::Auto && cells.iter().all(Option::is_none)
    };
    if rows.iter().all(empty) {
        rows.truncate(1);
        return;
    }
    rows.retain(|row| !empty(row));
}

/// Divide one axis's `fr` sizes by their greatest common divisor, when they
/// add up to at least 1 (below that, CSS gives them only that share of the
/// free space, so scaling would change the layout) and the result is whole
/// numbers up to [`MAX_REDUCED`] (`1.5fr 3fr` → `1fr 2fr`, but `1.001fr 2fr`
/// stays).
fn reduce_fr(tracks: &mut [Track]) {
    let frs: Vec<u32> = tracks
        .iter()
        .filter_map(|t| match t {
            Track::Fr(n) => Some(n.0),
            _ => None,
        })
        .collect();
    let sum: u64 = frs.iter().map(|n| u64::from(*n)).sum();
    if frs.is_empty() || sum < u64::from(Milli::ONE.0) {
        return;
    }
    let divisor = frs.iter().copied().fold(0, gcd);
    if divisor == 0 || frs.iter().any(|n| n / divisor > MAX_REDUCED) {
        return;
    }
    for track in tracks.iter_mut() {
        if let Track::Fr(n) = track {
            *n = Milli(n.0 / divisor * Milli::ONE.0);
        }
    }
}

/// The largest whole `fr` a reduction may write.
const MAX_REDUCED: u32 = 100;

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}
