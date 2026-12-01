//! The [`Native`] requests, served on the tao event loop's thread (the
//! `gui` feature; invoicer PLAN 3c).
//!
//! Three loops host it: the window's ([`super::gui`]), `--server`'s in a
//! desktop build ([`super::serve`]: PDF only), and the CLI's `pdf`
//! ([`super::pdf::run_cli`]). Each wraps a [`NativeEvent`] in its own event
//! type, hands every one to [`DesktopHost::handle`], and gives the API a
//! [`LoopNative`] that posts requests through the loop's proxy.
//!
//! **PDF** is MBR's `pdf_export::ExportSession` (MBR-CHANGES M4): a hidden
//! window and webview on the page, its readiness signal (or `load` plus
//! fonts), then the system's print to a verified file. Its progress events
//! come back through the same proxy. On Windows its WebView2 profile lives
//! in our cache folder ([`export_webview_dir`]), not mbr's.
//!
//! **Share…** is `NSSharingServicePicker` anchored at the SPA's button
//! (macOS only: Windows' share sheet needs a packaged app's identity, and
//! Linux has none). **Copy file** puts the PDF's file URL on the general
//! pasteboard (macOS), or the file on the clipboard as `CF_HDROP` (Windows,
//! what Explorer's Copy does); Linux has no one way to put a file on the
//! clipboard that every file manager pastes, so it isn't offered there.
//!
//! **Opening and showing files**, the open dialog and **Open in Ledgeline**
//! work on macOS (`open`, Launch Services), Windows (`ShellExecuteW`,
//! Explorer) and Linux (`xdg-open`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ::mbr::errors::PdfError as MbrPdfError;
use ::mbr::pdf_export::{
    self, ExportEvent, ExportSession, ExportSink, ExportViewOptions, JobId, OutputTarget, PdfFlags,
    PdfOptions, PendingOutput, ReadySignal,
};
use ledgeline_shell::AppDirs;
use ledgeline_shell::gui as shell;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::Window;

use super::APP;
use super::native::{Anchor, Capabilities, Native, NativeRequest, PrintJob, Printed, Reply};

/// What the loop is asked to do: a request from the API, or progress of an
/// export in flight.
pub(crate) enum NativeEvent {
    Request(NativeRequest),
    Export(ExportEvent),
}

/// The desktops whose file manager, default apps and open dialog the
/// window uses.
const DESKTOP: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));

/// What each kind of loop can do.
pub(crate) fn capabilities(window: bool) -> Capabilities {
    Capabilities {
        pdf: true,
        share: window && cfg!(target_os = "macos"),
        copy_file: window && cfg!(any(target_os = "macos", target_os = "windows")),
        open_url: window,
        open_file: window && DESKTOP,
        pick_file: window && DESKTOP,
        open_ledgeline: window && DESKTOP,
    }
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
        // Fails only once the loop is gone: the request is dropped with it,
        // and its caller hears that the app closed.
        let _ = proxy.send_event((self.wrap)(NativeEvent::Request(request)));
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        if !self.caps.open_url {
            return Err("this process has no window to open a browser from".to_string());
        }
        shell::open_in_browser(&APP, url);
        Ok(())
    }

    fn open_file(&self, file: &std::path::Path) -> Result<(), String> {
        if !self.caps.open_file {
            return Err("this process has no window to open a PDF from".to_string());
        }
        // An absolute path (never an option), vetted by the caller: an
        // exported PDF in `pdf-dir` or the temporary folder, or a document
        // in the books folder.
        platform::open(file).map_err(|e| format!("couldn't open {}: {e}", file.display()))
    }

    fn reveal_file(&self, file: &std::path::Path) -> Result<(), String> {
        if !self.caps.open_file {
            return Err("this process has no window to show a file from".to_string());
        }
        // Selected in the file manager (or its folder opened), never
        // launched.
        platform::reveal(file).map_err(|e| format!("couldn't show {}: {e}", file.display()))
    }

    fn pick_file(&self, start: &Path, title: &str) -> Result<Option<std::path::PathBuf>, String> {
        if !self.caps.pick_file {
            return Err("this process has no window to choose a file from".to_string());
        }
        // rfd's dialog blocks this thread, as File → Open's picker does
        // from its own: on macOS rfd runs it on the main thread for us; on
        // Windows it is a COM dialog on this one; on Linux it asks the XDG
        // desktop portal.
        Ok(rfd::FileDialog::new()
            .set_title(title)
            .set_directory(platform::plain(start))
            .pick_file())
    }

    fn open_in_ledgeline(&self, journal: &Path) -> Result<(), String> {
        if !self.caps.open_ledgeline {
            return Err("this process has no window to open Ledgeline from".to_string());
        }
        platform::open_in_ledgeline(journal)
    }
}

/// Ledgeline's executable, on the desktops where it is found by file.
#[cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "macOS finds Ledgeline by its bundle id")
)]
const LEDGELINE_EXE: &str = if cfg!(windows) {
    "ledgeline.exe"
} else {
    "ledgeline"
};

/// Where to look for Ledgeline's executable, in order: beside this one (a
/// portable or development build), Ledgeline's per-user install
/// (`%LOCALAPPDATA%\Programs\Ledgeline`, from its MSI; `local_app_data` is
/// `None` off Windows), then each folder of `path` (`$PATH`).
///
/// Pure, so it is compiled and unit-tested everywhere; macOS finds
/// Ledgeline by bundle id instead.
#[cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "macOS finds Ledgeline by its bundle id")
)]
fn ledgeline_candidates(
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
    path: Option<&std::ffi::OsStr>,
) -> Vec<std::path::PathBuf> {
    let installed = local_app_data.map(|d| d.join("Programs").join("Ledgeline"));
    exe_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(installed)
        .chain(path.into_iter().flat_map(std::env::split_paths))
        // A relative `$PATH` entry would depend on the working folder.
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(LEDGELINE_EXE))
        .collect()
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

/// Where the PDF export's hidden webview keeps its WebView2 profile
/// (cookies, caches): `<cache dir>/webview2/ledgeline-invoicer-export`, the
/// temp folder standing in when there is no cache folder. Left unnamed, the
/// export would use mbr's own `%LOCALAPPDATA%\mbr\WebView2`: the folder of
/// mbr the app, not ours.
///
/// Beside the window's profile (`<cache dir>/webview2/<log_prefix>`, see
/// ledgeline-shell's Windows glue), not inside it. WebView2 refuses a second
/// environment on a folder whose environment has different options, so
/// sharing would hold only while the window's webview and mbr's export view
/// are built with identical environment options, and nothing checks that:
/// an option added to the window later would break every export. The export
/// also runs from `--server` and the `pdf` command, which have no window,
/// possibly while the app is open in another process. It needs nothing from
/// the window's profile (it opens a one-time export link), so its own folder
/// costs nothing but a little disk.
///
/// Only Windows uses it: mbr ignores the folder on macOS (WKWebView has
/// none) and Linux (it would split WebKitGTK's profile from the default). It
/// is computed everywhere so that every platform builds and tests the same
/// path.
pub(crate) fn export_webview_dir(dirs: &AppDirs) -> PathBuf {
    dirs.cache_dir
        .as_ref()
        .unwrap_or(&dirs.temp_dir)
        .join("webview2")
        .join(format!("{}-export", APP.log_prefix))
}

/// The loop thread's half: exports in flight, and the Share… picker.
pub(crate) struct DesktopHost {
    sink: ExportSink,
    /// The export webview's choices: its WebView2 profile folder.
    view: ExportViewOptions,
    exports: HashMap<JobId, (ExportSession, Reply<Printed>)>,
    /// The picker shown last, kept alive while it is on screen.
    #[cfg(target_os = "macos")]
    picker: Option<objc2::rc::Retained<objc2_app_kit::NSSharingServicePicker>>,
}

impl DesktopHost {
    pub(crate) fn new(sink: ExportSink, dirs: &AppDirs) -> Self {
        Self {
            sink,
            view: ExportViewOptions::new().with_webview_data_dir(export_webview_dir(dirs)),
            exports: HashMap::new(),
            #[cfg(target_os = "macos")]
            picker: None,
        }
    }

    /// Serve `event`. `window` is the app's window, when there is one
    /// (Share… anchors to it).
    pub(crate) fn handle<T: 'static>(
        &mut self,
        target: &EventLoopWindowTarget<T>,
        event: NativeEvent,
        window: Option<&Window>,
    ) {
        match event {
            NativeEvent::Request(NativeRequest::Print(job, reply)) => {
                self.print(target, job, reply);
            }
            NativeEvent::Request(NativeRequest::Share {
                file,
                anchor,
                reply,
            }) => {
                let _ = reply.send(self.share(window, &file, anchor));
            }
            NativeEvent::Request(NativeRequest::CopyFile { file, reply }) => {
                let _ = reply.send(copy_file(window, &file));
            }
            NativeEvent::Export(event) => {
                let job = event.job;
                let Some((session, _)) = self.exports.get_mut(&job) else {
                    return;
                };
                if let Some(result) = session.handle(event, &mut std::io::sink())
                    && let Some((session, reply)) = self.exports.remove(&job)
                {
                    // The hidden window closes here, on the loop's thread.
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
        let flags = PdfFlags {
            ready: job.ready_on_load.then_some(ReadySignal::Load),
            ..PdfFlags::default()
        };
        // Here, on the main thread: the macOS default paper is read from
        // AppKit. A template's own `@page` wins over it.
        let options = PdfOptions::resolve(&job.pdf, &flags, pdf_export::default_paper);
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

    #[cfg(target_os = "macos")]
    fn share(
        &mut self,
        window: Option<&Window>,
        file: &Path,
        anchor: Option<Anchor>,
    ) -> Result<(), String> {
        let window = window.ok_or("Share… needs the app's window")?;
        let picker = macos::share(window, file, anchor)?;
        if let Some(previous) = self.picker.replace(picker) {
            previous.close();
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    #[allow(clippy::unused_self)]
    fn share(
        &mut self,
        _window: Option<&Window>,
        _file: &Path,
        _anchor: Option<Anchor>,
    ) -> Result<(), String> {
        Err("Share… is macOS only".to_string())
    }
}

#[cfg(target_os = "macos")]
fn copy_file(_window: Option<&Window>, file: &Path) -> Result<(), String> {
    macos::copy_file(file)
}

#[cfg(target_os = "windows")]
fn copy_file(window: Option<&Window>, file: &Path) -> Result<(), String> {
    use tao::platform::windows::WindowExtWindows as _;
    // The window owns the clipboard data; without one, no owner (which
    // Windows allows).
    windows::copy_file(window.map_or(0, Window::hwnd), file)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn copy_file(_window: Option<&Window>, _file: &Path) -> Result<(), String> {
    Err("Copy file isn't available on this system".to_string())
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

/// Where Share… points from, in the content view's coordinates: the
/// anchor (CSS pixels from the top left, the page at 100 %) flipped into
/// AppKit's bottom-left origin unless the view is flipped; with no anchor,
/// a point at the top centre.
///
/// Pure geometry, so it is compiled and unit-tested everywhere; only the
/// macOS Share… path calls it.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "only the macOS share picker calls it; tests run everywhere"
    )
)]
pub(crate) fn picker_rect(
    anchor: Option<Anchor>,
    view_width: f64,
    view_height: f64,
    flipped: bool,
) -> (f64, f64, f64, f64) {
    let a = anchor.unwrap_or(Anchor {
        x: view_width / 2.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    });
    let clamp = |v: f64, max: f64| {
        if v.is_finite() {
            v.clamp(0.0, max)
        } else {
            0.0
        }
    };
    let x = clamp(a.x, view_width);
    let top = clamp(a.y, view_height);
    let width = clamp(a.width, view_width - x).max(1.0);
    let height = clamp(a.height, view_height - top).max(1.0);
    let y = if flipped {
        top
    } else {
        (view_height - top - height).max(0.0)
    };
    (x, y, width, height)
}

#[cfg(target_os = "macos")]
mod macos {
    //! The AppKit calls. Every `unsafe` of the feature is here.

    use std::path::Path;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{AllocAnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting, NSSharingServicePicker, NSView};
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};
    use tao::platform::macos::WindowExtMacOS as _;
    use tao::window::Window;

    use super::{Anchor, picker_rect};

    fn file_url(file: &Path) -> Result<Retained<NSURL>, String> {
        let path = file
            .to_str()
            .ok_or_else(|| format!("{} isn't a UTF-8 path", file.display()))?;
        Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
    }

    /// Show the picker for `file` from `window`'s content view.
    pub(super) fn share(
        window: &Window,
        file: &Path,
        anchor: Option<Anchor>,
    ) -> Result<Retained<NSSharingServicePicker>, String> {
        MainThreadMarker::new().ok_or("Share… must run on the main thread")?;
        let url = file_url(file)?;
        let item: &AnyObject = &url;
        let items = NSArray::<AnyObject>::from_slice(&[item]);
        // SAFETY: `ns_view` is the live window's content view (an NSView),
        // borrowed for this call on the main thread, while `window` is.
        let view: &NSView = unsafe { window.ns_view().cast::<NSView>().as_ref() }
            .ok_or("the window has no content view")?;
        // SAFETY: every item is an NSURL, which conforms to
        // NSPasteboardWriting, as `initWithItems:` requires.
        let picker = unsafe {
            NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items)
        };
        let bounds = view.bounds();
        let (x, y, width, height) = picker_rect(
            anchor,
            bounds.size.width,
            bounds.size.height,
            view.isFlipped(),
        );
        picker.showRelativeToRect_ofView_preferredEdge(
            NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)),
            view,
            NSRectEdge::MinY,
        );
        Ok(picker)
    }

    /// Put `file`'s URL on the general pasteboard: what Finder's Copy puts
    /// there, so Paste in Finder, Mail or a chat attaches the file.
    pub(super) fn copy_file(file: &Path) -> Result<(), String> {
        MainThreadMarker::new().ok_or("Copy file must run on the main thread")?;
        let url = file_url(file)?;
        let item = ProtocolObject::<dyn NSPasteboardWriting>::from_retained(url);
        let items = NSArray::from_retained_slice(&[item]);
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        if pasteboard.writeObjects(&items) {
            Ok(())
        } else {
            Err("the pasteboard refused the file".to_string())
        }
    }
}

/// Opening and showing files, and launching Ledgeline: macOS.
#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;
    use std::process::Command;

    use ledgeline_shell::gui as shell;

    /// Ledgeline's bundle id (`assets/Info.plist.in`).
    const LEDGELINE_BUNDLE_ID: &str = "com.zmre.ledgeline";

    /// `path` as the system's tools take it: as it is, here.
    pub(super) fn plain(path: &Path) -> &Path {
        path
    }

    /// `open`: the default app for `file`.
    pub(super) fn open(file: &Path) -> std::io::Result<()> {
        shell::spawn_reaped(Command::new("/usr/bin/open").arg(file)).map(drop)
    }

    /// `open -R`: selected in a Finder window, never launched.
    pub(super) fn reveal(file: &Path) -> std::io::Result<()> {
        shell::spawn_reaped(Command::new("/usr/bin/open").arg("-R").arg(file)).map(drop)
    }

    /// Launch Services by bundle id: Ledgeline opens a document handed to
    /// it (tao's `Opened`), so it opens these books, or switches to them.
    /// `open` waits only for the hand-off, and fails when no app has the
    /// id: Ledgeline isn't installed.
    pub(super) fn open_in_ledgeline(journal: &Path) -> Result<(), String> {
        let output = Command::new("/usr/bin/open")
            .args(["-b", LEDGELINE_BUNDLE_ID])
            .arg(journal)
            .output()
            .map_err(|e| format!("couldn't open Ledgeline: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err("Ledgeline isn't installed on this Mac".to_string())
        }
    }
}

/// Opening and showing files, and launching Ledgeline: Windows.
#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::OsString;
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use ledgeline_shell::gui as shell;

    /// `CREATE_NO_WINDOW`: a console program started from the window gets
    /// no console window of its own.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// `path` without the `\\?\` prefix `canonicalize` adds (when it can
    /// go), which Explorer and the file dialog don't take.
    pub(super) fn plain(path: &Path) -> &Path {
        dunce::simplified(path)
    }

    /// Windows' "open" verb: the default app for `file`.
    pub(super) fn open(file: &Path) -> std::io::Result<()> {
        shell::shell_open(plain(file))
    }

    /// Explorer with `file` selected. `/select,` and the path must be one
    /// argument, which Explorer splits itself (so the path is quoted, for a
    /// comma in it), hence `raw_arg`. Explorer answers 1 even when it
    /// worked, so only failing to start counts.
    pub(super) fn reveal(file: &Path) -> std::io::Result<()> {
        let mut select = OsString::from("/select,\"");
        select.push(plain(file));
        select.push("\"");
        let mut command = Command::new(explorer());
        command.raw_arg(select);
        no_console(&mut command);
        shell::spawn_reaped(&mut command).map(drop)
    }

    /// Explorer, from the Windows folder rather than a search.
    fn explorer() -> PathBuf {
        std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("explorer.exe"))
            .filter(|exe| exe.is_absolute() && exe.is_file())
            .unwrap_or_else(|| PathBuf::from("explorer.exe"))
    }

    pub(super) fn no_console(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// Ledgeline's per-user install folder's parent: `%LOCALAPPDATA%`.
    pub(super) fn local_app_data() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }

    pub(super) fn open_in_ledgeline(journal: &Path) -> Result<(), String> {
        super::launch_ledgeline(journal)
    }
}

/// Opening and showing files, and launching Ledgeline: Linux (and any
/// other desktop with `xdg-open`, though only Linux is offered them).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use ledgeline_shell::gui as shell;

    /// `path` as the system's tools take it: as it is, here.
    pub(super) fn plain(path: &Path) -> &Path {
        path
    }

    /// `xdg-open`: the default app for `file`.
    pub(super) fn open(file: &Path) -> std::io::Result<()> {
        shell::spawn_reaped(Command::new("xdg-open").arg(file)).map(drop)
    }

    /// The file manager on `file`'s folder: `xdg-open` has no way to
    /// select a file in it.
    pub(super) fn reveal(file: &Path) -> std::io::Result<()> {
        let folder = file.parent().unwrap_or(file);
        shell::spawn_reaped(Command::new("xdg-open").arg(folder)).map(drop)
    }

    pub(super) fn no_console(_command: &mut Command) {}

    /// No per-user install folder to look in here.
    pub(super) fn local_app_data() -> Option<PathBuf> {
        None
    }

    pub(super) fn open_in_ledgeline(journal: &Path) -> Result<(), String> {
        super::launch_ledgeline(journal)
    }
}

/// Start Ledgeline's executable ([`ledgeline_candidates`]) on `journal`
/// (`ledgeline <journal>` opens its window on those books). Not waited
/// for: it runs as long as its window does.
#[cfg(not(target_os = "macos"))]
fn launch_ledgeline(journal: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH");
    let binary = ledgeline_candidates(
        exe_dir.as_deref(),
        platform::local_app_data().as_deref(),
        path.as_deref(),
    )
    .into_iter()
    .find(|candidate| candidate.is_file())
    .ok_or_else(|| "Ledgeline isn't installed on this computer".to_string())?;
    let mut command = Command::new(binary);
    command
        .arg(platform::plain(journal))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    platform::no_console(&mut command);
    shell::spawn_reaped(&mut command)
        .map(drop)
        .map_err(|e| format!("couldn't open Ledgeline: {e}"))
}

#[cfg(target_os = "windows")]
mod windows {
    //! The clipboard calls. Every `unsafe` of Copy file on Windows is here.

    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{GlobalFree, HWND, POINT};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::UI::Shell::DROPFILES;

    /// The standard clipboard format for a list of files (`CF_HDROP`,
    /// `winuser.h`).
    const CF_HDROP: u32 = 15;

    /// Put `file` on the clipboard as Explorer's Copy does (`CF_HDROP`: a
    /// `DROPFILES` header, then the path in UTF-16, the list ending in an
    /// empty name), so Paste in Explorer, Outlook or a chat attaches it.
    /// `owner` is the window's `HWND` (0: none).
    pub(super) fn copy_file(owner: isize, file: &Path) -> Result<(), String> {
        let wide: Vec<u16> = super::platform::plain(file)
            .as_os_str()
            .encode_wide()
            .chain([0, 0])
            .collect();
        if wide[..wide.len() - 2].contains(&0) {
            return Err(format!("{} isn't a path Windows takes", file.display()));
        }
        let header = size_of::<DROPFILES>();
        let size = header + wide.len() * size_of::<u16>();
        let pfiles = u32::try_from(header).map_err(|e| e.to_string())?;

        // SAFETY: `memory` is a fresh movable block of `size` bytes, locked
        // for the writes: the header at its start (GlobalAlloc's alignment
        // suits it), then `wide` at byte `header` (even, so aligned for
        // u16), which together fill exactly `size` bytes. It is unlocked
        // before the clipboard takes it, and freed here unless
        // `SetClipboardData` took ownership.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size);
            if memory.is_null() {
                return Err(format!(
                    "no memory for the clipboard: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let locked = GlobalLock(memory);
            if locked.is_null() {
                let error = std::io::Error::last_os_error();
                GlobalFree(memory);
                return Err(format!("no memory for the clipboard: {error}"));
            }
            locked.cast::<DROPFILES>().write(DROPFILES {
                pFiles: pfiles,
                pt: POINT { x: 0, y: 0 },
                fNC: 0,
                fWide: 1,
            });
            locked
                .cast::<u8>()
                .add(header)
                .cast::<u16>()
                .copy_from_nonoverlapping(wide.as_ptr(), wide.len());
            GlobalUnlock(memory);

            if !open_clipboard(owner as HWND) {
                let error = std::io::Error::last_os_error();
                GlobalFree(memory);
                return Err(format!("the clipboard is busy: {error}"));
            }
            EmptyClipboard();
            let set = SetClipboardData(CF_HDROP, memory);
            let error = std::io::Error::last_os_error();
            CloseClipboard();
            if set.is_null() {
                GlobalFree(memory);
                return Err(format!("the clipboard refused the file: {error}"));
            }
        }
        Ok(())
    }

    /// `OpenClipboard`, tried a few times: another app may hold it for a
    /// moment.
    ///
    /// # Safety
    /// `owner` is a live window of this thread, or null.
    unsafe fn open_clipboard(owner: HWND) -> bool {
        for _ in 0..10 {
            // SAFETY: as the caller promises.
            if unsafe { OpenClipboard(owner) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_points_from_the_button() {
        let button = Anchor {
            x: 100.0,
            y: 40.0,
            width: 80.0,
            height: 24.0,
        };
        // AppKit's origin is the bottom left.
        assert_eq!(
            picker_rect(Some(button), 1280.0, 800.0, false),
            (100.0, 736.0, 80.0, 24.0)
        );
        assert_eq!(
            picker_rect(Some(button), 1280.0, 800.0, true),
            (100.0, 40.0, 80.0, 24.0)
        );
        // No anchor: the top centre.
        assert_eq!(
            picker_rect(None, 1000.0, 600.0, false),
            (500.0, 599.0, 1.0, 1.0)
        );
        // Off the view, or nonsense: kept inside it.
        let wild = Anchor {
            x: f64::NAN,
            y: 5000.0,
            width: -3.0,
            height: f64::INFINITY,
        };
        let (x, y, w, h) = picker_rect(Some(wild), 1000.0, 600.0, false);
        assert!(x == 0.0 && (0.0..=600.0).contains(&y) && w >= 1.0 && h >= 1.0);
    }

    #[test]
    fn the_export_profile_sits_beside_the_windows_in_the_cache() {
        let dirs = AppDirs::under("/books-host");
        assert_eq!(
            export_webview_dir(&dirs),
            Path::new("/books-host/cache/webview2/ledgeline-invoicer-export")
        );
        // Not the window's own folder (`webview2/<log_prefix>`).
        assert_ne!(
            export_webview_dir(&dirs),
            Path::new("/books-host/cache/webview2").join(APP.log_prefix)
        );
        let no_cache = AppDirs {
            cache_dir: None,
            ..AppDirs::under("/books-host")
        };
        assert_eq!(
            export_webview_dir(&no_cache),
            Path::new("/books-host/tmp/webview2/ledgeline-invoicer-export")
        );
    }

    #[test]
    fn capabilities_follow_the_window() {
        let windowless = capabilities(false);
        assert!(windowless.pdf);
        assert!(
            !windowless.share
                && !windowless.copy_file
                && !windowless.open_url
                && !windowless.open_file
                && !windowless.pick_file
        );
        assert!(!windowless.open_ledgeline);
        let window = capabilities(true);
        assert!(window.pdf && window.open_url);
        assert_eq!(window.share, cfg!(target_os = "macos"));
        assert_eq!(
            window.copy_file,
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
        let desktop = cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ));
        assert_eq!(window.open_file, desktop);
        assert_eq!(window.pick_file, desktop);
        assert_eq!(window.open_ledgeline, desktop);
    }

    #[test]
    fn ledgeline_is_looked_for_beside_us_then_installed_then_on_the_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let (exe_dir, local) = (root.join("bin"), root.join("Local"));
        let path = std::env::join_paths([root.join("one"), "relative".into(), root.join("two")])
            .expect("joined");
        let found = ledgeline_candidates(Some(&exe_dir), Some(&local), Some(&path));
        assert_eq!(
            found,
            vec![
                exe_dir.join(LEDGELINE_EXE),
                local.join("Programs").join("Ledgeline").join(LEDGELINE_EXE),
                root.join("one").join(LEDGELINE_EXE),
                root.join("two").join(LEDGELINE_EXE),
            ],
            "a relative $PATH entry is skipped"
        );
        assert!(ledgeline_candidates(None, None, None).is_empty());
        assert_eq!(LEDGELINE_EXE.ends_with(".exe"), cfg!(windows));
    }
}
