//! The records of a staged export that can't be read, and what the user says
//! they should have said.
//!
//! A problem has an id made of its account and its text, so that a fix still
//! finds its record when the file has been exported again and its lines have
//! moved. A fix for a record that is no longer a problem does nothing.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use ledgeline_core::Dec;
use ledgeline_core::edit::render_dec;
use ledgeline_core::qb_journal::{FixablePart, QbJournal, RecordFix};
use ledgeline_core::qif::{DateOrder, date_in};
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::qb_journal_api::{clip, reported};
use crate::redact::Redactor;

/// The most unreadable records one response lists. The count is always exact.
const MAX_PROBLEMS: usize = 200;

/// What a record should have said.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WireFix {
    /// The problem's `id`.
    id: String,
    /// `YYYY-MM-DD`.
    #[serde(default)]
    date: Option<String>,
    /// A plain number, `-12.50`.
    #[serde(default)]
    amount: Option<String>,
}

/// The records an export holds that could not be read, in file order.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireProblems {
    /// How many there are.
    problem_count: usize,
    /// The first [`MAX_PROBLEMS`] of them, or the page asked for.
    problems: Vec<WireProblem>,
}

/// One record that is not imported.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProblem {
    /// Names it in a fix, here and after the file is read again.
    id: String,
    /// 1-based, in the file.
    line: usize,
    account: Option<String>,
    /// The record as the file has it, a field per line, already cut short by
    /// the reader.
    text: String,
    /// What is wrong, as a phrase: `no date`.
    reason: String,
    /// What a fix has to say, or `null` when only the file can be corrected.
    fix: Option<FixablePart>,
    /// What the account's balance is without, when the record says: a plain
    /// number.
    amount: Option<String>,
    /// The source says the record is reconciled.
    reconciled: bool,
}

impl WireProblems {
    /// Those of `parsed`, which is `ids`' export, perhaps with fixes.
    pub(crate) fn of(parsed: &QbJournal, ids: &ProblemIds, redactor: &Redactor) -> Self {
        Self::page(parsed, ids, redactor, 0, MAX_PROBLEMS)
    }

    /// The `limit` of them from the one at `offset` on.
    pub(crate) fn page(
        parsed: &QbJournal,
        ids: &ProblemIds,
        redactor: &Redactor,
        offset: usize,
        limit: usize,
    ) -> Self {
        let listed = parsed.problems.iter().skip(offset).take(limit);
        Self {
            problem_count: parsed.problems.len(),
            problems: listed
                .map(|problem| WireProblem {
                    id: ids.id_at(parsed, problem.line),
                    line: problem.line,
                    account: problem
                        .account
                        .as_deref()
                        .map(|account| reported(redactor, account)),
                    text: redactor.apply(&problem.text),
                    reason: reported(redactor, &problem.reason.to_string()),
                    fix: problem.reason.fixable(),
                    amount: problem.amount.map(|amount| render_dec(amount, '.')),
                    reconciled: problem.reconciled,
                })
                .collect(),
        }
    }
}

/// Each unreadable record's id, by the record's first line.
#[derive(Debug, Default)]
pub(crate) struct ProblemIds {
    by_record: HashMap<usize, String>,
    /// The line of each problem.
    lines: HashMap<String, usize>,
}

impl ProblemIds {
    /// Those of an export as the file has it, with no fixes.
    pub(crate) fn of(parsed: &QbJournal) -> Self {
        let mut seen: HashMap<u64, usize> = HashMap::new();
        let mut ids = Self::default();
        for problem in &parsed.problems {
            // Only ever compared with another made by this process.
            let mut hasher = DefaultHasher::new();
            (&problem.account, &problem.text).hash(&mut hasher);
            let hash = hasher.finish();
            let count = seen.entry(hash).or_default();
            *count += 1;
            let id = format!("{hash:016x}-{count}");
            ids.lines.insert(id.clone(), problem.line);
            ids.by_record.insert(record_at(parsed, problem.line), id);
        }
        ids
    }

    fn id_at(&self, parsed: &QbJournal, line: usize) -> String {
        let known = self.by_record.get(&record_at(parsed, line));
        known.cloned().unwrap_or_else(|| format!("line-{line}"))
    }

    /// `fixes` for the records they name, in file order.
    ///
    /// # Errors
    /// `400` for a date or an amount that isn't one, or a fix with neither.
    pub(crate) fn resolve(&self, fixes: &[WireFix]) -> Result<Vec<RecordFix>, AppError> {
        let mut resolved = Vec::with_capacity(fixes.len());
        for fix in fixes {
            if fix.date.is_none() && fix.amount.is_none() {
                return Err(AppError::BadRequest(
                    "a fix needs a date, an amount or both".to_string(),
                ));
            }
            let date = fix.date.as_deref().map(|date| {
                let read = date_in(date, DateOrder::MonthFirst);
                read.filter(|read| read == date).ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "{:?} is not a date; write it as 2026-01-31",
                        clip(date)
                    ))
                })
            });
            let amount = fix.amount.as_deref().map(|amount| {
                let read = Dec::parse(amount, '.');
                read.map(|_| amount.to_string()).map_err(|_| {
                    AppError::BadRequest(format!("{:?} is not an amount", clip(amount)))
                })
            });
            let (date, amount) = (date.transpose()?, amount.transpose()?);
            if let Some(&line) = self.lines.get(&fix.id) {
                resolved.push(RecordFix { line, date, amount });
            }
        }
        resolved.sort_by_key(|fix| fix.line);
        Ok(resolved)
    }
}

/// The first line of the record `line` is in, when the file's lines are
/// counted; else `line`.
fn record_at(parsed: &QbJournal, line: usize) -> usize {
    let records = parsed.raw.as_ref().map(|raw| raw.records.as_slice());
    records.map_or(line, |records| {
        let after = records.partition_point(|record| record.first <= line);
        let found = after.checked_sub(1).map(|at| &records[at]);
        found
            .filter(|record| line <= record.last)
            .map_or(line, |record| record.first)
    })
}
