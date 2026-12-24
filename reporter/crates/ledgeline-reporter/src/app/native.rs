//! What the API asks of the desktop: print a page to PDF (MBR's webview
//! export, on the tao event loop's thread), choose a folder, choose where
//! to save, open Ledgeline. A [`Native`] carries each request to the loop
//! and its answer back; a server-only build, or `--server` where the
//! platform can't print, has none and the routes answer `503`.
//!
//! The iOS app has one of its own ([`crate::mobile::Served::open`]): there is
//! no save dialog, so an export is written to the app's cache and handed to
//! the share sheet ([`Capabilities::share`]).
#![cfg_attr(not(any(feature = "gui", feature = "mobile")), allow(dead_code))]

use std::path::{Path, PathBuf};

use mbr_core::pdf_config::PdfConfig;
use serde::Serialize;
use tokio::sync::oneshot;

/// The answer to a request, sent back from the event loop. A dropped sender
/// means the app closed first.
pub type Reply<T> = oneshot::Sender<Result<T, String>>;

/// One page to print.
#[derive(Debug, Clone)]
pub struct PrintJob {
    /// The page, on this process's server (a one-time export link).
    pub url: String,
    /// The file to print to. Its folder must exist.
    pub output: PathBuf,
    /// The folder's MBR `[pdf]` settings.
    pub pdf: PdfConfig,
}

/// What a print produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printed {
    pub bytes: u64,
    pub warnings: Vec<String>,
}

/// A request for the main thread.
pub enum NativeRequest {
    Print(PrintJob, Reply<Printed>),
    /// Offer the file to other apps (the share sheet).
    #[cfg_attr(not(feature = "mobile"), allow(dead_code))]
    Share(PathBuf, Reply<()>),
}

/// What this process can do natively. The SPA hides what it can't.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Print a page to PDF.
    pub pdf: bool,
    /// The open-folder and save dialogs (the window).
    pub dialogs: bool,
    /// Exports go to the share sheet, not a save dialog (iOS).
    pub share: bool,
    /// Open the books in Ledgeline.
    pub open_ledgeline: bool,
}

/// The desktop, as the API sees it.
pub trait Native: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    /// Hand `request` to the loop; its reply comes through its sender.
    fn submit(&self, request: NativeRequest);
    /// The open-folder dialog (blocks: call off the async workers).
    ///
    /// # Errors
    /// When this process has no window.
    fn pick_folder(&self) -> Result<Option<PathBuf>, String>;
    /// Where to save a file named `name`: the save dialog's answer, starting
    /// in `start` (blocks), or with [`Capabilities::share`] a file in the
    /// app's own cache.
    ///
    /// # Errors
    /// When this process has no window.
    fn save_as(
        &self,
        start: &Path,
        name: &str,
        filter: (&str, &str),
    ) -> Result<Option<PathBuf>, String>;
    /// Open the books whose journal is `journal` in Ledgeline.
    ///
    /// # Errors
    /// When this process can't, or Ledgeline isn't installed.
    fn open_in_ledgeline(&self, journal: &Path) -> Result<(), String>;
}

/// Wait for a reply; a dropped sender is the app closing.
pub async fn answer<T>(reply: oneshot::Receiver<Result<T, String>>) -> Result<T, String> {
    reply
        .await
        .unwrap_or_else(|_| Err("the app closed before it finished".to_string()))
}
