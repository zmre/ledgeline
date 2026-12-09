//! The dashboard layout editor's routes (plan 58 E): thin over
//! `reporter_core::layout`. Writes are Revision-checked like every editor
//! write: the client echoes the `revision` it read, and a report changed
//! since answers `409`.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/editor/layout?path=` | `{path, revision, template, gap, layout, undrawable, sections}` |
//! | `POST /api/editor/layout/template` | `{layout}` → `{template, gap}`: the compact text a layout writes (no file) |
//! | `PUT /api/editor/layout` | `{path, revision, layout, sections}` (one area or null per section), or `{path, revision, raw: {template, gap}}` |
//!
//! The template comes from a report file, so it is untrusted: the core
//! parses it to a drawn layout or says why it can't, and holds every
//! template and gap it writes to MD1's grammar.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_shell::security::no_store_json;
use reporter_core::edit::store;
use reporter_core::layout::{
    self, GridLayout, LayoutEditError, apply_layout, apply_raw, gap_text, read_layout, to_template,
};
use serde::Deserialize;
use serde_json::json;

use super::AppState;
use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::blocks;
use super::editor::{announce, edit_error, opened, saved_json, served, store_error, write};

/// The layout editor's routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/editor/layout", get(read).put(save))
        .route("/api/editor/layout/template", post(template))
}

fn layout_error(error: LayoutEditError) -> ApiError {
    match error {
        LayoutEditError::Layout(why) => ApiError::bad_request(why.to_string()),
        LayoutEditError::Edit(error) => edit_error(error),
    }
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

async fn read(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let path = blocks::report_path(query.path.as_deref().unwrap_or_default())?;
    blocking(move || {
        let opened = store::open(folder.report_root(), &path).map_err(store_error)?;
        let read = read_layout(&opened.text);
        let mut value =
            serde_json::to_value(&read).map_err(|e| ApiError::internal(e.to_string()))?;
        value["path"] = json!(path.to_string());
        value["revision"] = json!(served(&folder, &path, &opened));
        // The compact text the current layout would write, for the editor's
        // "unchanged" check.
        value["compact"] = json!(read.layout.as_ref().map(to_template));
        Ok(no_store_json(value))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateBody {
    layout: GridLayout,
}

/// What a layout writes, without writing it (the editor's live text).
/// (A layout the core refuses fails to deserialise: `400` with its reason.)
async fn template(payload: Result<Json<TemplateBody>, JsonRejection>) -> ApiResult {
    let TemplateBody { layout } = body(payload)?;
    let template = to_template(&layout);
    layout::check_md1("grid-template", &template, true)
        .map_err(|why| ApiError::bad_request(why.to_string()))?;
    Ok(no_store_json(json!({
        "template": template,
        "gap": layout.gap().map(gap_text),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTemplate {
    template: String,
    #[serde(default)]
    gap: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    path: String,
    revision: String,
    #[serde(default)]
    layout: Option<GridLayout>,
    /// The wanted area per section (`null`: placed automatically).
    #[serde(default)]
    sections: Option<Vec<Option<String>>>,
    #[serde(default)]
    raw: Option<RawTemplate>,
}

async fn save(
    State(state): State<AppState>,
    payload: Result<Json<SaveBody>, JsonRejection>,
) -> ApiResult {
    let SaveBody {
        path,
        revision,
        layout,
        sections,
        raw,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &path, &revision)?;
        let edited = match (layout, sections, raw) {
            (Some(layout), Some(sections), None) => apply_layout(&opened.text, &layout, &sections),
            (None, None, Some(raw)) => apply_raw(&opened.text, &raw.template, raw.gap.as_deref()),
            _ => {
                return Err(ApiError::bad_request(
                    "send `layout` with `sections`, or `raw` with `template` (and `gap`)",
                ));
            }
        }
        .map_err(layout_error)?;
        let saved = write(&folder, &path, &opened, &edited)?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    // Plan 58 D1: the page learns of the write now, not when the watcher settles.
    announce(&written, answer.is_ok()).await;
    answer
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
