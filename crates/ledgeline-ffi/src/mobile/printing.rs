//! Printing a page to PDF natively: what an app whose documents are web pages
//! (the invoicer's invoices, Reporter's reports) asks of its Swift side, and
//! how the Swift side says no. The same types in every app, so one Swift
//! printer serves them all.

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
    /// (`ledgeline-invoicer://localhost/.ledgeline-invoicer/export/<ticket>`,
    /// say): good once, within a minute. Load it in a web view whose scheme
    /// handler adds the bearer token, as the app's own does: its answer is
    /// a page that replaces itself with the document's page (WebKit does not
    /// follow a scheme handler's redirect), which then runs MBR's scripts.
    pub url: String,
    /// The file to write. Its folder exists.
    pub output_path: String,
    /// The folder's MBR `[pdf] paper`; `None` is the device's default (Letter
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
