//! The app (the `server` feature): one local HTTP server, either headless
//! (`--server`) or in-process behind the desktop window (`gui`), booted
//! through `ledgeline-shell` exactly as Ledgeline boots
//! (ARCHITECTURE §6.1).
//!
//! The one server's routes:
//!
//! | Path                     | Served by                                                    |
//! |--------------------------|--------------------------------------------------------------|
//! | `/api/*`                 | The invoicer API ([`api`]): bearer token required.           |
//! | `/app/*`                 | The invoicer SPA (`invoicer/web`, SvelteKit base `/app`).    |
//! | `/.ledgeline-invoicer/*` | Export links ([`mbr`]) and the preview page ([`preview`]).   |
//! | `/.ledgeline/open`       | The frames' link hand-off: `204`, nothing opens (`handoff`).   |
//! | the rest                 | MBR's router, unmodified ([`mbr`]): behind a session cookie. |
//!
//! Every response passes the shell's Host guard and security headers. The
//! open books ([`books::OpenBooks`]) are swapped whole on File → Open, MBR
//! server included; the watcher (`watch`, the `server` feature) feeds the
//! reconciler. Without one (the iOS app, `crate::mobile`), the host's
//! refresh (`refresh`) finds what changed and feeds it the same way.

pub(crate) mod api;
pub(crate) mod books;
pub(crate) mod customers;
pub(crate) mod dashboard;
#[cfg(feature = "gui")]
pub(crate) mod desktop;
pub(crate) mod editor;
pub(crate) mod edits;
pub(crate) mod external_editor;
pub(crate) mod files;
#[cfg(feature = "gui")]
mod gui;
pub(crate) mod library;
pub(crate) mod mbr;
pub(crate) mod native;
pub(crate) mod pdf;
pub(crate) mod prefs;
pub(crate) mod preview;
mod protected_books;
#[cfg(any(feature = "mobile", test))]
pub(crate) mod refresh;
#[cfg(feature = "server")]
mod serve;
pub(crate) mod settings;
pub(crate) mod settings_wire;
pub(crate) mod templates;
pub(crate) mod time;
pub(crate) mod timer;
#[cfg(feature = "server")]
pub(crate) mod watch;

use std::path::PathBuf;
use std::sync::Arc;

use arc_swap::ArcSwapOption;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router, middleware};
use invoicer_core::time::last_stop::LastStops;
use ledgeline_core::ui_prefs::UiPrefsSession;
use ledgeline_shell::locked_books::{self, BooksHost as _};
use ledgeline_shell::security::{self, AccessToken, Security};
use ledgeline_shell::update_check::UpdateChecker;
use ledgeline_shell::{AppDirs, AppIdentity, spa};
use rust_embed::RustEmbed;

use books::OpenBooks;
use mbr::MbrGate;
use native::Native;

/// Who the invoicer is, to the shared shell.
///
/// The two `window` globals are Ledgeline's on purpose: they are the
/// contract of the shared API client (`packages/ui/src/api/client.ts`), which
/// reads `__LEDGELINE_TOKEN__` and the SPA's embedded marker. The token
/// variable is the invoicer's own, so a shell that exports Ledgeline's never
/// pins this app's token by accident.
pub(crate) static APP: AppIdentity = AppIdentity {
    name: "Ledgeline Invoicer",
    bundle_id: "com.zmre.ledgeline.invoicer",
    log_prefix: "ledgeline-invoicer",
    token_env: "LEDGELINE_INVOICER_TOKEN",
    token_global: "__LEDGELINE_TOKEN__",
    embedded_global: "__LEDGELINE_EMBEDDED__",
    // `SPA_BASE` with its trailing slash: MBR's pages share the origin, so
    // the window shows, and the token reaches, only the SPA under `/app/`.
    spa_base: "/app/",
    // An https link clicked in a note or invoice frame must reach the
    // desktop window's navigation handler, which opens it in the default
    // browser (`gui::external_url`) and keeps the frame where it is. Without
    // `https:` WebKit refuses the navigation first, silently. In `--server`
    // mode (a plain browser) such a link loads in the sandboxed frame.
    // mailto links never navigate a frame: WebKit refuses custom protocols
    // from a sandboxed one, so they go through the same-origin hand-off
    // (`security::HANDOFF_PATH`) instead.
    spa_frame_src: Some("'self' https:"),
};

/// `--server`'s default port. Ledgeline's e2e uses 5099 and 4173, so the
/// invoicer's (5199, and 4273 for the SPA's vite server) let both suites run
/// side by side.
#[cfg(feature = "server")]
pub(crate) const DEFAULT_SERVER_PORT: u16 = 5199;

/// The default bind address.
#[cfg(feature = "server")]
pub(crate) const DEFAULT_HOST: &str = "127.0.0.1";

/// Where the SPA is mounted (`paths.base` in `invoicer/web/vite.config.ts`).
pub(crate) const SPA_BASE: &str = "/app";

/// The invoicer SPA, mirrored into `spa/` by build.rs.
#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/spa"]
struct SpaAssets;

/// What the app was asked to do: the server's half of the command line.
#[cfg(feature = "server")]
#[derive(Debug, Clone)]
pub(crate) struct AppArgs {
    /// The journal or protected file the user named (JOURNAL, `-f`, the
    /// fixture variable). `None` opens the last books, or in the window none.
    pub journal: Option<PathBuf>,
    pub server: bool,
    pub host: String,
    pub port: Option<u16>,
    pub allow_origin: Vec<String>,
}

/// Run the app: the window, or with `--server` the headless server.
///
/// # Errors
/// A message for `main` to print.
#[cfg(feature = "server")]
pub(crate) fn run(args: &AppArgs) -> Result<(), String> {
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

/// The state every route shares. Cheap to clone.
#[derive(Clone)]
pub(crate) struct AppState {
    inner: Arc<Shared>,
    /// The update check: this launch's result, in memory only. Never
    /// checks unless the desktop boot or `--server` installed a real one
    /// ([`AppState::with_update_checker`]).
    update: Arc<UpdateChecker>,
    /// Ledgeline Timer, the macOS menu bar timer: unavailable unless the
    /// desktop window installed it ([`AppState::with_timer`]).
    timer: Arc<timer::TimerHelper>,
    /// Books in a file with a password: only ordinary ones can be opened
    /// until [`AppState::with_protected_books`].
    protected: protected_books::Protected,
}

struct Shared {
    books: ArcSwapOption<OpenBooks>,
    /// The books asked for that couldn't open because of a problem in their
    /// `ledgeline.toml`: the Settings page still reads it and says why.
    unopened: ArcSwapOption<Unopened>,
    app_dirs: AppDirs,
    prefs: UiPrefsSession,
    /// Where each person's timer last stopped, per books: the file in the
    /// app's data folder that the command line and Ledgeline Timer share;
    /// this process's memory in browser mode (e2e) or with no data folder.
    last_stops: LastStops,
    /// The desktop (PDF, Share…, Copy file, the browser), when this
    /// process has an event loop to serve it ([`native`]).
    native: Option<Arc<dyn Native>>,
}

impl AppState {
    /// State over `books` (or none yet). UI prefs go to the files unless
    /// [`prefs::IN_BROWSER_ENV`] says the browser keeps them (e2e).
    #[cfg(test)]
    pub(crate) fn new(books: Option<Arc<OpenBooks>>, app_dirs: AppDirs) -> Self {
        Self::with_native(books, app_dirs, None)
    }

    /// [`AppState::new`], with the desktop's [`Native`] side.
    pub(crate) fn with_native(
        books: Option<Arc<OpenBooks>>,
        app_dirs: AppDirs,
        native: Option<Arc<dyn Native>>,
    ) -> Self {
        Self::with_prefs(books, app_dirs, native, prefs::session_from_env())
    }

    /// [`AppState::with_native`], with the UI-prefs session given (tests of
    /// browser storage).
    pub(crate) fn with_prefs(
        books: Option<Arc<OpenBooks>>,
        app_dirs: AppDirs,
        native: Option<Arc<dyn Native>>,
        prefs: UiPrefsSession,
    ) -> Self {
        let last_stops = if prefs.is_browser() {
            LastStops::in_memory()
        } else {
            LastStops::in_dir(app_dirs.data_dir.as_deref())
        };
        Self {
            inner: Arc::new(Shared {
                books: ArcSwapOption::from(books),
                unopened: ArcSwapOption::empty(),
                app_dirs,
                prefs,
                last_stops,
                native,
            }),
            update: Arc::new(UpdateChecker::unavailable(env!("CARGO_PKG_VERSION"))),
            timer: Arc::new(timer::TimerHelper::unavailable()),
            protected: protected_books::Protected::unavailable(),
        }
    }

    /// Check for newer releases with `checker`: the desktop app and
    /// `--server` pass [`UpdateChecker::for_this_install`]; tests a fake.
    #[cfg(any(feature = "server", test))]
    #[must_use]
    pub(crate) fn with_update_checker(mut self, checker: UpdateChecker) -> Self {
        self.update = Arc::new(checker);
        self
    }

    /// This launch's update check.
    pub(crate) fn update(&self) -> &UpdateChecker {
        &self.update
    }

    /// Open Ledgeline Timer with `timer`: the macOS window passes
    /// [`timer::TimerHelper::for_this_install`]; tests a fake launcher.
    #[cfg(any(
        all(target_os = "macos", feature = "gui", not(feature = "mobile")),
        test
    ))]
    #[must_use]
    pub(crate) fn with_timer(mut self, timer: timer::TimerHelper) -> Self {
        self.timer = Arc::new(timer);
        self
    }

    /// Ledgeline Timer, as this process can open it.
    pub(crate) fn timer(&self) -> &timer::TimerHelper {
        &self.timer
    }

    /// The desktop's native side, if this process has one.
    pub(crate) fn native(&self) -> Option<Arc<dyn Native>> {
        self.inner.native.clone()
    }

    /// The books open now, if any: a stable view for one request even if
    /// File → Open swaps them meanwhile.
    pub(crate) fn books(&self) -> Option<Arc<OpenBooks>> {
        self.inner.books.load_full()
    }

    /// The books open now, or the `409` saying there are none (and, when
    /// they couldn't open, why: [`Unopened`]).
    pub(crate) fn open_books(&self) -> Result<Arc<OpenBooks>, api::ApiError> {
        self.books()
            .ok_or_else(|| api::no_books(self.unopened().as_deref()))
    }

    /// Put `books` in place of whatever was open (File → Open or an unlock;
    /// on iOS, a refresh that opens books whose settings had kept them closed).
    pub(crate) fn replace_books(&self, books: Arc<OpenBooks>) {
        self.inner.unopened.store(None);
        self.inner.books.store(Some(books));
    }

    /// The books asked for that couldn't open, if that is why none are.
    pub(crate) fn unopened(&self) -> Option<Arc<Unopened>> {
        self.inner.unopened.load_full()
    }

    /// Record that the books at `unopened.journal` couldn't open (and close
    /// whatever was open: the user asked for these).
    pub(crate) fn set_unopened(&self, unopened: Unopened) {
        self.inner.books.store(None);
        self.inner.unopened.store(Some(Arc::new(unopened)));
    }

    pub(crate) fn app_dirs(&self) -> &AppDirs {
        &self.inner.app_dirs
    }

    pub(crate) fn ui_prefs(&self) -> &UiPrefsSession {
        &self.inner.prefs
    }

    /// Where each person's timer last stopped ([`LastStops`]).
    pub(crate) fn last_stops(&self) -> &LastStops {
        &self.inner.last_stops
    }
}

/// Books that were asked for but couldn't open because of a problem in
/// their `ledgeline.toml` ([`books::OpenFailure::in_settings`]).
#[derive(Debug, Clone)]
pub(crate) struct Unopened {
    /// The main journal asked for.
    pub journal: PathBuf,
    /// Why, in plain words.
    pub problem: String,
}

/// The whole router, for a server bound to `port` with `security` (the
/// token and Host guard, pinned to that port).
pub(crate) fn router(state: AppState, security: Security, token: AccessToken, port: u16) -> Router {
    let gate = match MbrGate::new(token, port) {
        Ok(gate) => Arc::new(gate),
        // No entropy for the session secret: refuse MBR's pages rather than
        // serve them ungated.
        Err(error) => {
            eprintln!("{}: MBR pages are off: {error}", APP.log_prefix);
            Arc::new(MbrGate::closed())
        }
    };
    router_with_gate(state, security, gate)
}

/// [`router`] around a gate the caller keeps too (the CLI's `pdf` mints
/// its export link from it).
pub(crate) fn router_with_gate(state: AppState, security: Security, gate: Arc<MbrGate>) -> Router {
    // The token guard covers exactly the API routes (`route_layer`), as
    // Ledgeline's does.
    // The SPA's uncaught errors onto stderr (`ledgeline_shell::client_log`).
    let api = api::routes()
        .route(
            "/api/client-log",
            ledgeline_shell::client_log::route::<AppState>(),
        )
        // The unlock page's, the same in every app.
        .merge(locked_books::routes::<AppState>());
    let api = security::protect(api, &security, &[]);
    let router = Router::new()
        .merge(api)
        .route(SPA_BASE, get(spa_page))
        .route(&format!("{SPA_BASE}/"), get(spa_page))
        .route(&format!("{SPA_BASE}/{{*rest}}"), get(spa_page))
        // The PDF export's one-time links (no token: the ticket is the key).
        .route(
            &format!("{}{{ticket}}", mbr::EXPORT_LINK_PREFIX),
            get(mbr::export_link),
        )
        // A preview through another template, as a page for the SPA's
        // frame (behind MBR's gate, under MBR's CSP).
        .route(preview::PREVIEW_PAGE, get(preview::page))
        .route(security::HANDOFF_PATH, get(handoff))
        .fallback(mbr::fallback)
        .layer(Extension(gate))
        // Over everything: the pages, and the files in them, are the books too.
        .layer(middleware::from_fn_with_state(
            state.protected().clone(),
            locked_books::while_protected,
        ));
    security::harden(router, security).with_state(state)
}

/// `GET /.ledgeline/open` ([`security::HANDOFF_PATH`]): a link a note or
/// invoice frame could not follow (a `mailto:`), rewritten by the SPA to this
/// same-origin path. The desktop window's navigation handler takes it before
/// it is ever requested and opens the link in the default app; only a plain
/// browser (`--server` mode) gets here. `204 No Content` keeps the frame
/// where it is, and nothing is opened: in `--server` mode, mailto links in
/// notes and invoices do nothing.
async fn handoff() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// The SPA under [`SPA_BASE`]: the shell's SPA serving, with the base
/// taken off (SvelteKit's `paths.base` puts it on every asset URL).
async fn spa_page(uri: Uri) -> Response {
    let rest = uri.path().strip_prefix(SPA_BASE).unwrap_or_default();
    let inner = if rest.is_empty() { "/" } else { rest };
    match inner.parse::<Uri>() {
        Ok(inner) => spa::respond::<SpaAssets>(&APP, &inner),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod company_tests;
#[cfg(test)]
mod customers_tests;
#[cfg(test)]
mod dashboard_tests;
#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod mbr_csp_tests;
#[cfg(test)]
mod payments_tests;
#[cfg(test)]
mod protected_books_tests;
#[cfg(test)]
mod refresh_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod spa_shell_csp_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod time_tests;
#[cfg(test)]
mod timer_tests;
#[cfg(test)]
mod update_tests;

#[cfg(test)]
mod identity_tests {
    use ledgeline_shell::security::{AccessToken, in_spa, token_init_script};

    use super::{APP, SPA_BASE};

    /// The shell's SPA base is the router's mount with its trailing slash, so
    /// the window and the token follow wherever the SPA is served.
    #[test]
    fn the_shells_spa_base_is_the_routers_mount() {
        assert_eq!(APP.spa_base, format!("{SPA_BASE}/"));
    }

    /// SEC-6: the window and the token reach the SPA only, never an MBR page
    /// on the same origin.
    #[test]
    fn only_the_spa_is_the_app() {
        let origin = "http://127.0.0.1:5199";
        assert!(in_spa(origin, APP.spa_base, "http://127.0.0.1:5199/app/"));
        assert!(in_spa(
            origin,
            APP.spa_base,
            "http://127.0.0.1:5199/app/new"
        ));
        assert!(!in_spa(origin, APP.spa_base, "http://127.0.0.1:5199/"));
        assert!(!in_spa(
            origin,
            APP.spa_base,
            "http://127.0.0.1:5199/customers/contracts/sow.html"
        ));
        let token = AccessToken::parse("token-for-unit-tests").expect("well-formed");
        let script = token_init_script(&APP, origin, &token);
        assert!(
            script.contains("window.location.pathname.startsWith(\"/app/\")"),
            "{script}"
        );
    }
}
