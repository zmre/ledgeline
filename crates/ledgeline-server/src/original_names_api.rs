//! Moving the names an earlier import left in `alias` lines onto the accounts
//! they stand for: Settings → Account Aliases' "Keep these names on the
//! accounts instead".
//!
//! - `GET /api/import/original-names` says what would move, and why the rest
//!   stays. It writes nothing.
//! - `POST` on the same path does it, in one save, and answers the same way.
//!
//! What is safe to move is [`alias_move`]'s to say. A journal nobody asks this
//! of keeps its aliases, which an import still reads.

use axum::Json;
use axum::extract::State;
use axum::response::Response;
use ledgeline_core::edit::JournalEditor;
use ledgeline_core::model::{AliasDirective, Journal};
use ledgeline_core::rules;
use ledgeline_core::source_names::alias_move::{self, AliasMove, KeptAlias, RulesNames};
use serde::Serialize;
use std::sync::Arc;

use crate::AppState;
use crate::edit_api::{bound, lock_editor, resync_from_disk, save_and_publish};
use crate::error::{AppError, editing_disabled};
use crate::location::JournalLocation;
use crate::qb_accounts_api::{DeclareBatch, apply_declarations, inside};
use crate::qb_journal_api::journal_handle;
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;

/// What moves, or moved.
#[derive(Debug, Serialize)]
struct WireAliasMove {
    /// The aliases taken out of the journal, each name now on its account.
    moved: Vec<WireMovedAlias>,
    kept: Vec<WireKeptAlias>,
    /// Accounts declared to hold a name.
    declared: Vec<String>,
    /// Accounts already declared that gain a name.
    tagged: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireMovedAlias {
    name: String,
    account: String,
    journal_id: String,
    line: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireKeptAlias {
    /// The alias's left side, without a pattern's slashes.
    name: String,
    /// Its right side.
    account: String,
    journal_id: String,
    line: u32,
    /// `pattern`, `entries`, `rules`, `outside`, `account` or `clash`.
    reason: &'static str,
    /// The sentence to show for it.
    message: String,
}

fn reason(why: &KeptAlias) -> (&'static str, String) {
    match why {
        KeptAlias::Pattern => (
            "pattern",
            "It is a pattern, which can't be kept on one account.".to_string(),
        ),
        KeptAlias::Entries => (
            "entries",
            "Your journal is written with this name, and would read differently without the alias."
                .to_string(),
        ),
        KeptAlias::Rules(id) => (
            "rules",
            format!("Bank imports may need it: {id} can use this name."),
        ),
        KeptAlias::Outside => (
            "outside",
            "It is in a file outside your books' folder, or its account is declared in one."
                .to_string(),
        ),
        KeptAlias::Account => (
            "account",
            "The account it gives can't be declared under that name.".to_string(),
        ),
        KeptAlias::Clash => (
            "clash",
            "It would read the same as another account's name once kept on the account."
                .to_string(),
        ),
    }
}

fn wire(journal: &Journal, plan: &AliasMove<'_>) -> WireAliasMove {
    let handle = |alias: &AliasDirective| journal_handle(journal, &alias.source_file);
    WireAliasMove {
        moved: plan
            .moved
            .iter()
            .map(|(alias, account)| WireMovedAlias {
                name: alias.pattern.clone(),
                account: account.clone(),
                journal_id: handle(alias),
                line: alias.position.line,
            })
            .collect(),
        kept: plan
            .kept
            .iter()
            .map(|(alias, why)| {
                let (reason, message) = reason(why);
                WireKeptAlias {
                    name: alias.pattern.clone(),
                    account: alias.replacement.clone(),
                    journal_id: handle(alias),
                    line: alias.position.line,
                    reason,
                    message,
                }
            })
            .collect(),
        declared: plan
            .names
            .declare
            .iter()
            .map(|decl| decl.name.clone())
            .collect(),
        tagged: plan
            .names
            .changes
            .iter()
            .map(|change| change.account.clone())
            .collect(),
    }
}

/// `GET /api/import/original-names`.
pub(crate) async fn preview(State(state): State<AppState>) -> Result<Response, AppError> {
    run(state, false).await
}

/// `POST /api/import/original-names`.
pub(crate) async fn apply(State(state): State<AppState>) -> Result<Response, AppError> {
    run(state, true).await
}

async fn run(state: AppState, writes: bool) -> Result<Response, AppError> {
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || move_names(&state, writes)).await?;
    Ok(no_store(body))
}

fn move_names(state: &AppState, writes: bool) -> Result<WireAliasMove, AppError> {
    let location = state.snapshot().storage().ok_or_else(editing_disabled)?;
    let rules = rules_names(&location);
    let mut guard = lock_editor(state)?;
    let done = in_memory(bound(&mut guard)?, &rules, writes);
    if !writes {
        return done;
    }
    match done {
        Ok(answer) => {
            if !answer.moved.is_empty() {
                save_and_publish(state, &mut guard)?;
            }
            Ok(answer)
        }
        Err(error) => {
            resync_from_disk(state, &mut guard)?;
            Err(error)
        }
    }
}

fn in_memory(
    editor: &mut JournalEditor,
    rules: &RulesNames,
    writes: bool,
) -> Result<WireAliasMove, AppError> {
    let journal = Arc::clone(editor.journal());
    let may_write: Vec<std::path::PathBuf> = journal
        .source_files
        .iter()
        .filter(|file| inside(editor, file).is_some())
        .cloned()
        .collect();
    let plan = alias_move::plan(
        &journal,
        rules,
        |file| may_write.iter().any(|known| known == file),
        |aliases| editor.reads_same_without(aliases),
    )?;
    let answer = wire(&journal, &plan);
    if writes && !plan.moved.is_empty() {
        let aliases: Vec<&AliasDirective> = plan.moved.iter().map(|(alias, _)| *alias).collect();
        editor.remove_aliases(&aliases)?;
        apply_declarations(editor, DeclareBatch::default().with_names(plan.names))?;
    }
    Ok(answer)
}

/// The names the rules files beside the journal can give.
fn rules_names(location: &JournalLocation) -> RulesNames {
    let found = rules::discover_in(Arc::clone(location.vault()), location.main());
    let unlisted = found
        .truncated
        .then(|| ("a rules file not listed here".to_string(), None));
    let files: Vec<(String, Option<String>)> = found
        .files
        .iter()
        .map(|file| (file.id.clone(), file.path().read_text()))
        .chain(unlisted)
        .collect();
    RulesNames::read(&files)
}
