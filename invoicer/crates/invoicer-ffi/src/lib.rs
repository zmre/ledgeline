//! invoicer-ffi — the UniFFI surfaces of Ledgeline Invoicer, one per
//! feature:
//!
//! - **`app`** (the default): what the Invoicer iOS app links,
//!   [`InvoicerApp`] and its host, below.
//! - **`timer`**: what Ledgeline Timer, the macOS menu bar timer, links:
//!   `TimerCore`, the tracker over `invoicer_core::time` with its own
//!   watcher, and nothing of the web server, MBR or invoices. Built with
//!   `--no-default-features --features timer`; see the `timer` module.
//!
//! Either way it is built as `libinvoicer_ffi.a`; the Swift bindings come
//! from it with `uniffi-bindgen` in library mode (proc-macros, no UDL), which
//! writes this crate's Swift and, for `app`, the ledgeline-ffi types it
//! shares side by side. The app's surface stays at the crate root (UniFFI's
//! checksums hash the module path, so moving it would change the iOS
//! bindings for nothing).
//!
//! # `app`
//!
//! [`InvoicerApp`] is one open books folder, served in-process: the whole
//! invoicer server (`ledgeline-invoicer`'s router: `/api`, the SPA under
//! `/app/`, MBR's pages at the root) behind the app's `WKURLSchemeHandler` on
//! `ledgeline-invoicer://localhost/`. Everything that is not the
//! invoicer is ledgeline-ffi's, shared with Ledgeline's app so one Swift
//! scheme handler serves both:
//!
//! - **Storage**: a [`CoordinatedVault`] over the granted folder (reads on
//!   `std::fs`, writes through the app's [`FileCoordinator`]), wrapped in a
//!   [`TrackingVault`] that remembers what was not downloaded. MBR reads the
//!   same folder with `std::fs`, told about dataless files.
//! - **Threads**: ledgeline-ffi's [`BackgroundRuntime`], every thread
//!   failing fast on dataless files.
//! - **Requests**: [`InvoicerApp::handle`] answers a [`LedgelineResponse`],
//!   exactly as `LedgelineApp::handle` does. A page load answered with a
//!   redirect (MBR's trailing slash, the PDF export link) comes back as a
//!   page that navigates itself, since WebKit does not follow a scheme
//!   handler's redirect.
//! - **Access**: the bearer token ([`InvoicerApp::access_token`]) is
//!   required on `/api` and on MBR's pages. WebKit keeps no cookie a custom
//!   scheme sets, so the scheme handler must add `Authorization: Bearer
//!   <token>` to every request that has none. Install
//!   [`InvoicerApp::token_init_script`] as a document-start `WKUserScript`
//!   too: the SPA's API client reads the token from it.
//! - **Freshness**: no watcher. [`InvoicerApp::refresh`] on foreground
//!   and pull-to-refresh finds what changed in the books folder and applies
//!   it as the desktop watcher would (the reconciler, `GET /api/events`'
//!   `Changed` events, MBR's index). The app's own writes are followed the
//!   same way, a moment after each one, as the desktop watcher sees them.
//! - **Native**: an optional [`InvoicerHost`] (PDF, share sheet,
//!   pasteboard, Safari, Quick Look, document picker, Open in Ledgeline).
//!
//! The UniFFI exports are Apple targets only (`target_vendor = "apple"`, so
//! macOS too, where the tests exercise them); elsewhere this is plain Rust.

#[cfg(target_vendor = "apple")]
uniffi::setup_scaffolding!();

#[cfg(feature = "timer")]
mod timer;

#[cfg(feature = "timer")]
pub use timer::{
    RunningShows, TimerAccount, TimerChange, TimerChangeKind, TimerCore, TimerError, TimerListener,
    TimerRunning, TimerSettings, TimerSlot, TimerSlotKind, TimerState,
};

// Everything below is the `app` feature's.

#[cfg(feature = "app")]
mod host;

#[cfg(feature = "app")]
use std::{
    collections::HashMap,
    path::Path,
    sync::Arc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[cfg(feature = "app")]
use ledgeline_core::vault::{Vault, VaultPath};
#[cfg(feature = "app")]
use ledgeline_ffi::{
    CoordinatedVault, FileCoordinator, Header, LedgelineResponse, MobileError, RefreshOutcome,
    mobile::runtime::{self, BackgroundRuntime},
    mobile::tracking::TrackingVault,
    mobile::{canonical_dir, internal, locate, mobile_dirs, open_error, transport},
};
#[cfg(feature = "app")]
use ledgeline_invoicer::mobile::{MbrAvailability, MbrProbe, Native, RefreshKind, Served};
#[cfg(feature = "app")]
use ledgeline_shell::AppDirs;

#[cfg(feature = "app")]
pub use host::{HostCapabilities, InvoicerHost, ShareAnchor};
#[cfg(feature = "app")]
pub use ledgeline_ffi::{HostError, PaperSize, PrintRequest, PrintResult};
#[cfg(feature = "app")]
pub use ledgeline_invoicer::mobile::ORIGIN;

/// How long after a write the app's own change is followed: long enough for
/// the rest of a burst of writes (a save and its `paid:` mirror), as the
/// desktop watcher's debounce.
#[cfg(feature = "app")]
const ECHO_DELAY: Duration = Duration::from_millis(250);

/// The result of an [`InvoicerApp::refresh`].
#[cfg(feature = "app")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct InvoicerRefreshSummary {
    /// `Failed` before `Pending` before `Reloaded`: a refresh that applied
    /// some changes while others wait for a download is `Pending` (refresh
    /// again shortly), with what it did apply in [`Self::changed`].
    pub outcome: RefreshOutcome,
    /// The changed files applied, relative to the books folder.
    pub changed: Vec<String>,
    /// Files the books need that are not on the device (their download
    /// requested), relative to the books folder.
    pub not_downloaded: Vec<String>,
    /// Why the refresh failed, for [`RefreshOutcome::Failed`].
    pub message: Option<String>,
    pub duration_ms: u64,
}

/// One open books folder. See the [crate docs](crate).
#[cfg(feature = "app")]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct InvoicerApp {
    served: Arc<Served>,
    vault: Arc<TrackingVault>,
    main: VaultPath,
    /// A refresh after the app's own write is scheduled.
    echo_pending: Arc<AtomicBool>,
    /// Declared last so it is dropped last: the router's tasks run on it.
    runtime: BackgroundRuntime,
}

#[cfg(feature = "app")]
#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl InvoicerApp {
    /// Open the books whose main journal is `main_file` inside the folder at
    /// `root_path` (the security-scoped folder the picker granted, accessed
    /// for as long as this lives).
    ///
    /// - `main_file`: the main journal, relative to `root_path`
    ///   (`books.journal`).
    /// - `cache_dir`: the app's `Caches/` folder for these books (scratch
    ///   space, the temporary PDFs); `None` uses the process temp directory.
    /// - `config_dir`: the app-wide stores (`ui-prefs.toml`: theme, scale),
    ///   shared with Ledgeline's app through the App Group; `None` keeps
    ///   them in memory only.
    /// - `coordinator`: performs writes and downloads; `None` writes with
    ///   plain `std::fs` (only right for the app's own container).
    /// - `host`: the native side; `None` offers nothing native (the PDF,
    ///   share and picker routes answer `503`).
    /// - `located`: the includes the user located outside the folder (in
    ///   either app: the picks live on the shared books entry), in-folder
    ///   name → native path, as `LedgelineApp::open` takes them
    ///   ([`CoordinatedVault::with_located`]). Empty for none.
    ///
    /// # Errors
    /// [`MobileError::NotDownloaded`] when a file the books need is not on
    /// the device (its download is requested); [`MobileError::NeedsLocate`]
    /// when the journal includes files outside the folder this device cannot
    /// read; [`MobileError::Open`] for any other failure.
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    pub fn open(
        root_path: String,
        main_file: String,
        cache_dir: Option<String>,
        config_dir: Option<String>,
        coordinator: Option<Arc<dyn FileCoordinator>>,
        host: Option<Arc<dyn InvoicerHost>>,
        located: HashMap<String, String>,
    ) -> Result<Arc<Self>, MobileError> {
        let root = canonical_dir(Path::new(&root_path))?;
        let main = VaultPath::new(main_file.trim_start_matches('/'))
            .map_err(|e| open_error(format!("{main_file}: {e}")))?;
        let folder = Arc::new(
            CoordinatedVault::new(root, coordinator)
                .with_located(&located)
                .map_err(|e| open_error(format!("a located file: {e}")))?,
        );
        let dirs = mobile_dirs(cache_dir.as_deref(), config_dir.as_deref());
        Self::with_vault_probed(
            Arc::clone(&folder) as Arc<dyn Vault>,
            Some(&folder),
            main,
            dirs,
            host,
            mbr_probe(),
        )
    }

    /// The books folder (canonical).
    #[must_use]
    pub fn root_path(&self) -> String {
        self.vault.root().to_string_lossy().into_owned()
    }

    /// The main journal, relative to [`Self::root_path`].
    #[must_use]
    pub fn main_file(&self) -> String {
        self.main.to_string()
    }

    /// The books' name, as the SPA's sidebar shows it: the journal's
    /// title, else its file name. For the native bar's subtitle.
    #[must_use]
    pub fn books_name(&self) -> String {
        self.served.books_name()
    }

    /// The bearer token every `/api` request and MBR page must carry. Per
    /// open books, never persisted.
    #[must_use]
    pub fn access_token(&self) -> String {
        self.served.token().to_owned()
    }

    /// The document-start script that hands the token to the SPA on
    /// `origin` (default [`ORIGIN`]) and to no other page: install it as a
    /// `WKUserScript` (`.atDocumentStart`, main frame only).
    #[must_use]
    pub fn token_init_script(&self, origin: Option<String>) -> String {
        self.served
            .token_init_script(origin.as_deref().unwrap_or(ORIGIN))
    }

    /// Handle one request from the web view.
    ///
    /// `url` is the full `ledgeline-invoicer://localhost/path?query` URL;
    /// `body` is empty for requests without one. The status and headers are
    /// final when this returns; read the body with
    /// [`LedgelineResponse::next_chunk`].
    ///
    /// # Errors
    /// [`MobileError::InvalidRequest`] when the request cannot be built;
    /// [`MobileError::Internal`] if the runtime is gone. Every HTTP-level
    /// failure (401, 409, 503 …) is a response, not an error.
    pub async fn handle(
        &self,
        method: String,
        url: String,
        headers: Vec<Header>,
        body: Vec<u8>,
    ) -> Result<Arc<LedgelineResponse>, MobileError> {
        let request = transport::build_request(&method, &url, &headers, body)?;
        let navigation = transport::is_document_navigation(&request);
        let writes = !request.method().is_safe();
        let router = self.served.router();
        let runtime = self.runtime.handle().clone();
        let served = Arc::clone(&self.served);
        let echo_pending = Arc::clone(&self.echo_pending);
        // Spawned rather than awaited in place: the caller's executor is
        // UniFFI's (driven from Swift), not tokio's.
        self.on_runtime(async move {
            let response = transport::dispatch(router, request).await;
            if writes && response.status().is_success() {
                follow_own_write(served, echo_pending);
            }
            let response = if navigation {
                transport::redirect_as_document(response)
            } else {
                response
            };
            Arc::new(LedgelineResponse::from_response(response, &runtime))
        })
        .await
    }

    /// The books' files that are not on the device yet (their downloads
    /// requested), relative to the books folder: notes, templates or time
    /// files the books open without and read in once a [`Self::refresh`]
    /// finds them downloaded. Non-empty right after an open: refresh again
    /// shortly, as after a [`RefreshOutcome::Pending`].
    #[must_use]
    pub fn not_downloaded(&self) -> Vec<String> {
        self.served.downloading()
    }

    /// Pick up changes made outside the app: on foreground, pull-to-refresh,
    /// or after a provider finished a download. Cheap when nothing changed
    /// (one listing per folder, the journal compared by content).
    ///
    /// # Errors
    /// [`MobileError::Internal`] only if the runtime is gone; books that no
    /// longer read are [`RefreshOutcome::Failed`], still served as they were.
    pub async fn refresh(&self) -> Result<InvoicerRefreshSummary, MobileError> {
        let served = Arc::clone(&self.served);
        let vault = Arc::clone(&self.vault);
        self.on_runtime(refresh_now(served, vault)).await
    }
}

#[cfg(feature = "app")]
impl InvoicerApp {
    /// Open `main` in an arbitrary `vault`: the constructor [`Self::open`]
    /// funnels into, and how the tests drive the app. Not exported: Swift
    /// opens folders, never a Rust vault.
    ///
    /// # Errors
    /// As [`Self::open`].
    pub fn with_vault(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        app_dirs: AppDirs,
        host: Option<Arc<dyn InvoicerHost>>,
    ) -> Result<Arc<Self>, MobileError> {
        Self::with_vault_probed(vault, None, main, app_dirs, host, mbr_probe())
    }

    /// [`Self::with_vault`] with MBR's probe for not-downloaded files given
    /// (the tests' stand-in for `SF_DATALESS`, which nothing but a file
    /// provider can set), and the folder's own vault as `locator` when there
    /// is one: what turns a failed open into [`MobileError::NeedsLocate`].
    fn with_vault_probed(
        vault: Arc<dyn Vault>,
        locator: Option<&CoordinatedVault>,
        main: VaultPath,
        app_dirs: AppDirs,
        host: Option<Arc<dyn InvoicerHost>>,
        mbr_probe: Option<MbrProbe>,
    ) -> Result<Arc<Self>, MobileError> {
        let runtime = runtime::build().map_err(|e| open_error(format!("tokio runtime: {e}")))?;
        let tracking = Arc::new(TrackingVault::new(vault));
        let native = host.map(|host| {
            Arc::new(host::HostNative::new(host, runtime.handle().clone())) as Arc<dyn Native>
        });
        // The books are read on a runtime thread: those fail fast on a
        // dataless file instead of blocking on its download, and MBR spawns
        // its scan on the runtime.
        let opened =
            {
                let vault: Arc<dyn Vault> = Arc::clone(&tracking) as Arc<dyn Vault>;
                let main = main.clone();
                runtime
                    .block_on(runtime.spawn_blocking(move || {
                        Served::open(vault, main, app_dirs, native, mbr_probe)
                    }))
                    .map_err(|e| open_error(format!("open task: {e}")))?
            };
        let served = match opened {
            Ok(served) => served,
            Err(refused) => {
                let mut paths: Vec<String> = tracking
                    .take_not_downloaded()
                    .iter()
                    .map(ToString::to_string)
                    .chain(refused.not_downloaded)
                    .collect();
                paths.sort();
                paths.dedup();
                if !paths.is_empty() {
                    return Err(MobileError::NotDownloaded { paths });
                }
                // Includes outside the folder, as Ledgeline's app finds them
                // (the same precedence: downloads first).
                let items = locator
                    .map(|locator| locate::unreachable_includes(&tracking, locator, &main))
                    .unwrap_or_default();
                return Err(if items.is_empty() {
                    open_error(refused.message)
                } else {
                    MobileError::NeedsLocate {
                        message: locate::needs_locate_message(&items),
                        items,
                    }
                });
            }
        };
        tracking.reset();
        Ok(Arc::new(Self {
            served: Arc::new(served),
            vault: tracking,
            main,
            echo_pending: Arc::new(AtomicBool::new(false)),
            runtime: BackgroundRuntime::new(runtime),
        }))
    }

    /// Run `future` on these books' runtime and wait for it from whatever
    /// executor the caller is on.
    async fn on_runtime<T: Send + 'static>(
        &self,
        future: impl std::future::Future<Output = T> + Send + 'static,
    ) -> Result<T, MobileError> {
        self.runtime
            .handle()
            .spawn(future)
            .await
            .map_err(|e| internal(format!("background task: {e}")))
    }
}

/// MBR's probe for not-downloaded files, on Apple platforms (where dataless
/// files exist); none elsewhere, so MBR's vault does no extra I/O.
#[cfg(feature = "app")]
fn mbr_probe() -> Option<MbrProbe> {
    fn probe(metadata: &std::fs::Metadata) -> MbrAvailability {
        if ledgeline_ffi::is_dataless(metadata) {
            MbrAvailability::NotDownloaded
        } else {
            MbrAvailability::Local
        }
    }
    cfg!(target_vendor = "apple").then_some(probe as MbrProbe)
}

/// Follow the app's own write a moment later, as the desktop watcher sees
/// it: the paid mirror, the problems, MBR's index and the SPA's change
/// event. One pending at a time: a burst of writes is one refresh.
#[cfg(feature = "app")]
fn follow_own_write(served: Arc<Served>, pending: Arc<AtomicBool>) {
    if pending.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(ECHO_DELAY).await;
        pending.store(false, Ordering::Release);
        served.refresh().await;
    });
}

/// The body of [`InvoicerApp::refresh`], on the runtime.
#[cfg(feature = "app")]
async fn refresh_now(served: Arc<Served>, vault: Arc<TrackingVault>) -> InvoicerRefreshSummary {
    let started = Instant::now();
    vault.reset();
    let refreshed = served.refresh().await;
    // A read that found a file not downloaded is recorded by the vault even
    // when the refresh could only report it as a failure.
    let tracked = vault.take_not_downloaded();
    let mut not_downloaded = refreshed.not_downloaded;
    not_downloaded.extend(tracked.iter().map(ToString::to_string));
    not_downloaded.sort();
    not_downloaded.dedup();
    let outcome = match refreshed.kind {
        RefreshKind::Unchanged => RefreshOutcome::Unchanged,
        RefreshKind::Reloaded => RefreshOutcome::Reloaded,
        RefreshKind::Pending => RefreshOutcome::Pending,
        RefreshKind::Failed if !tracked.is_empty() => RefreshOutcome::Pending,
        RefreshKind::Failed => RefreshOutcome::Failed,
    };
    InvoicerRefreshSummary {
        outcome,
        changed: refreshed.changed,
        not_downloaded,
        message: refreshed
            .problem
            .filter(|_| outcome == RefreshOutcome::Failed),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

/// Write the sample books into `folder` as of `today_iso` (`YYYY-MM-DD`,
/// the device's local date): the folder Ledgeline's sample ledger opens too
/// (`ledgeline_core::sample_books`), Ledgeline's sample household with a
/// side business's customers, invoices and time beside it, moved into this
/// month. The app calls this every time the sample is opened, so it is
/// always pristine and always current. Returns the main journal, relative
/// to `folder` (`books.journal`), for [`InvoicerApp::open`].
///
/// An earlier sample in `folder` is replaced (only the entries the sample
/// writes are removed); a folder holding other books is refused untouched.
///
/// # Errors
/// [`MobileError::InvalidRequest`] for a `today_iso` that isn't a date or a
/// folder that holds other books; [`MobileError::Internal`] when a write
/// fails.
#[cfg(feature = "app")]
#[cfg_attr(target_vendor = "apple", uniffi::export)]
pub fn write_sample_books(folder: String, today_iso: String) -> Result<String, MobileError> {
    ledgeline_ffi::mobile::write_sample_books_into(&folder, &today_iso)
}

#[cfg(all(test, feature = "app"))]
mod tests;

#[cfg(all(test, feature = "app"))]
mod dataless_tests;
