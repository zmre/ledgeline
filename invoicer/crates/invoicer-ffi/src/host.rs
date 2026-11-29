//! [`InvoicerHost`]: what the Swift app does natively for the invoicer (plan
//! 51 V9), and [`HostNative`], which adapts it to the desktop's `Native`
//! trait (`ledgeline_invoicer::mobile::Native`) so the API's routes are the
//! desktop's, unchanged.
//!
//! | Desktop (`Native`)       | iOS (`InvoicerHost`)                                           |
//! |--------------------------|----------------------------------------------------------------|
//! | `Print` request          | [`InvoicerHost::print_pdf`]: an offscreen `WebPage` loads the export link, `exported(as: .pdf)` writes the file |
//! | `Share` request          | [`InvoicerHost::share`]: the share sheet (from the anchor on iPad) |
//! | `CopyFile` request       | [`InvoicerHost::copy_file`]: `UIPasteboard` with the file      |
//! | `open_url`               | [`InvoicerHost::open_url`]: Safari                             |
//! | `open_file`, `reveal_file` | [`InvoicerHost::open_file`]: Quick Look (iOS has no Finder to reveal in, and Quick Look runs nothing) |
//! | `pick_file`              | [`InvoicerHost::pick_file`]: the document picker               |
//! | `open_in_ledgeline`      | [`InvoicerHost::open_in_ledgeline`]: `ledgeline-app://open?books=…` (V10) |
//!
//! **Threads.** Every call comes from one of the invoicer's background
//! threads, never the main thread. The `async` methods are UniFFI foreign
//! futures: Swift does its UI work on the main actor and completes them
//! whenever it is done; Rust never blocks a request on them. The plain
//! methods must return promptly (hop to the main queue and return).
//!
//! **Paths** are absolute: a file in the books folder (inside the app's
//! security scope) or an exported PDF in the app's own cache.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_invoicer::mobile::pdf_config::{Orientation, ReadySignal};
use ledgeline_invoicer::mobile::{
    Anchor, Capabilities, Native, NativeRequest, ORIGIN, PrintJob, Printed,
};

/// What the host can do. The SPA hides what it can't; the routes answer
/// `503` for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct HostCapabilities {
    /// Print a page to PDF ([`InvoicerHost::print_pdf`]).
    pub pdf: bool,
    /// The share sheet ([`InvoicerHost::share`]).
    pub share: bool,
    /// A file on the pasteboard ([`InvoicerHost::copy_file`]).
    pub copy_file: bool,
    /// Open a URL in Safari ([`InvoicerHost::open_url`]). Without it the
    /// SPA opens the link itself.
    pub open_url: bool,
    /// Quick Look ([`InvoicerHost::open_file`]).
    pub open_file: bool,
    /// The document picker ([`InvoicerHost::pick_file`]).
    pub pick_file: bool,
    /// Ledgeline is installed ([`InvoicerHost::open_in_ledgeline`]).
    pub open_ledgeline: bool,
}

/// A paper size, in inches, portrait.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct PaperSize {
    /// As MBR's `[pdf] paper` names it: `letter`, `a4`, `legal`, or the
    /// custom size as written (`210x297mm`).
    pub name: String,
    pub width_in: f64,
    pub height_in: f64,
}

/// One page to print to PDF.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct PrintRequest {
    /// The one-time export link on the app's scheme
    /// (`ledgeline-invoicer://localhost/.ledgeline-invoicer/export/<ticket>`):
    /// good once, within a minute. Load it in a web view whose scheme
    /// handler adds the bearer token, as the app's own does: its answer is
    /// a page that replaces itself with the invoice's page (WebKit does not
    /// follow a scheme handler's redirect), which then runs MBR's scripts.
    pub url: String,
    /// The file to write. Its folder exists.
    pub output_path: String,
    /// The books' MBR `[pdf] paper`; `None` is the device's default (Letter
    /// in the US and Canada, else A4). A template's own `@page` wins.
    pub paper: Option<PaperSize>,
    pub landscape: bool,
    /// The page margin, a CSS `margin` shorthand (`0.6in 0.5in`).
    pub margin: String,
    /// Print a header and footer (title, date, page numbers).
    pub page_numbers: bool,
    /// How long to wait for the page to be ready before printing anyway,
    /// with a warning.
    pub timeout_ms: u64,
    /// Print on `load` plus `document.fonts.ready`; otherwise wait for the
    /// page's own `mbr:export-ready:` signal (MBR's export partial).
    pub ready_on_load: bool,
}

/// What a print produced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct PrintResult {
    /// The size of the file written.
    pub bytes: u64,
    /// Anything the user should hear about (the page was not ready in time).
    pub warnings: Vec<String>,
}

/// Where the share sheet points from on iPad: the button, in the page's CSS
/// pixels from the top left of the web view's content.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct ShareAnchor {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Why the host couldn't do it. The message reaches the user (the API's
/// error envelope).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Error))]
pub enum HostError {
    #[error("{message}")]
    Failed { message: String },
}

/// A Swift error that is not a `HostError` (or a panic across the boundary)
/// still has to come back as one.
#[cfg(target_vendor = "apple")]
impl From<uniffi::UnexpectedUniFFICallbackError> for HostError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: error.reason,
        }
    }
}

/// The app's native side. See the [module docs](self).
#[cfg_attr(target_vendor = "apple", uniffi::export(with_foreign))]
#[async_trait::async_trait]
pub trait InvoicerHost: Send + Sync {
    /// What this device can do now (called per request: may change, e.g.
    /// Ledgeline installed meanwhile). Must return at once.
    fn capabilities(&self) -> HostCapabilities;

    /// Print [`PrintRequest::url`] to [`PrintRequest::output_path`].
    async fn print_pdf(&self, request: PrintRequest) -> Result<PrintResult, HostError>;

    /// Show the share sheet for the file at `path`, from `anchor` on iPad.
    /// Completes once the sheet is shown (not when the user finishes).
    async fn share(&self, path: String, anchor: Option<ShareAnchor>) -> Result<(), HostError>;

    /// Put the file at `path` on the pasteboard.
    async fn copy_file(&self, path: String) -> Result<(), HostError>;

    /// Open `url` (vetted: plain `https`) in Safari. Must return at once.
    fn open_url(&self, url: String) -> Result<(), HostError>;

    /// Show the file at `path` in Quick Look. Must return at once.
    fn open_file(&self, path: String) -> Result<(), HostError>;

    /// Show the document picker, starting at `start` (a folder), titled
    /// `title`; the chosen file's path, or `None` when cancelled. A file
    /// outside the books folder must stay readable after this returns (copy
    /// it in, or keep its security scope).
    async fn pick_file(&self, start: String, title: String) -> Result<Option<String>, HostError>;

    /// Open these books in Ledgeline (`journal`: their main journal).
    async fn open_in_ledgeline(&self, journal: String) -> Result<(), HostError>;
}

/// [`InvoicerHost`] as the API's `Native`. See the [module docs](self).
pub(crate) struct HostNative {
    host: Arc<dyn InvoicerHost>,
    /// The open books' runtime: the async requests are awaited on it.
    runtime: tokio::runtime::Handle,
}

impl HostNative {
    pub(crate) fn new(host: Arc<dyn InvoicerHost>, runtime: tokio::runtime::Handle) -> Self {
        Self { host, runtime }
    }
}

impl Native for HostNative {
    fn capabilities(&self) -> Capabilities {
        let caps = self.host.capabilities();
        Capabilities {
            pdf: caps.pdf,
            share: caps.share,
            copy_file: caps.copy_file,
            open_url: caps.open_url,
            open_file: caps.open_file,
            pick_file: caps.pick_file,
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
            NativeRequest::Share {
                file,
                anchor,
                reply,
            } => {
                let anchor = anchor.map(share_anchor);
                self.runtime.spawn(async move {
                    let shared = host.share(path_string(&file), anchor).await;
                    let _ = reply.send(shared.map_err(|e| e.to_string()));
                });
            }
            NativeRequest::CopyFile { file, reply } => {
                self.runtime.spawn(async move {
                    let copied = host.copy_file(path_string(&file)).await;
                    let _ = reply.send(copied.map_err(|e| e.to_string()));
                });
            }
        }
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.host
            .open_url(url.to_string())
            .map_err(|e| e.to_string())
    }

    fn open_file(&self, file: &Path) -> Result<(), String> {
        self.host
            .open_file(path_string(file))
            .map_err(|e| e.to_string())
    }

    fn reveal_file(&self, file: &Path) -> Result<(), String> {
        // No Finder: Quick Look shows any file without running it.
        self.open_file(file)
    }

    fn pick_file(&self, start: &Path, title: &str) -> Result<Option<PathBuf>, String> {
        // Called off the async runtime (the trait's contract), so waiting
        // here holds a blocking thread, never a worker.
        futures::executor::block_on(self.host.pick_file(path_string(start), title.to_string()))
            .map(|picked| picked.map(PathBuf::from))
            .map_err(|e| e.to_string())
    }

    fn open_in_ledgeline(&self, journal: &Path) -> Result<(), String> {
        futures::executor::block_on(self.host.open_in_ledgeline(path_string(journal)))
            .map_err(|e| e.to_string())
    }
}

/// A desktop print job as the host is asked for it: the export link moved
/// onto the app's scheme, MBR's `[pdf]` settings spelled out.
fn print_request(job: &PrintJob) -> PrintRequest {
    let pdf = &job.pdf;
    PrintRequest {
        url: on_app_scheme(&job.url),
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
        ready_on_load: job.ready_on_load || pdf.ready == ReadySignal::Load,
    }
}

/// `url` on [`ORIGIN`]. The PDF route builds its link from the request's
/// `Host` as `http://localhost/…` (the desktop's server is plain http); the
/// path is what matters, and the app serves it on its own scheme.
pub(crate) fn on_app_scheme(url: &str) -> String {
    let path = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest.find('/').map_or("/", |i| &rest[i..]));
    format!("{ORIGIN}{path}")
}

fn share_anchor(anchor: Anchor) -> ShareAnchor {
    ShareAnchor {
        x: anchor.x,
        y: anchor.y,
        width: anchor.width,
        height: anchor.height,
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_export_link_moves_onto_the_apps_scheme() {
        assert_eq!(
            on_app_scheme("http://localhost/.ledgeline-invoicer/export/abc"),
            "ledgeline-invoicer://localhost/.ledgeline-invoicer/export/abc"
        );
        assert_eq!(
            on_app_scheme("http://127.0.0.1:5199/x?y=1"),
            "ledgeline-invoicer://localhost/x?y=1"
        );
        assert_eq!(
            on_app_scheme("http://localhost"),
            "ledgeline-invoicer://localhost/"
        );
        assert_eq!(
            on_app_scheme("/already/a/path"),
            "ledgeline-invoicer://localhost/already/a/path"
        );
    }
}
