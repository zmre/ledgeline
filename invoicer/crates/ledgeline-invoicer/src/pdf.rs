//! PDF export, the parts with no webview (ARCHITECTURE
//! §5.3): where a PDF goes, what it is named, how earlier exports are kept,
//! and the `sent_hash` mirror. The CLI's `pdf` and `POST
//! /api/invoices/{num}/pdf` both plan with [`plan`], print through MBR's
//! export (the `gui` feature's event loop), then file with [`complete`].
//!
//! **Where a PDF goes** ([`Destination`]):
//!
//! | The invoice           | Goes to                                                     |
//! |-----------------------|-------------------------------------------------------------|
//! | sent                  | **kept**: `pdf-dir/<the markdown's name>.pdf`         |
//! | draft or void         | a temporary file ([`temp_dir`]), for a look or a share |
//! | `pdf -o PATH`         | that file: a copy, nothing kept and no mirror written       |
//!
//! **Earlier exports are kept**: a kept export over an existing file
//! renames that file first to `<name> <its export date>.pdf` (` (2)`, ` (3)`
//! … on a second export the same day), so `pdf-dir` is an audit trail of
//! what was sent. The new PDF is printed to a hidden file beside it and
//! moved into place only once it is a verified PDF: a failed export leaves
//! the folder as it was.
//!
//! **The mirror.** A kept export records the invoice's hash as `sent_hash`
//! ([`invoicer_core::sent`]); [`plan`] reports whether the file changed
//! since, which is the "differs from what was sent" warning.
//!
//! In a CLI-only build nothing prints, so only the tests and `NEEDS_GUI`
//! use this; it stays in every build so the naming rules are tested there.
#![cfg_attr(not(feature = "server-core"), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use invoicer_core::doc::{Invoice, Status};
use invoicer_core::sent::{self, Recorded};
use invoicer_core::session::Session;
use invoicer_core::settings::Settings;

use crate::tera_scan;
#[cfg(feature = "server")]
use ledgeline_core::session_dir;
use ledgeline_core::session_dir::SessionDir;
use ledgeline_core::vault::{Vault, VaultPath};
#[cfg(feature = "server")]
use ledgeline_shell::{AppDirs, locked_books::ProtectedBooks};
use serde::{Deserialize, Serialize};

/// The folder under the system's temporary folder that the CLI's draft PDFs
/// (and anything else not kept) go to.
const TEMP_FOLDER: &str = "ledgeline-invoicer";

/// What the name of a running app's own temporary folder starts with
/// ([`TempPdfs::Session`]); 32 random hex digits follow.
const SESSION_PREFIX: &str = "ledgeline-invoicer-";

/// What a template includes when it signals its own readiness for paper
/// (MBR-CHANGES M5). A template without it is printed on `load` plus fonts.
const EXPORT_READY_PARTIAL: &str = "_export_ready";

/// The shipped base's block holding the export-ready partial.
const READY_BLOCK: &str = "ready";

/// The message for a build that can't print (no `gui` feature).
pub(crate) const NEEDS_GUI: &str = "PDF export needs the desktop build: it prints through the \
system's webview, and this ledgeline-invoicer was built without the `gui` feature";

/// Where an export's PDF goes. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Destination {
    /// A sent invoice's PDF, kept in `pdf-dir`.
    Kept,
    /// A draft's (or a void's), in the temporary folder.
    Temp,
    /// Where `-o` said.
    Copy,
}

/// Why an export can't be planned or filed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PdfError {
    /// No such invoice.
    NotFound(String),
    /// The request can't be met (a bad name, a missing folder).
    Refused(String),
    /// Something failed on the way (the disk, the print system).
    Failed(String),
}

impl std::fmt::Display for PdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(m) | Self::Refused(m) | Self::Failed(m) => f.write_str(m),
        }
    }
}

/// One export, planned: what to print and where it goes.
#[derive(Debug, Clone)]
pub(crate) struct ExportPlan {
    /// The invoice's number.
    pub number: String,
    /// The markdown file.
    pub document: VaultPath,
    pub destination: Destination,
    /// Where the PDF ends up.
    pub path: PathBuf,
    /// Where the exporter prints it: a hidden file beside [`Self::path`]
    /// when kept, else the path itself.
    pub staging: PathBuf,
    /// The file's [`sent::hash`] as read now.
    pub hash: String,
    /// Whether it changed since its PDF was last kept (`None`: never kept).
    pub changed_since_sent: Option<bool>,
    /// MBR's page for the invoice (`/invoices/A%20B/`).
    pub page: String,
    /// Print on `load` plus fonts: the template doesn't include MBR's
    /// export-ready partial.
    pub ready_on_load: bool,
}

/// Plan the export of `target` (a number or a path in the books folder).
/// `output` is `-o`; `temp` asks for a temporary file even for a sent
/// invoice (a share of the PDF, a look at it).
///
/// Makes the folder a kept PDF goes to; writes nothing else.
///
/// # Errors
/// [`PdfError`].
pub(crate) fn plan(
    session: &Session,
    target: &str,
    output: Option<&Path>,
    temp: bool,
) -> Result<ExportPlan, PdfError> {
    let doc = session
        .find(target)
        .map_err(|e| PdfError::NotFound(e.to_string()))?;
    let number = doc
        .number()
        .ok_or_else(|| PdfError::Refused(format!("{} has no `invoice_num`", doc.path)))?
        .to_string();
    let source = session
        .vault()
        .read(&doc.path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| PdfError::Failed(format!("{} can't be read as text", doc.path)))?;
    let invoice = Invoice::parse(source.as_str(), &session.settings().words);
    let status = invoice.header().status;
    let pdf_dir = local_dir(session, &session.settings().pdf_dir)?;
    let name = pdf_name(&doc.path)?;
    let (destination, path) = match output {
        Some(given) => (Destination::Copy, given.to_path_buf()),
        None if status == Some(Status::Sent) && !temp => (Destination::Kept, pdf_dir.join(&name)),
        None => (Destination::Temp, temp_dir()?.join(&name)),
    };
    // Kept and temporary exports print into a staging file of their own and
    // are renamed into place, so two exports of one invoice at once (Share…
    // then Copy file, two windows) never print into the same file.
    let staging = match destination {
        Destination::Kept => {
            std::fs::create_dir_all(&pdf_dir)
                .map_err(|e| PdfError::Failed(format!("making {}: {e}", pdf_dir.display())))?;
            staging_path(&path)
        }
        Destination::Temp => staging_path(&path),
        Destination::Copy => path.clone(),
    };
    let ready_on_load = invoice
        .header()
        .template
        .as_deref()
        .is_some_and(|template| !signals_ready(session, template));
    Ok(ExportPlan {
        number,
        document: doc.path.clone(),
        destination,
        path,
        staging,
        hash: sent::hash(&source),
        changed_since_sent: sent::changed_since_sent(&invoice),
        page: page_url(&doc.path),
        ready_on_load,
    })
}

/// A folder named in the settings (`invoices/pdf`), on disk.
fn local_dir(session: &Session, dir: &str) -> Result<PathBuf, PdfError> {
    let path = Settings::vault_path(dir)
        .map_err(|e| PdfError::Refused(format!("pdf-dir = {dir:?}: {e}")))?;
    Ok(session.local_path(&path))
}

/// Whether the template at `template` (`/invoices/tpl/x.html`) includes
/// MBR's export-ready partial, through what it extends: a child of the
/// shipped base signals when the base's `ready` block does and
/// the child doesn't replace it with one that doesn't (the fixture's
/// template empties it). Unreadable counts as no: printing on load beats
/// waiting out the timeout.
fn signals_ready(session: &Session, template: &str) -> bool {
    let Ok(path) = VaultPath::new(template.trim_start_matches('/')) else {
        return false;
    };
    signals_ready_at(session.vault(), &path, 0)
}

/// [`signals_ready`] for the template file `path`, `depth` parents up.
fn signals_ready_at(vault: &dyn Vault, path: &VaultPath, depth: usize) -> bool {
    // Tera's chains are short; a loop of `extends` is Tera's error to report.
    const MAX_DEPTH: usize = 8;
    let Ok(bytes) = vault.read(path) else {
        return false;
    };
    let source = String::from_utf8_lossy(&bytes);
    if let Some(ready) = tera_scan::block_body(&source, READY_BLOCK) {
        return ready.contains(EXPORT_READY_PARTIAL);
    }
    match tera_scan::extends(&source) {
        // MBR registers a template's siblings by file name: the parent is
        // beside it.
        Some(parent) if depth < MAX_DEPTH => path
            .parent()
            .unwrap_or_default()
            .child(parent)
            .is_ok_and(|parent| signals_ready_at(vault, &parent, depth + 1)),
        Some(_) => false,
        None => source.contains(EXPORT_READY_PARTIAL),
    }
}

/// The PDF's file name: the markdown's, with `.pdf` (ARCHITECTURE §5.3:
/// `2026-11-17 Customer X Invoice 105.pdf`).
///
/// # Errors
/// A file with no name to give.
pub(crate) fn pdf_name(document: &VaultPath) -> Result<String, PdfError> {
    Path::new(document.as_str())
        .file_stem()
        .map(|stem| format!("{}.pdf", stem.to_string_lossy()))
        .filter(|name| name != ".pdf")
        .ok_or_else(|| PdfError::Refused(format!("{document} has no file name")))
}

/// MBR's URL path for a note: the path without its extension, each segment
/// percent-encoded as `encodeURIComponent` does, with a trailing slash. The
/// SPA's `pageUrl` (`invoicer/web/src/lib/invoices.ts`) is the same rule.
pub(crate) fn page_url(document: &VaultPath) -> String {
    let path = document.as_str().trim_start_matches('/');
    let lower = path.to_ascii_lowercase();
    let bare = [".markdown", ".md"]
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map_or(path, |ext| &path[..path.len() - ext.len()]);
    let encoded: Vec<String> = bare.split('/').map(encode_component).collect();
    format!("/{}/", encoded.join("/"))
}

/// `encodeURIComponent`: everything but `A–Z a–z 0–9 - _ . ! ~ * ' ( )` as
/// UTF-8 `%XX`.
fn encode_component(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Where this process's temporary PDFs go.
#[derive(Debug)]
#[cfg_attr(not(feature = "server"), allow(dead_code))]
enum TempPdfs {
    /// The CLI: `pdf` prints the PDF's path and ends, so the file must outlive
    /// the process. [`cli_temp_dir`].
    LeftForTheUser,
    /// The window and `--server`: a folder of the process's own, made for the
    /// first temporary PDF and removed when the app quits.
    Session(Option<SessionDir>),
    /// The app is quitting, and the folder is gone.
    Closed,
}

impl TempPdfs {
    /// The folder, made under `parent` when it doesn't exist yet.
    fn dir(&mut self, parent: &Path) -> Result<PathBuf, PdfError> {
        match self {
            Self::LeftForTheUser => cli_temp_dir(),
            Self::Session(Some(dir)) => Ok(dir.path().to_path_buf()),
            Self::Session(none) => {
                let made = SessionDir::create(parent, SESSION_PREFIX).map_err(|e| {
                    PdfError::Failed(format!("making a folder in {}: {e}", parent.display()))
                })?;
                Ok(none.insert(made).path().to_path_buf())
            }
            Self::Closed => Err(PdfError::Failed("the app is closing".to_string())),
        }
    }

    /// Remove an app's own folder. The next PDF makes another.
    #[cfg(feature = "server")]
    fn forget(&mut self) {
        if let Self::Session(dir) = self
            && let Some(dir) = dir.take()
        {
            dir.remove();
        }
    }

    /// Remove an app's own folder, for good. The CLI's PDFs stay.
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    fn close(&mut self) {
        if let Self::Session(dir) = std::mem::replace(self, Self::Closed)
            && let Some(dir) = dir
        {
            dir.remove();
        }
    }
}

static TEMP_PDFS: Mutex<TempPdfs> = Mutex::new(TempPdfs::LeftForTheUser);

/// Where the app's own folder is made: the temporary folder unless
/// [`own_temp_pdfs`] was told about books that have their own.
#[cfg(feature = "server")]
static PARENT: Mutex<Option<TempParent>> = Mutex::new(None);
#[cfg(feature = "server")]
type TempParent = Box<dyn Fn() -> PathBuf + Send>;

/// See [`PARENT`].
fn temp_parent() -> PathBuf {
    #[cfg(feature = "server")]
    if let Some(parent) = &*PARENT.lock().unwrap_or_else(PoisonError::into_inner) {
        return parent();
    }
    std::env::temp_dir()
}

fn temp_pdfs() -> std::sync::MutexGuard<'static, TempPdfs> {
    TEMP_PDFS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The temporary folder (made, private to the user on Unix).
///
/// # Errors
/// When it can't be made.
pub(crate) fn temp_dir() -> Result<PathBuf, PdfError> {
    temp_pdfs().dir(&temp_parent())
}

/// Keep this process's temporary PDFs in a folder of its own, for
/// [`remove_temp_pdfs`] to remove: the window and `--server` call it as they
/// start. A PDF of an invoice in `protected` books stays in them, and goes when
/// they are left. `sweep` also removes, in the background, the folders of runs
/// that crashed or were killed.
#[cfg(feature = "server")]
pub(crate) fn own_temp_pdfs(protected: &ProtectedBooks, app_dirs: &AppDirs, sweep: bool) {
    let (books, dirs) = (protected.clone(), app_dirs.clone());
    *PARENT.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(Box::new(move || books.book_dirs(&dirs).temp_dir));
    protected.on_leaving(|| temp_pdfs().forget());
    *temp_pdfs() = TempPdfs::Session(None);
    if sweep {
        session_dir::sweep_in_background(&std::env::temp_dir(), SESSION_PREFIX);
    }
}

/// Remove this app's temporary PDFs, as it quits. A viewer that has one open
/// keeps showing it.
#[cfg(feature = "server")]
pub(crate) fn remove_temp_pdfs() {
    temp_pdfs().close();
}

/// The CLI's temporary folder (made, private to the user on Unix).
///
/// macOS's (and Windows') temporary folder is the user's own, so the
/// folder there has a fixed name. Elsewhere it is usually a shared `/tmp`,
/// where a fixed name could be taken first by another user (SEC-7): each
/// process makes its own there, with an unpredictable name, private from
/// the moment it exists.
///
/// # Errors
/// When it can't be made.
#[cfg(all(unix, not(target_os = "macos")))]
fn cli_temp_dir() -> Result<PathBuf, PdfError> {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(dir) = DIR.get() {
        return Ok(dir.clone());
    }
    let made = private_temp_dir(&std::env::temp_dir())?;
    Ok(DIR.get_or_init(|| made).clone())
}

/// [`cli_temp_dir`] where the temporary folder is the user's own:
/// `<it>/ledgeline-invoicer`.
///
/// # Errors
/// When it can't be made.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn cli_temp_dir() -> Result<PathBuf, PdfError> {
    let dir = std::env::temp_dir().join(TEMP_FOLDER);
    let made = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    let made = made.and_then(|()| {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
    });
    made.map_err(|e| PdfError::Failed(format!("making {}: {e}", dir.display())))?;
    Ok(dir)
}

/// A new folder under `base`, named `ledgeline-invoicer-<random>` and made
/// `0700` by the one `mkdir` that creates it (never an existing folder or a
/// link), kept after the process ends like any temporary file.
///
/// # Errors
/// When it can't be made.
#[cfg(all(unix, any(test, not(target_os = "macos"))))]
fn private_temp_dir(base: &Path) -> Result<PathBuf, PdfError> {
    use std::os::unix::fs::PermissionsExt as _;
    tempfile::Builder::new()
        .prefix(&format!("{TEMP_FOLDER}-"))
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(base)
        .map(tempfile::TempDir::keep)
        .map_err(|e| PdfError::Failed(format!("making a folder in {}: {e}", base.display())))
}

/// Distinguishes staging files made in one process.
static STAGING: AtomicU64 = AtomicU64::new(0);

/// A hidden file beside `path` to print into: hidden, so neither the
/// invoicer's scan nor MBR's lists it, and on the same filesystem, so the
/// final move is a rename.
fn staging_path(path: &Path) -> PathBuf {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let n = STAGING.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".{name}.export-{}-{n}.pdf", std::process::id()))
}

/// The name an earlier export is kept under: `<stem> <date>.pdf`, then
/// `<stem> <date> (2).pdf`, … the first that `taken` says is free.
pub(crate) fn kept_name(path: &Path, date: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (1..)
        .map(|n| {
            let name = if n == 1 {
                format!("{stem} {date}.pdf")
            } else {
                format!("{stem} {date} ({n}).pdf")
            };
            path.with_file_name(name)
        })
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| path.to_path_buf())
}

/// Whether `file` is one of `stem`'s exports: `<stem>.pdf`, or a kept
/// earlier one (`<stem> YYYY-MM-DD.pdf`, `<stem> YYYY-MM-DD (n).pdf`).
pub(crate) fn is_export_of(file: &str, stem: &str) -> bool {
    let Some(rest) = file.strip_prefix(stem) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".pdf") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix(' ') else {
        return false;
    };
    let (date, count) = rest.split_at(rest.len().min(10));
    let dated = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    dated
        && (count.is_empty()
            || count
                .strip_prefix(" (")
                .and_then(|c| c.strip_suffix(')'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// The local date `path` was last written, `YYYY-MM-DD`.
fn written_on(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(
        chrono::DateTime::<chrono::Local>::from(modified)
            .format("%Y-%m-%d")
            .to_string(),
    )
}

/// Move a printed PDF from `staging` to `path`, keeping whatever was there
/// as `<stem> <its date>.pdf` first. Returns where the earlier one went.
/// If the final move fails, the earlier file is put back.
///
/// # Errors
/// The renames.
pub(crate) fn file_kept(
    staging: &Path,
    path: &Path,
    today: &str,
) -> Result<Option<PathBuf>, PdfError> {
    let earlier = if path.exists() {
        let date = written_on(path).unwrap_or_else(|| today.to_string());
        let kept = kept_name(path, &date, Path::exists);
        rename_patiently(path, &kept).map_err(|e| {
            PdfError::Failed(format!(
                "keeping {} as {}: {}",
                path.display(),
                kept.display(),
                rename_failure(&e)
            ))
        })?;
        Some(kept)
    } else {
        None
    };
    if let Err(error) = rename_patiently(staging, path) {
        if let Some(kept) = &earlier {
            let _ = std::fs::rename(kept, path);
        }
        let _ = std::fs::remove_file(staging);
        return Err(PdfError::Failed(format!(
            "moving the PDF to {}: {}",
            path.display(),
            rename_failure(&error)
        )));
    }
    Ok(earlier)
}

/// Move a printed temporary PDF from `staging` to `path`, replacing any
/// earlier one in one rename.
///
/// # Errors
/// The rename (the staging file is removed).
fn file_temp(staging: &Path, path: &Path) -> Result<(), PdfError> {
    rename_patiently(staging, path).map_err(|error| {
        let _ = std::fs::remove_file(staging);
        PdfError::Failed(format!(
            "moving the PDF to {}: {}",
            path.display(),
            rename_failure(&error)
        ))
    })
}

/// How many more times a rename is tried while the file is held open, and
/// the pause before each: a viewer, a virus scanner or the search indexer
/// on Windows, where a file that is open can't be renamed or replaced.
const RENAME_RETRIES: u32 = 4;
const RENAME_PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

/// `std::fs::rename`, tried again briefly while the file is held open
/// ([`held_open`]); a scanner lets go within moments, a viewer doesn't.
fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut retries = RENAME_RETRIES;
    loop {
        match std::fs::rename(from, to) {
            Err(error) if retries > 0 && held_open(&error) => {
                retries -= 1;
                std::thread::sleep(RENAME_PAUSE);
            }
            done => return done,
        }
    }
}

/// Whether `error` says another program has the file open: Windows'
/// access denied, sharing or lock violation.
fn held_open(error: &std::io::Error) -> bool {
    held_open_code(error.raw_os_error(), cfg!(windows))
}

/// [`held_open`] by OS error code: `ERROR_ACCESS_DENIED` (5),
/// `ERROR_SHARING_VIOLATION` (32), `ERROR_LOCK_VIOLATION` (33). Only on
/// Windows: elsewhere those numbers mean something else (`EIO`, `EPIPE`).
const fn held_open_code(code: Option<i32>, windows: bool) -> bool {
    windows && matches!(code, Some(5 | 32 | 33))
}

/// A failed rename for people: the error, and what to do when a viewer
/// holds the PDF open.
fn rename_failure(error: &std::io::Error) -> String {
    with_viewer_hint(error, held_open(error))
}

fn with_viewer_hint(error: &std::io::Error, held: bool) -> String {
    if held {
        format!("{error}. The PDF may be open in a viewer: close it there, then export again")
    } else {
        error.to_string()
    }
}

/// A finished export, as the CLI's `--json` and the API answer it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Exported {
    pub number: String,
    /// The markdown file.
    pub document: VaultPath,
    pub destination: Destination,
    /// The PDF's file name.
    pub file: String,
    /// The PDF in the books folder (kept exports only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept_at: Option<VaultPath>,
    /// The earlier export, kept under its date (`invoices/pdf/… 2026-11-10.pdf`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earlier: Option<VaultPath>,
    /// The PDF on disk. The CLI prints it; the API leaves it out (it names
    /// files by the books folder, never by full path).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub bytes: u64,
    /// Whether the invoice changed since its PDF was last kept, before this
    /// export (`None`: never kept). `true` is the "differs from what was
    /// sent" warning.
    pub changed_since_sent: Option<bool>,
    /// What became of `sent_hash` (kept exports only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_hash: Option<Recorded>,
    pub warnings: Vec<String>,
}

/// File a printed PDF as `plan` says (see the module docs): move a kept one
/// into `pdf-dir`, keeping the earlier one, and record `sent_hash`.
/// `bytes` and `warnings` come from the print.
///
/// # Errors
/// [`PdfError`] when the PDF can't be moved into place. A mirror that can't
/// be written is a warning: the PDF is there.
pub(crate) fn complete(
    session: &mut Session,
    plan: &ExportPlan,
    bytes: u64,
    mut warnings: Vec<String>,
    today: &str,
) -> Result<Exported, PdfError> {
    let mut earlier = None;
    let mut recorded = None;
    let mut kept_at = None;
    if plan.destination == Destination::Temp {
        file_temp(&plan.staging, &plan.path)?;
    }
    if plan.destination == Destination::Kept {
        earlier = file_kept(&plan.staging, &plan.path, today)?;
        kept_at = session.vault().vault_path(&plan.path).ok();
        let (index, vault) = session.parts_mut();
        match sent::record(index, vault, &plan.document, &plan.hash) {
            Ok(Recorded::Stale) => {
                warnings.push(format!(
                    "{} changed while the PDF was printing; `sent_hash` still names the last \
                     kept export, so the next export will warn",
                    plan.document
                ));
                recorded = Some(Recorded::Stale);
            }
            Ok(done) => recorded = Some(done),
            Err(error) => warnings.push(format!(
                "the PDF is kept, but `sent_hash` wasn't written: {error}"
            )),
        }
    }
    if plan.changed_since_sent == Some(true) {
        warnings.push(format!(
            "invoice {} changed since its PDF was last kept: this PDF differs from what was sent",
            plan.number
        ));
    }
    Ok(Exported {
        number: plan.number.clone(),
        document: plan.document.clone(),
        destination: plan.destination,
        file: plan
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        earlier: earlier.and_then(|p| session.vault().vault_path(&p).ok()),
        kept_at,
        path: Some(plan.path.display().to_string()),
        bytes,
        changed_since_sent: plan.changed_since_sent,
        sent_hash: recorded,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).expect("vault path")
    }

    /// Readiness with the base: a child signals readiness through the
    /// base it extends, unless it empties the `ready` block, as the
    /// fixture's template does.
    #[test]
    fn the_export_ready_signal_is_read_through_the_base() {
        use crate::starters::{BASE, STARTERS};
        let vault = ledgeline_core::vault::MemVault::new()
            .with_file("tpl/_invoice_base.v1.html", BASE.source)
            .with_file("tpl/classic.html", STARTERS[0].source)
            .with_file("tpl/modern.html", STARTERS[1].source)
            .with_file("tpl/classic-logo.html", STARTERS[2].source)
            .with_file("tpl/modern-logo.html", STARTERS[3].source)
            .with_file(
                "tpl/myco.html",
                "{% extends \"_invoice_base.v1.html\" %}{% block ready %}{% endblock ready %}",
            )
            .with_file("tpl/orphan.html", "{% extends \"_gone.html\" %}")
            .with_file("tpl/loop.html", "{% extends \"loop.html\" %}")
            .with_file(
                "tpl/whole.html",
                "<head>{% include \"/.mbr/_export_ready.html\" %}</head>",
            )
            .with_file("tpl/plain.html", "<p>{{ frontmatter.invoice_num }}</p>")
            .with_file("root.html", "{% extends \"tpl/x.html\" %}");
        let signals = |p: &str| signals_ready_at(&vault, &vp(p), 0);
        for yes in [
            "tpl/classic.html",
            "tpl/modern.html",
            "tpl/classic-logo.html",
            "tpl/modern-logo.html",
            "tpl/whole.html",
            "tpl/_invoice_base.v1.html",
        ] {
            assert!(signals(yes), "{yes}");
        }
        for no in [
            "tpl/myco.html",
            "tpl/orphan.html",
            "tpl/loop.html",
            "tpl/plain.html",
            "root.html",
            "tpl/none.html",
        ] {
            assert!(!signals(no), "{no}");
        }
    }

    #[test]
    fn a_pdf_is_named_like_its_markdown() {
        assert_eq!(
            pdf_name(&vp("invoices/2026-11-17 Customer X Invoice 105.md")).unwrap(),
            "2026-11-17 Customer X Invoice 105.pdf"
        );
        assert_eq!(pdf_name(&vp("x/105.markdown")).unwrap(), "105.pdf");
    }

    #[test]
    fn page_urls_match_the_spa() {
        // The same cases as invoicer/web/src/lib/invoices.test.ts.
        assert_eq!(
            page_url(&vp("invoices/2026-11-10 Customer X Invoice 105.md")),
            "/invoices/2026-11-10%20Customer%20X%20Invoice%20105/"
        );
        // `?` is no part of a name on Windows, so no such note exists there.
        #[cfg(not(windows))]
        assert_eq!(page_url(&vp("a/b#c?.markdown")), "/a/b%23c%3F/");
        assert_eq!(page_url(&vp("a/b#c.markdown")), "/a/b%23c/");
        assert_eq!(page_url(&vp("x.MD")), "/x/");
        assert_eq!(page_url(&vp("Café (1).md")), "/Caf%C3%A9%20(1)/");
    }

    #[test]
    fn earlier_exports_are_kept_under_their_date() {
        let path = Path::new("/books/invoices/pdf/2026-11-17 X Invoice 105.pdf");
        let none = kept_name(path, "2026-11-20", |_| false);
        assert_eq!(
            none,
            Path::new("/books/invoices/pdf/2026-11-17 X Invoice 105 2026-11-20.pdf")
        );
        let taken = [
            PathBuf::from("/books/invoices/pdf/2026-11-17 X Invoice 105 2026-11-20.pdf"),
            PathBuf::from("/books/invoices/pdf/2026-11-17 X Invoice 105 2026-11-20 (2).pdf"),
        ];
        assert_eq!(
            kept_name(path, "2026-11-20", |p| taken.iter().any(|t| t == p)),
            Path::new("/books/invoices/pdf/2026-11-17 X Invoice 105 2026-11-20 (3).pdf")
        );
    }

    #[test]
    fn exports_of_an_invoice_are_recognized_by_name() {
        let stem = "2026-11-10 X Invoice 10";
        for yes in [
            "2026-11-10 X Invoice 10.pdf",
            "2026-11-10 X Invoice 10 2026-11-12.pdf",
            "2026-11-10 X Invoice 10 2026-11-12 (2).pdf",
        ] {
            assert!(is_export_of(yes, stem), "{yes}");
        }
        for no in [
            "2026-11-10 X Invoice 105.pdf",
            "2026-11-10 X Invoice 105 2026-11-12.pdf",
            "2026-11-10 X Invoice 10 copy.pdf",
            "2026-11-10 X Invoice 10 2026-11-12 (x).pdf",
            "2026-11-10 X Invoice 10 2026-11-12 ().pdf",
            "2026-11-10 X Invoice 10.md",
            ".2026-11-10 X Invoice 10.export-1-0.pdf",
        ] {
            assert!(!is_export_of(no, stem), "{no}");
        }
    }

    #[test]
    fn filing_keeps_the_earlier_pdf_and_replaces_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("105.pdf");
        std::fs::write(&path, b"%PDF-old").unwrap();
        let staging = staging_path(&path);
        assert!(
            staging
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".105.export-")
        );
        std::fs::write(&staging, b"%PDF-new").unwrap();
        let earlier = file_kept(&staging, &path, "2026-11-23")
            .expect("filed")
            .expect("an earlier one");
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-new");
        assert_eq!(std::fs::read(&earlier).unwrap(), b"%PDF-old");
        assert!(!staging.exists());
        let name = earlier.file_name().unwrap().to_string_lossy().into_owned();
        assert!(is_export_of(&name, "105"), "{name}");

        // A first export: nothing to keep.
        let fresh = dir.path().join("106.pdf");
        let staging = staging_path(&fresh);
        std::fs::write(&staging, b"%PDF-1").unwrap();
        assert_eq!(file_kept(&staging, &fresh, "2026-11-23").unwrap(), None);
        assert!(fresh.exists());
    }

    /// The window's and the server's temporary PDFs go with the app. The CLI's
    /// don't: it has printed the path of one and ended.
    #[test]
    fn an_apps_temporary_pdfs_go_when_it_quits() {
        let base = tempfile::tempdir().expect("tempdir");
        let mut app = TempPdfs::Session(None);
        let dir = app.dir(base.path()).expect("made");
        assert_eq!(dir.parent(), Some(base.path()));
        assert_eq!(
            app.dir(base.path()),
            Ok(dir.clone()),
            "one for the whole run"
        );
        std::fs::write(dir.join("105.pdf"), b"%PDF-1").unwrap();
        app.close();
        assert!(!dir.exists());
        assert!(app.dir(base.path()).is_err(), "none is made while quitting");
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
    }

    /// SEC-7: a folder someone else made first under the fixed name is
    /// never used; each private folder is new, unguessable and `0700`.
    #[cfg(unix)]
    #[test]
    fn the_private_temporary_folder_is_new_and_the_users_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let base = tempfile::tempdir().expect("tempdir");
        let squatted = base.path().join(TEMP_FOLDER);
        std::fs::create_dir(&squatted).unwrap();
        std::fs::set_permissions(&squatted, std::fs::Permissions::from_mode(0o777)).unwrap();
        let one = private_temp_dir(base.path()).expect("made");
        let two = private_temp_dir(base.path()).expect("made");
        assert_ne!(one, two);
        for dir in [&one, &two] {
            assert_ne!(dir, &squatted);
            assert_eq!(dir.parent(), Some(base.path()));
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.starts_with("ledgeline-invoicer-"), "{name}");
            let meta = std::fs::symlink_metadata(dir).unwrap();
            assert!(meta.is_dir());
            assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn a_failed_move_puts_the_earlier_pdf_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("105.pdf");
        std::fs::write(&path, b"%PDF-old").unwrap();
        let missing = dir.path().join(".105.export-gone.pdf");
        let error = file_kept(&missing, &path, "2026-11-23").unwrap_err();
        assert!(matches!(error, PdfError::Failed(_)), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-old");
        let others: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(others.len(), 1, "only 105.pdf is left");
    }

    #[test]
    fn a_pdf_held_open_says_to_close_it() {
        // Access denied, sharing and lock violations, on Windows only.
        for code in [5, 32, 33] {
            assert!(held_open_code(Some(code), true), "{code}");
            assert!(!held_open_code(Some(code), false), "{code}");
        }
        assert!(!held_open_code(Some(2), true));
        assert!(!held_open_code(None, true));

        let error = std::io::Error::other("in use");
        let hint = with_viewer_hint(&error, true);
        assert!(hint.starts_with("in use. "), "{hint}");
        assert!(hint.contains("close it there"), "{hint}");
        assert_eq!(with_viewer_hint(&error, false), "in use");
        // Elsewhere a failed rename is just its error, at once.
        let missing = std::path::Path::new("/nonexistent/ledgeline-invoicer/x.pdf");
        let failed = rename_patiently(missing, missing).unwrap_err();
        assert!(!rename_failure(&failed).contains("viewer") || cfg!(windows));
    }
}
