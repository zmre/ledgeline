//! "Open sample…" (plan 57 §12): the sample folders, written out as of
//! today and opened.
//!
//! | Route | Does |
//! | --- | --- |
//! | `GET /api/samples` | the sample folders: id, title, description, the report each opens on |
//! | `POST /api/samples/open` | `{id}`: writes that sample as of today and opens it (the answer is `/api/open`'s) |
//!
//! **Where.** `<cache dir>/reporter-samples/<id>` (a folder under the temp
//! dir, private to this user, when there is no cache dir:
//! [`super::private_cache`]), so a sample never lands in the user's own
//! folders.
//!
//! **Writing.** Into a missing or empty folder, or over an earlier sample,
//! which carries [`MARKER`]. Only the sample's own files are overwritten;
//! anything else the user added there stays. A folder that holds files but
//! no marker is refused and left as it is, as is a link in the way.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::routing::{get, post};
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::no_store_json;
use reporter_core::samples::{FOLDERS, MARKER, SampleFolder, folder};
use serde::Deserialize;
use serde_json::json;

use super::AppState;
use super::api::{ApiError, ApiResult, blocking, body};
use super::blocks::{self, local_today};
use super::folder::Target;

/// The folder the samples are written under.
const SAMPLES_DIR: &str = "reporter-samples";

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/samples", get(list))
        .route("/api/samples/open", post(open))
}

async fn list() -> ApiResult {
    Ok(no_store_json(json!({ "samples": FOLDERS })))
}

#[derive(Deserialize)]
struct OpenBody {
    id: String,
}

async fn open(
    State(state): State<AppState>,
    payload: Result<Json<OpenBody>, JsonRejection>,
) -> ApiResult {
    let OpenBody { id } = body(payload)?;
    let sample = folder(&id).ok_or_else(|| ApiError::bad_request(format!("no sample `{id}`")))?;
    let dir = sample_dir(state.app_dirs(), sample).map_err(ApiError::bad_request)?;
    let opened = {
        let state = state.clone();
        blocking(move || {
            write(&dir, sample, &local_today()).map_err(ApiError::bad_request)?;
            let target = Target::of(&dir).map_err(ApiError::bad_request)?;
            state.open(&target).map_err(ApiError::bad_request)
        })
        .await?
    };
    let listing = blocking(move || Ok(blocks::listing(&opened))).await?;
    Ok(no_store_json(listing))
}

/// Where sample `sample` is written.
///
/// # Errors
/// There is no cache folder and the temp fallback isn't private to this
/// user ([`super::private_cache`]).
pub(crate) fn sample_dir(dirs: &AppDirs, sample: &SampleFolder) -> Result<PathBuf, String> {
    Ok(super::private_cache::base(dirs)?
        .join(SAMPLES_DIR)
        .join(sample.id))
}

/// Write `sample` as of `today` into `dir` (see the module docs).
pub(crate) fn write(dir: &Path, sample: &SampleFolder, today: &str) -> Result<(), String> {
    let files = sample
        .files(today)
        .ok_or_else(|| format!("today ({today}) is not a date"))?;
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if !meta.is_dir() => {
            return Err(format!("{} is in the way (not a folder)", dir.display()));
        }
        Ok(_) => {
            let empty = std::fs::read_dir(dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?
                .next()
                .is_none();
            if !empty && !dir.join(MARKER).is_file() {
                return Err(format!(
                    "{} holds files that aren't a Reporter sample; left as it is",
                    dir.display()
                ));
            }
        }
        Err(_) => {}
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(
        dir.join(MARKER),
        "Written by Ledgeline Reporter's Open sample; writing the sample again\n\
         overwrites its files here (and nothing else).\n",
    )
    .map_err(|e| format!("{}: {e}", dir.display()))?;
    for (path, text) in files {
        let file = dir.join(&path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        // Never write through a link someone left in the sample.
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link; not written", file.display()));
        }
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health() -> &'static SampleFolder {
        folder("health").expect("the health sample")
    }

    #[test]
    fn writes_into_a_new_folder_and_over_an_earlier_sample() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let dir = root.path().join("health");
        write(&dir, health(), "2026-12-08").expect("written");
        assert!(dir.join(MARKER).is_file());
        assert!(dir.join("health.journal").is_file());
        assert!(dir.join("reports/fitness.md").is_file());
        // The user's own file survives a rewrite; the sample's are refreshed.
        std::fs::write(dir.join("mine.md"), "mine").expect("write");
        std::fs::write(dir.join("health.journal"), "edited").expect("write");
        write(&dir, health(), "2026-12-09").expect("written again");
        assert_eq!(
            std::fs::read_to_string(dir.join("mine.md")).expect("read"),
            "mine"
        );
        let journal = std::fs::read_to_string(dir.join("health.journal")).expect("read");
        assert!(journal.contains("as of\n; 2026-12-09"), "{journal}");
    }

    #[test]
    fn refuses_a_folder_that_is_not_a_sample() {
        let root = tempfile::tempdir().expect("a scratch folder");
        std::fs::write(root.path().join("books.journal"), "real books").expect("write");
        let error = write(root.path(), health(), "2026-12-08").expect_err("refused");
        assert!(error.contains("aren't a Reporter sample"), "{error}");
        assert_eq!(
            std::fs::read_dir(root.path()).expect("list").count(),
            1,
            "nothing written"
        );
        assert!(write(root.path(), health(), "not a day").is_err());
    }

    #[test]
    fn samples_go_under_the_cache_dir() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let dirs = AppDirs::under(root.path());
        assert!(
            sample_dir(&dirs, health())
                .expect("a folder")
                .ends_with(Path::new("cache/reporter-samples/health"))
        );
    }
}
