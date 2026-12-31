//! The [`Native`] requests, served on the tao event loop's thread (`gui`).
//!
//! Three loops host it, as in the invoicer: the window's ([`super::gui`]),
//! `--server`'s in a desktop build (PDF only), and the CLI's `export`
//! ([`super::pdf::run_cli`]). Each wraps a [`NativeEvent`] in its own event
//! type and hands every one to [`DesktopHost::handle`].
//!
//! **PDF** is MBR's `pdf_export::ExportSession`: a hidden window and
//! webview on the page, its ready signal, then the system's print to a
//! verified file. The dialogs are rfd's, called from a blocking thread (rfd
//! runs them on the main thread on macOS itself).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ::mbr::errors::PdfError as MbrPdfError;
use ::mbr::pdf_export::{
    self, ExportEvent, ExportSession, ExportSink, ExportViewOptions, JobId, OutputTarget, PdfFlags,
    PdfOptions, PendingOutput,
};
use ledgeline_shell::AppDirs;
use ledgeline_shell::gui as shell;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};

use super::APP;
use super::native::{Capabilities, Native, NativeRequest, PrintJob, Printed, Reply};

/// What the loop is asked to do: a request from the API, or progress of an
/// export in flight.
pub(crate) enum NativeEvent {
    Request(NativeRequest),
    Export(ExportEvent),
}

/// The journals the dialog lets through beside folders and protected files.
#[cfg(target_os = "macos")]
const JOURNAL_ENDINGS: [&str; 4] = ["journal", "hledger", "ledger", "j"];

/// The desktops whose dialogs and companion apps the window uses.
const DESKTOP: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));

/// What each kind of loop can do.
pub(crate) fn capabilities(window: bool) -> Capabilities {
    Capabilities {
        pdf: true,
        dialogs: window && DESKTOP,
        share: false,
        open_ledgeline: window && DESKTOP,
    }
}

/// Ask for the folder to open: or, on a Mac, for a protected file or a journal.
/// Blocks.
pub(super) fn pick_books() -> Option<PathBuf> {
    let dialog =
        rfd::FileDialog::new().set_title("Open a folder of reports, or a journal's folder");
    #[cfg(target_os = "macos")]
    let picked = dialog
        .add_filter(
            "Books",
            &[&JOURNAL_ENDINGS[..], shell::PROTECTED_FILE_ENDINGS].concat(),
        )
        .pick_file_or_folder();
    #[cfg(not(target_os = "macos"))]
    let picked = dialog.pick_folder();
    picked
}

/// The API's [`Native`]: posts each request to the loop.
pub(crate) struct LoopNative<E: 'static> {
    proxy: Mutex<EventLoopProxy<E>>,
    wrap: fn(NativeEvent) -> E,
    caps: Capabilities,
}

impl<E: 'static> LoopNative<E> {
    pub(crate) fn new(
        proxy: EventLoopProxy<E>,
        wrap: fn(NativeEvent) -> E,
        caps: Capabilities,
    ) -> Self {
        Self {
            proxy: Mutex::new(proxy),
            wrap,
            caps,
        }
    }
}

impl<E: Send + 'static> Native for LoopNative<E> {
    fn capabilities(&self) -> Capabilities {
        self.caps
    }

    fn submit(&self, request: NativeRequest) {
        let proxy = self.proxy.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = proxy.send_event((self.wrap)(NativeEvent::Request(request)));
    }

    fn pick_folder(&self) -> Result<Option<PathBuf>, String> {
        if !self.caps.dialogs {
            return Err("this process has no window to choose a folder from".to_string());
        }
        Ok(pick_books())
    }

    fn save_as(
        &self,
        start: &Path,
        name: &str,
        (label, extension): (&str, &str),
    ) -> Result<Option<PathBuf>, String> {
        if !self.caps.dialogs {
            return Err("this process has no window to save from".to_string());
        }
        Ok(rfd::FileDialog::new()
            .set_title("Save as")
            .set_directory(ledgeline_shell::gui::dialog_folder(start))
            .set_file_name(name)
            .add_filter(label, &[extension])
            .save_file())
    }

    fn open_in_ledgeline(&self, journal: &Path) -> Result<(), String> {
        if !self.caps.open_ledgeline {
            return Err("this process has no window to open Ledgeline from".to_string());
        }
        shell::companion::open(&shell::companion::LEDGELINE, journal)
    }
}

/// The sink MBR's exports report through: back into the loop.
pub(crate) fn export_sink<E: Send + 'static>(
    proxy: EventLoopProxy<E>,
    wrap: fn(NativeEvent) -> E,
) -> ExportSink {
    let proxy = Mutex::new(proxy);
    Arc::new(move |event| {
        let proxy = proxy.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = proxy.send_event(wrap(NativeEvent::Export(event)));
    })
}

/// Where the export's hidden webview keeps its WebView2 profile (Windows):
/// beside the window's, not inside it (the invoicer's reasoning).
pub(crate) fn export_webview_dir(dirs: &AppDirs) -> PathBuf {
    dirs.cache_dir
        .as_ref()
        .unwrap_or(&dirs.temp_dir)
        .join("webview2")
        .join(format!("{}-export", APP.log_prefix))
}

/// The loop thread's half: exports in flight.
pub(crate) struct DesktopHost {
    sink: ExportSink,
    view: ExportViewOptions,
    exports: HashMap<JobId, (ExportSession, Reply<Printed>)>,
}

impl DesktopHost {
    pub(crate) fn new(sink: ExportSink, dirs: &AppDirs) -> Self {
        Self {
            sink,
            view: ExportViewOptions::new().with_webview_data_dir(export_webview_dir(dirs)),
            exports: HashMap::new(),
        }
    }

    /// Serve `event`.
    pub(crate) fn handle<T: 'static>(
        &mut self,
        target: &EventLoopWindowTarget<T>,
        event: NativeEvent,
    ) {
        match event {
            NativeEvent::Request(NativeRequest::Print(job, reply)) => {
                self.print(target, job, reply);
            }
            NativeEvent::Request(NativeRequest::Share(_, reply)) => {
                let _ = reply.send(Err("this computer has no share sheet".to_string()));
            }
            NativeEvent::Export(event) => {
                let job = event.job;
                let Some((session, _)) = self.exports.get_mut(&job) else {
                    return;
                };
                if let Some(result) = session.handle(event, &mut std::io::sink())
                    && let Some((session, reply)) = self.exports.remove(&job)
                {
                    drop(session);
                    let _ = reply.send(
                        result
                            .map(|done| Printed {
                                bytes: done.bytes,
                                warnings: done.warnings,
                            })
                            .map_err(|e| report(&e)),
                    );
                }
            }
        }
    }

    fn print<T: 'static>(
        &mut self,
        target: &EventLoopWindowTarget<T>,
        job: PrintJob,
        reply: Reply<Printed>,
    ) {
        // The page's own ready signal (MBR's export-ready script; the widget
        // has drawn every block by then).
        let options =
            PdfOptions::resolve(&job.pdf, &PdfFlags::default(), pdf_export::default_paper);
        let started = PendingOutput::prepare(OutputTarget::File(job.output)).and_then(|output| {
            ExportSession::start_with_view_options(
                target,
                &job.url,
                options,
                output,
                Arc::clone(&self.sink),
                self.view.clone(),
            )
        });
        match started {
            Ok(session) => {
                self.exports.insert(session.id(), (session, reply));
            }
            Err(error) => {
                let _ = reply.send(Err(report(&error)));
            }
        }
    }
}

/// An MBR export error and its causes, one sentence each.
pub(crate) fn report(error: &MbrPdfError) -> String {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_need_the_window() {
        assert!(capabilities(true).pdf);
        assert!(capabilities(false).pdf);
        assert!(!capabilities(false).dialogs);
        assert!(!capabilities(false).open_ledgeline);
        assert_eq!(capabilities(true).dialogs, DESKTOP);
    }
}
