//! [`ReporterHost`]: what the Swift app does natively for Reporter, and
//! [`HostNative`], which adapts it to the desktop's `Native` trait
//! (`ledgeline_reporter::mobile::Native`) so the API's routes are the
//! desktop's, unchanged.
//!
//! | Desktop (`Native`)  | iOS (`ReporterHost`)                                      |
//! |---------------------|-----------------------------------------------------------|
//! | `Print` request     | [`ReporterHost::print_pdf`]: an offscreen web view prints the export link |
//! | `Share` request     | [`ReporterHost::share`]: the share sheet                  |
//! | `save_as`           | a file in the app's cache, which `Share` then hands over  |
//! | `open_in_ledgeline` | [`ReporterHost::open_in_ledgeline`]: `ledgeline-app://open?books=…` |
//! | `pick_folder`       | none: the app's own books list opens folders              |
//!
//! **Threads.** Every call comes from one of Reporter's background threads,
//! never the main thread. The `async` methods are UniFFI foreign futures:
//! Swift does its UI work on the main actor and completes them whenever it is
//! done; Rust never blocks a request on them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_ffi::{HostError, PaperSize, PrintRequest, PrintResult};
use ledgeline_reporter::mobile::pdf_config::{Orientation, ReadySignal};
use ledgeline_reporter::mobile::{Capabilities, Native, NativeRequest, PrintJob, Printed};

/// What the host can do. The SPA hides what it can't; the routes answer
/// `503` for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct ReporterCapabilities {
    /// Print a page to PDF ([`ReporterHost::print_pdf`]).
    pub pdf: bool,
    /// The share sheet ([`ReporterHost::share`]): where exports go.
    pub share: bool,
    /// Ledgeline is installed ([`ReporterHost::open_in_ledgeline`]).
    pub open_ledgeline: bool,
}

/// The app's native side. See the [module docs](self).
#[cfg_attr(target_vendor = "apple", uniffi::export(with_foreign))]
#[async_trait::async_trait]
pub trait ReporterHost: Send + Sync {
    /// What this device can do now (called per request: may change, e.g.
    /// Ledgeline installed meanwhile). Must return at once.
    fn capabilities(&self) -> ReporterCapabilities;

    /// Print [`PrintRequest::url`] to [`PrintRequest::output_path`].
    async fn print_pdf(&self, request: PrintRequest) -> Result<PrintResult, HostError>;

    /// Show the share sheet for the file at `path`. Completes once the sheet
    /// is shown (not when the user finishes).
    async fn share(&self, path: String) -> Result<(), HostError>;

    /// Open these books in Ledgeline (`journal`: the report's journal).
    async fn open_in_ledgeline(&self, journal: String) -> Result<(), HostError>;
}

/// [`ReporterHost`] as the API's `Native`. See the [module docs](self).
pub(crate) struct HostNative {
    host: Arc<dyn ReporterHost>,
    /// The open folder's runtime: the async requests are awaited on it.
    runtime: tokio::runtime::Handle,
    /// Where exports are written before they are shared.
    exports: PathBuf,
}

impl HostNative {
    pub(crate) fn new(
        host: Arc<dyn ReporterHost>,
        runtime: tokio::runtime::Handle,
        exports: PathBuf,
    ) -> Self {
        Self {
            host,
            runtime,
            exports,
        }
    }
}

impl Native for HostNative {
    fn capabilities(&self) -> Capabilities {
        let caps = self.host.capabilities();
        Capabilities {
            pdf: caps.pdf,
            dialogs: false,
            share: caps.share,
            open_ledgeline: caps.open_ledgeline,
        }
    }

    fn submit(&self, request: NativeRequest) {
        let host = Arc::clone(&self.host);
        // The reply channels answer; a dropped request (the runtime gone)
        // is the app closing, which the caller hears as such.
        match request {
            NativeRequest::Print(job, reply) => {
                let request = print_request(&job);
                self.runtime.spawn(async move {
                    let printed = host
                        .print_pdf(request)
                        .await
                        .map(|done| Printed {
                            bytes: done.bytes,
                            warnings: done.warnings,
                        })
                        .map_err(|e| e.to_string());
                    let _ = reply.send(printed);
                });
            }
            NativeRequest::Share(file, reply) => {
                self.runtime.spawn(async move {
                    let shared = host.share(path_string(&file)).await;
                    let _ = reply.send(shared.map_err(|e| e.to_string()));
                });
            }
        }
    }

    fn pick_folder(&self) -> Result<Option<PathBuf>, String> {
        Err("open other books from the app's list".to_string())
    }

    fn save_as(
        &self,
        _start: &Path,
        name: &str,
        _filter: (&str, &str),
    ) -> Result<Option<PathBuf>, String> {
        std::fs::create_dir_all(&self.exports)
            .map_err(|e| format!("no room for the export: {e}"))?;
        Ok(Some(self.exports.join(name)))
    }

    fn open_in_ledgeline(&self, journal: &Path) -> Result<(), String> {
        // Called off the async runtime (the trait's contract), so waiting
        // here holds a blocking thread, never a worker.
        futures::executor::block_on(self.host.open_in_ledgeline(path_string(journal)))
            .map_err(|e| e.to_string())
    }
}

/// A desktop print job as the host is asked for it, MBR's `[pdf]` settings
/// spelled out.
fn print_request(job: &PrintJob) -> PrintRequest {
    let pdf = &job.pdf;
    PrintRequest {
        url: job.url.clone(),
        output_path: path_string(&job.output),
        paper: pdf.paper.map(|paper| {
            let (width_in, height_in) = paper.dimensions_in();
            PaperSize {
                name: paper.to_string(),
                width_in,
                height_in,
            }
        }),
        landscape: pdf.orientation == Orientation::Landscape,
        margin: pdf.margin.as_css().to_string(),
        page_numbers: pdf.page_numbers,
        timeout_ms: pdf.timeout_ms,
        ready_on_load: pdf.ready == ReadySignal::Load,
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
