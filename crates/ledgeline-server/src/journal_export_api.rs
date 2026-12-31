//! `GET /api/journal/export/hledger`: the journal view's transactions as a
//! plain hledger journal ([`ledgeline_core::export::journal`]).
//!
//! It reads the same filter query as `/api/journal/rows` (`from`, `to`,
//! `accounts`, `q`, `within`), so the file holds exactly the transactions the table
//! lists — both halves of a linked transfer, every recognition entry, whatever
//! the table folds. `today` dates the header. The body is `text/plain`, tagged
//! with the snapshot (and date) like every journal-view route.

use crate::error::AppError;
use crate::journal_api::{dated_etag, journal_filter, not_modified};
use crate::reports_api::{self, parse_date, today_utc};
use crate::{AppState, if_none_match_hits};
use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use ledgeline_core::export::journal::{JournalExport, hledger_journal};
use ledgeline_core::title::journal_title;
use ledgeline_core::view::filter::JournalFilter;
use serde::Deserialize;

/// `?from&to&accounts&q&within&today`: the rows filter, and the day the header names.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportQuery {
    from: Option<String>,
    to: Option<String>,
    accounts: Option<String>,
    q: Option<String>,
    within: Option<String>,
    today: Option<String>,
}

/// The header's lines for what `filter` narrows, none when it narrows nothing.
fn filter_lines(filter: &JournalFilter) -> Vec<String> {
    let mut lines = Vec::new();
    if filter.from.is_some() || filter.to.is_some() {
        lines.push(format!(
            "Dates: {} to {}",
            filter.from.as_deref().unwrap_or("the start"),
            filter.to.as_deref().unwrap_or("the end")
        ));
    }
    if !filter.accounts.is_empty() {
        lines.push(format!("Accounts: {}", filter.accounts.join(", ")));
    }
    if !filter.search().is_empty() {
        lines.push(format!("Search: \"{}\"", filter.search()));
    }
    if let Some(within) = filter.report_filter() {
        lines.push(format!("Filter: {}", within.text()));
    }
    lines
}

/// `GET /api/journal/export/hledger` — see the module docs.
pub(crate) async fn export_hledger(
    State(state): State<AppState>,
    Query(query): Query<ExportQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let today = parse_date("today", query.today, today_utc)?;
    let filter = journal_filter(
        query.from,
        query.to,
        query.accounts.as_deref(),
        query.q.as_deref(),
        query.within.as_deref(),
        &today,
    )?;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    if if_none_match_hits(&headers, &etag) {
        return Ok(not_modified(etag));
    }
    let body = reports_api::compute(move || {
        let journal = &snapshot.journal;
        let filtered = snapshot.view.filtered(journal, &filter);
        let title = journal_title(journal);
        let text = hledger_journal(
            journal,
            &filtered.positions,
            &JournalExport {
                title: title.as_deref(),
                exported_on: &today,
                filters: filter_lines(&filter),
            },
        );
        Ok::<_, AppError>(text)
    })
    .await?
    .0;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )
        .body(Body::from(Bytes::from(body)))
        .unwrap_or_else(|error| crate::error::response_build_failed(&error)))
}
