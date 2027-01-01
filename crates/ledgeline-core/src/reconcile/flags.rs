//! What an import writes for the reconciled marks its source recorded.
//!
//! Most accounts are nearly all reconciled, so the usual case is short: one
//! checkpoint on the day of the account's last reconciled line, and an
//! `outstanding:` tag on each line by then that isn't reconciled. An account
//! that was mostly *not* reconciled is written the other way round: each
//! reconciled line is tagged `reconciled:` and the checkpoint says that only
//! those count (`only-tagged:`). Read back by the rule in
//! [`Checkpoints::on_statement`], both give exactly the source's marks.

use super::checkpoint::{CheckpointSpec, Checkpoints, OwnTag, is_checkpoint, is_on, quantity_in};
use super::{OUTSTANDING, RECONCILED};
use crate::assertions::effective_date;
use crate::decimal::{Dec, DecError};
use crate::edit::{EditOp, upsert_tag};
use crate::model::{AccountName, Commodity, Journal, Posting, Transaction};
use crate::reports::periods::add_days;
use std::collections::{BTreeMap, HashMap, HashSet};

/// An entry of the source, as the journal has it or will have it.
#[derive(Debug, Clone)]
pub struct FlaggedEntry<'a> {
    pub transaction: &'a Transaction,
    /// For each posting of `transaction`: whether the source says it is
    /// reconciled, or `None` for one the source doesn't know.
    pub flags: Vec<Option<bool>>,
    pub place: Place,
}

/// Where a [`FlaggedEntry`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// About to be added.
    New,
    /// Already in the journal, at this place in [`Journal::transactions`].
    /// Only tags can change, and not even those when it isn't `editable`.
    Held {
        position: usize,
        editable: bool,
        /// It is new to the source's side of it: a line of it is the other side
        /// of a transfer that is being imported.
        joined: bool,
    },
    /// About to be written over the entry at this place.
    Replaces { position: usize },
}

/// A tag to set on one posting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineTag {
    /// Which of the entries given to [`plan_flags`].
    pub entry: usize,
    /// Which of its postings.
    pub posting: usize,
    /// [`RECONCILED`] or [`OUTSTANDING`].
    pub name: &'static str,
    /// The statement's date.
    pub date: String,
}

impl LineTag {
    /// The edits that set it on an entry already in the journal. A line that
    /// becomes reconciled is no longer outstanding.
    #[must_use]
    pub fn ops(&self) -> Vec<EditOp> {
        let set = |name: &str, value: Option<&str>| EditOp::SetPostingTag {
            posting: self.posting,
            name: name.to_string(),
            value: value.map(str::to_string),
        };
        let dropped = (self.name == RECONCILED).then(|| set(OUTSTANDING, None));
        dropped
            .into_iter()
            .chain([set(self.name, Some(&self.date))])
            .collect()
    }

    /// Set it on `posting`, which is not in a file yet.
    pub fn apply(&self, posting: &mut Posting) {
        set_tag(posting, self.name, Some(&self.date));
        if self.name == RECONCILED {
            set_tag(posting, OUTSTANDING, None);
        }
    }
}

/// Set (or remove) tag `name` in the comment of a posting that is not in a file
/// yet. Any further comment lines stay.
pub fn set_tag(posting: &mut Posting, name: &str, value: Option<&str>) {
    let (first, rest) = match posting.comment.split_once('\n') {
        Some((first, rest)) => (first, rest),
        None => (posting.comment.as_str(), ""),
    };
    let first = upsert_tag(first, name, value);
    let first = first.trim();
    let comment = if first.is_empty() && rest.is_empty() {
        String::new()
    } else {
        format!("{first}\n{rest}")
    };
    if !posting.tags.is_empty() {
        posting.tags = comment.lines().flat_map(crate::parse::parse_tags).collect();
    }
    posting.comment = comment;
}

/// Why an account's reconciled lines get tags but no checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoCheckpoint {
    /// Several of the source's accounts are this one account here, and a
    /// checkpoint records one statement.
    SeveralSources(Vec<String>),
    /// Units of a security: a checkpoint records money.
    Units,
    /// The account is already reconciled through this date, which is not before
    /// the source's.
    AlreadyReconciled { through: String },
    /// Its balance check could not be shown to pass where it would go.
    CannotPass,
    /// The lines are in the journal already, from an import that didn't record
    /// what was reconciled, and this import adds none. Nothing is written,
    /// unless it is asked to: see [`HeldLines`].
    NotRecorded,
}

/// What to do with an account whose reconciled lines are all in the journal
/// already, and not marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeldLines {
    /// Leave them: importing a file again changes nothing by itself.
    #[default]
    Leave,
    /// Record them as a first import would have.
    Record,
}

/// What an import does with one account's reconciled marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountFlags {
    pub account: AccountName,
    pub commodity: Commodity,
    /// The date of the last line the source says is reconciled.
    pub through: Option<String>,
    /// What is reconciled by then, added up: what the statement of that day
    /// should show.
    pub balance: Option<Dec>,
    /// `None` when a checkpoint is written.
    pub no_checkpoint: Option<NoCheckpoint>,
    /// How many lines are newly recorded as reconciled.
    pub recorded: usize,
    /// How many of those are of entries the journal had already.
    pub recorded_held: usize,
    /// How many lines the source says are reconciled and the journal still
    /// doesn't.
    pub unrecorded: usize,
    /// The first checkpoint whose asserted balance is off once the import has
    /// added lines before it. [`super::Standing::keep`] corrects it.
    pub corrects: Option<Corrected>,
}

/// A checkpoint that an import adds lines before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corrected {
    pub date: String,
    /// See [`super::Checkpoint::computed`].
    pub computed: bool,
}

/// What [`plan_flags`] works out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlagPlan {
    pub tags: Vec<LineTag>,
    pub checkpoints: Vec<CheckpointSpec>,
    /// Each account with something to say, by name.
    pub accounts: Vec<AccountFlags>,
}

/// One posting's amount in one commodity.
struct Line<'a> {
    /// The entry and posting, for a line the source knows of.
    at: Option<(usize, usize)>,
    place: Option<Place>,
    /// The date hledger counts it on.
    date: &'a str,
    /// The date its entry is written under.
    written: &'a str,
    quantity: Dec,
    own: OwnTag,
    flag: Option<bool>,
}

impl Line<'_> {
    fn is_new(&self) -> bool {
        self.place == Some(Place::New)
    }

    fn can_be_tagged(&self) -> bool {
        !matches!(
            self.place,
            None | Some(Place::Held {
                editable: false,
                ..
            })
        )
    }
}

/// How an account's marks are written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A checkpoint; the lines that aren't reconciled are tagged.
    Usual,
    /// A checkpoint for tagged lines only; the lines that are get tagged.
    OnlyTagged,
    /// No checkpoint; the lines that are get tagged.
    TagsOnly,
}

/// Work out how to record which of `entries`' lines are reconciled, in a
/// journal that holds `existing`. Changes nothing itself: the caller writes the
/// tags and the checkpoints in the same save as the entries.
///
/// Each account's last reconciled line dates its checkpoint. After a first
/// import only the lines since the account's newest checkpoint count. An
/// account in `tags_only` gets no checkpoint, for the reason given.
///
/// An entry the source doesn't know is never changed, so when the account holds
/// one in the period, the reconciled lines are tagged instead of the rest.
///
/// # Errors
/// [`DecError`] when a total overflows.
pub fn plan_flags(
    existing: &Journal,
    entries: &[FlaggedEntry<'_>],
    tags_only: &BTreeMap<String, NoCheckpoint>,
) -> Result<FlagPlan, DecError> {
    plan_flags_with(existing, entries, tags_only, HeldLines::Leave)
}

/// [`plan_flags`], and what to do with an account that has nothing new.
///
/// # Errors
/// [`DecError`] when a total overflows.
pub fn plan_flags_with(
    existing: &Journal,
    entries: &[FlaggedEntry<'_>],
    tags_only: &BTreeMap<String, NoCheckpoint>,
    held: HeldLines,
) -> Result<FlagPlan, DecError> {
    let checkpoints = Checkpoints::find(existing);
    let mut groups: BTreeMap<(&str, &str), Group<'_>> = BTreeMap::new();
    for (entry, flagged) in entries.iter().enumerate() {
        for (at, posting) in flagged.transaction.postings.iter().enumerate() {
            let flag = flagged.flags.get(at).copied().flatten();
            for amount in &posting.amounts {
                let group = groups
                    .entry((&posting.account.0, &amount.commodity.0))
                    .or_insert_with(|| Group::new(&posting.account, &amount.commodity));
                group.units |= flag == Some(true) && amount.is_annotated();
                group.lines.push(Line {
                    at: Some((entry, at)),
                    place: Some(flagged.place),
                    date: effective_date(flagged.transaction, posting),
                    written: &flagged.transaction.date,
                    quantity: amount.quantity,
                    own: OwnTag::of(posting),
                    flag,
                });
            }
        }
    }
    // An account nobody reconciled needs nothing, unless Ledgeline did and the
    // import adds lines to a period it closed.
    groups.retain(|_, group| {
        group.lines.iter().any(|line| line.flag == Some(true))
            || checkpoints
                .latest(&group.account.0, group.commodity)
                .is_some()
    });
    if groups.is_empty() {
        return Ok(FlagPlan::default());
    }
    add_unknown_lines(existing, entries, &mut groups)?;

    let mut plan = FlagPlan::default();
    for group in groups.values_mut() {
        group.settle_alike(&checkpoints);
        group.plan(&checkpoints, tags_only, held, &mut plan)?;
    }
    Ok(plan)
}

/// Add the journal's own lines to `groups`: those the source doesn't know of,
/// and what the entries about to be replaced hold.
fn add_unknown_lines<'a>(
    existing: &'a Journal,
    entries: &[FlaggedEntry<'_>],
    groups: &mut BTreeMap<(&str, &str), Group<'a>>,
) -> Result<(), DecError> {
    let mut known = HashSet::new();
    let mut replaced = HashSet::new();
    for flagged in entries {
        match flagged.place {
            Place::New => {}
            Place::Held { position, .. } => {
                known.insert(position);
            }
            Place::Replaces { position } => {
                replaced.insert(position);
            }
        }
    }
    let mut by_account: HashMap<&str, Vec<&mut Group<'a>>> = HashMap::new();
    for ((account, _), group) in groups.iter_mut() {
        by_account.entry(*account).or_default().push(group);
    }
    for (position, txn) in existing.transactions.iter().enumerate() {
        if known.contains(&position) || is_checkpoint(txn) {
            continue;
        }
        for posting in &txn.postings {
            let Some(groups) = by_account.get_mut(posting.account.0.as_str()) else {
                continue;
            };
            for group in groups {
                let quantity = quantity_in(posting, group.commodity)?;
                if quantity.is_zero() {
                    continue;
                }
                let date = effective_date(txn, posting);
                if replaced.contains(&position) {
                    group.replaced.push((date, quantity));
                } else {
                    group.lines.push(Line {
                        at: None,
                        place: None,
                        date,
                        written: &txn.date,
                        quantity,
                        own: OwnTag::of(posting),
                        flag: None,
                    });
                }
            }
        }
    }
    Ok(())
}

/// One account's lines in one commodity.
struct Group<'a> {
    account: &'a AccountName,
    commodity: &'a Commodity,
    lines: Vec<Line<'a>>,
    /// What the entries about to be replaced hold.
    replaced: Vec<(&'a str, Dec)>,
    /// A reconciled line is of a security, at a cost.
    units: bool,
}

impl<'a> Group<'a> {
    fn new(account: &'a AccountName, commodity: &'a Commodity) -> Self {
        Self {
            account,
            commodity,
            lines: Vec::new(),
            replaced: Vec::new(),
            units: false,
        }
    }

    /// Whether the journal says that `line` is reconciled.
    fn is_recorded(&self, line: &Line<'_>, checkpoints: &Checkpoints) -> bool {
        let account = self.account.0.as_str();
        match &line.own {
            OwnTag::Reconciled(_) => true,
            _ if line.is_new() => false,
            own => checkpoints
                .latest(account, self.commodity)
                .is_some_and(|on| {
                    is_on(own, line.date, &on.date, || {
                        let covering = checkpoints.first_from(account, self.commodity, line.date);
                        covering.map(|checkpoint| checkpoint.only_tagged)
                    })
                }),
        }
    }

    /// Among lines of one day and amount that the journal has, give the source's
    /// marks to those that are reconciled already. They can stand in for each other:
    /// two equal transfers can be the other way round in the next file. As many are
    /// reconciled as the source says, so there is nothing to change. A line that the
    /// source says nothing about is another one, which a person typed.
    fn settle_alike(&mut self, checkpoints: &Checkpoints) {
        let mut alike: HashMap<(&str, i128, u32), Vec<usize>> = HashMap::new();
        for (at, line) in self.lines.iter().enumerate() {
            if !line.is_new() {
                let Dec { mantissa, places } = line.quantity.normalized();
                let key = (line.date, mantissa, places);
                alike.entry(key).or_default().push(at);
            }
        }
        for alike in alike.into_values().filter(|at| at.len() > 1) {
            let (said, others): (Vec<usize>, Vec<usize>) = alike
                .into_iter()
                .partition(|&at| self.lines[at].flag == Some(true));
            if said.is_empty() {
                continue;
            }
            let is_recorded = |at: &usize| self.is_recorded(&self.lines[*at], checkpoints);
            let open = said.into_iter().filter(|at| !is_recorded(at));
            let is_known = |at: &usize| self.lines[*at].flag == Some(false);
            let has_it = others.into_iter().filter(is_known).filter(is_recorded);
            for (open, has_it) in open.zip(has_it).collect::<Vec<_>>() {
                self.lines[open].flag = self.lines[has_it].flag.replace(true);
            }
        }
    }

    fn plan(
        &self,
        checkpoints: &Checkpoints,
        tags_only: &BTreeMap<String, NoCheckpoint>,
        held: HeldLines,
        plan: &mut FlagPlan,
    ) -> Result<(), DecError> {
        let account = self.account.0.as_str();
        let covering = |date: &str| {
            checkpoints
                .first_from(account, self.commodity, date)
                .map(|checkpoint| checkpoint.only_tagged)
        };
        let previous = checkpoints
            .latest(account, self.commodity)
            .map(|checkpoint| checkpoint.date.as_str());
        let since = |line: &Line<'_>| previous.is_none_or(|date| line.date > date);

        // What the journal already says is reconciled needs nothing more.
        let recorded = |line: &Line<'_>| self.is_recorded(line, checkpoints);
        let claimed = || self.lines.iter().filter(|line| line.flag == Some(true));
        let pending: Vec<&Line<'_>> = claimed().filter(|line| !recorded(line)).collect();
        let last = claimed().map(|line| line.date).max();
        let late = |line: &Line<'_>| {
            line.is_new() && !since(line) && (line.flag.is_some() || !line.quantity.is_zero())
        };
        // What a person reconciled is the statement's own figure: no line added
        // since was on it, whatever the source says.
        let theirs = checkpoints
            .latest_theirs(account, self.commodity)
            .map(|checkpoint| checkpoint.date.as_str());
        let last_theirs = |date: &str| theirs.filter(|theirs| *theirs >= date);
        let has_record =
            previous.is_some() || self.lines.iter().any(|line| line.own != OwnTag::None);
        let adds = pending.iter().any(|line| match line.place {
            Some(Place::Held {
                editable, joined, ..
            }) => editable && (joined || held == HeldLines::Record),
            _ => true,
        });
        if !adds && (pending.is_empty() || !has_record) {
            if let (false, Some(last)) = (pending.is_empty(), last) {
                let balance =
                    claimed().try_fold(Dec::zero(), |sum, line| sum.add(line.quantity))?;
                plan.accounts.push(AccountFlags {
                    account: self.account.clone(),
                    commodity: self.commodity.clone(),
                    through: Some(last.to_string()),
                    balance: Some(balance),
                    no_checkpoint: Some(NoCheckpoint::NotRecorded),
                    recorded: 0,
                    recorded_held: 0,
                    unrecorded: pending.len(),
                    corrects: None,
                });
                return Ok(());
            }
            if !self.lines.iter().any(late) {
                return Ok(());
            }
        }

        let closes = last.filter(|last| previous.is_none_or(|date| *last > date));
        let in_period =
            |line: &&Line<'_>| since(line) && closes.is_some_and(|closes| line.date <= closes);
        let reason = self.no_checkpoint(tags_only, previous, closes);
        let mode = self.mode(reason.is_some(), &in_period);

        // A line the journal has already seen a statement for goes on the next
        // one: the last checkpoint's figure was right without it.
        let after_previous = previous.map(|date| add_days(date, 1));
        let next = closes.map(str::to_string).or(after_previous);
        let mut tags = Vec::new();
        let mut unrecorded = 0;
        for line in &self.lines {
            // Nothing says that a line without a flag was on a statement that
            // is closed.
            let flag = line.flag.or_else(|| late(line).then_some(false));
            let (Some((entry, posting)), Some(flag)) = (line.at, flag) else {
                continue;
            };
            let tag = if flag {
                if recorded(line)
                    || (mode == Mode::Usual && in_period(&line) && line.own == OwnTag::None)
                {
                    continue;
                }
                let date = if line.is_new() {
                    match last_theirs(line.date) {
                        Some(theirs) if last.is_none_or(|last| last <= theirs) => {
                            Some(add_days(theirs, 1))
                        }
                        _ => last.map(str::to_string),
                    }
                } else {
                    next.clone()
                };
                (RECONCILED, date)
            } else {
                if line.own != OwnTag::None {
                    continue;
                }
                let date = if late(line) {
                    last.or(previous)
                } else if mode == Mode::Usual && in_period(&line) {
                    closes
                } else {
                    None
                };
                (OUTSTANDING, date.map(str::to_string))
            };
            let (name, Some(date)) = tag else { continue };
            if !line.can_be_tagged() {
                unrecorded += usize::from(flag);
                continue;
            }
            tags.push(LineTag {
                entry,
                posting,
                name,
                date,
            });
        }

        let is_held = |line: &&&Line<'_>| matches!(line.place, Some(Place::Held { .. }));
        let held_pending = pending.iter().filter(is_held).count();
        let balance = last
            .map(|on| {
                let only_tagged = mode != Mode::Usual;
                self.total_on(on, &tags, |date| {
                    covering(date).or_else(|| closes.map(|_| only_tagged))
                })
            })
            .transpose()?;
        if let (None, Some(date), Some(statement)) = (&reason, closes, balance) {
            plan.checkpoints.push(CheckpointSpec {
                account: self.account.clone(),
                commodity: self.commodity.clone(),
                date: date.to_string(),
                statement,
                only_tagged: mode == Mode::OnlyTagged,
                inclusive: false,
                computed: true,
            });
        }
        plan.accounts.push(AccountFlags {
            account: self.account.clone(),
            commodity: self.commodity.clone(),
            through: last.map(str::to_string),
            balance,
            no_checkpoint: reason,
            recorded: pending.len() - unrecorded,
            // Only those can be in a file that isn't changed.
            recorded_held: held_pending - unrecorded,
            unrecorded,
            corrects: self.corrected(checkpoints)?,
        });
        plan.tags.append(&mut tags);
        Ok(())
    }

    /// Why this account gets no checkpoint, or `None` when it gets one.
    fn no_checkpoint(
        &self,
        tags_only: &BTreeMap<String, NoCheckpoint>,
        previous: Option<&str>,
        closes: Option<&str>,
    ) -> Option<NoCheckpoint> {
        if let Some(reason) = tags_only.get(&self.account.0) {
            return Some(reason.clone());
        }
        if self.units {
            return Some(NoCheckpoint::Units);
        }
        let Some(closes) = closes else {
            return previous.map(|through| NoCheckpoint::AlreadyReconciled {
                through: through.to_string(),
            });
        };
        // hledger counts it that day, but it is written further down than any
        // entry of that day can be, so a balance there would miss it.
        let below = |line: &Line<'_>| {
            line.date == closes && line.written > closes && !line.quantity.is_zero()
        };
        self.lines
            .iter()
            .any(below)
            .then_some(NoCheckpoint::CannotPass)
    }

    fn mode(&self, tags_only: bool, in_period: &impl Fn(&&Line<'_>) -> bool) -> Mode {
        if tags_only {
            return Mode::TagsOnly;
        }
        let mut reconciled = 0_usize;
        let mut others = 0_usize;
        for line in self.lines.iter().filter(in_period) {
            match line.flag {
                Some(true) => reconciled += 1,
                // Can't be told apart from the reconciled lines by a tag.
                Some(false) if line.own == OwnTag::None && !line.can_be_tagged() => {
                    return Mode::OnlyTagged;
                }
                Some(false) => others += 1,
                None if line.own == OwnTag::None && !line.quantity.is_zero() => {
                    return Mode::OnlyTagged;
                }
                None => {}
            }
        }
        if others > reconciled {
            Mode::OnlyTagged
        } else {
            Mode::Usual
        }
    }

    /// What is on the statement of `on` once `tags` are set, added up.
    fn total_on(
        &self,
        on: &str,
        tags: &[LineTag],
        covering: impl Fn(&str) -> Option<bool>,
    ) -> Result<Dec, DecError> {
        let set: HashMap<(usize, usize), OwnTag> = tags
            .iter()
            .map(|tag| {
                let own = if tag.name == RECONCILED {
                    OwnTag::Reconciled(tag.date.clone())
                } else {
                    OwnTag::Outstanding
                };
                ((tag.entry, tag.posting), own)
            })
            .collect();
        self.lines
            .iter()
            .filter(|line| {
                // It was, by then, though a person's statement may put it on a
                // later one here.
                if line.is_new() && line.flag == Some(true) {
                    return true;
                }
                let own = line.at.and_then(|at| set.get(&at)).unwrap_or(&line.own);
                is_on(own, line.date, on, || covering(line.date))
            })
            .try_fold(Dec::zero(), |sum, line| sum.add(line.quantity))
    }

    /// The first checkpoint of this account whose balance is another once the
    /// import is in. Lines of its own day go below it, so they don't count.
    fn corrected(&self, checkpoints: &Checkpoints) -> Result<Option<Corrected>, DecError> {
        let closed = checkpoints.all().iter().filter(|checkpoint| {
            checkpoint.commodity == *self.commodity
                && super::checkpoint::covers(
                    &checkpoint.account.0,
                    checkpoint.inclusive,
                    &self.account.0,
                )
        });
        for checkpoint in closed {
            let date = checkpoint.date.as_str();
            let added = self
                .lines
                .iter()
                .filter(|line| line.is_new() || matches!(line.place, Some(Place::Replaces { .. })))
                .filter(|line| line.date < date)
                .try_fold(Dec::zero(), |sum, line| sum.add(line.quantity))?;
            let removed = self
                .replaced
                .iter()
                .filter(|(on, _)| *on < date)
                .try_fold(Dec::zero(), |sum, (_, quantity)| sum.add(*quantity))?;
            if added != removed {
                return Ok(Some(Corrected {
                    date: checkpoint.date.clone(),
                    computed: checkpoint.computed,
                }));
            }
        }
        Ok(None)
    }
}
