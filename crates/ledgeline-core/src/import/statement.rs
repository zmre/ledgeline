//! The closing balance a statement is imported with: does it match the books,
//! and the entry that records it.
//!
//! The question is the Reconcile page's, asked of the books as the import will
//! leave them, so it is answered by the same code ([`crate::reconcile`]). An
//! entry the bank hasn't seen is in the books and not in the statement, and
//! that is no mismatch. What is recorded is what the page's Finish records.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;

use crate::decimal::Dec;
use crate::edit::{JournalEditor, dominant_line_terminator, with_line_terminator};
use crate::holdings::commodities::CurrencyCodes;
use crate::holdings::shown::same_currency;
use crate::model::{AccountName, Commodity, Journal, Transaction};
use crate::reconcile::explain::{Kind, TIME_LIMIT};
use crate::reconcile::finish::locks;
use crate::reconcile::keep::{KeepError, Standing};
use crate::reconcile::session::{has_come, latest_today, no_longer_right};
use crate::reconcile::words::{self, Money};
use crate::reconcile::{
    self, Ask, Checkpoints, Corrected, Finish, Group, Locked, ReconcileError, Row, Session,
};
use crate::vault::VaultPath;

use super::ImportError;
use super::handles::quoted;
use super::host::{EditorGuard, ImportHost, bound};
use super::pipeline::{
    Amount, Plan, WireDryRunRequest, appended_text, argument_field, has_assertions,
    journal_unreadable, kept, plain_field, read_text, split_amount,
};

/// The entries named one by one in a note. Past this they are counted.
const NAMED: usize = 3;

/// The statement balance beside what the books come to.
///
/// The amounts are in one commodity and one style, the journal's: they are
/// shown side by side, and `2949.8` beside `$2949.80` reads as a mismatch.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBalance {
    /// What the user typed.
    pub statement: String,
    /// What the entries on the statement come to: the books', with the new
    /// ones, less those the bank hasn't seen. Empty when it can't be known.
    pub computed: String,
    pub matches: bool,
    /// `statement - computed`, or `null` when they can't be subtracted.
    pub difference: Option<String>,
    /// The day it is the balance of, `YYYY-MM-DD`.
    pub date: String,
    /// What else there is to say of it: which entries the bank hasn't seen,
    /// what the difference could be, or why it can't be recorded.
    pub note: Option<String>,
}

/// A statement balance to check.
#[derive(Debug, Clone)]
pub struct Asked {
    /// As it was typed.
    balance: String,
    account: String,
    /// The statement's date.
    date: String,
}

/// The balance `request` carries, if it carries one, on the statement's day:
/// the one the request gives, else the one the file gives, else the day of the
/// newest entry in `rows` (every row of the statement, imported before or not).
/// A bank can date a row ahead, and that is no statement's day.
///
/// # Errors
/// [`ImportError::BadRequest`] for a field that can't be used, and a day given
/// that hasn't come.
pub fn asked(
    plan: &Plan,
    request: &WireDryRunRequest,
    rows: &str,
) -> Result<Option<Asked>, ImportError> {
    let Some(balance) = &request.balance else {
        return Ok(None);
    };
    let balance = plain_field(balance, "statement balance")?;
    let account = request.balance_account.as_deref().ok_or_else(|| {
        ImportError::BadRequest(
            "a statement balance needs the account it is a balance OF".to_string(),
        )
    })?;
    let account = argument_field(account, "balance account")?;
    let today = latest_today();
    let given = match (request.balance_date.as_deref(), plan.staged.as_of()) {
        (Some(given), _) => Some(
            crate::parse::normalize_date(given.trim(), None)
                .map_err(|_| refused(&ReconcileError::BadDate(given.trim().to_string())))?,
        ),
        (None, as_of) => as_of.map(str::to_string),
    };
    let date = match given {
        Some(date) => {
            has_come(&date, &today).map_err(|error| refused(&error))?;
            date
        }
        None => match newest_date(rows, &today) {
            Some(date) => date,
            None => newest_date(
                &read_text(&**plan.location.vault(), &plan.target_path)
                    .map_err(journal_unreadable)?,
                &today,
            )
            .ok_or_else(|| {
                ImportError::BadRequest(
                    "Ledgeline could not tell what day this balance is of. Give the statement's \
                     date"
                        .to_string(),
                )
            })?,
        },
    };
    Ok(Some(Asked {
        balance,
        account,
        date,
    }))
}

/// The newest entry date in `text`, of those that aren't after `today`.
fn newest_date(text: &str, today: &str) -> Option<String> {
    crate::parse_journal(text, "journal")
        .ok()?
        .transactions
        .into_iter()
        .map(|txn| txn.date)
        .filter(|date| date.as_str() <= today)
        .max()
}

/// A reconciled period that an import adds entries to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireCorrected {
    pub account: String,
    /// The date of the account's first statement that is corrected.
    pub date: String,
    /// All of it in words, account and date too.
    pub message: String,
}

/// What an import would do to the balances of the books.
#[derive(Debug, Default)]
pub struct Checked {
    /// The statement balance it was asked about.
    pub balance: Option<WireBalance>,
    pub corrected: Vec<WireCorrected>,
    /// Why a commit would refuse them, when it would.
    pub refused: Option<String>,
}

/// Check `asked` against the books with `entries` appended as a commit appends
/// them, and find which reconciled periods that corrects. Nothing is written,
/// but whether the balance could be recorded is found out by doing it to a
/// copy. With `unattended` nobody reads what it says of reconciled periods, so
/// only `asked` is looked at.
///
/// # Errors
/// The journal can't be read, or it has no account of that name.
pub fn check(
    state: &dyn ImportHost,
    plan: &Plan,
    asked: Option<&Asked>,
    entries: &str,
    unattended: bool,
) -> Result<Checked, ImportError> {
    let fits = !unattended && (plan.can_give_balances() || has_assertions(&state.books().raw));
    if asked.is_none() && !fits {
        return Ok(Checked::default());
    }
    let vault = plan.location.vault();
    let text = read_text(&**vault, &plan.target_path).map_err(journal_unreadable)?;
    let appended = appended_text(entries);
    let mut given = HashMap::new();
    if !appended.is_empty() {
        let terminator = dominant_line_terminator(text.as_bytes());
        let appended = with_line_terminator(&appended, terminator);
        given.insert(plan.target_path.clone(), format!("{text}{appended}"));
    }
    match JournalEditor::open_with(Arc::clone(vault), plan.location.main().clone(), &given) {
        Ok(mut editor) => {
            let imported = imported(editor.journal(), plan, text.as_bytes());
            let aside = on_disk(plan, &HashMap::new()).and_then(|before| {
                set_rows_aside(&mut editor, &before, &imported, books(state), unattended)
            });
            let (aside, refused) = match aside {
                Ok(aside) => (aside, None),
                Err(error) => {
                    let why = (!appended.is_empty()).then(|| error.to_string());
                    (Aside::default(), why)
                }
            };
            let balance = asked
                .map(|asked| settle(&mut editor, asked, &imported, books(state)))
                .transpose()?;
            Ok(Checked {
                balance,
                corrected: said(&aside.corrected, plan),
                refused: refused.map(|why| plan.redactor.apply(&why)),
            })
        }
        Err(error) => Ok(Checked {
            balance: asked.map(|asked| {
                unknown(
                    asked,
                    String::new(),
                    plan.redactor.apply(&error.to_string()),
                )
            }),
            ..Checked::default()
        }),
    }
}

fn said(corrected: &[(AccountName, Commodity, Corrected)], plan: &Plan) -> Vec<WireCorrected> {
    let several = |account: &AccountName, commodity: &Commodity| {
        let mut others = corrected.iter();
        others.any(|(other, with, _)| other == account && with != commodity)
    };
    corrected
        .iter()
        .map(|(name, commodity, period)| {
            let account = plan.redactor.apply(&name.0);
            let about = if several(name, commodity) {
                format!("{account} ({}): this", commodity.0)
            } else {
                format!("{account}: this")
            };
            WireCorrected {
                message: period.message(&about),
                date: period.date.clone(),
                account,
            }
        })
        .collect()
}

/// [`check`] before a commit writes anything: a balance that doesn't match
/// refuses the whole import.
///
/// # Errors
/// As [`check`], and [`ImportError::BadRequest`] when it doesn't match.
pub fn require_match(
    state: &dyn ImportHost,
    plan: &Plan,
    asked: &Asked,
    entries: &str,
) -> Result<(), ImportError> {
    let Some(found) = check(state, plan, Some(asked), entries, false)?
        .balance
        .filter(|found| !found.matches)
    else {
        return Ok(());
    };
    Err(ImportError::BadRequest(format!(
        "the statement balance does not match what this import would produce, so NOTHING was \
         written — not the CSV, not the journal. {}",
        found.said()
    )))
}

/// Refuse, before a commit writes anything, when `entries` can't go in without
/// making a balance in the journal, or their own, wrong. `edited` holds the commit's edits to
/// the entries already there. With `unattended` a balance somebody wrote is no
/// reason, and one that can't be corrected for the new entries still is.
///
/// # Errors
/// [`ImportError::BadRequest`] naming the balance, or why it can't be put right.
pub fn require_room(
    state: &dyn ImportHost,
    plan: &Plan,
    edited: Option<JournalEditor>,
    entries: &str,
    unattended: bool,
) -> Result<(), ImportError> {
    let appended = appended_text(entries);
    if appended.is_empty() {
        return Ok(());
    }
    let vault = plan.location.vault();
    let mut given = HashMap::new();
    let before = match edited {
        Some(mut edited) => {
            for file in edited.dirty_sources() {
                let text = edited.source_text(&file)?;
                given.insert(file, text);
            }
            Arc::clone(edited.journal())
        }
        None => on_disk(plan, &given)?,
    };
    let text = match given.remove(&plan.target_path) {
        Some(text) => text,
        None => read_text(&**vault, &plan.target_path).map_err(journal_unreadable)?,
    };
    let terminator = dominant_line_terminator(text.as_bytes());
    let appended = with_line_terminator(&appended, terminator);
    given.insert(plan.target_path.clone(), format!("{text}{appended}"));
    let mut editor =
        JournalEditor::open_with(Arc::clone(vault), plan.location.main().clone(), &given)?;
    let imported = imported(editor.journal(), plan, text.as_bytes());
    set_rows_aside(&mut editor, &before, &imported, books(state), unattended).map(drop)
}

/// Whether the journal has a reconciled statement, by what its files say now.
///
/// # Errors
/// The journal can't be read.
pub fn closes_a_period(plan: &Plan) -> Result<bool, ImportError> {
    let journal = on_disk(plan, &HashMap::new())?;
    Ok(!Checkpoints::find(&journal).all().is_empty())
}

/// The journal as its files are now, but for the text of those in `given`. What
/// the host holds can be behind them.
fn on_disk(plan: &Plan, given: &HashMap<VaultPath, String>) -> Result<Arc<Journal>, ImportError> {
    let read = plan.location.reparse(given).map(Arc::new);
    read.map_err(|error| ImportError::BadRequest(plan.redactor.apply(&error.to_string())))
}

/// What was done about the reconciled periods an import adds entries to.
#[derive(Debug, Default)]
struct Aside {
    corrected: Vec<(AccountName, Commodity, Corrected)>,
    /// What is wrong now and nobody was there to be refused.
    wrong: Option<KeepError>,
}

/// The entries of `imported` that come before a statement already closed were
/// not on it, unless they are what it was missing: tag them so, and correct the
/// balances asserted from there on.
fn set_rows_aside(
    editor: &mut JournalEditor,
    before: &Arc<Journal>,
    imported: &HashSet<usize>,
    books: reconcile::Books,
    unattended: bool,
) -> Result<Aside, ImportError> {
    let standing = Standing::of(before).map_err(kept)?;
    reconcile::settle_added(editor, before, imported, unattended, books).map_err(|error| {
        match error {
            ReconcileError::Balance(failure) => {
                kept(standing.broken(&failure, editor.journal(), imported))
            }
            error => standing
                .in_the_way(before, editor.journal(), imported)
                .map_or_else(|| refused(&error), kept),
        }
    })?;
    let wrong = standing.still_passes_with(editor.journal(), imported).err();
    match wrong {
        Some(error) if !unattended => Err(kept(error)),
        wrong => Ok(Aside {
            corrected: standing
                .corrected(editor.journal(), imported)
                .map_err(kept)?,
            wrong,
        }),
    }
}

/// What there is to put right in the journal an import has just been written
/// to.
pub struct Landed<'a> {
    /// The text of the file it was added to, without it.
    pub before: &'a [u8],
    /// It added entries.
    pub added: bool,
    /// The statement balance to record.
    pub asked: Option<&'a Asked>,
    /// Nobody is there to read an error, so what is wrong is logged.
    pub unattended: bool,
}

/// Put the balances of the journal right after an import, and record the one
/// it was imported with. That is not written when it can't be recorded:
/// [`check`] said so, and why. Returns the reconciled periods corrected.
///
/// # Errors
/// The journal has changed since and no longer matches, or can't be saved. The
/// import itself stays. None when `unattended`: what was imported has to be
/// kept, or it is imported again.
pub fn land(
    state: &dyn ImportHost,
    plan: &Plan,
    landed: &Landed,
) -> Result<Vec<WireCorrected>, ImportError> {
    match put_in(state, plan, landed) {
        Err(error) if landed.unattended => {
            eprintln!("ledgeline: {error}");
            Ok(Vec::new())
        }
        done => done,
    }
}

fn put_in(
    state: &dyn ImportHost,
    plan: &Plan,
    landed: &Landed,
) -> Result<Vec<WireCorrected>, ImportError> {
    let without = || {
        let text = String::from_utf8_lossy(landed.before).into_owned();
        let given = HashMap::from([(plan.target_path.clone(), text)]);
        on_disk(plan, &given)
            .ok()
            .filter(|it| plan.can_give_balances() || has_assertions(it))
    };
    let before = landed.added.then(without).flatten();
    if before.is_none() && landed.asked.is_none() {
        return Ok(Vec::new());
    }
    let what = if landed.asked.is_some() {
        "its balance was not recorded"
    } else {
        "a balance in your journal may be wrong"
    };
    let applied = |error: ImportError| {
        let message = format!("{error} The import itself was applied, and {what}.");
        error.with_message(message)
    };
    if let Some(Err(error)) = state.reopen_editor() {
        return Err(applied(ImportError::Internal(format!(
            "the journal could not be re-read: {}.",
            plan.redactor.apply(&error.to_string())
        ))));
    }
    let mut guard = state.lock_editor().map_err(applied)?;
    let put = put_right(state, plan, landed, before.as_ref(), &mut guard);
    let (corrected, found) = put.map_err(|error| {
        // What was done by then isn't saved, and the next save would write it.
        if let Err(unread) = state.resync_from_disk(&mut guard) {
            eprintln!("ledgeline: the journal could not be re-read after an import: {unread}");
        }
        applied(error)
    })?;
    match found {
        Some(found) if !found.matches => Err(applied(ImportError::Conflict(format!(
            "the statement balance does not match the journal. {}",
            found.said()
        )))),
        _ => Ok(corrected),
    }
}

/// [`land`], in the editor `guard` holds, which it saves.
fn put_right(
    state: &dyn ImportHost,
    plan: &Plan,
    landed: &Landed,
    before: Option<&Arc<Journal>>,
    guard: &mut EditorGuard<'_>,
) -> Result<(Vec<WireCorrected>, Option<WireBalance>), ImportError> {
    let editor = bound(guard)?;
    let imported = imported(editor.journal(), plan, landed.before);
    let aside = before
        .map(|it| set_rows_aside(editor, it, &imported, books(state), landed.unattended))
        .transpose()?
        .unwrap_or_default();
    if let Some(wrong) = &aside.wrong {
        eprintln!("ledgeline: a balance in the journal is off after an import: {wrong}");
    }
    let set_aside = !editor.dirty_files().is_empty();
    let found = landed
        .asked
        .map(|asked| settle(editor, asked, &imported, books(state)))
        .transpose()?;
    if !editor.dirty_files().is_empty()
        && let Some(save) = state.save_and_publish(guard)?
        && set_aside
    {
        // Undone with the new entries still there, it would make a balance
        // wrong.
        state.forget_save(save);
    }
    Ok((said(&aside.corrected, plan), found))
}

fn books(state: &dyn ImportHost) -> reconcile::Books {
    reconcile::Books {
        auto: state.auto_rules(),
        sorted: state.auto_sort_journal(),
    }
}

/// The positions in `journal` of the entries this import wrote after `before`,
/// the text of their file.
fn imported(journal: &Journal, plan: &Plan, before: &[u8]) -> HashSet<usize> {
    let file = plan.target_key();
    let lines = before.iter().filter(|byte| **byte == b'\n').count();
    let ours = |txn: &Transaction| {
        txn.source_file == file
            && usize::try_from(txn.source_span.0.line).is_ok_and(|line| line > lines)
    };
    let entries = journal.transactions.iter().enumerate();
    entries
        .filter(|(_, txn)| ours(txn))
        .map(|(position, _)| position)
        .collect()
}

/// Check `asked` against `editor`'s journal, and when it matches and can be
/// recorded, record it there, unsaved.
fn settle(
    editor: &mut JournalEditor,
    asked: &Asked,
    imported: &HashSet<usize>,
    books: reconcile::Books,
) -> Result<WireBalance, ImportError> {
    let journal = Arc::clone(editor.journal());
    let journal = &*journal;
    match crate::parse::check_transaction_balances(journal) {
        Err(error) => return Ok(unknown(asked, String::new(), error.to_string())),
        Ok(unbalanced) => {
            if let Some(problem) = unbalanced.first() {
                return Ok(unknown(asked, String::new(), problem.message()));
            }
        }
    }
    require_account(journal, &asked.account)?;
    let typed = split_amount(&asked.balance).and_then(|typed| Some((typed.value()?, typed)));
    let Some((statement, typed)) = typed else {
        let note = format!(
            "{} is not one amount, written with `.` for the decimal point",
            quoted(&asked.balance)
        );
        return Ok(unknown(asked, String::new(), note));
    };
    let commodity = match commodity_of(journal, &asked.account, &typed) {
        Ok(commodity) => commodity,
        Err(held) => {
            let note = format!(
                "{} holds more than one currency. Type the balance with its symbol",
                words::name(&asked.account)
            );
            return Ok(unknown(asked, held, note));
        }
    };

    let mut off = None;
    // An account's own balance is worth a try when the one with its
    // subaccounts doesn't match: which of the two a bank means depends on what
    // the subaccounts are for.
    for inclusive in [None, Some(false)] {
        let ask = Ask {
            account: asked.account.clone(),
            commodity: commodity.clone(),
            date: asked.date.clone(),
            inclusive,
        };
        let mut session = match Session::of(journal, &ask, &locks(editor)) {
            Ok(session) => session,
            // Nothing is in the account itself, so what it holds is what its
            // subaccounts do, and that has been tried.
            Err(_) if off.is_some() => break,
            Err(error) => {
                return by_the_rule(journal, &ask, statement, &error, &locks(editor));
            }
        };
        for row in &mut session.rows {
            // One set aside from an earlier statement can only be on this one.
            let new = imported.contains(&row.position);
            row.from_bank |= new;
            row.on |= new;
        }
        let tried = Tried::of(journal, &session, statement).map_err(|error| refused(&error))?;
        let shown = Shown {
            money: Money::of(journal, &commodity),
            statement,
            difference: tried.difference,
            date: &session.date,
        };
        if tried.difference.is_zero() {
            let mut notes: Vec<String> = tried.note.into_iter().collect();
            let done = reconcile::finish(
                editor,
                &Finish {
                    ask: Ask {
                        inclusive: Some(session.inclusive),
                        ..ask
                    },
                    reopen: None,
                    statement,
                    ticked: tried.ticked,
                    revision: session.revision.clone(),
                    mark_cleared: false,
                },
                books,
            );
            if let Err(error) = &done {
                notes.push(cannot_record(error));
            }
            let note = (!notes.is_empty()).then(|| notes.join(" "));
            return shown.wire(note);
        }
        let whole = session.inclusive;
        off.get_or_insert(shown.wire(tried.note)?);
        if !whole {
            break;
        }
    }
    off.ok_or_else(|| ImportError::Internal("no statement balance was checked".to_string()))
}

/// Which entries are taken to be on the statement, and what that leaves.
struct Tried {
    ticked: HashSet<String>,
    difference: Dec,
    note: Option<String>,
}

impl Tried {
    /// Everything dated by the statement's day that isn't tagged as waiting.
    /// When that doesn't match, what is marked as seen by the bank or comes
    /// from it, so long as that is the one set that does.
    fn of(journal: &Journal, session: &Session, statement: Dec) -> Result<Self, ReconcileError> {
        let on: HashSet<String> = session
            .rows
            .iter()
            .filter(|row| row.on && row.group != Group::After)
            .map(|row| row.id.clone())
            .collect();
        let difference = session.difference(statement, &on)?;
        if difference.is_zero() {
            return Ok(Self {
                ticked: on,
                difference,
                note: None,
            });
        }
        // No `today`, so every day has its year, as in the other notes here.
        // The amounts are the books' own, like the figures beside them: what is
        // owed is negative.
        let in_the_books = Session {
            owed: false,
            ..session.clone()
        };
        let found = reconcile::explain(journal, &in_the_books, statement, &on, "", TIME_LIMIT)?;
        // One of the two it was entered as is not on its way to the bank.
        let twice = found.ideas.iter().any(|idea| idea.kind == Kind::Duplicate);
        Ok(match found.exact {
            Some((_, ids)) if !twice => {
                let ticked: HashSet<String> = ids.into_iter().collect();
                let only_in = |these: &HashSet<String>, those: &HashSet<String>| -> Vec<&Row> {
                    session
                        .rows
                        .iter()
                        .filter(|row| these.contains(&row.id) && !those.contains(&row.id))
                        .collect()
                };
                let notes: Vec<String> = [
                    not_seen(journal, &only_in(&on, &ticked)),
                    seen_after_all(journal, &only_in(&ticked, &on)),
                ]
                .into_iter()
                .flatten()
                .collect();
                Self {
                    note: (!notes.is_empty()).then(|| notes.join(" ")),
                    ticked,
                    difference: Dec::zero(),
                }
            }
            _ => Self {
                ticked: on,
                difference,
                note: found.ideas.into_iter().next().map(|idea| idea.message),
            },
        })
    }
}

/// `“City Water” on Jan 10, 2026 and “Rent” on Jan 12, 2026`, or how many there
/// are.
fn who(journal: &Journal, rows: &[&Row]) -> String {
    if rows.len() > NAMED {
        format!("{} entries", rows.len())
    } else {
        let mut named: Vec<String> = rows
            .iter()
            .map(|row| {
                let payee = &journal.transactions[row.position].description;
                format!("“{payee}” on {}", words::date(&row.date))
            })
            .collect();
        match named.pop() {
            Some(last) if !named.is_empty() => format!("{} and {last}", named.join(", ")),
            only => only.unwrap_or_default(),
        }
    }
}

/// “City Water” on Jan 10, 2026 hasn't reached the bank yet.
fn not_seen(journal: &Journal, rows: &[&Row]) -> Option<String> {
    let (have, them) = match rows.len() {
        0 => return None,
        1 => ("hasn't", "it"),
        _ => ("haven't", "them"),
    };
    Some(format!(
        "{} {have} reached the bank yet. Recording the balance marks {them} outstanding.",
        who(journal, rows)
    ))
}

/// “City Water” on Jan 10, 2026 is marked outstanding, and the statement has it.
fn seen_after_all(journal: &Journal, rows: &[&Row]) -> Option<String> {
    let (are, them) = match rows.len() {
        0 => return None,
        1 => ("is", "it"),
        _ => ("are", "them"),
    };
    Some(format!(
        "{} {are} marked outstanding, but your statement only adds up with {them}. Recording the \
         balance marks {them} as on this statement.",
        who(journal, rows)
    ))
}

fn cannot_record(error: &ReconcileError) -> String {
    let why = match error {
        ReconcileError::Refused(why) => why.clone(),
        ReconcileError::Balance(failure) => no_longer_right(failure),
        error => error.to_string(),
    };
    format!("The balance can't be recorded: {why}.")
}

/// The balance on a day nothing can be recorded for, for the reason `error`.
fn by_the_rule(
    journal: &Journal,
    ask: &Ask,
    statement: Dec,
    error: &ReconcileError,
    locked: &dyn Fn(&Transaction) -> Option<Locked>,
) -> Result<WireBalance, ImportError> {
    let checkpoints = Checkpoints::find(journal);
    let newest = checkpoints.latest(&ask.account, &ask.commodity);
    let own = newest.filter(|newest| newest.account.0 == ask.account);
    // An account with nothing of its own holds what its subaccounts do. When
    // they have statements, that is why it can't have one.
    let mut why = cannot_record(error);
    let has_money = || {
        let mut postings = journal.transactions.iter().flat_map(|txn| &txn.postings);
        postings.any(|posting| posting.account.0 == ask.account)
    };
    let inclusive = own.map_or_else(|| !has_money(), |newest| newest.inclusive);
    if own.is_none() && inclusive {
        let whole = Ask {
            inclusive: Some(true),
            ..ask.clone()
        };
        if let Err(ReconcileError::SubaccountReconciled(below, _)) =
            Session::of(journal, &whole, locked)
        {
            why = format!(
                "The balance can't be recorded: {} has statements of its own.",
                words::name(&below)
            );
        }
    }
    let total = checkpoints
        .total_on(journal, &ask.account, inclusive, &ask.commodity, &ask.date)
        .and_then(|total| statement.sub(total))
        .map_err(|error| refused(&error.into()))?;
    let recorded =
        own.is_some_and(|newest| newest.date == ask.date && newest.statement == Some(statement));
    let shown = Shown {
        money: Money::of(journal, &ask.commodity),
        statement,
        difference: total,
        date: &ask.date,
    };
    shown.wire(Some(if recorded {
        "This statement is already recorded.".to_string()
    } else {
        why
    }))
}

/// The figures of a [`WireBalance`].
struct Shown<'a> {
    money: Money,
    statement: Dec,
    difference: Dec,
    date: &'a str,
}

impl Shown<'_> {
    fn wire(&self, note: Option<String>) -> Result<WireBalance, ImportError> {
        let computed = self
            .statement
            .sub(self.difference)
            .map_err(|error| refused(&error.into()))?;
        Ok(WireBalance {
            statement: self.money.show(self.statement),
            computed: self.money.show(computed),
            matches: self.difference.is_zero(),
            difference: Some(self.money.show(self.difference)),
            date: self.date.to_string(),
            note,
        })
    }
}

impl WireBalance {
    /// Why it doesn't match, for an error message.
    fn said(&self) -> String {
        let mut said = match &self.difference {
            Some(difference) => format!(
                "Your statement says {} on {}, and the books come to {}: a difference of \
                 {difference}.",
                self.statement,
                words::date(&self.date),
                self.computed
            ),
            None => format!(
                "Your statement says {} on {}.",
                self.statement,
                words::date(&self.date)
            ),
        };
        if let Some(note) = &self.note {
            said.push(' ');
            said.push_str(note);
        }
        said
    }
}

/// A balance that can't be compared, because of `note`.
fn unknown(asked: &Asked, computed: String, note: String) -> WireBalance {
    WireBalance {
        statement: asked.balance.clone(),
        computed,
        matches: false,
        difference: None,
        date: asked.date.clone(),
        note: Some(format!("{}.", note.trim_end_matches('.'))),
    }
}

fn refused(error: &ReconcileError) -> ImportError {
    let said = error.to_string();
    let end = if said.ends_with('.') { "" } else { "." };
    ImportError::BadRequest(format!("{said}{end}"))
}

/// Which of the account's commodities `typed` is an amount of. A number with
/// no symbol, which is what a bank's file gives, is in the one it holds.
/// `Err` is what it holds, when that is several.
fn commodity_of(journal: &Journal, account: &str, typed: &Amount) -> Result<Commodity, String> {
    let mut held: BTreeMap<&str, Dec> = BTreeMap::new();
    for inclusive in [false, true] {
        for amount in journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| reconcile::checkpoint::covers(account, inclusive, &posting.account.0))
            .flat_map(|posting| &posting.amounts)
        {
            let total = held.entry(&amount.commodity.0).or_insert_with(Dec::zero);
            *total = total.add(amount.quantity).unwrap_or(*total);
        }
        if !held.is_empty() {
            break;
        }
    }
    let named = typed.commodity();
    if !named.0.is_empty() {
        let codes = CurrencyCodes::from_tags(&journal.commodity_tags);
        let own = held
            .keys()
            .map(|held| Commodity((*held).to_string()))
            .find(|held| same_currency(&codes, held, &named));
        return Ok(own.unwrap_or(named));
    }
    if held.len() > 1 {
        held.retain(|_, total| !total.is_zero());
    }
    match held.keys().collect::<Vec<_>>()[..] {
        [] => Ok(named),
        [only] => Ok(Commodity((*only).to_string())),
        _ => Err(held
            .iter()
            .map(|(name, total)| Money::of(journal, &Commodity((*name).to_string())).show(*total))
            .collect::<Vec<_>>()
            .join(", ")),
    }
}

/// Refuse `account` unless it is declared or posted to: a misspelt name has no
/// balance, which would read as zero. The refusal suggests the account it was
/// probably meant to be when only one ends with, or else contains, what was
/// typed.
///
/// An account that holds lots is posted to as `ACCOUNT:{…}`, so it counts too.
fn require_account(journal: &Journal, account: &str) -> Result<(), ImportError> {
    let posted = journal.transactions.iter().flat_map(|txn| &txn.postings);
    let declared = journal.accounts.iter().map(|decl| &decl.name);
    let known: BTreeSet<&str> = posted
        .map(|posting| &posting.account)
        .chain(declared)
        .map(|name| name.0.split_once(":{").map_or(&*name.0, |(base, _)| base))
        .collect();
    if known.contains(account) {
        return Ok(());
    }
    let typed = account.to_lowercase();
    let only = |like: &dyn Fn(&str) -> bool| {
        let mut found = known.iter().filter(|name| like(&name.to_lowercase()));
        found.next().filter(|_| found.next().is_none())
    };
    let hint = only(&|name| name.ends_with(&typed))
        .or_else(|| only(&|name| name.contains(&typed)))
        .map(|name| format!("; did you mean {name}?"))
        .unwrap_or_default();
    Err(ImportError::BadRequest(format!(
        "the books have no account {} to check the statement balance against{hint}",
        quoted(account),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    #[test]
    fn a_statement_account_must_be_in_the_books() {
        let journal = parse_journal(
            "2026-01-05 Opening\n    assets:bank:checking          $5.00\n    \
             assets:bank:checking:joint    $5.00\n    liabilities:Visa             $-5.00\n    \
             assets:broker:{2026-01-02, $5}    1 ABC\n    equity:opening\n",
            "test.journal",
        )
        .expect("parses");
        let said = |typed: &str| match require_account(&journal, typed) {
            Ok(()) => None,
            Err(ImportError::BadRequest(message)) => Some(message),
            Err(_) => panic!("{typed}: another error"),
        };
        // The second is posted to only through its lots.
        for there in ["assets:bank:checking", "assets:broker", "liabilities:Visa"] {
            assert_eq!(said(there), None, "{there}");
        }
        for (typed, hint) in [
            // The one that ends with it, before the two that contain it.
            ("checking", Some("assets:bank:checking")),
            ("visa", Some("liabilities:Visa")),
            ("assets:bank", None),
            ("assets:chequing", None),
        ] {
            let message = said(typed).expect("refused");
            assert!(message.contains(typed), "{message}");
            assert_eq!(
                message.split_once("did you mean ").map(|(_, name)| name),
                hint.map(|name| format!("{name}?")).as_deref(),
                "{message}"
            );
        }
    }
}
