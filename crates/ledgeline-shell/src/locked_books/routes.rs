//! The unlock page's routes, the same in every app.
//!
//! | Route | |
//! | --- | --- |
//! | `GET /api/locked-books` | [`Status`] |
//! | `POST /api/locked-books/unlock` `{"password": "…"}` | `password` may be missing: try again |
//! | `POST /api/locked-books/main` `{"choice": 0}` | a place in [`Status::candidates`] |
//! | `POST /api/locked-books/lock` | |
//! | `POST /api/locked-books/cancel` | back to the books behind the question |
//! | `POST /api/locked-books/other` | File > Open, in the desktop window |
//! | `POST /api/locked-books/show` | the unlocked folder, in Finder |
//!
//! Each `POST` answers an [`Outcome`] with the new status in it. A request
//! never names a file: the app knows which one it asked about.
//!
//! # The password
//!
//! It crosses the loopback connection once, in a request body. Nothing here
//! logs a body, and a body that can't be read is refused with a fixed sentence:
//! serde's would quote what it found.

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize as _, Zeroizing};

use super::Password;
use super::service::{BooksHost, Outcome, ProtectedBooks, Status};
use crate::security::{no_store, no_store_json};

/// Longer than any password a file takes.
const LONGEST_BODY: usize = 16 * 1024;
/// The longest error that is looked into for a full disk.
const LONGEST_ERROR: usize = 64 * 1024;
/// How a full disk is told: the end of the system's own words (`ENOSPC`, on
/// macOS and Linux), and Rust's for the kind of error.
const DISK_FULL: [&str; 2] = ["(os error 28)", "no storage space"];
/// What a save says then.
const FULL: &str = "There's no room left in this protected file, so nothing was saved. Your \
                    change is still here.";

/// The routes. Put them behind the access token.
pub fn routes<S>() -> Router<S>
where
    S: BooksHost + Clone + 'static,
{
    Router::new()
        .route("/api/locked-books", get(status::<S>))
        .route("/api/locked-books/unlock", post(unlock::<S>))
        .route("/api/locked-books/main", post(choose_main::<S>))
        .route("/api/locked-books/lock", post(lock::<S>))
        .route("/api/locked-books/cancel", post(cancel::<S>))
        .route("/api/locked-books/other", post(other::<S>))
        .route("/api/locked-books/show", post(show::<S>))
        .route_layer(unlock_body_limit())
}

/// For any route that takes a password.
pub fn unlock_body_limit() -> DefaultBodyLimit {
    DefaultBodyLimit::max(LONGEST_BODY)
}

/// The password in an unlock request's `body`, if there is one. The bytes are
/// wiped.
///
/// # Errors
/// The answer to a body that can't be read, which says nothing of what is in it.
pub fn password_in(body: Bytes) -> Result<Option<Password>, Response> {
    let UnlockBody { mut password } = read(body).map_err(unreadable)?;
    // Taken out of its wrapper, so there is still one copy.
    Ok(password
        .as_mut()
        .map(|given| Password::new(std::mem::take(&mut **given))))
}

#[derive(Serialize)]
struct Answer {
    #[serde(flatten)]
    outcome: Outcome,
    status: Status,
}

/// No `Debug`: it holds the password.
#[derive(Default, Deserialize)]
struct UnlockBody {
    #[serde(default)]
    password: Option<Zeroizing<String>>,
}

#[derive(Deserialize)]
struct MainBody {
    choice: usize,
}

/// `body` as a `T`, and the bytes wiped.
fn read<T: DeserializeOwned>(body: Bytes) -> Result<T, StatusCode> {
    let read = serde_json::from_slice(&body);
    if let Ok(mut bytes) = body.try_into_mut() {
        bytes.zeroize();
    }
    read.map_err(|_| StatusCode::BAD_REQUEST)
}

fn unreadable(status: StatusCode) -> Response {
    (status, "That request couldn't be read.").into_response()
}

/// Do `work` off the async workers, and answer with the status after it.
async fn run<S>(state: S, work: impl FnOnce(&S) -> Outcome + Send + 'static) -> Response
where
    S: BooksHost + 'static,
{
    let done = tokio::task::spawn_blocking(move || Answer {
        outcome: work(&state),
        status: state.protected().status(&state),
    })
    .await;
    match done {
        Ok(answer) => no_store_json(answer),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The books couldn't be opened or locked: the app hit a bug.",
        )
            .into_response(),
    }
}

async fn status<S: BooksHost + 'static>(State(state): State<S>) -> Response {
    match tokio::task::spawn_blocking(move || state.protected().status(&state)).await {
        Ok(status) => no_store_json(status),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn unlock<S: BooksHost + 'static>(State(state): State<S>, body: Bytes) -> Response {
    let password = match password_in(body) {
        Ok(password) => password,
        Err(refused) => return refused,
    };
    run(state, |state| state.protected().unlock(state, password)).await
}

async fn choose_main<S: BooksHost + 'static>(State(state): State<S>, body: Bytes) -> Response {
    let MainBody { choice } = match read(body) {
        Ok(body) => body,
        Err(status) => return unreadable(status),
    };
    run(state, move |state| {
        state.protected().choose_main(state, choice)
    })
    .await
}

async fn lock<S: BooksHost + 'static>(State(state): State<S>) -> Response {
    run(state, |state| state.protected().lock(state)).await
}

async fn cancel<S: BooksHost + 'static>(State(state): State<S>) -> Response {
    run(state, |state| state.protected().cancel(state)).await
}

async fn other<S: BooksHost + 'static>(State(state): State<S>) -> StatusCode {
    if state.protected().show_other() {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_IMPLEMENTED
    }
}

async fn show<S: BooksHost + 'static>(State(state): State<S>) -> StatusCode {
    let Some(folder) = state.protected().folder_to_show() else {
        return StatusCode::NOT_FOUND;
    };
    if !cfg!(target_os = "macos") {
        return StatusCode::NOT_IMPLEMENTED;
    }
    let mut finder = std::process::Command::new("/usr/bin/open");
    // Working in the books would keep them from being locked.
    match crate::child::spawn_reaped(finder.arg(folder).current_dir("/")) {
        Ok(_) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// Middleware for every route that answers with the books' content, the pages of
/// notes and reports and the files in them too. While what an app has read may be
/// from protected books, no answer may be kept in the browser's cache on disk, and an error that says the disk is full says what is full and that
/// nothing was lost. Ordinary books pass untouched.
pub async fn while_protected(
    State(books): State<ProtectedBooks>,
    request: Request,
    next: Next,
) -> Response {
    // Before too: they may be locked by the time it is answered.
    let were_protected = books.may_be_showing();
    let mut response = next.run(request).await;
    if !were_protected && !books.may_be_showing() {
        return response;
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, no_store());
    if !response.status().is_server_error() {
        return response;
    }
    let (mut head, body) = response.into_parts();
    let Ok(body) = axum::body::to_bytes(body, LONGEST_ERROR).await else {
        return head.status.into_response();
    };
    let Some(said) = std::str::from_utf8(&body).ok().and_then(say_it_is_full) else {
        return Response::from_parts(head, Body::from(body));
    };
    head.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(head, Body::from(said))
}

/// Middleware for work that takes a while and writes about the books in
/// [`ProtectedBooks::book_dirs`] as it goes, as a bank sync does: it stops when
/// protected books are locked or left. What it has to say then belongs nowhere.
pub async fn unless_left(
    State(books): State<ProtectedBooks>,
    request: Request,
    next: Next,
) -> Response {
    match books.unless_left(next.run(request)).await {
        Some(response) => response,
        None => (
            StatusCode::CONFLICT,
            "The books were locked, or others were opened, so this was stopped.",
        )
            .into_response(),
    }
}

/// `error` with [`FULL`] for its message, if the disk is full: the whole text,
/// or a JSON body's `error`.
fn say_it_is_full(error: &str) -> Option<String> {
    if !DISK_FULL.iter().any(|words| error.contains(words)) {
        return None;
    }
    let json = serde_json::from_str(error)
        .ok()
        .and_then(|body| match body {
            serde_json::Value::Object(mut body) => {
                body.insert("error".into(), FULL.into());
                serde_json::to_string(&body).ok()
            }
            _ => None,
        });
    Some(json.unwrap_or_else(|| FULL.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_explained_in_either_sort_of_body() {
        let system = std::io::Error::from_raw_os_error(28);
        if cfg!(unix) {
            assert_eq!(system.kind(), std::io::ErrorKind::StorageFull);
            assert!(system.to_string().ends_with(DISK_FULL[0]), "{system}");
        }
        assert_eq!(std::io::ErrorKind::StorageFull.to_string(), DISK_FULL[1]);
        assert_eq!(
            say_it_is_full("saving main.journal: No space left on device (os error 28)"),
            Some(FULL.to_string())
        );
        let json = say_it_is_full(r#"{"code":"io","error":"… (os error 28)"}"#).expect("explained");
        let body: serde_json::Value = serde_json::from_str(&json).expect("still JSON");
        assert_eq!(body["code"], "io");
        assert_eq!(body["error"], FULL);
        assert_eq!(say_it_is_full("Permission denied (os error 13)"), None);
    }

    #[test]
    fn a_body_that_is_not_understood_is_not_repeated() {
        for body in [
            r#"{"password": "four unrelated words""#,
            r#"{"password": ["four unrelated words"]}"#,
            r#""four unrelated words""#,
        ] {
            assert_eq!(
                read::<UnlockBody>(Bytes::from(body.to_string())).err(),
                Some(StatusCode::BAD_REQUEST)
            );
        }
        let none: UnlockBody = read(Bytes::from("{}")).unwrap_or_default();
        assert!(none.password.is_none());
    }
}
