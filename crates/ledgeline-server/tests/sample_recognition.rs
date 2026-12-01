//! The shared sample books' recognition due, read the way Ledgeline reads it
//! (`GET /api/accrual`'s `counts.due`, `GET /api/recognition/due`) and the
//! way Ledgeline Invoicer's Home reads it (`ledgeline_core::accrual::ops`'s
//! `Loaded::due`, then `DueSet::through(today)`): the two must agree on any
//! day, and both must count what **Post through ‹today›** would post.
//!
//! The sample's one schedule (rc1005, invoice 1005's three-month care plan)
//! posts on 2026-05-09, 2026-06-09 and 2026-07-09 as authored.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use ledgeline::{AppDirs, AppState, router_with_state};
use ledgeline_core::accrual::ops::Books;
use ledgeline_core::sample_books;
use serde_json::Value;
use tower::ServiceExt;

async fn get(state: &AppState, uri: &str) -> Value {
    let response = router_with_state(state.clone())
        .oneshot(Request::get(uri).body(Body::empty()).expect("request"))
        .await
        .expect("router responds");
    assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body collects")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

/// The due count on `today` for the sample written as of `written`: from
/// Ledgeline's two routes and from the Invoicer's computation, asserted
/// equal, and returned.
async fn due_on(written: &str, today: &str) -> usize {
    let dir = tempfile::tempdir().expect("temp dir");
    sample_books::write(dir.path(), written).expect("writes");
    let main = dir.path().join(sample_books::MAIN_FILE);
    let scratch = tempfile::tempdir().expect("scratch app dirs");
    let state = AppState::from_journal_path(main.clone())
        .expect("opens")
        .with_app_dirs(AppDirs::under(scratch.path()));

    let accrual = get(&state, &format!("/api/accrual?today={today}")).await;
    let counted = accrual["counts"]["due"].as_u64().expect("counts.due");
    let listed: u64 = get(&state, &format!("/api/recognition/due?today={today}")).await["months"]
        .as_array()
        .expect("months")
        .iter()
        .map(|month| month["count"].as_u64().expect("count"))
        .sum();
    let loaded = Books::open(&main).expect("books").load().expect("loads");
    let invoicer = loaded.due(today).through(today).len();

    let counted = usize::try_from(counted).expect("fits");
    let listed = usize::try_from(listed).expect("fits");
    assert_eq!(
        (counted, listed),
        (invoicer, invoicer),
        "written {written}, today {today}: /api/accrual, /api/recognition/due, the Invoicer"
    );
    assert_eq!(accrual["counts"]["dueClosed"], 0, "no closed-through");
    invoicer
}

#[tokio::test]
async fn both_apps_count_the_same_recognition_due_on_the_sample() {
    let reference = sample_books::REFERENCE_DATE;
    for (today, expected) in [
        // As authored: May and June are due, July's entry is on the 9th.
        (reference, 2),
        // The last day before July's entry, and its own day.
        ("2026-07-08", 2),
        ("2026-07-09", 3),
        // The last day of July's period, and the first of the next.
        ("2026-07-31", 3),
        ("2026-08-01", 3),
        // Before the schedule starts.
        ("2026-05-08", 0),
    ] {
        assert_eq!(due_on(reference, today).await, expected, "{today}");
    }
}

/// The sample moves by whole months to the month it is opened in, so its
/// schedule keeps its day of the month: opened on or after the 9th, the
/// third entry is due too. Both apps still agree.
#[tokio::test]
async fn both_apps_agree_on_a_sample_moved_to_today() {
    for (today, expected) in [("2026-12-01", 2), ("2026-11-08", 2), ("2026-11-30", 3)] {
        assert_eq!(due_on(today, today).await, expected, "{today}");
    }
}
