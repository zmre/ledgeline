//! Which section goes in which area (MD1): MBR gives the template's named
//! areas to the sections in the order each name first appears, and a
//! section's `--- {area=x}` puts it in `x` instead (taking `x` out of that
//! order). A section left over when the names run out is placed
//! automatically, after the areas.
//!
//! The editor writes `{area=…}` only where that order would put a section
//! in the wrong place ([`explicit_areas`]), and `{area=auto}` for a section
//! that should be placed automatically while names are still left (CSS
//! `grid-area: auto`; the editor never names an area `auto`).

use super::Undrawable;

/// The `area=` value that places a section automatically.
pub const AUTO: &str = "auto";

/// What MBR gives each section: its own `area=` (`explicit[i]`, a valid
/// name) or the next of the template's names (`template_areas`, in
/// first-appearance order) not claimed by any `area=`; `None` once they
/// run out. `Some("auto")` comes back as `None` (auto-placed).
#[must_use]
pub fn mbr_areas(template_areas: &[String], explicit: &[Option<String>]) -> Vec<Option<String>> {
    let claimed: Vec<&String> = explicit.iter().flatten().collect();
    let mut queue = template_areas.iter().filter(|area| !claimed.contains(area));
    explicit
        .iter()
        .map(|own| match own {
            Some(own) if own == AUTO => None,
            Some(own) => Some(own.clone()),
            None => queue.next().cloned(),
        })
        .collect()
}

/// The fewest `area=` attributes that make MBR give section `i` the area
/// `wanted[i]` (`None`: placed automatically after the areas), with
/// `template_areas` in first-appearance order. `Some(name)` in the result
/// is an `{area=name}` to write ([`AUTO`] for "placed automatically");
/// `None` is no `area=` at all.
///
/// How: sections without `area=` take the unclaimed names in order, so
/// those left implicit must want an increasing run of names that comes
/// before every name nobody wants (an empty area would otherwise take the
/// next section), and a section wanting no area may stay implicit only
/// once the names have run out. Among the choices that satisfy that, the
/// one leaving the most sections implicit wins (the longest increasing
/// run, traded against the auto-placed sections after it).
///
/// # Errors
/// [`Undrawable`] when a wanted name isn't in the template or two sections
/// want the same area.
pub fn explicit_areas(
    template_areas: &[String],
    wanted: &[Option<String>],
) -> Result<Vec<Option<String>>, Undrawable> {
    let index_of = |name: &str| template_areas.iter().position(|a| a == name);
    let mut positions: Vec<Option<usize>> = Vec::with_capacity(wanted.len());
    for (i, want) in wanted.iter().enumerate() {
        let Some(name) = want else {
            positions.push(None);
            continue;
        };
        let Some(at) = index_of(name) else {
            return Err(Undrawable::new(format!(
                "section {} is in area `{name}`, which the layout doesn't have",
                i + 1
            )));
        };
        if wanted[..i].iter().flatten().any(|w| w == name) {
            return Err(Undrawable::new(format!(
                "two sections are in area `{name}`"
            )));
        }
        positions.push(Some(at));
    }
    // The first name nobody wants: an implicit section must want a name
    // before it.
    let first_unwanted = (0..template_areas.len())
        .find(|at| !positions.contains(&Some(*at)))
        .unwrap_or(usize::MAX);
    let candidate = |i: usize| positions[i].filter(|&at| at < first_unwanted);

    // chain[i]: the longest increasing run of candidates ending at i, and
    // the section before i in it.
    let n = wanted.len();
    let mut chain: Vec<(usize, Option<usize>)> = vec![(0, None); n];
    for i in 0..n {
        let Some(at) = candidate(i) else { continue };
        let mut best = (1, None);
        for (j, (length, _)) in chain.iter().enumerate().take(i) {
            if let Some(before) = candidate(j)
                && before < at
                && length + 1 > best.0
            {
                best = (length + 1, Some(j));
            }
        }
        chain[i] = best;
    }
    // Implicit sections wanting no area: only after the run ends, and only
    // when every name is wanted (else an empty area takes them).
    let autos_from = |p: usize| {
        if first_unwanted == usize::MAX {
            wanted[p..].iter().filter(|w| w.is_none()).count()
        } else {
            0
        }
    };
    // The run ending at `last` (or none), whichever leaves the most
    // sections implicit; ties keep the longer run.
    let mut best_end: Option<usize> = None;
    let mut best_score = autos_from(0);
    for (i, (length, _)) in chain.iter().enumerate() {
        if *length == 0 {
            continue;
        }
        let score = length + autos_from(i + 1);
        if score > best_score
            || (score == best_score && best_end.is_none_or(|b| chain[b].0 < *length))
        {
            best_score = score;
            best_end = Some(i);
        }
    }
    let mut implicit = vec![false; n];
    let mut at = best_end;
    while let Some(i) = at {
        implicit[i] = true;
        at = chain[i].1;
    }
    let run_end = best_end.map_or(0, |i| i + 1);
    let tail_auto = first_unwanted == usize::MAX;
    Ok(wanted
        .iter()
        .enumerate()
        .map(|(i, want)| match want {
            Some(_) if implicit[i] => None,
            Some(name) => Some(name.clone()),
            None if tail_auto && i >= run_end => None,
            None => Some(AUTO.to_string()),
        })
        .collect())
}
