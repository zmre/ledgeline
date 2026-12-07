//! The assistant's tools against Ledgeline as their host.

use axum::extract::FromRef;
use ledgeline_assistant::Host;
use ledgeline_assistant::tools::{books::internal_get, reports::example_uris};

use crate::{AppDirs, AppState};

/// Scratch copies of committed fixture files (the first is the main
/// journal), with their own app dirs: nothing here can touch
/// `fixtures/` or the developer's config.
fn fixture_state(files: &[&str]) -> (tempfile::TempDir, AppState) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let books = dir.path().join("books");
    std::fs::create_dir_all(&books).expect("books");
    for file in files {
        let name = std::path::Path::new(file).file_name().expect("name");
        std::fs::copy(fixtures.join(file), books.join(name)).expect("copy");
    }
    let main = std::path::Path::new(files[0]).file_name().expect("name");
    let dirs = AppDirs::under(dir.path().join("app"));
    dirs.create_all().expect("app dirs");
    let state = AppState::from_journal_path(books.join(main))
        .expect("opens")
        .with_app_dirs(dirs);
    (dir, state)
}

/// Every `ledgeline_report` catalog entry answers 200 on the fixtures with
/// only its required params, so the catalog can't name a route that's gone.
#[tokio::test]
async fn every_report_answers_on_the_fixtures() {
    let trees = [
        fixture_state(&["sample.journal"]),
        fixture_state(&[
            "accrual/books.journal",
            "accrual/books-2025.journal",
            "accrual/recognition.journal",
            "accrual/ledgeline.toml",
        ]),
    ];
    for (index, (_dir, state)) in trees.iter().enumerate() {
        let host = Host::from_ref(state);
        for (name, uri) in example_uris() {
            let body = internal_get(&host, &uri)
                .await
                .unwrap_or_else(|error| panic!("tree {index}: {name} ({uri}) failed: {error}"));
            assert!(body.is_object(), "tree {index}: {name} answered {body}");
        }
    }
}
