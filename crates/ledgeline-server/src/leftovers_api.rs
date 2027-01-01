//! `POST /api/books/erase-leftovers`: Settings › Books › Erase leftover copies.
//!
//! Books that are kept in a protected file now may have been open unprotected
//! before. What was written about them then is still in the app's own folders,
//! and nothing says which books it was: undo history (whole journal files),
//! bank sync's memory, temporary files of runs that crashed. This erases all of
//! it, for every ledger, and answers `{"erased": bool}`: whether there was any.
//!
//! Never touched: anything in protected books or beside a journal, settings,
//! saved reports, and the files of an app that is running.

use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use axum::extract::State;
use axum::response::Response;
use ledgeline_core::import::stage;
use ledgeline_core::session_dir;
use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::wait_for_writes;
use ledgeline_shell::security::no_store_json;

use crate::AppState;
use crate::error::AppError;

/// Where Ledgeline Invoicer puts PDFs that are only looked at: its own folder
/// for each run, and one for its command line, which leaves them.
const INVOICER_RUNS: &str = "ledgeline-invoicer-";
const INVOICER_COMMAND: &str = "ledgeline-invoicer";
/// Scratch folders that go when the check they were made for is done.
const SCRATCH: [&str; 2] = ["ledgeline-proposal-", "ledgeline-ai-files-"];
/// Longer than any such check takes.
const LEFT_BEHIND: Duration = Duration::from_secs(60 * 60);

pub(crate) async fn erase(State(state): State<AppState>) -> Result<Response, AppError> {
    let erased = tokio::task::spawn_blocking(move || {
        // No import or bank sync here is half-way through its files.
        let _writes = wait_for_writes([state.import_writes(), state.rules_writes()])
            .map_err(AppError::Conflict)?;
        erase_from(state.app_dirs()).map_err(|error| {
            AppError::Internal(format!(
                "Some copies couldn't be erased ({}). Quit the other Ledgeline apps and try again.",
                error.kind()
            ))
        })
    })
    .await
    .map_err(|_| AppError::Internal("the copies couldn't be erased".to_string()))??;
    Ok(no_store_json(serde_json::json!({ "erased": erased })))
}

/// Erase what `dirs` hold. Goes on after a failure, and answers the first.
fn erase_from(dirs: &AppDirs) -> io::Result<bool> {
    let mut done = Vec::new();
    #[cfg(feature = "ai")]
    if let Some(undo) = dirs.config_file(ledgeline_assistant::UNDO_DIR) {
        done.push(ledgeline_sync::runner::remove(&undo));
    }
    if let Some(cache) = &dirs.cache_dir {
        done.extend(ledgeline_sync::runner::forget_all(cache));
    }
    let temp = &dirs.temp_dir;
    let swept = stage::sweep_abandoned_now(temp) + session_dir::sweep(temp, INVOICER_RUNS);
    done.push(Ok(swept > 0));
    done.push(ledgeline_sync::runner::remove(&temp.join(INVOICER_COMMAND)));
    done.extend(left_scratch(temp).map(|dir| ledgeline_sync::runner::remove(&dir)));
    done.into_iter()
        .try_fold(false, |any, one| one.map(|erased| any || erased))
}

/// The [`SCRATCH`] folders in `temp` nobody has used for a while.
fn left_scratch(temp: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    let before = SystemTime::now().checked_sub(LEFT_BEHIND);
    std::fs::read_dir(temp)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            SCRATCH
                .iter()
                .any(|prefix| name.to_string_lossy().starts_with(prefix))
        })
        .filter(move |entry| {
            let changed = entry.metadata().and_then(|found| found.modified());
            changed.is_ok_and(|at| before.is_some_and(|before| at < before))
        })
        .map(|entry| entry.path())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, "Marlowe Tea Rooms").expect("a file");
    }

    #[test]
    fn it_erases_the_copies_and_nothing_else() {
        let root = tempfile::tempdir().expect("a folder");
        let dirs = AppDirs::under(root.path());
        dirs.create_all().expect("its folders");
        let copies = [
            #[cfg(feature = "ai")]
            "config/ai-changesets/1.json",
            "cache/sync-state.json",
            "cache/sync-import/1-2-3/a.csv",
            "cache/sync/fetched/books/bank/a.csv",
            "cache/fetcher/stripe/page.json",
            "tmp/ledgeline-invoicer/Invoice 7.pdf",
        ];
        let kept = [
            "config/ui-prefs.toml",
            "config/recent.json",
            "config/ai-recipes.toml",
            "cache/sample/main.journal",
            "cache/sync/locks/books.lock",
            "tmp/somebody-elses/file",
            // One that may still be in use.
            "tmp/ledgeline-proposal-x/before/main.journal",
        ];
        copies
            .iter()
            .chain(&kept)
            .for_each(|at| write(&root.path().join(at)));
        // A window of ours that is open has its statements locked.
        let running = stage::StageArea::new(dirs.temp_dir.clone());
        let (_, staged) = running.put_headless("a\n1\n", "a.csv").expect("staged");

        assert!(erase_from(&dirs).expect("erased"));
        for at in copies {
            assert!(!root.path().join(at).exists(), "{at}");
        }
        for at in kept {
            assert!(root.path().join(at).exists(), "{at}");
        }
        assert!(staged.data().exists());
        assert!(!erase_from(&dirs).expect("nothing left"), "nothing was");
    }
}
