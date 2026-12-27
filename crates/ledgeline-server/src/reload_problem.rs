//! Why the last re-read of the journal failed, for the banner over the books it
//! left on screen: `/api/journal` carries it as `reloadError` until a re-read
//! succeeds.

use ledgeline_core::redact::Redactor;
use ledgeline_core::{EditError, Journal, ParseError};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A failed re-read, as the client is told of it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReloadProblem {
    /// What is wrong, without the file and line when those are known.
    message: String,
    /// The file it is in, from the journal's folder, never an absolute path.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u32>,
    /// That file where it is, which the watcher must watch: the last good
    /// journal may never have read it.
    #[serde(skip)]
    pub(crate) source: Option<PathBuf>,
    /// Unique per failure, so the `ETag` moves with each one.
    #[serde(skip)]
    pub(crate) serial: u64,
}

impl ReloadProblem {
    /// `error`, met re-reading `journal`.
    pub(crate) fn of(error: &EditError, journal: &Journal) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let redactor = Redactor::for_journal(journal);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let EditError::Parse(ParseError::Located {
            source_name,
            line,
            message,
            ..
        }) = error
        else {
            return Self {
                message: redactor.apply(&error.to_string()),
                file: None,
                line: None,
                source: None,
                serial,
            };
        };
        Self {
            message: redactor.apply(message),
            file: Some(shown_file(source_name, journal, &redactor)),
            line: Some(*line),
            source: Some(PathBuf::from(source_name)),
            serial,
        }
    }
}

/// `source` from the main file's folder; outside it, what the redactor makes
/// of it, or its bare name.
fn shown_file(source: &str, journal: &Journal, redactor: &Redactor) -> String {
    let path = Path::new(source);
    let inside = journal
        .source_files
        .first()
        .and_then(|main| main.parent())
        .and_then(|dir| path.strip_prefix(dir).ok());
    if let Some(inside) = inside {
        return inside.to_string_lossy().replace('\\', "/");
    }
    let shown = redactor.apply(source);
    match Path::new(&shown).file_name() {
        Some(name) if Path::new(&shown).is_absolute() => name.to_string_lossy().into_owned(),
        _ => shown,
    }
}
