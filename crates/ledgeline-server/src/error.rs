//! One error type for the native `/api/*` surface (CLEANUP.md DRY-4).
//!
//! Both native API modules used to declare their own
//! `type ApiError = (StatusCode, String)` and build the tuple ad hoc at ~15
//! sites, with the status→condition mapping living in two private functions
//! (`reports_api::report_error`, `edit_api::edit_error`) that nothing connected.
//! Every fallible engine call therefore carried a `.map_err(…)` closure whose
//! only job was to re-state that mapping.
//!
//! [`AppError`] replaces both. It names the failure CLASS rather than an HTTP
//! constant, implements [`IntoResponse`], and — because it has
//! `From<ReportError>` and `From<EditError>` — lets every one of those call
//! sites collapse to a bare `?`.
//!
//! # The body stays `text/plain`, deliberately
//!
//! The obvious next step would be a JSON error body carrying a machine-readable
//! code. That would be a BREAKING change to a contract the SPA already depends
//! on: `web/src/lib/api/native.ts` reads the write path's error body with
//! `response.text()` and hands the string, verbatim and unparsed, to
//! `ValidationError` / `NotFoundError` / `ConflictError` /
//! `NativeApiUnavailableError` — whose `.message` the edit popup and the setup
//! modal display to the user. Switching to JSON would show people a raw
//! `{"code":…}` blob.
//!
//! So [`into_response`](AppError::into_response) delegates to the exact
//! `(StatusCode, String)` rendering the tuple alias produced, and the status +
//! media type + body bytes of every error are pinned by
//! `tests/error_surface.rs`. The enum discriminant is the machine-readable code
//! the finding asked for; it is simply not on the wire yet. Putting it there is
//! a one-line change here plus a matching change in `native.ts` — which is a
//! coordinated Rust+SPA change, not a refactor.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ledgeline_core::EditError;
use ledgeline_core::reports::ReportError;
use ledgeline_core::rules::RulesError;
use thiserror::Error;

/// A failed `/api/*` request: the class of failure plus the sentence the client
/// (and, on the write path, the user) sees.
///
/// The variants are named for the CONDITION, not the status code — the
/// status is derived in exactly one place ([`AppError::status`]), so the
/// mapping can no longer drift between modules the way `report_error` and
/// `edit_error` could.
///
/// `Display` is the response body verbatim, so a message is written once, at
/// the site that knows what went wrong.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum AppError {
    /// The request asked something we cannot answer: a malformed date, an
    /// unknown interval, an out-of-range count, an amount the journal must
    /// never be asked to hold. `400`.
    #[error("{0}")]
    BadRequest(String),
    /// The addressed transaction (or posting) does not exist. `404`.
    #[error("{0}")]
    NotFound(String),
    /// The journal file changed on disk under us; the client should re-fetch
    /// and retry. `409` — the SPA's `ConflictError`.
    #[error("{0}")]
    Conflict(String),
    /// This server has no editor bound, so the write path is unavailable.
    /// `501` — the SPA's `NativeApiUnavailableError`.
    #[error("{0}")]
    EditingDisabled(String),
    /// The report scheduler is shutting down. `503`.
    #[error("{0}")]
    Unavailable(String),
    /// A file the request needs is listed by its file provider (iCloud Drive,
    /// …) but its content is not on this device yet — the vault's
    /// `NotDownloaded`, which reaches here as an `io::ErrorKind::WouldBlock`.
    /// `503` with a `Retry-After`: the download has been (or can be) asked
    /// for, and the same request is expected to succeed once it lands.
    #[error("{0}")]
    NotDownloaded(String),
    /// An invariant broke, or an operation that cannot fail for realistic data
    /// did. `500`.
    #[error("{0}")]
    Internal(String),
}

/// Bank sync's error, which names the same classes one for one (it lives in
/// `ledgeline-sync`, which can't depend on this crate), so the status and
/// the sentence come through unchanged in both directions.
impl From<ledgeline_sync::runner::SyncError> for AppError {
    fn from(error: ledgeline_sync::runner::SyncError) -> Self {
        use ledgeline_sync::runner::SyncError as E;
        match error {
            E::BadRequest(message) => Self::BadRequest(message),
            E::NotFound(message) => Self::NotFound(message),
            E::Conflict(message) => Self::Conflict(message),
            E::EditingDisabled(message) => Self::EditingDisabled(message),
            E::Unavailable(message) => Self::Unavailable(message),
            E::NotDownloaded(message) => Self::NotDownloaded(message),
            E::Internal(message) => Self::Internal(message),
        }
    }
}

impl From<AppError> for ledgeline_sync::runner::SyncError {
    fn from(error: AppError) -> Self {
        match error {
            AppError::BadRequest(message) => Self::BadRequest(message),
            AppError::NotFound(message) => Self::NotFound(message),
            AppError::Conflict(message) => Self::Conflict(message),
            AppError::EditingDisabled(message) => Self::EditingDisabled(message),
            AppError::Unavailable(message) => Self::Unavailable(message),
            AppError::NotDownloaded(message) => Self::NotDownloaded(message),
            AppError::Internal(message) => Self::Internal(message),
        }
    }
}

/// The `501` returned when this state has no editor bound (it was built from a
/// parsed journal with no backing file, or the editor was unbound after a
/// failure it could not recover from).
///
/// It lives here rather than in [`edit_api`](crate::edit_api) because BOTH write
/// surfaces answer with it — the transaction endpoints and the rules-file `PUT`
/// — and the SPA matches on the sentence, not the status: `native.ts` turns a
/// `501` into a `NativeApiUnavailableError` whose `.message` the setup modal
/// shows verbatim. Two copies of this string is two copies of a user-facing
/// sentence, and `tests/error_surface.rs` pins it.
pub(crate) fn editing_disabled() -> AppError {
    AppError::EditingDisabled(
        "editing is not enabled: this server was started without a journal file bound to an editor"
            .to_string(),
    )
}

impl AppError {
    /// The HTTP status this failure is reported with — the single source of
    /// truth for the mapping.
    pub(crate) fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::EditingDisabled(_) => StatusCode::NOT_IMPLEMENTED,
            Self::Unavailable(_) | Self::NotDownloaded(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The same failure class with a different sentence — how a caller adds
    /// context without re-deciding the status.
    pub(crate) fn with_message(self, message: String) -> Self {
        match self {
            Self::BadRequest(_) => Self::BadRequest(message),
            Self::NotFound(_) => Self::NotFound(message),
            Self::Conflict(_) => Self::Conflict(message),
            Self::EditingDisabled(_) => Self::EditingDisabled(message),
            Self::Unavailable(_) => Self::Unavailable(message),
            Self::NotDownloaded(_) => Self::NotDownloaded(message),
            Self::Internal(_) => Self::Internal(message),
        }
    }

    /// `otherwise`, unless `error` is a not-downloaded file — then the `503`
    /// that tells the client to retry. For the storage failures the handlers
    /// render themselves (a rules file, a projection, the journal).
    pub(crate) fn unless_not_downloaded(error: &std::io::Error, otherwise: Self) -> Self {
        if error.kind() == std::io::ErrorKind::WouldBlock {
            Self::NotDownloaded(format!(
                "{otherwise}. The file is not downloaded to this device yet; its download was \
                 requested, so try again shortly."
            ))
        } else {
            otherwise
        }
    }
}

/// The `500` for a response that could not be assembled (`Response::builder`
/// refusing a header). Unreachable with the constant headers every caller
/// passes, but never a bodyless `500`: the client shows the sentence.
pub(crate) fn response_build_failed(error: &axum::http::Error) -> Response {
    AppError::Internal(format!(
        "Internal error: the server could not assemble its response ({error})."
    ))
    .into_response()
}

/// How many lines of an external tool's stderr an error message carries.
pub(crate) const TOOL_OUTPUT_LINES: usize = 15;

/// The last [`TOOL_OUTPUT_LINES`] lines of `stderr` (hledger's own message is
/// at the end; a long parse error or a stack of warnings before it would
/// otherwise make the sentence too long for the SPA to show), with a note
/// saying how many lines were left out.
pub(crate) fn tool_output_tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.trim_end().lines().collect();
    if lines.len() <= TOOL_OUTPUT_LINES {
        return lines.join("\n");
    }
    let omitted = lines.len() - TOOL_OUTPUT_LINES;
    format!(
        "… ({omitted} earlier line{} omitted)\n{}",
        if omitted == 1 { "" } else { "s" },
        lines[omitted..].join("\n")
    )
}

/// Seconds a client should wait before retrying a [`AppError::NotDownloaded`].
/// Short: a journal is small, and the download was already asked for.
const NOT_DOWNLOADED_RETRY_SECS: &str = "2";

impl IntoResponse for AppError {
    /// Renders exactly as the `(StatusCode, String)` tuple this type replaced:
    /// the status, `Content-Type: text/plain; charset=utf-8`, and the message
    /// as the body. See the module docs for why it is not JSON. A
    /// [`AppError::NotDownloaded`] adds a `Retry-After`.
    ///
    /// An [`AppError::Internal`] also carries its message in the response's
    /// extensions, where the shell's logging layer
    /// (`ledgeline_shell::security::log_server_errors`) finds it and logs it
    /// with the request's method and path: a `500` is our bug, and its sentence
    /// is the one thing a bug report needs.
    fn into_response(self) -> Response {
        let retry = matches!(self, Self::NotDownloaded(_));
        let internal = matches!(self, Self::Internal(_));
        let message = self.to_string();
        let mut response = (self.status(), message.clone()).into_response();
        if internal {
            response
                .extensions_mut()
                .insert(ledgeline_shell::logging::ErrorMessage(message));
        }
        if retry {
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static(NOT_DOWNLOADED_RETRY_SECS),
            );
        }
        response
    }
}

/// A bad bucket key is a client error; a decimal overflow is ours. Both are
/// unreachable for realistic journals, but neither is unwrapped.
///
/// # Why the table is only two rows
///
/// It used to carry four more: a `400` each for an `account` directive whose
/// `issection:`, `bsterm:`, `holdings:` or `valuation:` value was outside its
/// closed vocabulary. The reasoning was that such a response FAILS rather than
/// serving a plausible statement with a box reading zero, and that the sentence
/// naming the account and the valid codes reaches a human.
///
/// The first half was wrong. The cause of those four was the JOURNAL, not the
/// request, and a whole-response failure is far too blunt an instrument for it:
/// one mistyped `issection:` took down the entire P&L tab, and one mistyped
/// `holdings:` took down both Holdings tabs, Insights, and the Problems drawer's
/// own `stock-*` findings along with it. A typo in one directive is not a reason
/// to stop answering questions about the other nine hundred.
///
/// The second half was right, and it is what survives: those tags now read an
/// unrecognized value as UNDECLARED, so the report renders on its documented
/// fallback, and `wire::journal_to_tag_diagnostics` emits the same naming
/// sentence as an `account-tag` warning in the Problems drawer — the home this
/// comment used to say was the better one.
///
/// What is left divides cleanly on the old axis. [`ReportError::InvalidBucketKey`]
/// is a `400` because its cause really is the REQUEST — an `interval` or period
/// the caller sent — and [`ReportError::Decimal`] is a `500` because its cause is
/// an arithmetic invariant of ours; `500` is reserved here for "our bug, nothing
/// you can do". [`ReportError::BalanceAssignment`] — a `~` rule's assignment
/// hledger refuses to expand — is the journal's to fix, so a `400` with
/// hledger's sentence.
impl From<ReportError> for AppError {
    fn from(error: ReportError) -> Self {
        let message = error.to_string();
        match error {
            ReportError::InvalidBucketKey(_) | ReportError::BalanceAssignment(_) => {
                Self::BadRequest(message)
            }
            ReportError::Decimal(_) => Self::Internal(message),
        }
    }
}

/// The `EditError` → HTTP table, moved here verbatim from `edit_api`.
///
/// A `409` is the one the client must act on: it means the file changed under
/// us and the edit did NOT land.
impl From<EditError> for AppError {
    fn from(error: EditError) -> Self {
        let message = error.to_string();
        match error {
            EditError::ExternalChange => Self::Conflict(message),
            EditError::Unbalanced(_)
            | EditError::Unsupported(_)
            | EditError::ParseInvalidAfterEdit(_)
            | EditError::RoundTripMismatch(_)
            | EditError::LineRefused { .. }
            // A refusal the user can read and act on, never a fault: an
            // automatic write would have reached a shared file outside the
            // books (#157).
            | EditError::OutsideFolder { .. } => Self::BadRequest(message),
            EditError::TransactionNotFound(_) | EditError::PostingNotFound { .. } => {
                Self::NotFound(message)
            }
            EditError::Io(ref io) if io.kind() == std::io::ErrorKind::WouldBlock => {
                Self::NotDownloaded(message)
            }
            EditError::Io(_)
            // Half-landed and named: the message lists the files that hold
            // the new text, which is the one thing the user must be told.
            | EditError::PartiallySaved { .. }
            | EditError::Parse(_)
            | EditError::Decimal(_)
            | EditError::Internal(_) => Self::Internal(message),
            // Reached only if a `BulkTransaction` escapes unwrapped — in the
            // current wiring `edit_api::apply_additions` always destructures it
            // (to recover the attributable index) before any `EditError` of
            // this shape reaches a `?`/`From` conversion, so this arm exists
            // for exhaustiveness rather than a route anything takes today. A
            // `BulkTransaction` is exactly its wrapped failure, just attributed
            // to one input transaction, so it gets the SAME classification —
            // with THIS variant's own message (which names the batch position).
            EditError::BulkTransaction { source, .. } => Self::from(*source).with_message(message),
        }
    }
}

/// The `RulesError` → HTTP table, mirroring [`From<EditError>`] above.
///
/// Every variant but one is the client's fault: a stale item id, a duplicated
/// or omitted one, a construct the edit policy will not rewrite, a value this
/// engine will not write, an arrangement in which two constructs would re-parse
/// as one. The exception is `RoundTripMismatch`, which stays a `500`.
///
/// # Why `RoundTripMismatch` is still a `500`
///
/// It was ROUTINELY reachable, and that was the bug rather than the mapping.
/// A conditional table's extent ends at a blank line, so a table written at EOF
/// carried no terminator; appending a rule after one produced text in which the
/// new block re-parsed as further table rows, `verify` refused (correctly), and
/// an ordinary "add a rule" answered `500` with a sentence naming nothing the
/// user could do. The engine now supplies that blank line the moment the table
/// stops being last, exactly as it already supplied a missing final newline.
///
/// What remains behind `RoundTripMismatch` is genuinely ours: the rendered text
/// did not match what the plan renders, or the re-parse did not tile.
/// [`rules_api`](crate::rules_api) verifies [`RulesDoc::apply`]'s own output —
/// the only supported way to use the pair — so no request body can reach either
/// without a bug in this codebase. `500` is the honest answer to that.
///
/// The caller-caused half moved to `WouldMergeConstructs`, a `400`: some extents
/// are ended by the KIND of the next line (a bare `if` with no assignments reads
/// any column-1 line beneath it as another matcher), where there is no
/// terminator to supply and the arrangement really is the caller's to change.
/// Its sentence names the offending position and what to do instead.
///
/// There is deliberately no `409` row: `RulesError` never observes the
/// filesystem (it is `Clone`/`PartialEq` precisely because it carries no
/// [`std::io::Error`]), so optimistic-concurrency conflicts are raised by
/// [`rules_api`](crate::rules_api), which is the layer that read the bytes.
///
/// [`RulesDoc::apply`]: ledgeline_core::rules::RulesDoc::apply
impl From<RulesError> for AppError {
    fn from(error: RulesError) -> Self {
        let message = error.to_string();
        match error {
            RulesError::UnknownItem(_)
            | RulesError::DuplicateItem(_)
            | RulesError::MissingItems(_)
            | RulesError::NotEditable { .. }
            | RulesError::Invalid(_)
            | RulesError::BomMustLeadDocument
            | RulesError::WouldMergeConstructs(_) => Self::BadRequest(message),
            RulesError::RoundTripMismatch => Self::Internal(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::decimal::DecError;
    use ledgeline_core::rules::ItemId;

    #[test]
    fn tool_output_keeps_the_last_lines_and_counts_the_rest() {
        assert_eq!(tool_output_tail("one\ntwo\n"), "one\ntwo");
        let long: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let tail = tool_output_tail(&long);
        assert!(
            tail.starts_with("… (5 earlier lines omitted)\nline 6\n"),
            "{tail}"
        );
        assert!(tail.ends_with("line 20"), "{tail}");
        assert_eq!(tail.lines().count(), TOOL_OUTPUT_LINES + 1);
    }

    /// An internal error carries its sentence twice: as the body the SPA
    /// shows, and as the extension the shell's log line reads.
    #[test]
    fn an_internal_error_carries_its_message_for_the_log() {
        let response = AppError::Internal("Internal error: kaboom".into()).into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let logged = response
            .extensions()
            .get::<ledgeline_shell::logging::ErrorMessage>()
            .map(|message| message.0.clone());
        assert_eq!(logged.as_deref(), Some("Internal error: kaboom"));
        let client = AppError::BadRequest("nope".into()).into_response();
        assert!(
            client
                .extensions()
                .get::<ledgeline_shell::logging::ErrorMessage>()
                .is_none(),
            "a client error is the request's fault and is not logged as ours"
        );
    }

    /// The status table in full. It used to live in two private functions in
    /// two modules; this is the test neither of them had.
    #[test]
    fn each_variant_maps_to_its_status() {
        let cases = [
            (AppError::BadRequest(String::new()), StatusCode::BAD_REQUEST),
            (AppError::NotFound(String::new()), StatusCode::NOT_FOUND),
            (AppError::Conflict(String::new()), StatusCode::CONFLICT),
            (
                AppError::EditingDisabled(String::new()),
                StatusCode::NOT_IMPLEMENTED,
            ),
            (
                AppError::Unavailable(String::new()),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                AppError::NotDownloaded(String::new()),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                AppError::Internal(String::new()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.status(), expected, "{error:?}");
        }
    }

    /// A converted error keeps the source's own sentence — the response body is
    /// the engine's message, not a re-worded one.
    #[test]
    fn conversions_preserve_the_status_and_the_message() {
        let bucket = ReportError::InvalidBucketKey("2026-00".to_string());
        let expected = bucket.to_string();
        let converted = AppError::from(bucket);
        assert_eq!(converted.status(), StatusCode::BAD_REQUEST);
        assert_eq!(converted.to_string(), expected);

        assert_eq!(
            AppError::from(ReportError::Decimal(DecError::Overflow)).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );

        let missing = EditError::TransactionNotFound(7);
        let expected = missing.to_string();
        let converted = AppError::from(missing);
        assert_eq!(converted.status(), StatusCode::NOT_FOUND);
        assert_eq!(converted.to_string(), expected);

        assert_eq!(
            AppError::from(EditError::ExternalChange).status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            AppError::from(EditError::Unbalanced(Default::default())).status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            AppError::from(EditError::Internal("x".to_string())).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    /// One row per [`RulesError`] variant, so adding a variant to the engine
    /// without deciding its status fails here rather than defaulting to a `500`
    /// in front of a user who typed a bad account name.
    /// A not-downloaded file (the vault's `NotDownloaded`, carried as
    /// `WouldBlock`) is a retryable `503`, never the `500` an unexplained I/O
    /// failure gets — and only that kind is.
    #[test]
    fn a_not_downloaded_file_is_a_503_with_a_retry_hint() {
        let blocked = EditError::Io(std::io::Error::from(std::io::ErrorKind::WouldBlock));
        let converted = AppError::from(blocked);
        assert!(matches!(converted, AppError::NotDownloaded(_)));
        let response = converted.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers()[axum::http::header::RETRY_AFTER],
            NOT_DOWNLOADED_RETRY_SECS
        );

        let other = EditError::Io(std::io::Error::other("disk on fire"));
        assert_eq!(
            AppError::from(other).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert!(
            !AppError::Internal(String::new())
                .into_response()
                .headers()
                .contains_key(axum::http::header::RETRY_AFTER)
        );

        let read = std::io::Error::from(std::io::ErrorKind::WouldBlock);
        let mapped =
            AppError::unless_not_downloaded(&read, AppError::Internal("could not read x".into()));
        assert!(
            matches!(mapped, AppError::NotDownloaded(ref m) if m.starts_with("could not read x"))
        );
        let plain = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(matches!(
            AppError::unless_not_downloaded(&plain, AppError::Internal("x".into())),
            AppError::Internal(_)
        ));
    }

    #[test]
    fn every_rules_error_variant_maps_to_its_status() {
        let cases = [
            (RulesError::UnknownItem(3), StatusCode::BAD_REQUEST),
            (RulesError::DuplicateItem(3), StatusCode::BAD_REQUEST),
            (
                RulesError::MissingItems("2, 5".to_string()),
                StatusCode::BAD_REQUEST,
            ),
            (
                RulesError::NotEditable {
                    id: Some(ItemId(4)),
                    why: "item 4 is an `include`".to_string(),
                },
                StatusCode::BAD_REQUEST,
            ),
            (
                RulesError::Invalid("a matcher pattern may not be empty".to_string()),
                StatusCode::BAD_REQUEST,
            ),
            (RulesError::BomMustLeadDocument, StatusCode::BAD_REQUEST),
            // The caller's arrangement, so the caller's error — see the
            // conversion's docs for what stayed a `500` and why.
            (RulesError::WouldMergeConstructs(2), StatusCode::BAD_REQUEST),
            (
                RulesError::RoundTripMismatch,
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ];
        for (error, expected) in cases {
            let message = error.to_string();
            let converted = AppError::from(error);
            assert_eq!(converted.status(), expected, "{message}");
            assert_eq!(
                converted.to_string(),
                message,
                "a converted error must keep the engine's own sentence"
            );
        }
    }
}
