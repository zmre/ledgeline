//! Which half of a transfer in one register goes with which in another.
//!
//! Weekly transfers of one amount that take a few days each have a wrong half nearer
//! than their own. If each took the nearest, the first and the last of them would be
//! left over, years apart. So as many as can go together do, and of all the ways to do
//! that it is the one with the fewest days between them. What goes together on one day
//! is settled before this: a half that has its own day is no other's.
//!
//! The best pairs of points on a line never cross, so a table finds them. Two lines of
//! splits can't go together, though, and then crossing can make more pairs of them.
//! What the table leaves is found a place by moving others ([`make_room`]).

/// How many cells of the table one group of equal transfers can fill. More than that
/// are thousands of one amount within days of each other, and then any will do.
const CELLS: usize = 4_000_000;
/// How many pairs are looked at to make room for the lines of splits in one group.
/// Beyond that some stay apart, and the balances of their accounts say so.
const LOOKS: usize = 5_000_000;

use std::collections::VecDeque;

/// One half of a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Half {
    pub day: i64,
    /// It is a line of a split that says more. Two of these are two transfers.
    pub is_line: bool,
}

impl Half {
    fn goes_with(self, other: Self, days: i64) -> bool {
        (self.day - other.day).abs() <= days && !(self.is_line && other.is_line)
    }
}

/// How good some pairs are: how many there are, then how few days are between them,
/// then how many are with a split, which says more.
type Worth = (usize, i64, usize);

/// What the best pairs are worth of the halves before this one in the first register
/// and those before `from`, `from + 1` … in the second. What is beyond the last is no
/// better, since nothing so far reaches it.
struct Row {
    from: usize,
    worth: Vec<Worth>,
}

impl Row {
    fn at(&self, second: usize) -> Worth {
        let last = self.worth.len() - 1;
        self.worth[(second - self.from).min(last)]
    }
}

/// Which of `first` goes with which of `second`, no more than `days` apart. Both are
/// in order of their days.
pub fn pairs(first: &[Half], second: &[Half], days: i64) -> Vec<(usize, usize)> {
    let mut windows = Vec::with_capacity(first.len());
    let (mut from, mut to) = (0, 0);
    for half in first {
        while second.get(from).is_some_and(|s| s.day < half.day - days) {
            from += 1;
        }
        while second.get(to).is_some_and(|s| s.day <= half.day + days) {
            to += 1;
        }
        windows.push((from, to));
    }
    let cells: usize = windows.iter().map(|(from, to)| to - from + 1).sum();
    let found = match cells > CELLS {
        true => in_turn(first, second, days),
        false => in_order(first, second, &windows, days),
    };
    let has_lines = |halves: &[Half]| halves.iter().any(|half| half.is_line);
    if has_lines(first) && has_lines(second) {
        make_room(first, second, &windows, days, found)
    } else {
        found
    }
}

/// What of the second register is near enough for each of the first.
type Window = (usize, usize);

/// The best pairs of which no two cross.
fn in_order(first: &[Half], second: &[Half], windows: &[Window], days: i64) -> Vec<(usize, usize)> {
    let mut rows = vec![Row {
        from: 0,
        worth: vec![(0, 0, 0)],
    }];
    for (half, &(from, to)) in first.iter().zip(windows) {
        let above = &rows[rows.len() - 1];
        let mut worth: Vec<Worth> = Vec::with_capacity(to - from + 1);
        worth.push(above.at(from));
        for at in from..to {
            let without = above.at(at + 1).max(worth[at - from]);
            let other = second[at];
            worth.push(if half.goes_with(other, days) {
                let (count, near, lines) = above.at(at);
                let apart = (half.day - other.day).abs();
                let has_line = usize::from(half.is_line || other.is_line);
                without.max((count + 1, near - apart, lines + has_line))
            } else {
                without
            });
        }
        rows.push(Row { from, worth });
    }

    // Back from the end, along what each cell came from.
    let mut found = Vec::new();
    let mut left = second.len();
    for at in (1..rows.len()).rev() {
        let (row, above) = (&rows[at], &rows[at - 1]);
        left = left.min(row.from + row.worth.len() - 1);
        let worth = row.at(left);
        if worth == above.at(left) {
            continue;
        }
        while left > row.from && row.at(left - 1) == worth {
            left -= 1;
        }
        left -= 1;
        found.push((at - 1, left));
    }
    found.reverse();
    found
}

/// `found`, with all that can still get a place when others take another one.
fn make_room(
    first: &[Half],
    second: &[Half],
    windows: &[Window],
    days: i64,
    found: Vec<(usize, usize)>,
) -> Vec<(usize, usize)> {
    let mut place_of: Vec<Option<usize>> = vec![None; first.len()];
    let mut held_by: Vec<Option<usize>> = vec![None; second.len()];
    for (a, b) in found {
        (place_of[a], held_by[b]) = (Some(b), Some(a));
    }
    // From whom each place was seen, and in which search.
    let mut seen: Vec<(usize, usize)> = vec![(0, 0); second.len()];
    let mut looks = 0;
    for start in 0..first.len() {
        if place_of[start].is_some() {
            continue;
        }
        let search = start + 1;
        let mut waiting = VecDeque::from([start]);
        let mut free = None;
        'search: while let Some(a) = waiting.pop_front() {
            let (from, to) = windows[a];
            looks += to - from;
            for b in from..to {
                if seen[b].0 == search || !first[a].goes_with(second[b], days) {
                    continue;
                }
                seen[b] = (search, a);
                match held_by[b] {
                    Some(holder) => waiting.push_back(holder),
                    None => {
                        free = Some(b);
                        break 'search;
                    }
                }
            }
        }
        // Each takes the place it saw, and the one that had that takes the next.
        while let Some(b) = free {
            let a = seen[b].1;
            held_by[b] = Some(a);
            free = place_of[a].replace(b);
        }
        if looks > LOOKS {
            break;
        }
    }
    let found = place_of.into_iter().enumerate();
    found.filter_map(|(a, b)| Some((a, b?))).collect()
}

/// The same number of pairs, or nearly, whichever they are: each with the first that
/// is left.
fn in_turn(first: &[Half], second: &[Half], days: i64) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let (mut a, mut b) = (0, 0);
    while let (Some(one), Some(other)) = (first.get(a), second.get(b)) {
        if one.goes_with(*other, days) {
            found.push((a, b));
            a += 1;
            b += 1;
        } else if one.day <= other.day {
            a += 1;
        } else {
            b += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    fn halves(days: &[i64]) -> Vec<Half> {
        let half = |day: &i64| Half {
            day: *day,
            is_line: false,
        };
        days.iter().map(half).collect()
    }

    #[test]
    fn regular_transfers_that_take_days_all_go_together() {
        for (step, lag) in [(7, 4), (7, 6), (7, 7), (7, 8), (14, 13), (14, 14), (1, 14)] {
            let sent: Vec<i64> = (0..1300).map(|at| at * step).collect();
            let came: Vec<i64> = sent.iter().map(|day| day + lag).collect();
            let found = pairs(&halves(&sent), &halves(&came), 14);
            let own: Vec<(usize, usize)> = (0..1300).map(|at| (at, at)).collect();
            assert_eq!(found, own, "every {step} days, {lag} later");
        }
    }

    #[test]
    fn as_many_at_once_as_are_there() {
        let (first, second) = (halves(&[3; 5000]), halves(&[4; 5000]));
        assert_eq!(pairs(&first, &second, 14).len(), 5000);
    }

    /// The best there is, by trying them all.
    fn best(first: &[Half], second: &[Half], days: i64) -> (usize, i64) {
        let Some((half, rest)) = first.split_first() else {
            return (0, 0);
        };
        let without = best(rest, second, days);
        let others = second.iter().enumerate();
        let others = others.filter(|(_, other)| half.goes_with(**other, days));
        let with = others.map(|(at, other)| {
            let mut left = second.to_vec();
            left.remove(at);
            let (count, near) = best(rest, &left, days);
            (count + 1, near - (half.day - other.day).abs())
        });
        with.fold(without, Ord::max)
    }

    proptest! {
        #[test]
        fn no_other_pairs_are_better(
            mut first in proptest::collection::vec(0_i64..30, 0..7),
            mut second in proptest::collection::vec(0_i64..30, 0..7),
        ) {
            first.sort_unstable();
            second.sort_unstable();
            let (first, second) = (halves(&first), halves(&second));
            let found = pairs(&first, &second, 6);
            let near: i64 = found.iter().map(|(a, b)| -(first[*a].day - second[*b].day).abs()).sum();
            prop_assert_eq!((found.len(), near), best(&first, &second, 6));
            prop_assert!(found.windows(2).all(|two| two[0].0 < two[1].0 && two[0].1 < two[1].1));
            // Every one can go together, so taking them in turn finds as many.
            prop_assert_eq!(in_turn(&first, &second, 6).len(), found.len());
        }

        /// Two lines of splits can't go together, and still as many do as can.
        #[test]
        fn lines_never_go_together_and_no_more_can(
            mut first in proptest::collection::vec((0_i64..20, any::<bool>()), 0..7),
            mut second in proptest::collection::vec((0_i64..20, any::<bool>()), 0..7),
        ) {
            first.sort_unstable();
            second.sort_unstable();
            let of = |all: &[(i64, bool)]| -> Vec<Half> {
                all.iter().map(|&(day, is_line)| Half { day, is_line }).collect()
            };
            let (first, second) = (of(&first), of(&second));
            let found = pairs(&first, &second, 6);
            for (a, b) in &found {
                prop_assert!(first[*a].goes_with(second[*b], 6));
            }
            let places: HashSet<usize> = found.iter().map(|(_, b)| *b).collect();
            prop_assert_eq!(places.len(), found.len());
            prop_assert_eq!(found.len(), best(&first, &second, 6).0);
        }
    }
}
