//! The app: one local HTTP server, headless (`--server`) or
//! in-process behind the desktop window (`gui`), booted through
//! `ledgeline-shell` as Ledgeline and the invoicer boot.
//!
//! | Path | Served by |
//! | --- | --- |
//! | `/api/*` | the API ([`api`]): the token; the render routes also the page cookie |
//! | `/api/sync/*` | Sync now and its status ([`sync`]; the token) |
//! | `/api/update*` | the check for a newer release ([`update`]; the token) |
//! | `/app/*` | the SPA (`reporter/web`, SvelteKit base `/app`) |
//! | `/.ledgeline-reporter/widget.{js,css}` | the widget report pages load |
//! | `/.ledgeline-reporter/export/*` | one-time PDF export links ([`mbr`]) |
//! | the rest | MBR's router over the open folder, behind the gate, with the report-page CSP ([`mbr`]) |
//!
//! Every response passes the shell's Host guard and security headers. The
//! open folder ([`folder::OpenFolder`]) is swapped whole on File → Open, MBR
//! server and watcher included.

pub(crate) mod api;
// The authoring routes (journals, rename, builder, entries).
pub(crate) mod authoring;
// `snapshots: auto`: writes after the watcher's bursts.
#[cfg(feature = "server")]
pub(crate) mod auto_snapshots;
pub(crate) mod blocks;
#[cfg(feature = "gui")]
pub(crate) mod desktop;
// The block editor's routes.
pub(crate) mod editor;
// Opening a report in the user's own editor.
pub(crate) mod external_editor;
pub(crate) mod folder;
#[cfg(feature = "gui")]
mod gui;
// The report viewed last in each folder: per-machine app state.
pub(crate) mod last_report;
// The dashboard layout editor's routes.
pub(crate) mod layout;
pub(crate) mod mbr;
pub(crate) mod native;
// Reporter's own MBR page templates.
pub(crate) mod page_templates;
#[cfg(feature = "gui")]
pub(crate) mod pdf;
pub(crate) mod prefs;
// Reporter's own files: the cache folder, else a private temp folder.
pub(crate) mod private_cache;
// Open sample…
pub(crate) mod samples;
// Changes found without a watcher (iOS).
#[cfg(feature = "mobile")]
pub(crate) mod refresh;
// Decisions 2026-12-09: texts served to the editors, for saves after a snapshot write.
#[cfg(feature = "server")]
mod serve;
pub(crate) mod served;
// Auto sync and Sync now, over `ledgeline-sync`.
#[cfg(feature = "sync")]
pub(crate) mod sync;
// Books in a file with a password.
mod protected_books;
// Where the open folder's files are read and written.
pub(crate) mod storage;
// The Track area's and the accounts editor's routes.
pub(crate) mod track;
// The opt-in check for a newer release.
pub(crate) mod update;
pub(crate) mod vault;
// What a home-screen widget draws, written as files.
#[cfg(feature = "server")]
pub(crate) mod watch;
pub(crate) mod widget_files;

#[cfg(feature = "server")]
use std::sync::Mutex;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use arc_swap::{ArcSwap, ArcSwapOption};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router, middleware};
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::locked_books::{self, BooksHost as _};
#[cfg(feature = "server")]
use ledgeline_shell::security::AccessToken;
use ledgeline_shell::security::{self, Security};
use ledgeline_shell::update_check::UpdateChecker;
use ledgeline_shell::{AppDirs, AppIdentity, spa};
use rust_embed::RustEmbed;

use blocks::Engines;
use folder::{OpenFolder, Target, ThemeName};
use mbr::MbrGate;
use native::Native;
use storage::Storage;

/// Who Reporter is, to the shared shell. The two `window` globals are the
/// shared API client's contract (`packages/ui/src/api/client.ts`); the token
/// variable is Reporter's own.
pub(crate) static APP: AppIdentity = AppIdentity {
    name: "Ledgeline Reporter",
    bundle_id: "com.zmre.ledgeline.reporter",
    log_prefix: "ledgeline-reporter",
    token_env: "LEDGELINE_REPORTER_TOKEN",
    token_global: "__LEDGELINE_TOKEN__",
    embedded_global: "__LEDGELINE_EMBEDDED__",
    // MBR's report pages share the origin: the window shows, and the token
    // reaches, only the SPA under `/app/`.
    spa_base: "/app/",
    // The report frame is on our own origin.
    spa_frame_src: Some("'self'"),
};

/// `--server`'s default port (5180–5184; Ledgeline's e2e uses
/// 5099 and 4173, the invoicer's 5199).
#[cfg(feature = "server")]
pub(crate) const DEFAULT_SERVER_PORT: u16 = 5180;

/// Where the SPA is mounted (`paths.base` in `reporter/web`).
pub(crate) const SPA_BASE: &str = "/app";

/// Reporter's own paths beside MBR's pages: the widget and export links.
pub(crate) const HOST_PREFIX: &str = "/.ledgeline-reporter/";

/// Where the widget's build sits in the SPA build (`reporter/web`'s
/// `bun run build` writes it there, after SvelteKit's).
const WIDGET_DIR: &str = "reporter-widget/";

/// The reporter SPA and widget, mirrored into `spa/` by build.rs.
#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/spa"]
struct SpaAssets;

/// Run the app: the window, or with `--server` the headless server.
///
/// # Errors
/// A message for `main` to print.
#[cfg(feature = "server")]
pub(crate) fn run(args: &crate::AppCli) -> Result<(), String> {
    let app_dirs = AppDirs::from_env();
    #[cfg(feature = "gui")]
    if !args.server {
        return gui::run(args, app_dirs);
    }
    #[cfg(not(feature = "gui"))]
    if !args.server {
        return Err(
            "built without the `gui` feature: pass --server for the local server, or run a \
             command (see --help)"
                .to_string(),
        );
    }
    serve::run(args, app_dirs)
}

/// No server in this build.
#[cfg(not(feature = "server"))]
pub(crate) fn run(_args: &crate::AppCli) -> Result<(), String> {
    Err("built without the `server` feature: run a command (see --help)".to_string())
}

/// The state every route shares. Cheap to clone.
#[derive(Clone)]
pub(crate) struct AppState {
    inner: Arc<Shared>,
}

struct Shared {
    folder: ArcSwapOption<OpenFolder>,
    app_dirs: AppDirs,
    prefs: UiPrefsSession,
    /// Each folder's last viewed report (app state, not a preference).
    last_reports: last_report::LastReports,
    native: Option<Arc<dyn Native>>,
    engines: Arc<Engines>,
    /// The update check's last result: unavailable unless the boot gives it
    /// a checker ([`AppState::with_update_checker`]).
    update: ArcSwap<UpdateChecker>,
    /// Books in a file with a password: unavailable unless the boot gives it
    /// them ([`AppState::with_protected_books`]).
    protected: OnceLock<protected_books::Protected>,
    track: Arc<track::TrackState>,
    theme: ThemeName,
    /// Reporter's MBR page templates, written at startup;
    /// `None` when they couldn't be, and MBR's own (with chrome) are used.
    page_templates: Option<std::path::PathBuf>,
    /// Whether MBR runs for a window (its GUI mode).
    gui: bool,
    /// The watcher over the open folder (`server`).
    #[cfg(feature = "server")]
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    /// The assistant's state.
    #[cfg(feature = "ai")]
    assistant: Arc<crate::ai::Assistant>,
    /// The synced journals' hosts and the loop's wake.
    #[cfg(feature = "sync")]
    sync: sync::SyncState,
}

/// Whether an opened folder is kept up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Follow {
    /// Pre-flight every report's journals at once, and watch the folder.
    Changes,
    /// Neither. A host's first page would wait for every report's journals,
    /// and it says itself when to look; `export --pdf` prints one report and
    /// ends.
    #[cfg_attr(not(any(feature = "mobile", feature = "gui")), allow(dead_code))]
    Nothing,
}

impl AppState {
    /// State with nothing open. UI prefs go to the files unless
    /// [`prefs::IN_BROWSER_ENV`] says the browser keeps them (e2e).
    pub(crate) fn new(app_dirs: AppDirs, native: Option<Arc<dyn Native>>, gui: bool) -> Self {
        Self::with_ui_prefs(app_dirs, native, gui, prefs::session_from_env())
    }

    /// [`Self::new`] with the given UI-prefs session: tests ask for the
    /// browser's without setting [`prefs::IN_BROWSER_ENV`].
    pub(crate) fn with_ui_prefs(
        app_dirs: AppDirs,
        native: Option<Arc<dyn Native>>,
        gui: bool,
        prefs: UiPrefsSession,
    ) -> Self {
        let page_templates = page_templates::install(&app_dirs)
            .inspect_err(|error| {
                eprintln!(
                    "{}: report pages keep MBR's chrome: {error}",
                    APP.log_prefix
                )
            })
            .ok();
        let last_reports = last_report::LastReports::new(&app_dirs, prefs.is_browser());
        #[cfg(feature = "sync")]
        let sync = sync::SyncState::new(&app_dirs, prefs.is_browser());
        let state = Self {
            inner: Arc::new(Shared {
                folder: ArcSwapOption::empty(),
                app_dirs,
                prefs,
                last_reports,
                native,
                engines: Arc::new(Engines::default()),
                update: ArcSwap::from_pointee(UpdateChecker::unavailable(env!(
                    "CARGO_PKG_VERSION"
                ))),
                protected: OnceLock::new(),
                track: Arc::default(),
                theme: Arc::new(RwLock::new("default".to_string())),
                page_templates,
                gui,
                #[cfg(feature = "server")]
                watcher: Mutex::new(None),
                #[cfg(feature = "ai")]
                assistant: Arc::new(crate::ai::Assistant::from_env()),
                #[cfg(feature = "sync")]
                sync,
            }),
        };
        state.set_theme(prefs::theme(&state));
        state
    }

    /// This state with `checker` for the update check: the window and
    /// `--server` pass [`UpdateChecker::for_this_install`]; tests a fake.
    #[cfg(any(feature = "server", test))]
    pub(crate) fn with_update_checker(self, checker: UpdateChecker) -> Self {
        self.inner.update.store(Arc::new(checker));
        self
    }

    /// The update check's state.
    pub(crate) fn update(&self) -> Arc<UpdateChecker> {
        self.inner.update.load_full()
    }

    /// The folder open now, if any: a stable view for one request.
    pub(crate) fn folder(&self) -> Option<Arc<OpenFolder>> {
        self.inner.folder.load_full()
    }

    /// Open `target` in place of whatever was open, watch it, and remember it
    /// as the last one. Must run inside the tokio runtime (MBR spawns its tasks
    /// on it). A folder that is a protected file, unlocked elsewhere, stays
    /// unlocked for as long as it is open here.
    ///
    /// # Errors
    /// Why MBR can't start over the folder.
    pub(crate) fn open(&self, target: &Target) -> Result<Arc<OpenFolder>, String> {
        let path = target.journal.as_deref().unwrap_or(&target.root);
        let folder = self
            .protected()
            .open_journal(path, |_| self.open_on_disk(target))
            .map_err(|error| error.to_string())?;
        if let Some(journal) = target.journal.as_deref() {
            self.remember(journal);
        }
        Ok(folder)
    }

    /// Record the books at `journal` as the most recent: by the protected file
    /// they are in, or the journal.
    pub(crate) fn remember(&self, journal: &std::path::Path) {
        if !self.ui_prefs().is_browser() {
            ledgeline_shell::recents::record(self.app_dirs(), self.protected().recent(journal));
        }
    }

    /// [`Self::open`], only that.
    fn open_on_disk(&self, target: &Target) -> Result<Arc<OpenFolder>, String> {
        let storage = Storage::Disk(target.root.clone());
        self.open_in(target, storage, Follow::Changes)
    }

    /// Close the open folder, and forget what was read from it.
    fn close(&self) {
        #[cfg(feature = "server")]
        {
            let mut watcher = self
                .inner
                .watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *watcher = None;
            self.inner.folder.store(None);
        }
        #[cfg(not(feature = "server"))]
        self.inner.folder.store(None);
        #[cfg(feature = "sync")]
        self.inner.sync.close();
        #[cfg(feature = "ai")]
        self.inner.assistant.close_all();
    }

    /// [`Self::open`] with the folder's files in `storage`, whose root is
    /// `target`'s; read ahead (in the background) and watched only with
    /// [`Follow::Changes`].
    ///
    /// # Errors
    /// Why MBR can't start over the folder.
    pub(crate) fn open_in(
        &self,
        target: &Target,
        storage: Storage,
        follow: Follow,
    ) -> Result<Arc<OpenFolder>, String> {
        let folder = Arc::new(OpenFolder::open_in(
            target,
            storage,
            self.inner.gui,
            Arc::clone(&self.inner.theme),
            self.inner.page_templates.clone(),
        )?);
        // Through a weak reference: the state holds the folder.
        let weak = Arc::downgrade(&self.inner);
        folder.follow_receivable_matching(Box::new(move || {
            weak.upgrade()
                .map(|inner| prefs::receivable_matching(&Self { inner }))
        }));
        #[cfg(feature = "server")]
        {
            let mut watcher = self
                .inner
                .watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // The old watcher first: it holds the old folder.
            *watcher = None;
            self.inner.folder.store(Some(Arc::clone(&folder)));
            if follow == Follow::Changes {
                *watcher = watch::spawn(Arc::clone(&folder), self.auto_context())
                    .inspect_err(|error| {
                        eprintln!("{}: live updates are off: {error}", APP.log_prefix);
                    })
                    .ok();
                drop(watcher);
                self.read_ahead(&folder);
            }
        }
        #[cfg(not(feature = "server"))]
        {
            // Nothing here watches a folder: the host says when to look.
            let _ = follow;
            self.inner.folder.store(Some(Arc::clone(&folder)));
        }
        // The old folder's sync hosts hold it.
        #[cfg(feature = "sync")]
        self.inner.sync.forget();
        eprintln!("{}: opened {}", APP.log_prefix, folder.root().display());
        Ok(folder)
    }

    /// Pre-flight `folder`'s journals behind the window that is opening, then
    /// watch what they read from outside it too. The page asks for its own
    /// journals meanwhile and waits for those alone. Must run inside the
    /// tokio runtime.
    #[cfg(feature = "server")]
    fn read_ahead(&self, folder: &Arc<OpenFolder>) {
        let weak = Arc::downgrade(&self.inner);
        let folder = Arc::clone(folder);
        let runtime = tokio::runtime::Handle::current();
        let read = move || {
            let still_open = || {
                weak.upgrade().filter(|inner| {
                    inner
                        .folder
                        .load_full()
                        .is_some_and(|open| Arc::ptr_eq(&open, &folder))
                })
            };
            folder.warm(|| still_open().is_some());
            let Some(inner) = still_open() else {
                return;
            };
            if let Some(watcher) = inner
                .watcher
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
                .filter(|_| still_open().is_some())
            {
                watch::follow_outside(watcher, &folder);
            }
            drop(inner);
            // What changed out there before it was watched.
            let vault = folder.report_root().vault();
            let missed: Vec<std::path::PathBuf> = folder
                .rewritten_sources()
                .iter()
                .map(|path| vault.key(path))
                .collect();
            if !missed.is_empty() {
                runtime.block_on(folder.apply_changes(&missed));
            }
        };
        let thread = std::thread::Builder::new().name("reporter-read-ahead".to_string());
        if let Err(error) = thread.spawn(read) {
            eprintln!(
                "{}: the journals aren't read ahead: {error}",
                APP.log_prefix
            );
        }
    }

    /// Reporter's MBR page templates folder, when it was written.
    pub(crate) fn page_templates(&self) -> Option<&std::path::Path> {
        self.inner.page_templates.as_deref()
    }

    pub(crate) fn app_dirs(&self) -> &AppDirs {
        &self.inner.app_dirs
    }

    pub(crate) fn last_reports(&self) -> &last_report::LastReports {
        &self.inner.last_reports
    }

    /// Have `folder` open at the report `file` (an absolute path) when its
    /// page next loads, by making it the folder's last viewed one. A file
    /// that isn't one of its reports changes nothing.
    #[cfg(any(feature = "gui", test))]
    pub(crate) fn reopen_at(&self, folder: &OpenFolder, file: &std::path::Path) {
        let report = folder::real_path(file)
            .strip_prefix(folder.root())
            .ok()
            .and_then(std::path::Path::to_str)
            .and_then(|path| blocks::report_path(path).ok())
            .filter(|path| blocks::load(folder, path).is_ok());
        if let Some(report) = report {
            self.last_reports().set(folder.root(), report.as_str());
        }
    }

    pub(crate) fn ui_prefs(&self) -> &UiPrefsSession {
        &self.inner.prefs
    }

    /// The desktop's native side, if this process has one.
    pub(crate) fn native(&self) -> Option<Arc<dyn Native>> {
        self.inner.native.clone()
    }

    /// The assistant's state.
    #[cfg(feature = "ai")]
    pub(crate) fn assistant(&self) -> &crate::ai::Assistant {
        &self.inner.assistant
    }

    /// Sync's state.
    #[cfg(feature = "sync")]
    pub(crate) fn sync(&self) -> &sync::SyncState {
        &self.inner.sync
    }

    pub(crate) fn engines(&self) -> Arc<Engines> {
        Arc::clone(&self.inner.engines)
    }

    /// What `snapshots: auto` needs from the state: the engines, and the
    /// snapshot prefs read when a write runs (through a weak reference, so
    /// the watcher the state holds doesn't hold the state).
    #[cfg(feature = "server")]
    pub(crate) fn auto_context(&self) -> auto_snapshots::AutoContext {
        let weak = Arc::downgrade(&self.inner);
        auto_snapshots::AutoContext {
            engines: self.engines(),
            prefs: Arc::new(move || {
                weak.upgrade()
                    .map(|inner| editor::snapshot_prefs(&Self { inner }))
                    .unwrap_or_default()
            }),
        }
    }

    /// The theme the pages use now.
    pub(crate) fn theme(&self) -> String {
        self.inner
            .theme
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_theme(&self, theme: String) {
        *self
            .inner
            .theme
            .write()
            .unwrap_or_else(PoisonError::into_inner) = theme;
    }
}

/// The whole router for a server bound to `port`.
#[cfg(feature = "server")]
pub(crate) fn router(
    state: AppState,
    security: Security,
    token: AccessToken,
    port: u16,
    extra_origins: Vec<String>,
) -> Router {
    let gate = match MbrGate::new(token, port, extra_origins) {
        Ok(gate) => Arc::new(gate),
        // No entropy for the session secret: refuse the pages rather than
        // serve them ungated.
        Err(error) => {
            eprintln!("{}: report pages are off: {error}", APP.log_prefix);
            Arc::new(MbrGate::closed())
        }
    };
    router_with_gate(state, security, gate)
}

/// [`router`] around a gate the caller keeps too (the CLI's export mints
/// its link from it).
pub(crate) fn router_with_gate(state: AppState, security: Security, gate: Arc<MbrGate>) -> Router {
    let api = api::token_routes(Arc::clone(&state.inner.track));
    // `/api/ai/*`, behind the same token.
    #[cfg(feature = "ai")]
    let api = api.merge(crate::ai::routes());
    // `/api/sync/*`, behind the same token.
    #[cfg(feature = "sync")]
    let api = api.merge(sync::routes().route_layer(middleware::from_fn_with_state(
        state.protected().clone(),
        locked_books::unless_left,
    )));
    // The SPA's uncaught errors onto stderr (`ledgeline_shell::client_log`).
    let api = api.route(
        "/api/client-log",
        ledgeline_shell::client_log::route::<AppState>(),
    );
    // The unlock page's, the same in every app.
    let api = api.merge(locked_books::routes::<AppState>());
    let api = security::protect(api, &security, &[]);
    let router = Router::new()
        .merge(api)
        .merge(api::page_routes())
        .route(SPA_BASE, get(spa_page))
        .route(&format!("{SPA_BASE}/"), get(spa_page))
        .route(&format!("{SPA_BASE}/{{*rest}}"), get(spa_page))
        .route(&format!("{HOST_PREFIX}widget.js"), get(widget_js))
        .route(&format!("{HOST_PREFIX}widget.css"), get(widget_css))
        .route(
            &format!("{}{{ticket}}", mbr::EXPORT_LINK_PREFIX),
            get(mbr::export_link),
        )
        .fallback(mbr::fallback)
        .layer(Extension(gate))
        // Over everything: the pages, and the files in them, are the books too.
        .layer(middleware::from_fn_with_state(
            state.protected().clone(),
            locked_books::while_protected,
        ));
    security::harden(router, security).with_state(state)
}

/// The SPA under [`SPA_BASE`], the base taken off.
async fn spa_page(uri: Uri) -> Response {
    let rest = uri.path().strip_prefix(SPA_BASE).unwrap_or_default();
    let inner = if rest.is_empty() { "/" } else { rest };
    match inner.parse::<Uri>() {
        Ok(inner) => spa::respond::<SpaAssets>(&APP, &inner),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn widget_js() -> Response {
    widget_asset("widget.js", "text/javascript; charset=utf-8")
}

async fn widget_css() -> Response {
    widget_asset("widget.css", "text/css; charset=utf-8")
}

/// One of the widget's files from the embedded build; `404` when the SPA
/// wasn't built (the pages then show their fences as code).
fn widget_asset(name: &str, content_type: &'static str) -> Response {
    match SpaAssets::get(&format!("{WIDGET_DIR}{name}")) {
        Some(file) => (
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            file.data.into_owned(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod protected_books_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod timing;

#[cfg(test)]
mod identity_tests {
    use ledgeline_shell::security::in_spa;

    use super::{APP, SPA_BASE};

    #[test]
    fn the_shells_spa_base_is_the_routers_mount() {
        assert_eq!(APP.spa_base, format!("{SPA_BASE}/"));
        let origin = "http://127.0.0.1:5180";
        assert!(in_spa(origin, APP.spa_base, "http://127.0.0.1:5180/app/"));
        assert!(!in_spa(
            origin,
            APP.spa_base,
            "http://127.0.0.1:5180/reports/health/"
        ));
    }
}
