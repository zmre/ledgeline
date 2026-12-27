//! Goals are hledger budgets: a tracker's goal is a `~` rule's
//! posting to its account, `~ weekly  (fitness:run)  20 mi`, so `hledger bal
//! --budget` reads the same goal Reporter shows. `~ every weekday` makes
//! weekends rest days.
//!
//! Plain intervals (daily … yearly) are written through core's
//! [`periodic`] document, exactly as Ledgeline's budget editor writes them.
//! `every weekday` is a period `periodic` won't rewrite a header for, so its
//! goals are added as a new block, and set or removed by splicing the one
//! amount or line; the whole journal is re-parsed either way and the goal
//! must read back as asked.
//!
//! A level's `target:` tag has no hledger form (a budget is a flow per
//! period, not a level to reach); [`Goals::target`] carries it with a note
//! saying so.
//!
//! A tracker may have goals of several periods, but hledger adds every
//! rule's goal for an account (`~ weekly 25 mi` and `~ monthly 90 mi` give
//! December a 190 mi budget), so [`Goals::warning`] and
//! [`GoalWritten::warning`] say so; nothing is refused.
//!
//! A new goal goes into the file holding the tracker's other goals, else
//! the first file holding any `~` rule, else the main journal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::edit::{JournalEditor, render_amount};
use ledgeline_core::model::{Journal, PeriodExpr, PeriodicTransaction};
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::periodic::{self, GoalRequest, PeriodicDoc};
use ledgeline_core::vault::{Vault, VaultError, VaultPath};

use super::TrackError;
use super::entry::{Outside, amount_in};
use super::model::{Kind, Tracker, Trackers};

/// How often a goal recurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalPeriod {
    /// `daily`, `weekly`, `monthly`, `quarterly`, `yearly`.
    Every(PeriodExpr),
    /// `every weekday` (Monday to Friday: weekends are rest days).
    Weekdays,
}

impl GoalPeriod {
    /// The period expression as written after `~`.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Every(PeriodExpr::Daily) => "daily",
            Self::Every(PeriodExpr::Weekly) => "weekly",
            Self::Every(PeriodExpr::Monthly) => "monthly",
            Self::Every(PeriodExpr::Quarterly) => "quarterly",
            Self::Every(PeriodExpr::Yearly) => "yearly",
            Self::Weekdays => "every weekday",
        }
    }

    /// One of [`Self::words`] (any case).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        [
            Self::Every(PeriodExpr::Daily),
            Self::Every(PeriodExpr::Weekly),
            Self::Every(PeriodExpr::Monthly),
            Self::Every(PeriodExpr::Quarterly),
            Self::Every(PeriodExpr::Yearly),
            Self::Weekdays,
        ]
        .into_iter()
        .find(|p| p.words().eq_ignore_ascii_case(text))
    }

    /// The period of a `~` rule, when it is one of these.
    #[must_use]
    pub fn of(rule: &PeriodicTransaction) -> Option<Self> {
        match rule.period.interval() {
            Some(expr) => Some(Self::Every(expr)),
            None => is_weekdays(&rule.period.raw).then_some(Self::Weekdays),
        }
    }

    /// How often a `~` rule recurs, whatever its `from` and `to`: for showing
    /// a goal. Editing asks [`Self::of`], since a word alone would drop the
    /// dates.
    #[must_use]
    pub fn recurring(rule: &PeriodicTransaction) -> Option<Self> {
        rule.period
            .bounded_interval()
            .map(Self::Every)
            .or_else(|| {
                let words = rule.period.interval_words()?;
                is_weekdays(&words).then_some(Self::Weekdays)
            })
            .or_else(|| Self::of(rule))
    }
}

fn is_weekdays(raw: &str) -> bool {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .eq_ignore_ascii_case("every weekday")
}

/// One goal: a `~` rule's posting to the tracker's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    /// The period expression as written.
    pub period_text: String,
    /// The period, when Reporter can write it back.
    pub period: Option<GoalPeriod>,
    /// How often it recurs, its dates aside ([`GoalPeriod::recurring`]).
    pub recurring: Option<GoalPeriod>,
    /// The first day it applies (ISO), when the rule has a `from`.
    pub from: Option<String>,
    /// The day it stops applying (ISO, exclusive), when the rule has a `to`.
    pub to: Option<String>,
    /// The rule's description (what `--budget=DESCPAT` matches).
    pub description: String,
    /// The goal per period.
    pub amount: Dec,
    /// Its commodity (`None` for a bare number).
    pub unit: Option<String>,
    /// The file it is written in (the parser's key).
    pub source_file: PathBuf,
}

impl Goal {
    /// Whether the goal applies in the period `[start, end)` (ISO dates).
    #[must_use]
    pub fn applies(&self, start: &str, end: &str) -> bool {
        self.from.as_deref().is_none_or(|from| from < end)
            && self.to.as_deref().is_none_or(|to| start < to)
    }

    /// Whether some day has both goals.
    fn overlaps(&self, other: &Self) -> bool {
        let meets = |from: &Option<String>, to: &Option<String>| match (from, to) {
            (Some(from), Some(to)) => from < to,
            _ => true,
        };
        meets(&self.from, &other.to) && meets(&other.from, &self.to)
    }
}

/// A level's `target:` and why it isn't a budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetNote {
    /// The target.
    pub value: Dec,
    /// Why hledger can't express it.
    pub note: &'static str,
}

/// What hledger can't do with a level's target.
pub const TARGET_NOTE: &str = "hledger has no form for a level to reach (a budget is an amount per \
     period), so Reporter reads `target:` itself; `hledger bal --budget` won't show it";

/// A tracker's goals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Goals {
    /// Its budget goals, in file order.
    pub budgets: Vec<Goal>,
    /// A level's `target:`, which is not a budget.
    pub target: Option<TargetNote>,
    /// Said when the tracker has more than one budget goal: hledger adds
    /// every rule's goal for an account ([`stacking_warning`]).
    pub warning: Option<String>,
}

/// `tracker`'s goals in `journal`.
#[must_use]
pub fn goals(journal: &Journal, tracker: &Tracker) -> Goals {
    let budgets: Vec<Goal> = journal
        .periodic_transactions
        .iter()
        .flat_map(|rule| {
            rule.postings
                .iter()
                .filter(|p| p.account.0 == tracker.account)
                .filter_map(move |p| {
                    let amount = p.amounts.first()?;
                    Some(Goal {
                        period_text: rule.period.raw.clone(),
                        period: GoalPeriod::of(rule),
                        recurring: GoalPeriod::recurring(rule),
                        from: rule.period.start.clone(),
                        to: rule.period.end.clone(),
                        description: rule.description.clone(),
                        amount: amount.quantity,
                        unit: Some(amount.commodity.0.clone()).filter(|c| !c.is_empty()),
                        source_file: rule.source_file.clone(),
                    })
                })
        })
        .collect();
    let target = (tracker.kind == Kind::Level)
        .then_some(tracker.target)
        .flatten()
        .map(|value| TargetNote {
            value,
            note: TARGET_NOTE,
        });
    let warning = stacking_warning(&tracker.account, &budgets);
    Goals {
        budgets,
        target,
        warning,
    }
}

/// What [`set_goal`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalWritten {
    /// The file written (or that would have been).
    pub file: VaultPath,
    /// Whether anything changed.
    pub changed: bool,
    /// The tracker's [`Goals::warning`] after the edit (a second period's
    /// goal is written, and said to stack).
    pub warning: Option<String>,
}

/// Set `tracker`'s goal for `period` to `quantity` (in the tracker's unit),
/// or remove it (`None`). A goal of that period already in the books is
/// changed where it is; a new one is added (see the [module docs](self) for
/// which file).
///
/// # Errors
/// [`TrackError::Unknown`]/[`TrackError::Ambiguous`]; [`TrackError::Invalid`]
/// when the rule can't be edited here (a locked `~` block) or the goal would
/// not read back; [`TrackError::Outside`]; [`TrackError::Changed`];
/// [`TrackError::Write`]. Nothing is written on any error.
pub fn set_goal(
    vault: Arc<dyn Vault>,
    main: &VaultPath,
    tracker: &str,
    period: GoalPeriod,
    quantity: Option<Dec>,
    outside: Outside,
) -> Result<GoalWritten, TrackError> {
    let mut editor = JournalEditor::open_in(Arc::clone(&vault), main.clone())?;
    let tracker = Trackers::read(editor.journal()).find(tracker)?.clone();
    let journal = Arc::clone(editor.journal());
    let existing = journal
        .periodic_transactions
        .iter()
        .find(|rule| {
            GoalPeriod::of(rule) == Some(period)
                && rule.postings.iter().any(|p| p.account.0 == tracker.account)
        })
        .map(|rule| rule.source_file.clone());
    let other = journal
        .periodic_transactions
        .iter()
        .filter(|rule| GoalPeriod::of(rule) == Some(period))
        .flat_map(|rule| &rule.postings)
        .find(|p| p.account.0 == tracker.account)
        .and_then(|p| p.amounts.first())
        .filter(|a| !tracker.counts_in(&a.commodity.0));
    if let (Some(other), Some(_)) = (other, quantity) {
        return Err(TrackError::Invalid(format!(
            "the {} goal for {} is written as {}, not in {}; change it in the file, or remove it \
             first",
            period.words(),
            tracker.account,
            render_amount(other),
            tracker.unit.as_deref().unwrap_or("plain numbers"),
        )));
    }
    let key = match (&existing, quantity) {
        (Some(key), _) => key.clone(),
        (None, None) => {
            return Ok(GoalWritten {
                file: editor.main().clone(),
                changed: false,
                warning: goals(&journal, &tracker).warning,
            });
        }
        (None, Some(_)) => goal_file(&journal, &tracker, &editor),
    };
    let file = editor
        .source_path(&key)
        .ok_or_else(|| TrackError::Journal("the goal's file is not readable".to_string()))?;
    if outside == Outside::Refuse && editor.is_outside_folder(&file) {
        return Err(TrackError::Outside(file.to_string()));
    }
    let text = editor.source_text(&file)?;
    let revision = editor
        .file_revision(&file)
        .cloned()
        .ok_or(TrackError::Changed)?;
    let rules: Vec<PeriodicTransaction> = journal
        .periodic_transactions
        .iter()
        .filter(|rule| rule.source_file == key)
        .cloned()
        .collect();
    let doc = PeriodicDoc::parse(&text);
    if doc.blocks().len() != rules.len() {
        return Err(TrackError::Changed);
    }
    let amount = quantity.map(|q| amount_in(&journal, tracker.unit.as_deref(), q));
    // (block, line) of the existing goal in this file.
    let line = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| GoalPeriod::of(rule) == Some(period))
        .find_map(|(block, rule)| {
            let at = rule
                .postings
                .iter()
                .position(|p| p.account.0 == tracker.account)?;
            doc.blocks().get(block)?.lines.get(at).copied()
        });
    let new_text = match (period, line, &amount) {
        (GoalPeriod::Every(expr), line, amount) => {
            let request = match (line, amount) {
                (Some(index), Some(amount)) => GoalRequest::Set {
                    index,
                    quantity: amount.quantity,
                },
                (Some(index), None) => GoalRequest::Remove { index },
                (None, Some(amount)) => GoalRequest::AddBlock {
                    period: expr,
                    description: String::new(),
                    account: tracker.account.clone(),
                    amount: amount.clone(),
                },
                (None, None) => return Err(TrackError::Changed),
            };
            let plan = periodic::plan(&doc, &rules, &request).map_err(periodic_error)?;
            let new_text = doc.apply(&plan).map_err(periodic_error)?;
            doc.verify(&plan, &new_text).map_err(periodic_error)?;
            new_text
        }
        (GoalPeriod::Weekdays, line, amount) => {
            weekday_edit(&doc, line, amount.as_ref(), &tracker)?
        }
    };
    if new_text == text {
        return Ok(GoalWritten {
            file,
            changed: false,
            warning: goals(&journal, &tracker).warning,
        });
    }
    let after = confirm(
        &*vault, main, &file, &key, &new_text, &tracker, period, quantity,
    )?;
    vault
        .replace(&file, new_text.as_bytes(), &revision)
        .map_err(|error| match error {
            VaultError::Changed { .. } => TrackError::Changed,
            other => TrackError::Write {
                path: file.to_string(),
                message: std::io::Error::from(other.kind()).to_string(),
            },
        })?;
    Ok(GoalWritten {
        file,
        changed: true,
        warning: goals(&after, &tracker).warning,
    })
}

/// The file a tracker's new goal goes into: the one holding its other
/// goals, else the first holding any `~` rule, else the main journal.
fn goal_file(journal: &Journal, tracker: &Tracker, editor: &JournalEditor) -> PathBuf {
    let own = journal
        .periodic_transactions
        .iter()
        .find(|rule| rule.postings.iter().any(|p| p.account.0 == tracker.account));
    own.or_else(|| journal.periodic_transactions.first())
        .map(|rule| rule.source_file.clone())
        .filter(|key| editor.source_path(key).is_some())
        // The main file is the first source.
        .or_else(|| journal.source_files.first().cloned())
        .unwrap_or_default()
}

/// An `every weekday` goal set, removed or added as text.
fn weekday_edit(
    doc: &PeriodicDoc,
    line: Option<usize>,
    amount: Option<&ledgeline_core::model::Amount>,
    tracker: &Tracker,
) -> Result<String, TrackError> {
    let text = doc.text();
    let splice = |span: std::ops::Range<usize>, with: &str| {
        format!("{}{with}{}", &text[..span.start], &text[span.end..])
    };
    match (line.and_then(|at| doc.lines().get(at)), amount) {
        (Some(goal), Some(amount)) => {
            if goal.amount_span.is_empty() {
                return Err(TrackError::Invalid(
                    "that goal has no written amount to change".to_string(),
                ));
            }
            Ok(splice(goal.amount_span.clone(), &render_amount(amount)))
        }
        (Some(goal), None) => {
            let block = &doc.blocks()[goal.block];
            let span = if block.lines.len() == 1 {
                block.full.clone()
            } else {
                goal.full.clone()
            };
            Ok(splice(span, ""))
        }
        (None, Some(amount)) => {
            let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let separator = match (text.is_empty(), text.ends_with('\n')) {
                (true, _) => "",
                (false, true) => newline,
                (false, false) => "\n\n",
            };
            Ok(format!(
                "{text}{separator}~ every weekday{newline}    ({})  {}{newline}",
                tracker.account,
                render_amount(amount)
            ))
        }
        (None, None) => Ok(text.to_string()),
    }
}

/// Re-parse the journal with `file` as `new_text`: the goal must read back
/// as asked (or be gone). Returns the journal as it will read.
#[allow(clippy::too_many_arguments)]
fn confirm(
    vault: &dyn Vault,
    main: &VaultPath,
    file: &VaultPath,
    key: &Path,
    new_text: &str,
    tracker: &Tracker,
    period: GoalPeriod,
    quantity: Option<Dec>,
) -> Result<Journal, TrackError> {
    let overrides = HashMap::from([(file.clone(), new_text.to_string())]);
    let reparsed = parse_journal_in(vault, main, &overrides).map_err(|_| {
        TrackError::Invalid(
            "that goal would make the journal unreadable; nothing was written".to_string(),
        )
    })?;
    let found: Vec<Dec> = reparsed
        .journal
        .periodic_transactions
        .iter()
        .filter(|rule| rule.source_file == key && GoalPeriod::of(rule) == Some(period))
        .flat_map(|rule| &rule.postings)
        .filter(|p| p.account.0 == tracker.account)
        .filter_map(|p| p.amounts.first().map(|a| a.quantity))
        .collect();
    let ok = match quantity {
        Some(q) => found == [q],
        None => found.is_empty(),
    };
    if ok {
        Ok(reparsed.journal)
    } else {
        Err(TrackError::Invalid(
            "the goal would not read back as asked; nothing was written".to_string(),
        ))
    }
}

/// When a tracker has more than one budget goal, what hledger makes of it:
/// `fitness:run has goals weekly 25 mi + monthly 90 mi; hledger adds them,
/// so a budget report counts every goal that falls in its period (a month
/// gets the monthly goal plus each week starting in it)`.
#[must_use]
pub fn stacking_warning(account: &str, budgets: &[Goal]) -> Option<String> {
    // Goals whose dates never meet don't add up: one took over from the other.
    let stacked: Vec<&Goal> = budgets
        .iter()
        .enumerate()
        .filter(|(at, goal)| {
            budgets
                .iter()
                .enumerate()
                .any(|(other_at, other)| other_at != *at && goal.overlaps(other))
        })
        .map(|(_, goal)| goal)
        .collect();
    if stacked.is_empty() {
        return None;
    }
    let each = stacked
        .iter()
        .map(|goal| {
            let amount = super::entry::plain(goal.amount);
            match &goal.unit {
                Some(unit) => format!("{} {amount} {unit}", goal.period_text),
                None => format!("{} {amount}", goal.period_text),
            }
        })
        .collect::<Vec<_>>()
        .join(" + ");
    Some(format!(
        "{account} has goals {each}; hledger adds them, so a budget report counts every goal \
         that falls in its period (a month gets a monthly goal plus each week starting in it)"
    ))
}

fn periodic_error(error: periodic::PeriodicError) -> TrackError {
    TrackError::Invalid(format!("the goal can't be written here: {error}"))
}
