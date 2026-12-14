//! Opening Ledgeline Invoicer on the open books, from the Invoices page: the
//! mirror of the invoicer's "Open in Ledgeline" (its `dashboard.rs`).
//!
//! | Route                     | Does                                                                     |
//! |---------------------------|--------------------------------------------------------------------------|
//! | `GET /api/invoicer`       | `{canOpen, link}`: whether this host can open the Invoicer on these books, and how. |
//! | `POST /api/invoicer/open` | The desktop: open the open books' main journal in the Invoicer. `501` without a desktop host, `500` (the host's sentence) when it isn't installed. |
//!
//! Two hosts can do it, each its own way:
//!
//! - **The desktop app** ([`DesktopHost`](crate::DesktopHost)): the SPA posts,
//!   and the shell starts the Invoicer on the journal
//!   (`ledgeline_shell::gui::companion`). The journal is the open books' own,
//!   never one the request names. A bare `--server` in a browser has no host:
//!   `canOpen` is false and the page shows no button.
//! - **The iOS app**: Rust can't open another app there, so the shell hands
//!   the server a link ([`AppState::set_invoicer_link`]), only once it knows
//!   the Invoicer is installed, and the SPA follows it
//!   (`ledgeline-invoicer-app://open?books=<id>`; the web view opens other
//!   schemes outside the app). The link names the books by their id in the
//!   apps' shared list, never by a path.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use crate::AppState;
use crate::error::AppError;
use crate::security::no_store_json;

/// The start of every link the iOS shell may hand over: the Invoicer's app
/// link scheme (its project.yml URL type) and the one action it takes.
const LINK_PREFIX: &str = "ledgeline-invoicer-app://open?books=";

/// `GET /api/invoicer`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireInvoicer {
    /// Whether the page should offer to open the Invoicer.
    can_open: bool,
    /// The link to follow instead of posting (iOS); `null` on the desktop.
    link: Option<String>,
}

/// `link` when it is an Invoicer open link with a books id (a UUID's
/// characters only), else why not.
pub(crate) fn checked_link(link: &str) -> Result<String, String> {
    let id = link
        .strip_prefix(LINK_PREFIX)
        .ok_or_else(|| format!("not a Ledgeline Invoicer link: {link}"))?;
    let uuid_like =
        !id.is_empty() && id.len() <= 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if uuid_like {
        Ok(link.to_string())
    } else {
        Err(format!("not a books id: {id}"))
    }
}

/// `GET /api/invoicer`: the iOS link when the shell gave one; else whether
/// the desktop host can open the Invoicer on journal on this disk.
pub(crate) async fn status(State(state): State<AppState>) -> Response {
    let link = state.invoicer_link();
    let can_open = link.is_some()
        || (state
            .desktop()
            .is_some_and(|desktop| desktop.host().can_open_invoicer())
            && open_journal(&state).is_ok());
    no_store_json(WireInvoicer { can_open, link })
}

/// `POST /api/invoicer/open`: the open books in the Invoicer.
pub(crate) async fn open(State(state): State<AppState>) -> Result<Response, AppError> {
    let host = state
        .desktop()
        .map(|desktop| std::sync::Arc::clone(desktop.host()))
        .filter(|host| host.can_open_invoicer())
        .ok_or_else(|| {
            AppError::EditingDisabled(
                "opening Ledgeline Invoicer needs the Ledgeline desktop app".to_string(),
            )
        })?;
    let journal = open_journal(&state)?;
    // Its own blocking thread: `open` waits for Launch Services' hand-off.
    tokio::task::spawn_blocking(move || host.open_invoicer(&journal))
        .await
        .map_err(|error| AppError::Internal(format!("opening Ledgeline Invoicer failed: {error}")))?
        .map_err(AppError::Internal)?;
    Ok(no_store_json(serde_json::json!({ "done": true })))
}

/// The open books' main journal on this disk.
fn open_journal(state: &AppState) -> Result<std::path::PathBuf, AppError> {
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
    Ok(location.local_path(location.main(), "Opening Ledgeline Invoicer")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_invoicer_open_link_with_a_books_id_is_taken() {
        let good = "ledgeline-invoicer-app://open?books=0F8B6C1E-7A2D-4C55-9E1B-3D2A1C0B9E8F";
        assert_eq!(checked_link(good).as_deref(), Ok(good));
        for bad in [
            "https://example.com/",
            "ledgeline-app://open?books=0F8B6C1E-7A2D-4C55-9E1B-3D2A1C0B9E8F",
            "ledgeline-invoicer-app://open?books=",
            "ledgeline-invoicer-app://open?books=1&x=javascript:alert(1)",
            "ledgeline-invoicer-app://open?books=0F8B6C1E-7A2D-4C55-9E1B-3D2A1C0B9E8F-0000",
        ] {
            assert!(checked_link(bad).is_err(), "{bad}");
        }
    }
}
