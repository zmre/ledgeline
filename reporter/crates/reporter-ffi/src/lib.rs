//! reporter-ffi — the UniFFI surface the Ledgeline Reporter iOS app links,
//! built as `libreporter_ffi.a`. The Swift bindings come from it with
//! `uniffi-bindgen` in library mode (proc-macros, no UDL), which writes this
//! crate's Swift and the ledgeline-ffi types it shares side by side.
//!
//! [`ReporterApp`] is one open folder, served in-process: Reporter's whole
//! server (`ledgeline-reporter`'s router: `/api`, the SPA under `/app/`, MBR's
//! report pages at the root) behind the app's scheme handler on
//! `ledgeline-reporter://localhost/`. Everything that is not Reporter's is
//! ledgeline-ffi's, shared with Ledgeline's and the invoicer's apps:
//!
//! - **Storage**: a [`CoordinatedVault`] over the granted folder (reads on
//!   `std::fs`, writes through the app's [`FileCoordinator`]), wrapped in a
//!   [`TrackingVault`] that remembers what was not downloaded. MBR reads the
//!   same folder with `std::fs`, told about dataless files.
//! - **Threads**: ledgeline-ffi's [`BackgroundRuntime`], every thread failing
//!   fast on dataless files.
//! - **Requests**: [`ReporterApp::handle`] answers a [`LedgelineResponse`]. A
//!   page load answered with a redirect comes back as a page that navigates
//!   itself, since WebKit does not follow a scheme handler's redirect.
//! - **Access**: the bearer token ([`ReporterApp::access_token`]) is required
//!   on `/api` and on MBR's pages. WebKit keeps no cookie a custom scheme
//!   sets, so the scheme handler adds `Authorization: Bearer <token>` to every
//!   request that has none; the SPA reads it from
//!   [`ReporterApp::token_init_script`].
//! - **Freshness**: no watcher. [`ReporterApp::refresh`] on foreground and
//!   pull-to-refresh applies what changed in the folder as the desktop's
//!   watcher would. The app's own writes are followed the same way.
//! - **Widgets**: another process, which can't open the folder. It draws the
//!   files [`ReporterApp::write_widget_files`] leaves in the apps' shared
//!   container.
//! - **Apple Health**: [`HealthBooks`] keeps the CSVs of what the app read from
//!   Health. It needs only the folder, not the server: iOS gives the app a few
//!   seconds when Health has something new.
//! - **Missing files don't keep the folder from opening.** A report whose
//!   journal is still downloading, or was never in the folder, says so in its
//!   own blocks. Only MBR's settings (`.mbr/`) have to be there.
//!
//! The UniFFI exports are Apple targets only (`target_vendor = "apple"`, so
//! macOS too, where the tests exercise them); elsewhere this is plain Rust.

#[cfg(target_vendor = "apple")]
uniffi::setup_scaffolding!();

mod health;
mod host;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_ffi::mobile::runtime::{self, BackgroundRuntime};
use ledgeline_ffi::mobile::tracking::TrackingVault;
use ledgeline_ffi::mobile::{canonical_dir, internal, mobile_dirs, open_error, transport};
use ledgeline_ffi::{
    CoordinatedVault, FileCoordinator, Header, LedgelineResponse, MobileError, RefreshOutcome,
};
use ledgeline_reporter::mobile::{MbrAvailability, MbrProbe, Native, RefreshKind, Served};
use ledgeline_shell::AppDirs;

pub use health::{
    HealthBooks, HealthDataType, HealthError, HealthFeed, HealthPart, HealthPlan, HealthRow,
    HealthSettings, HealthSetup, HealthUnits, health_data_types,
};
pub use host::{ReporterCapabilities, ReporterHost};
pub use ledgeline_ffi::{HostError, PaperSize, PrintRequest, PrintResult};
pub use ledgeline_reporter::mobile::ORIGIN;

/// How long after a write the app's own change is followed: long enough for
/// the rest of a burst of writes, as the desktop watcher's debounce.
const ECHO_DELAY: Duration = Duration::from_millis(250);

/// The result of a [`ReporterApp::refresh`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct ReporterRefreshSummary {
    /// A refresh that applied some changes while other files wait for a
    /// download is `Pending` (refresh again shortly), with what it did apply
    /// in [`Self::changed`].
    pub outcome: RefreshOutcome,
    /// The changed files applied, relative to the folder.
    pub changed: Vec<String>,
    /// Files the reports need that are not on the device (their download
    /// requested), relative to the folder.
    pub not_downloaded: Vec<String>,
    /// Why the refresh failed, for [`RefreshOutcome::Failed`].
    pub message: Option<String>,
    pub duration_ms: u64,
}

/// The result of a [`ReporterApp::write_widget_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct WidgetFiles {
    /// Whether any file was written or deleted: only then have the widgets
    /// anything to reload.
    pub changed: bool,
    /// How many report blocks have a file.
    pub blocks: u32,
    /// How many trackers there are.
    pub trackers: u32,
    pub duration_ms: u64,
}

/// One open folder. See the [crate docs](crate).
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct ReporterApp {
    served: Arc<Served>,
    root: PathBuf,
    /// A refresh after the app's own write is scheduled.
    echo_pending: Arc<AtomicBool>,
    /// Declared last so it is dropped last: the router's tasks run on it.
    runtime: BackgroundRuntime,
}

#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl ReporterApp {
    /// Open the folder at `root_path` (the security-scoped folder the picker
    /// granted, accessed for as long as this lives).
    ///
    /// - `main_file`: the main journal the saved books name, relative to
    ///   `root_path`; `None` for a folder of reports.
    /// - `cache_dir`: the app's `Caches/` folder for these books (exports,
    ///   page templates); `None` uses the process temp directory.
    /// - `config_dir`: the app-wide stores (`ui-prefs.toml`), shared with
    ///   Ledgeline's app through the App Group; `None` keeps them in memory.
    /// - `coordinator`: performs writes and downloads; `None` writes with
    ///   plain `std::fs` (only right for the app's own container).
    /// - `host`: the native side; `None` offers nothing native (the PDF and
    ///   share routes answer `503`).
    /// - `located`: the includes the user located outside the folder (in any
    ///   of the apps: the picks live on the shared books entry), in-folder
    ///   name → native path. Empty for none.
    ///
    /// # Errors
    /// [`MobileError::NotDownloaded`] when MBR's settings are not on the
    /// device (their download is requested); [`MobileError::Open`] for any
    /// other failure.
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    pub fn open(
        root_path: String,
        main_file: Option<String>,
        cache_dir: Option<String>,
        config_dir: Option<String>,
        coordinator: Option<Arc<dyn FileCoordinator>>,
        host: Option<Arc<dyn ReporterHost>>,
        located: HashMap<String, String>,
    ) -> Result<Arc<Self>, MobileError> {
        let main = main_file.as_deref().map(journal_path).transpose()?;
        let folder = open_folder(&root_path, coordinator, &located)?;
        let mut dirs = mobile_dirs(cache_dir.as_deref(), config_dir.as_deref());
        // The report viewed last in each folder is kept there.
        dirs.data_dir.clone_from(&dirs.config_dir);
        Self::with_vault(Arc::new(folder), main, dirs, host)
    }

    /// The folder (canonical).
    #[must_use]
    pub fn root_path(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    /// The folder's name, for the native bar's subtitle.
    #[must_use]
    pub fn name(&self) -> String {
        self.served.name()
    }

    /// The bearer token every `/api` request and report page must carry. Per
    /// open folder, never persisted.
    #[must_use]
    pub fn access_token(&self) -> String {
        self.served.token().to_owned()
    }

    /// The document-start script that hands the token to the SPA and to no
    /// report page: install it as a `WKUserScript` (`.atDocumentStart`, main
    /// frame only).
    #[must_use]
    pub fn token_init_script(&self) -> String {
        self.served.token_init_script()
    }

    /// Handle one request from the web view.
    ///
    /// `url` is the full `ledgeline-reporter://localhost/path?query` URL;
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
        let previews = asks_only_a_preview(&body);
        let request = transport::build_request(&method, &url, &headers, body)?;
        let navigation = transport::is_document_navigation(&request);
        let writes = !request.method().is_safe() && !only_reads(request.uri().path(), previews);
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

    /// The files the reports need that are not on the device yet (their
    /// downloads requested), relative to the folder. Non-empty right after an
    /// open: refresh again shortly, as after a [`RefreshOutcome::Pending`].
    #[must_use]
    pub fn not_downloaded(&self) -> Vec<String> {
        self.served.downloading()
    }

    /// Pick up changes made outside the app: on foreground, pull-to-refresh,
    /// or after a provider finished a download. Cheap when nothing changed.
    ///
    /// # Errors
    /// [`MobileError::Internal`] only if the runtime is gone.
    pub async fn refresh(&self) -> Result<ReporterRefreshSummary, MobileError> {
        let served = Arc::clone(&self.served);
        self.on_runtime(refresh_now(served)).await
    }

    /// Write what the home-screen widgets draw into `folder`, one per set of
    /// books (made if missing): every report block and tracker as of today
    /// and tomorrow. See `ledgeline_reporter`'s `write_widget_files`.
    ///
    /// Reads the books as last refreshed, so call it after an open, a write
    /// or a [`Self::refresh`], and once a day. Calls wait for each other. A
    /// report that can't be worked out is no error: its blocks say why.
    ///
    /// # Errors
    /// [`MobileError::Internal`] when the files can't be written.
    pub async fn write_widget_files(&self, folder: String) -> Result<WidgetFiles, MobileError> {
        let served = Arc::clone(&self.served);
        self.on_runtime(async move {
            let started = Instant::now();
            let written =
                tokio::task::spawn_blocking(move || served.write_widget_files(Path::new(&folder)))
                    .await
                    .map_err(|e| internal(format!("background task: {e}")))?
                    .map_err(internal)?;
            Ok(WidgetFiles {
                changed: !written.changed.is_empty(),
                blocks: count(written.blocks),
                trackers: count(written.trackers),
                duration_ms: millis_since(started),
            })
        })
        .await?
    }
}

impl ReporterApp {
    /// Open the folder an arbitrary `vault` is over: what [`Self::open`]
    /// funnels into. Not exported: Swift opens folders, never a Rust vault.
    ///
    /// # Errors
    /// As [`Self::open`].
    pub fn with_vault(
        vault: Arc<dyn Vault>,
        main: Option<VaultPath>,
        app_dirs: AppDirs,
        host: Option<Arc<dyn ReporterHost>>,
    ) -> Result<Arc<Self>, MobileError> {
        let runtime = runtime::build().map_err(|e| open_error(format!("tokio runtime: {e}")))?;
        let root = vault.root().to_path_buf();
        let tracking = Arc::new(TrackingVault::new(vault));
        let exports = app_dirs
            .cache_dir
            .as_ref()
            .unwrap_or(&app_dirs.temp_dir)
            .join("exports");
        let native = host.map(|host| {
            Arc::new(host::HostNative::new(
                host,
                runtime.handle().clone(),
                exports,
            )) as Arc<dyn Native>
        });
        // Opened on a runtime thread: those fail fast on a dataless file
        // instead of blocking on its download, and MBR spawns its scan on
        // the runtime.
        let opened = {
            let vault: Arc<dyn Vault> = Arc::clone(&tracking) as Arc<dyn Vault>;
            runtime
                .block_on(runtime.spawn_blocking(move || {
                    Served::open(vault, main.as_ref(), app_dirs, native, mbr_probe())
                }))
                .map_err(|e| open_error(format!("open task: {e}")))?
        };
        let served = opened.map_err(|refused| {
            let mut paths: Vec<String> = tracking
                .take_not_downloaded()
                .iter()
                .map(ToString::to_string)
                .chain(refused.not_downloaded)
                .collect();
            paths.sort();
            paths.dedup();
            if paths.is_empty() {
                open_error(refused.message)
            } else {
                MobileError::NotDownloaded { paths }
            }
        })?;
        Ok(Arc::new(Self {
            served: Arc::new(served),
            root,
            echo_pending: Arc::new(AtomicBool::new(false)),
            runtime: BackgroundRuntime::new(runtime),
        }))
    }

    /// Run `future` on this folder's runtime and wait for it from whatever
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

/// The granted folder, with the includes the user located outside it.
fn open_folder(
    root_path: &str,
    coordinator: Option<Arc<dyn FileCoordinator>>,
    located: &HashMap<String, String>,
) -> Result<CoordinatedVault, MobileError> {
    CoordinatedVault::new(canonical_dir(Path::new(root_path))?, coordinator)
        .with_located(located)
        .map_err(|e| open_error(format!("a located file: {e}")))
}

/// The main journal the saved books name.
fn journal_path(main: &str) -> Result<VaultPath, MobileError> {
    VaultPath::new(main.trim_start_matches('/')).map_err(|e| open_error(format!("{main}: {e}")))
}

/// Whether a `POST` to `path` only reads: the render routes, which every open
/// report calls, and the previews of an entry (one for each pause in typing
/// it) or an account's new name. Following each with a refresh would redraw
/// in a circle, or read the whole folder again while someone types.
fn only_reads(path: &str, previews: bool) -> bool {
    match path {
        "/api/client-log" | "/api/session" => true,
        "/api/track/quick" | "/api/track/entry" | "/api/accounts/rename" => previews,
        _ => path.starts_with("/api/blocks/"),
    }
}

/// Whether a request's JSON `body` says neither to log nor to apply: those
/// routes only write when told to.
fn asks_only_a_preview(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .is_ok_and(|body| body["log"] != true && body["apply"] != true)
}

/// MBR's probe for not-downloaded files, on Apple platforms (where dataless
/// files exist); none elsewhere, so MBR's vault does no extra I/O.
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

/// Follow the app's own write a moment later, as the desktop's watcher sees
/// it. One pending at a time: a burst of writes is one refresh.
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

fn millis_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The body of [`ReporterApp::refresh`], on the runtime.
async fn refresh_now(served: Arc<Served>) -> ReporterRefreshSummary {
    let started = Instant::now();
    let refreshed = served.refresh().await;
    ReporterRefreshSummary {
        outcome: match refreshed.kind {
            RefreshKind::Unchanged => RefreshOutcome::Unchanged,
            RefreshKind::Reloaded => RefreshOutcome::Reloaded,
            RefreshKind::Pending => RefreshOutcome::Pending,
            RefreshKind::Failed => RefreshOutcome::Failed,
        },
        changed: refreshed.changed,
        not_downloaded: refreshed.not_downloaded,
        message: refreshed.problem,
        duration_ms: millis_since(started),
    }
}

/// Write Reporter's sample `id` (`health`, …) into `folder` as of `today_iso`
/// (`YYYY-MM-DD`, the device's local date). Returns the report it opens on,
/// relative to `folder`. An earlier copy of the sample is overwritten; a
/// folder holding anything else is refused untouched.
///
/// # Errors
/// [`MobileError::InvalidRequest`] saying why it wasn't written.
#[cfg_attr(target_vendor = "apple", uniffi::export)]
pub fn write_sample_reports(
    folder: String,
    id: String,
    today_iso: String,
) -> Result<String, MobileError> {
    ledgeline_reporter::mobile::write_sample(Path::new(&folder), &id, &today_iso)
        .map(str::to_string)
        .map_err(|message| MobileError::InvalidRequest { message })
}

#[cfg(test)]
mod tests;
