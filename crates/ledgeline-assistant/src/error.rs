//! The `/api/ai/*` error type, and the two small helpers every route uses.
//!
//! [`AppError`] mirrors Ledgeline's own `AppError` variant for variant and
//! renders the same way: the status, `text/plain` and the message as the
//! body, plus `Retry-After` for a file that isn't downloaded yet. The SPA
//! reads the body as text and switches on the status, so a host's errors and
//! the assistant's look alike on the wire. A host converts its own errors at
//! the [`AssistantHost`](crate::AssistantHost) boundary.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use thiserror::Error;

/// A failed assistant request: the class of failure and the sentence the
/// client sees. `Display` is the response body.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AppError {
    /// `400`.
    #[error("{0}")]
    BadRequest(String),
    /// `404`.
    #[error("{0}")]
    NotFound(String),
    /// The books changed under us, or the request clashes with their state.
    /// `409`.
    #[error("{0}")]
    Conflict(String),
    /// The host has no editor bound. `501`.
    #[error("{0}")]
    EditingDisabled(String),
    /// `503`.
    #[error("{0}")]
    Unavailable(String),
    /// A file is listed by its provider but not on this device yet. `503`
    /// with `Retry-After`.
    #[error("{0}")]
    NotDownloaded(String),
    /// `500`.
    #[error("{0}")]
    Internal(String),
}

/// Seconds a client waits before retrying [`AppError::NotDownloaded`].
const NOT_DOWNLOADED_RETRY_SECS: &str = "2";

impl AppError {
    /// The HTTP status.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::EditingDisabled(_) => StatusCode::NOT_IMPLEMENTED,
            Self::Unavailable(_) | Self::NotDownloaded(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let retry = matches!(self, Self::NotDownloaded(_));
        let mut response = (self.status(), self.to_string()).into_response();
        if retry {
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static(NOT_DOWNLOADED_RETRY_SECS),
            );
        }
        response
    }
}

/// A JSON body, or the `400` naming what was wrong with it.
pub(crate) fn json_body<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    payload
        .map(|Json(body)| body)
        .map_err(|rejection| AppError::BadRequest(format!("invalid request body: {rejection}")))
}

/// Run `job` on the blocking pool within the host's `slots` (its report
/// scheduler's, so the assistant never runs more blocking work than the
/// host allows), and wrap the result as JSON.
pub(crate) async fn compute<T, F>(
    slots: &'static tokio::sync::Semaphore,
    job: F,
) -> Result<Json<T>, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let Ok(_permit) = slots.acquire().await else {
        return Err(AppError::Unavailable(
            "the report scheduler is shutting down".to_string(),
        ));
    };
    match tokio::task::spawn_blocking(job).await {
        Ok(result) => result.map(Json),
        Err(error) => Err(AppError::Internal(format!(
            "the report task failed: {error}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_render_as_plain_text_with_their_status() {
        let response = AppError::Conflict("changed".into()).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let response = AppError::NotDownloaded("later".into()).into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(axum::http::header::RETRY_AFTER),
            Some(&axum::http::HeaderValue::from_static("2"))
        );
    }
}
