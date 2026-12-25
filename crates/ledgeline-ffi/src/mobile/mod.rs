//! The iOS app's core: an open journal, served in-process to the app's web
//! view — and, with the `transport` feature alone, the app-agnostic half any
//! in-process app shares.
//!
//! **The shared half** (`transport`): the background runtime
//! ([`runtime`]), custom-scheme requests in and streamed responses out
//! ([`transport`]), the record of what the vault could not serve
//! ([`tracking`]), and what crosses the FFI boundary the same way for every
//! app: [`MobileError`], [`RefreshOutcome`], [`Header`],
//! [`LedgelineResponse`]. The invoicer's iOS crate (`invoicer-ffi`) builds on
//! it with its own router, so one Swift scheme handler serves both apps. Its
//! exported types stay in this module (and `transport` in `mobile::transport`)
//! because UniFFI's checksums cover each item's module path: Ledgeline's
//! generated Swift is byte for byte what it was before the split.
//!
//! **Ledgeline's app** (`mobile` = `transport` + Ledgeline's server), below:
//!
//! The app renders the same SvelteKit SPA the desktop embeds, in a
//! `WKWebView` whose `ledgeline://localhost/…` requests go to a Swift
//! `WKURLSchemeHandler`. That handler passes each request to
//! [`LedgelineApp::handle`], which runs it through Ledgeline's own axum router
//! — the desktop server minus its listener — so every wire route, every
//! `/api` route and the SPA shell itself work unchanged.
//!
//! A [`LedgelineApp`] is one open journal:
//!
//! - **Storage**: a [`CoordinatedVault`] over the granted folder — reads in
//!   Rust on `std::fs`, writes and download requests through the app's
//!   [`FileCoordinator`], not-downloaded files reported as such — or a
//!   [`SingleFileVault`] for one file opened in place
//!   ([`LedgelineApp::open_file`]).
//! - **App state**: [`AppDirs`] under the app's `Caches/` directory — the
//!   staging area for dropped statements, and room for a cache — plus an
//!   optional config directory (the app's `Application Support/Ledgeline`)
//!   where `ui-prefs.toml` persists the view settings. Recents are the app's
//!   own bookmarks ([`ledgeline::recents`] stores a bookmark id as an opaque
//!   token if the app wants Ledgeline to keep them).
//! - **Threads**: its own small tokio runtime, every thread failing fast on
//!   dataless files ([`crate::iopolicy`]).
//! - **Access**: the bearer token is still required
//!   ([`ledgeline::Security::in_process`]). The app hands it to its own pages
//!   with [`LedgelineApp::token_init_script`] as a document-start
//!   `WKUserScript`, exactly as the desktop WebView gets it.
//! - **Files outside the folder**: an include that leads out of the granted
//!   folder (a symlink, a broken one, or a file iCloud did not sync) cannot be
//!   read. The open fails with [`MobileError::NeedsLocate`] listing each one
//!   by its in-folder name ([`locate`]); the app has the user pick them, keeps
//!   the picks, and passes them to the next [`LedgelineApp::open`] as
//!   `located` ([`CoordinatedVault::with_located`]).
//! - **Freshness**: no watcher. [`LedgelineApp::refresh`] re-checks the
//!   journal's files and reloads only when one changed; the app calls it on
//!   foreground and pull-to-refresh. The SPA's own 30 s poll then picks the
//!   new snapshot up (or the app reloads the page).
//!
//! Everything compiles on every platform with the `mobile` feature; the
//! UniFFI exports and the dataless-file handling are Apple-only.

pub mod locate;
pub mod printing;
pub mod runtime;
pub mod tracking;
pub mod transport;

#[cfg(feature = "mobile")]
use std::collections::HashMap;
use std::path::Path;
#[cfg(feature = "mobile")]
use std::sync::Arc;
#[cfg(feature = "mobile")]
use std::time::Instant;

#[cfg(feature = "mobile")]
use axum::Router;
#[cfg(feature = "mobile")]
use ledgeline::{AccessToken, AppDirs, AppState, Refreshed, Security, router_with_security};
#[cfg(feature = "mobile")]
use ledgeline_core::EditError;
#[cfg(feature = "mobile")]
use ledgeline_core::vault::{Availability, Vault, VaultPath};

pub use transport::{Header, LedgelineResponse};

use crate::located::LocateItem;

#[cfg(feature = "mobile")]
use crate::coordinated_vault::CoordinatedVault;
#[cfg(feature = "mobile")]
use crate::coordinator::FileCoordinator;
#[cfg(feature = "mobile")]
use crate::single_file::SingleFileVault;
#[cfg(feature = "mobile")]
use runtime::BackgroundRuntime;
#[cfg(feature = "mobile")]
use tracking::TrackingVault;

/// Errors crossing the FFI boundary.
#[derive(Debug, thiserror::Error)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Error))]
pub enum MobileError {
    /// The journal could not be opened (bad path, unreadable, does not
    /// parse, runtime).
    #[error("could not open: {message}")]
    Open { message: String },
    /// Files the journal needs are listed but not on this device. Their
    /// download has been requested; open (or refresh) again once they land.
    /// `paths` are relative to the vault root.
    #[error("not downloaded yet: {}", paths.join(", "))]
    NotDownloaded { paths: Vec<String> },
    /// A file opened on its own `include`s other files, which are outside the
    /// grant. Ask the user for the folder and [`LedgelineApp::open`] it.
    #[error("{message}")]
    NeedsFolder { message: String },
    /// A folder's journal includes files outside the folder — a link out of
    /// it, a broken link, or a file that is not there (a link iCloud did not
    /// sync) — so this device cannot read them. Ask the user to locate each
    /// `item` (a file or a folder, named by its place in the folder) and open
    /// again with the picks as `located`. See [`locate`].
    ///
    /// Precedence, when an open fails for several reasons at once:
    /// [`Self::NotDownloaded`] first (it clears up by itself, and a file
    /// still downloading may be the one that made the rest look missing),
    /// then [`Self::NeedsFolder`] for a file opened on its own (granting its
    /// folder is the answer there, and only then can a link out be told from
    /// a sibling), then this.
    #[error("{message}")]
    NeedsLocate {
        items: Vec<LocateItem>,
        message: String,
    },
    /// The request could not be turned into an HTTP request.
    #[error("invalid request: {message}")]
    InvalidRequest { message: String },
    /// A background task or a response body failed.
    #[error("{message}")]
    Internal { message: String },
}

/// [`MobileError::Open`] with `message`.
pub fn open_error(message: impl std::fmt::Display) -> MobileError {
    MobileError::Open {
        message: message.to_string(),
    }
}

/// [`MobileError::Internal`] with `message`.
pub fn internal(message: impl std::fmt::Display) -> MobileError {
    MobileError::Internal {
        message: message.to_string(),
    }
}

/// Write the sample books (`ledgeline_core::sample_books`, the folder both
/// apps open) into `folder` as of `today_iso` (`YYYY-MM-DD`, the device's
/// local date), every file moved by whole months into that month. Each app
/// calls this every time its sample is opened, so the sample is always
/// pristine and always current. Returns the main journal, relative to
/// `folder` (`books.journal`).
///
/// An earlier sample in `folder` is replaced (only the entries the sample
/// writes are removed); a folder holding other books is refused untouched.
///
/// # Errors
/// [`MobileError::InvalidRequest`] for a `today_iso` that isn't a date or a
/// folder that holds other books; [`MobileError::Internal`] when a write
/// fails.
pub fn write_sample_books_into(folder: &str, today_iso: &str) -> Result<String, MobileError> {
    use ledgeline_core::sample_books::{self, SampleError};
    sample_books::write(std::path::Path::new(folder), today_iso)
        .map(str::to_string)
        .map_err(|error| match error {
            SampleError::BadDate(_) | SampleError::NotASample => MobileError::InvalidRequest {
                message: error.to_string(),
            },
            SampleError::Failed(_) => internal(error),
        })
}

/// What a [`LedgelineApp::refresh`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Enum))]
pub enum RefreshOutcome {
    /// Every file still holds the bytes last read; nothing was reparsed.
    Unchanged,
    /// The journal was re-read and the snapshot republished: reload the page
    /// (or let the SPA's poll notice).
    Reloaded,
    /// Some of the journal's files are not on the device; their download was
    /// requested and nothing was reloaded. Refresh again shortly.
    Pending,
    /// The journal no longer reads cleanly (see
    /// [`RefreshSummary::message`]); the last good snapshot is still served.
    Failed,
}

/// The app's directories on a phone: scratch under `cache_dir` (or the
/// process temp directory), the app-wide stores in `config_dir` when the app
/// gives one, no `hledger`.
#[must_use]
pub fn mobile_dirs(cache_dir: Option<&str>, config_dir: Option<&str>) -> ledgeline_shell::AppDirs {
    let cache = cache_dir.map(std::path::PathBuf::from);
    ledgeline_shell::AppDirs {
        config_dir: config_dir
            .filter(|dir| !dir.is_empty())
            .map(std::path::PathBuf::from),
        temp_dir: cache
            .as_ref()
            .map_or_else(std::env::temp_dir, |dir| dir.join("tmp")),
        cache_dir: cache,
        // Bank sync is hidden on the phone: no shared device files.
        data_dir: None,
        hledger_bin: None,
        // A phone has no home directory that is the user's: no `~/.hledger.conf`.
        hledger_conf: ledgeline_core::hledger_conf::UserConfDirs::default(),
        portable: None,
    }
}

/// `path`, canonical, provided it is a directory.
///
/// # Errors
/// [`MobileError::Open`] when it does not exist or is not a folder.
pub fn canonical_dir(path: &Path) -> Result<std::path::PathBuf, MobileError> {
    let root = path
        .canonicalize()
        .map_err(|e| open_error(format!("{}: {e}", path.display())))?;
    if !root.is_dir() {
        return Err(open_error(format!("not a folder: {}", root.display())));
    }
    Ok(root)
}

// ---- Ledgeline's app (the `mobile` feature) ----

/// The origin the app must load the SPA from. Any origin works for routing,
/// but [`LedgelineApp::token_init_script`] hands the token only to this one
/// unless told otherwise.
#[cfg(feature = "mobile")]
pub const MOBILE_ORIGIN: &str = "ledgeline://localhost";

/// Ledgeline's sample ledger: [`write_sample_books_into`], which see. The
/// app opens the folder at the journal it returns.
///
/// # Errors
/// As [`write_sample_books_into`].
#[cfg(feature = "mobile")]
#[cfg_attr(target_vendor = "apple", uniffi::export)]
pub fn write_sample_books(folder: String, today_iso: String) -> Result<String, MobileError> {
    write_sample_books_into(&folder, &today_iso)
}

/// The result of a [`LedgelineApp::refresh`].
#[cfg(feature = "mobile")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Record))]
pub struct RefreshSummary {
    pub outcome: RefreshOutcome,
    /// Vault-relative paths found not downloaded (their download requested).
    pub not_downloaded: Vec<String>,
    /// Why the refresh failed, for [`RefreshOutcome::Failed`].
    pub message: Option<String>,
    /// Whether the write endpoints are live after this refresh.
    pub editable: bool,
    pub duration_ms: u64,
    /// For [`RefreshOutcome::Failed`]: the includes outside the folder the
    /// journal now needs and cannot read (a new link out, a located file that
    /// is gone), as [`MobileError::NeedsLocate`] lists them. Opening again
    /// asks for them.
    pub needs_locate: Vec<LocateItem>,
}

/// An open journal. See the [module docs](self).
#[cfg(feature = "mobile")]
#[cfg_attr(target_vendor = "apple", derive(uniffi::Object))]
pub struct LedgelineApp {
    state: AppState,
    router: Router,
    token: AccessToken,
    vault: Arc<TrackingVault>,
    /// The folder's own vault, which judges what to ask the user to locate;
    /// `None` for a single file or a vault the tests built.
    locator: Option<Arc<CoordinatedVault>>,
    main: VaultPath,
    single_file: bool,
    /// Declared last so it is dropped last: the router's tasks run on it.
    runtime: BackgroundRuntime,
}

#[cfg(feature = "mobile")]
#[cfg_attr(target_vendor = "apple", uniffi::export)]
impl LedgelineApp {
    /// Open the journal `main_file` inside the folder at `root_path` — the
    /// path of the security-scoped URL the folder picker returned, accessed
    /// for as long as this lives.
    ///
    /// - `main_file`: the journal, relative to `root_path` (`2026.journal`,
    ///   `books/main.journal`). Its `include`s resolve inside `root_path`.
    /// - `cache_dir`: the app's `Caches/` directory (or a subfolder); the
    ///   staging area for dropped statements lives under it. `None` uses the
    ///   process temp directory.
    /// - `config_dir`: where the app-wide stores live (`ui-prefs.toml`, the
    ///   view settings) — the app's `Application Support/Ledgeline`. Shared by
    ///   every journal the app opens; created on first write. `None` keeps
    ///   view settings in memory only (the SPA says so).
    /// - `coordinator`: performs writes and downloads; `None` writes with
    ///   plain `std::fs` (only right for the app's own container).
    /// - `located`: the includes the user located outside the folder, after
    ///   a [`MobileError::NeedsLocate`]: in-folder name (an item's `path`) →
    ///   the native path of the file or folder picked for it, accessed for as
    ///   long as this lives. Empty for none.
    ///
    /// # Errors
    /// [`MobileError::NotDownloaded`] when a file the journal needs is not on
    /// the device (its download is requested); [`MobileError::NeedsLocate`]
    /// when it includes files outside the folder that this device cannot
    /// read; [`MobileError::Open`] for any other failure.
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    pub fn open(
        root_path: String,
        main_file: String,
        cache_dir: Option<String>,
        config_dir: Option<String>,
        coordinator: Option<Arc<dyn FileCoordinator>>,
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
        let vault: Arc<dyn Vault> = Arc::clone(&folder) as Arc<dyn Vault>;
        let dirs = mobile_dirs(cache_dir.as_deref(), config_dir.as_deref());
        Self::with_parts(vault, Some(folder), main, dirs, false)
    }

    /// Open one journal file in place — what iOS grants for a file opened
    /// from Files or the share sheet, and all a provider that cannot grant
    /// folders offers. Only that file is visible ([`SingleFileVault`]): its
    /// `include`s are unavailable, so a journal that has any fails with
    /// [`MobileError::NeedsFolder`]. Granting the folder later means opening
    /// it with [`LedgelineApp::open`] and dropping this.
    ///
    /// `config_dir` is as for [`LedgelineApp::open`].
    ///
    /// # Errors
    /// As [`LedgelineApp::open`], plus [`MobileError::NeedsFolder`].
    #[cfg_attr(target_vendor = "apple", uniffi::constructor)]
    pub fn open_file(
        path: String,
        config_dir: Option<String>,
        coordinator: Option<Arc<dyn FileCoordinator>>,
    ) -> Result<Arc<Self>, MobileError> {
        let given = Path::new(&path);
        let file = given.canonicalize().unwrap_or_else(|_| given.to_path_buf());
        let (Some(parent), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str()))
        else {
            return Err(open_error(format!("no folder or name: {}", file.display())));
        };
        let single = SingleFileVault::new(CoordinatedVault::new(parent, coordinator), name)
            .map_err(open_error)?;
        let main = single.file().clone();
        let dirs = mobile_dirs(None, config_dir.as_deref());
        Self::with_parts(Arc::new(single), None, main, dirs, true)
    }

    /// The vault's root folder (canonical).
    #[must_use]
    pub fn root_path(&self) -> String {
        self.vault.root().to_string_lossy().into_owned()
    }

    /// The journal's main file, relative to [`Self::root_path`].
    #[must_use]
    pub fn main_file(&self) -> String {
        self.main.to_string()
    }

    /// Whether this is a single file opened in place.
    #[must_use]
    pub fn is_single_file(&self) -> bool {
        self.single_file
    }

    /// Whether the write endpoints are live (an editor is bound).
    #[must_use]
    pub fn is_editable(&self) -> bool {
        self.state.editing_enabled()
    }

    /// The bearer token every wire and `/api` request must carry. Per open
    /// journal, never persisted.
    #[must_use]
    pub fn access_token(&self) -> String {
        self.token.as_str().to_owned()
    }

    /// The document-start script that hands the token to pages on `origin`
    /// (default [`MOBILE_ORIGIN`]) and to no other — install it as a
    /// `WKUserScript` (`.atDocumentStart`, main frame only).
    #[must_use]
    pub fn token_init_script(&self, origin: Option<String>) -> String {
        ledgeline::token_init_script(origin.as_deref().unwrap_or(MOBILE_ORIGIN), &self.token)
    }

    /// Offer Ledgeline Invoicer on the Invoices page: `link` is its
    /// `ledgeline-invoicer-app://open?books=<id>` for these books (the id in
    /// the apps' shared list), handed over once the shell knows the Invoicer
    /// is installed; `None` takes the offer back. The page follows the link,
    /// and the web view opens it outside the app.
    ///
    /// # Errors
    /// [`MobileError::InvalidRequest`] for anything but such a link.
    pub fn set_invoicer_link(&self, link: Option<String>) -> Result<(), MobileError> {
        self.state
            .set_invoicer_link(link.as_deref())
            .map_err(|message| MobileError::InvalidRequest { message })
    }

    /// Handle one request from the web view.
    ///
    /// `url` is the full `ledgeline://localhost/path?query` URL; `body` is
    /// empty for requests without one. The status and headers are final when
    /// this returns; read the body with [`LedgelineResponse::next_chunk`].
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
        let router = self.router.clone();
        let runtime = self.runtime.handle().clone();
        // Spawned rather than awaited in place: the caller's executor is
        // UniFFI's (driven from Swift), not tokio's, and the router needs
        // tokio. A `JoinHandle` can be awaited from any executor.
        self.on_runtime(async move {
            let response = transport::dispatch(router, request).await;
            Arc::new(LedgelineResponse::from_response(response, &runtime))
        })
        .await
    }

    /// Pick up changes made outside the app — on foreground, pull-to-refresh,
    /// or after a provider finished a download. Cheap when nothing changed:
    /// each file is read and compared by content, nothing is reparsed.
    ///
    /// Not-downloaded files are checked for FIRST (one stat each), so an
    /// evicted file is reported as [`RefreshOutcome::Pending`] — and its
    /// download requested — without disturbing the open editor. When an
    /// earlier failure left the journal read-only, a clean refresh binds a
    /// fresh editor again.
    ///
    /// # Errors
    /// [`MobileError::Internal`] only if the runtime is gone; a journal that
    /// fails to reload is [`RefreshOutcome::Failed`], with the last good
    /// snapshot still served.
    pub async fn refresh(&self) -> Result<RefreshSummary, MobileError> {
        let state = self.state.clone();
        let vault = Arc::clone(&self.vault);
        let locator = self.locator.clone();
        let main = self.main.clone();
        self.on_runtime(async move {
            tokio::task::spawn_blocking(move || {
                refresh_now(&state, &vault, locator.as_deref(), &main)
            })
            .await
        })
        .await?
        .map_err(internal)
    }
}

#[cfg(feature = "mobile")]
impl LedgelineApp {
    /// Open `main` in an arbitrary `vault` — the constructor every other one
    /// funnels into, and how the tests drive the app over a
    /// [`MemVault`](ledgeline_core::vault::MemVault). Not exported: Swift opens
    /// folders and files, never a Rust vault.
    ///
    /// # Errors
    /// As [`LedgelineApp::open`]; `single_file` additionally turns a missing
    /// `include` into [`MobileError::NeedsFolder`].
    pub fn with_vault(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        app_dirs: AppDirs,
        single_file: bool,
    ) -> Result<Arc<Self>, MobileError> {
        Self::with_parts(vault, None, main, app_dirs, single_file)
    }

    /// [`Self::with_vault`], with the folder's own vault as `locator` when
    /// there is one: what turns a failed open into
    /// [`MobileError::NeedsLocate`].
    fn with_parts(
        vault: Arc<dyn Vault>,
        locator: Option<Arc<CoordinatedVault>>,
        main: VaultPath,
        app_dirs: AppDirs,
        single_file: bool,
    ) -> Result<Arc<Self>, MobileError> {
        let runtime = runtime::build().map_err(|e| open_error(format!("tokio runtime: {e}")))?;
        let tracking = Arc::new(TrackingVault::new(vault));
        // The parse reads the whole journal, so it runs on a runtime thread:
        // those fail fast on a dataless file instead of blocking on its
        // download (the caller's thread is Swift's, with no such policy).
        let opened = {
            let vault: Arc<dyn Vault> = Arc::clone(&tracking) as Arc<dyn Vault>;
            let main = main.clone();
            runtime
                .block_on(runtime.spawn_blocking(move || AppState::from_vault(vault, main)))
                .map_err(|e| open_error(format!("open task: {e}")))?
        };
        let state = match opened {
            // Nothing serves a model on the phone's own loopback.
            Ok(state) => state.with_app_dirs(app_dirs).without_loopback_ai(),
            Err(error) => {
                return Err(open_failure(
                    &tracking,
                    locator.as_deref(),
                    &main,
                    &error,
                    single_file,
                ));
            }
        };
        tracking.reset();
        let token = AccessToken::generate().map_err(open_error)?;
        let router = router_with_security(state.clone(), Security::in_process(token.clone()));
        Ok(Arc::new(Self {
            state,
            router,
            token,
            vault: tracking,
            locator,
            main,
            single_file,
            runtime: BackgroundRuntime::new(runtime),
        }))
    }

    /// The served state, for a Rust host that wants more than HTTP.
    #[must_use]
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Run `future` on this journal's runtime and wait for it from whatever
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

/// Why an open failed, in the terms the app acts on — in the precedence
/// [`MobileError::NeedsLocate`] documents.
#[cfg(feature = "mobile")]
fn open_failure(
    tracking: &Arc<TrackingVault>,
    locator: Option<&CoordinatedVault>,
    main: &VaultPath,
    error: &EditError,
    single_file: bool,
) -> MobileError {
    let not_downloaded = tracking.take_not_downloaded();
    if !not_downloaded.is_empty() {
        return MobileError::NotDownloaded {
            paths: not_downloaded.iter().map(ToString::to_string).collect(),
        };
    }
    if single_file
        && tracking
            .take_missing()
            .into_iter()
            .any(|path| path != *main)
    {
        return MobileError::NeedsFolder {
            message: format!(
                "{main} includes other files, which opening it on its own cannot reach. Open \
                 the folder that contains it instead."
            ),
        };
    }
    if let Some(locator) = locator {
        let items = locate::unreachable_includes(tracking, locator, main);
        if !items.is_empty() {
            return MobileError::NeedsLocate {
                message: locate::needs_locate_message(&items),
                items,
            };
        }
    }
    open_error(error)
}

/// The body of [`LedgelineApp::refresh`], on a blocking thread.
#[cfg(feature = "mobile")]
fn refresh_now(
    state: &AppState,
    vault: &Arc<TrackingVault>,
    locator: Option<&CoordinatedVault>,
    main: &VaultPath,
) -> RefreshSummary {
    let started = Instant::now();
    vault.reset();
    let summary = |outcome, not_downloaded: Vec<VaultPath>, message| RefreshSummary {
        outcome,
        not_downloaded: not_downloaded.iter().map(ToString::to_string).collect(),
        message,
        editable: state.editing_enabled(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        needs_locate: Vec::new(),
    };

    // Evicted files first: a reload that tripped over one would unbind the
    // editor for nothing. CSV data the journal includes is waited for too.
    let evicted: Vec<VaultPath> = state
        .files_read()
        .iter()
        .filter_map(|key| vault.vault_path(key).ok())
        .filter(|path| vault.availability(path) == Availability::NotDownloaded)
        .collect();
    if !evicted.is_empty() {
        vault.request_download(&evicted);
        return summary(RefreshOutcome::Pending, evicted, None);
    }

    let refreshed = match (state.editing_enabled(), state.location()) {
        // An earlier failure unbound the editor; a journal that reads cleanly
        // now gets one back (and is republished by it).
        (false, Some(location)) => state
            .rebind_vault(Arc::clone(location.vault()), main.clone())
            .map(|()| Refreshed::Reloaded),
        _ => state.refresh(),
    };
    let not_downloaded = vault.take_not_downloaded();
    match refreshed {
        Ok(Refreshed::Unchanged) => summary(RefreshOutcome::Unchanged, not_downloaded, None),
        Ok(Refreshed::Reloaded | Refreshed::NoStorage) => {
            summary(RefreshOutcome::Reloaded, not_downloaded, None)
        }
        Err(_) if !not_downloaded.is_empty() => {
            summary(RefreshOutcome::Pending, not_downloaded, None)
        }
        Err(error) => {
            let needs_locate = locator
                .map(|locator| locate::unreachable_includes(vault, locator, main))
                .unwrap_or_default();
            let message = if needs_locate.is_empty() {
                error.to_string()
            } else {
                locate::needs_locate_message(&needs_locate)
            };
            RefreshSummary {
                needs_locate,
                ..summary(RefreshOutcome::Failed, not_downloaded, Some(message))
            }
        }
    }
}

#[cfg(all(test, feature = "mobile"))]
mod tests;
