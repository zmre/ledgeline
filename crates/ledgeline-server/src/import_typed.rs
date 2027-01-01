//! What becomes of an entry that somebody typed, or that a bank sync wrote, when
//! an import has the same one.
//!
//! It is the person's, so an import never changes it unless they say so, and says
//! what it would do first. Without an answer it only gets the id of the new one,
//! and only when the journal has all that the new one moves between the person's
//! own accounts, in this entry or in another one ([`Fit::is_only_an_id`]).
//! Otherwise the new entry is added, and the two are listed.
//!
//! None of its lines is ever taken out, and none for another of the person's
//! accounts is changed. All its ids stay: they are what a later sync knows it by.

use std::collections::{HashMap, HashSet};

use ledgeline_core::Dec;
use ledgeline_core::edit::render_amount;
use ledgeline_core::model::{Journal, Posting, PostingType, Tindex, Transaction};
use ledgeline_core::reconcile::words::date as readable_date;
use ledgeline_core::reimport::ID_TAG;
use ledgeline_core::reports::account_types::AccountType;
use ledgeline_core::view::Classes;

use crate::import_transfers::{
    Around, Join, Known, Line, Moves, Side, There, ids_of, is_like, is_same_amounts, plain_money,
    say_above, take_over, with_id,
};
use crate::qb_journal_api::Classified;

/// How a new entry fits an entry of the person's, if the two are the same.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Fit {
    /// Where the person's entry has a line of the new one.
    placed: Vec<(usize, Line)>,
    /// The ids that the registers of those lines' accounts have the transfers under,
    /// so that a file of one finds them, whatever the person called the entry.
    pub(crate) ids: Vec<String>,
    /// Lines of the new one that are in another entry of the person's.
    pub(crate) elsewhere: Vec<Elsewhere>,
    /// Lines that are in none.
    missing: Vec<usize>,
    /// What becomes of those.
    rest: Rest,
    /// The lines of the new one whose transfer an import wrote as an entry by
    /// itself, which goes: the person's entry has that line, or gets it.
    sides: Vec<usize>,
}

/// Where a line of a new entry is, when that isn't in the entry it is the same as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Elsewhere {
    line: usize,
    pub(crate) index: Tindex,
    place: Line,
    /// The id that entry gets, so that the file of its account finds it.
    pub(crate) id: Option<String>,
}

/// What becomes of lines that the journal has nowhere.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Rest {
    #[default]
    None,
    /// They are written, and this line gets so much less.
    From(Line),
    /// Nothing is written, for this reason.
    Out(String),
}

impl Fit {
    /// Whether the person's entry gets an id and nothing else, and no money of the
    /// new one's is left out.
    pub(crate) fn is_only_an_id(&self) -> bool {
        self.sides.is_empty() && self.rest == Rest::None
    }

    /// The lines of `held`, the person's entry, that are one of the new one's.
    pub(crate) fn lines_in(&self, held: &Transaction) -> impl Iterator<Item = usize> {
        let placed = self.placed.iter();
        placed.filter_map(|(_, line)| line.place_in(held))
    }

    /// The places in `journal` of the other entries that lines of the new one are in.
    pub(crate) fn elsewhere_in(&self, journal: &Journal) -> impl Iterator<Item = usize> {
        let indexes = self.elsewhere.iter().map(|other| other.index);
        indexes.filter_map(|index| crate::import_marks::position_of(journal, index))
    }

    /// Whether a line of the new one is in `entry`, another than the one it is the
    /// same as.
    pub(crate) fn has_elsewhere(&self, entry: &Transaction) -> bool {
        self.elsewhere
            .iter()
            .any(|there| there.index == entry.index)
    }

    /// Whether what this says is in other entries is still there.
    pub(crate) fn is_still_so(&self, journal: &Journal) -> bool {
        self.elsewhere.iter().all(|Elsewhere { index, place, .. }| {
            crate::import_marks::position_of(journal, *index)
                .is_some_and(|at| place.place_in(&journal.transactions[at]).is_some())
        })
    }

    /// What saying that `row` and `held` are the same does, for a person to read.
    pub(crate) fn describe(
        &self,
        row: &Classified,
        held: &Transaction,
        journal: &Journal,
    ) -> String {
        let new = |line: usize| {
            let line = &row.transaction.postings[line];
            format!("{} {}", line.account.0, amounts(line))
        };
        let missing: Vec<String> = self.missing.iter().map(|&line| new(line)).collect();
        let first = match &self.rest {
            Rest::From(line) => self.less(row, held, line).map(|now| {
                let lines = if missing.len() == 1 {
                    "a line"
                } else {
                    "lines"
                };
                format!("Yours gets {lines}, {}, and {now}.", list(&missing))
            }),
            _ => None,
        };
        let first =
            first.unwrap_or_else(|| "Nothing is added, and yours gets the file's id.".to_string());
        let elsewhere = self
            .elsewhere
            .iter()
            .filter_map(|Elsewhere { line, index, .. }| {
                let at = crate::import_marks::position_of(journal, *index)?;
                let entry = &journal.transactions[at];
                Some(format!(
                    "You have {} already, in {} from {}.",
                    new(*line),
                    named(entry),
                    readable_date(&entry.date)
                ))
            });
        let out = match &self.rest {
            Rest::Out(why) => Some(format!("{} isn't written: {why}.", list(&missing))),
            _ => None,
        };
        let sides = sides_of(row).iter();
        let sides = sides.filter(|side| self.sides.contains(&side.line));
        let sides = sides.map(|side| {
            format!(
                "{} from {}, which an import added, goes, because yours has it then.",
                named(&side.entry),
                readable_date(&side.entry.date)
            )
        });
        [first]
            .into_iter()
            .chain(elsewhere)
            .chain(out)
            .chain(sides)
            .collect::<Vec<String>>()
            .join(" ")
    }

    /// What becomes of `line` of `held`, in words.
    fn less(&self, row: &Classified, held: &Transaction, line: &Line) -> Option<String> {
        let was = &held.postings[line.place_in(held)?];
        let mut now = was.clone();
        now.amounts[0].quantity = self.left(row, was)?;
        Some(format!(
            "{} goes from {} to {}",
            was.account.0,
            amounts(was),
            amounts(&now)
        ))
    }

    /// What is left of `line` once the missing lines are written.
    fn left(&self, row: &Classified, line: &Posting) -> Option<Dec> {
        let commodity = &line.amounts.first()?.commodity;
        let of = |line: &Posting| plain_money(line, commodity);
        let missing = self
            .missing
            .iter()
            .map(|&at| of(&row.transaction.postings[at]));
        let mut missing = missing.collect::<Option<Vec<Dec>>>()?.into_iter();
        let left = missing.try_fold(of(line)?, |left, amount| left.sub(amount).ok())?;
        // One that comes to nothing would be replaced by the others, and one that
        // turns round is something else than what the person wrote.
        let is_out = |amount: Dec| amount < Dec::zero();
        (!left.is_zero() && is_out(left) == is_out(of(line)?)).then_some(left)
    }
}

fn named(entry: &Transaction) -> String {
    match entry.description.trim() {
        "" => "an entry with no description".to_string(),
        description => format!("\"{}\"", clip(description)),
    }
}

/// So much of `text` as a sentence has room for.
fn clip(text: &str) -> String {
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn amounts(line: &Posting) -> String {
    let amounts: Vec<String> = line.amounts.iter().map(render_amount).collect();
    amounts.join(", ")
}

fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The lines of a new entry that say what the person's accounts have.
fn own_lines(around: &Around) -> impl Iterator<Item = usize> + '_ {
    let others = around.transfers.iter().copied().chain(around.other_line);
    around.own_line.into_iter().chain(others)
}

/// The entries that `row` is to be written over.
fn sides_of(row: &Classified) -> &[Side] {
    match &row.join {
        Some(Join::Over(sides)) => sides,
        _ => &[],
    }
}

/// What the entries of the journal are compared by.
pub(crate) struct Books<'a> {
    pub(crate) journal: &'a Journal,
    pub(crate) known: &'a Known,
    pub(crate) classes: &'a Classes,
}

impl Books<'_> {
    /// Whether `account` is one of the person's own, which has a balance.
    fn is_own(&self, account: &str) -> bool {
        self.classes.is_type(account, AccountType::Asset)
            || self.classes.is_type(account, AccountType::Liability)
    }

    /// Whether `line` is in the account of `wanted`, or in a part of it.
    fn is_there(&self, line: &Posting, wanted: &Posting) -> bool {
        self.known.is_there(&line.account.0, &wanted.account.0)
    }

    /// How `row`, the new entry at `at`, fits the entry at `position`. `taken` are
    /// the lines of the journal that something else of the file is.
    pub(crate) fn fit(
        &self,
        (at, row): (usize, &Classified),
        position: usize,
        taken: &mut HashSet<(usize, usize)>,
    ) -> Fit {
        let Some(around) = &row.around else {
            return Fit::default();
        };
        let held = &self.journal.transactions[position];
        let mut fit = Fit::default();
        let mut used: HashSet<usize> = HashSet::new();
        let mut in_the_way = None;
        // One that an import wrote by itself has its id, and that goes with it.
        let is_side = |line: usize| sides_of(row).iter().any(|side| side.line == line);
        // The ids that an entry has already, each of which one of the lines has.
        let mut ids_left: HashMap<(Tindex, &Moves), usize> = HashMap::new();
        let mut id_of = |line: usize, entry: &Transaction| {
            let in_books = self.known.there.get(&(at, line))?;
            let id = in_books.id.clone().filter(|_| !is_side(line))?;
            let moves = &in_books.moves;
            let left = ids_left
                .entry((entry.index, moves))
                .or_insert_with(|| moves.ids_in(entry));
            let is_named = *left > 0;
            *left = left.saturating_sub(1);
            (!is_named && !ids_of(entry).contains(&id.as_str())).then_some(id)
        };
        for line in own_lines(around) {
            let wanted = &row.transaction.postings[line];
            if let Some(places) = self.place(held, wanted, &used) {
                if let [only] = places.as_slice() {
                    fit.placed.push((line, Line::of(held, *only)));
                }
                used.extend(places);
                fit.ids.extend(id_of(line, held));
                continue;
            }
            let in_books = self.known.there.get(&(at, line));
            let there: Vec<&There> = in_books
                .iter()
                .flat_map(|in_books| &in_books.places)
                .filter(|there| {
                    let index = self.journal.transactions[there.position].index;
                    there.position != position
                        && !taken.contains(&(there.position, there.line))
                        && !sides_of(row).iter().any(|side| side.entry.index == index)
                })
                .collect();
            if let Some(there) = there.iter().find(|there| there.is_deposit) {
                let entry = &self.journal.transactions[there.position];
                taken.insert((there.position, there.line));
                fit.elsewhere.push(Elsewhere {
                    line,
                    index: entry.index,
                    place: Line::of(entry, there.line),
                    id: id_of(line, entry).filter(|_| there.is_editable()),
                });
                continue;
            }
            in_the_way = in_the_way.or(there.first().map(|there| there.position));
            fit.missing.push(line);
        }
        if !fit.missing.is_empty() {
            let open = held.postings.iter().enumerate();
            let open =
                open.filter(|(at, line)| line.ptype == PostingType::Regular && !used.contains(at));
            let open: Vec<(usize, &Posting)> = open.collect();
            fit.rest = match in_the_way {
                Some(other) => {
                    let other = &self.journal.transactions[other];
                    Rest::Out(format!(
                        "{} from {} has that amount, so it would be there twice",
                        named(other),
                        readable_date(&other.date)
                    ))
                }
                None => self.rest(&fit, row, held, &open),
            };
        }
        let is_written = matches!(fit.rest, Rest::From(_));
        fit.sides = sides_of(row)
            .iter()
            .map(|side| side.line)
            .filter(|line| {
                fit.placed.iter().any(|(at, _)| at == line)
                    || (is_written && fit.missing.contains(line))
            })
            .collect();
        fit
    }

    /// The lines of `held` that are `wanted`: one, or those a person made of it in
    /// parts of its account. None of `used`.
    fn place(
        &self,
        held: &Transaction,
        wanted: &Posting,
        used: &HashSet<usize>,
    ) -> Option<Vec<usize>> {
        let lines = held.postings.iter().enumerate();
        let open: Vec<(usize, &Posting)> = lines
            .filter(|(at, line)| line.ptype == PostingType::Regular && !used.contains(at))
            .collect();
        let same = open.iter().find(|(_, line)| is_like(line, wanted));
        let there = || open.iter().filter(|(_, line)| self.is_there(line, wanted));
        let part = || there().find(|(_, line)| is_same_amounts(&line.amounts, &wanted.amounts));
        if let Some((at, _)) = same.or_else(part) {
            return Some(vec![*at]);
        }
        let commodity = &wanted.amounts.first()?.commodity;
        let sum = there().try_fold(Dec::zero(), |sum, (_, line)| {
            sum.add(plain_money(line, commodity)?).ok()
        });
        let is_all = there().next().is_some() && sum == plain_money(wanted, commodity);
        is_all.then(|| there().map(|(at, _)| *at).collect())
    }

    /// What becomes of the missing lines of `fit`. `open` are the lines of `held`
    /// that are nothing of `row`'s.
    fn rest(
        &self,
        fit: &Fit,
        row: &Classified,
        held: &Transaction,
        open: &[(usize, &Posting)],
    ) -> Rest {
        let words = |line: &Posting| format!("{} {}", line.account.0, amounts(line));
        let own = open.iter().filter(|(_, line)| self.is_own(&line.account.0));
        let own: Vec<String> = own.map(|(_, line)| words(line)).collect();
        match open {
            _ if !own.is_empty() => Rest::Out(format!("yours has {}", list(&own))),
            [(at, line)] if fit.left(row, line).is_some() => Rest::From(Line::of(held, *at)),
            [(_, line)] => Rest::Out(format!("yours has {}", words(line))),
            _ => Rest::Out("nothing says which line of yours it is a part of".to_string()),
        }
    }
}

/// What becomes of an entry somebody typed when a new one is the same.
pub(crate) enum Typed {
    /// It gets the id of the new one.
    Named,
    /// It is written again as this, which takes the place of it and of the sides
    /// that the new one was to go over.
    Written(Box<Classified>),
}

/// `row` as `typed`, an entry somebody typed that is the same, which `fit` was made
/// for. What was typed stays, with every id it has, and `row`'s id and the transfers
/// it goes over are put in it, so that nothing is there twice.
///
/// `None` when `typed` has changed since.
pub(crate) fn as_typed(row: &Classified, typed: &Transaction, fit: &Fit) -> Option<Typed> {
    let Some(around) = &row.around else {
        return Some(Typed::Named);
    };
    let placed = fit.placed.iter();
    let placed = placed.map(|(line, place)| Some((*line, place.place_in(typed)?)));
    let mut places: HashMap<usize, usize> = placed.collect::<Option<_>>()?;
    // What it was joined with before.
    let known = ids_of(typed).first().copied();
    let is_first = known.is_none() || around.transfers.is_empty();
    if fit.is_only_an_id() && is_first {
        return Some(Typed::Named);
    }
    let mut entry = typed.clone();
    if let Rest::From(line) = &fit.rest {
        let at = line.place_in(typed)?;
        entry.postings[at].amounts[0].quantity = fit.left(row, &typed.postings[at])?;
        for &line in &fit.missing {
            places.insert(line, entry.postings.len());
            entry.postings.push(row.transaction.postings[line].clone());
        }
    }
    let sides: Vec<Side> = sides_of(row)
        .iter()
        .filter(|side| fit.sides.contains(&side.line))
        .filter_map(|side| {
            let line = *places.get(&side.line)?;
            Some(Side {
                line,
                ..side.clone()
            })
        })
        .collect();
    if entry == *typed && sides.is_empty() && is_first {
        return Some(Typed::Named);
    }
    // Its own id is the first that an import gave, and those of what is joined with
    // it come after that.
    entry.comment = match known {
        Some(id) => entry
            .comment
            .replacen(id, &format!("{}, {ID_TAG}: {id}", row.id), 1),
        None => with_id(&entry.comment, &row.id),
    };
    for id in &fit.ids {
        entry.comment = with_id(&entry.comment, id);
    }
    let mut flags = vec![None; entry.postings.len()];
    for (line, at) in &places {
        flags[*at] = row.flags.get(*line).copied().flatten();
    }
    let mut written = Classified {
        transaction: entry,
        flags,
        ..row.clone()
    };
    take_over(&mut written, &sides);
    say_above(&mut written.transaction.comment, &sides);
    let own = Side {
        entry: typed.clone(),
        line: 0,
    };
    written.join = Some(Join::Over([own].into_iter().chain(sides).collect()));
    Some(Typed::Written(Box::new(written)))
}
