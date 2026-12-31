//! Ledgeline's desktop window (default `gui` feature): the shared shell's boot
//! pieces ([`ledgeline_shell::gui`]) strung together around [`AppState`].
//!
//! Boot sequence (the shell's, see its docs):
//!  1. Parse the journal → build the shared [`AppState`].
//!  2. [`shell::spawn_server`]: axum on `127.0.0.1:0` (ephemeral) on a Tokio
//!     runtime; the ACTUAL bound port comes back over a `oneshot`.
//!  3. On the MAIN thread (native UI requires it): the menu bar, the tao
//!     window, then the wry webview pointed at `http://127.0.0.1:<port>/`.
//!  4. muda menus drive actions: File→Open journal… (rfd picker → reparse +
//!     hot-swap the shared state + reload the webview) and View→Reload/Back/
//!     Forward/Zoom (`webview` script/navigation). The Tokio runtime keeps serving on
//!     its worker threads while the (diverging) event loop owns the main thread.
//!
//! What is Ledgeline's here, and not the shell's: the journal, File → New (the
//! wizard), File → Export, opening Ledgeline Invoicer from the
//! Invoices page, the "Make Ledgeline the Default" command,
//! which outside pages may open in the system browser, and the event loop that
//! ties them to the state.
//!
//! Because the SPA is served same-origin and the journal is hot-swapped in place,
//! File→Open needs NO server restart: the ephemeral port is stable for the whole
//! session; we just republish the parsed journal and reload the page.
//!
//! Double-clicking a `.journal` in Finder arrives as [`Event::Opened`] and takes
//! the same hot-swap path — see that arm in [`run_event_loop`] for why the
//! document shows up AFTER startup has already parsed a different journal.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline::{
    APP, AccessToken, AppState, DesktopHost, boot_appearance, recents, router_with_security,
    token_init_script, update_check,
};
use ledgeline_shell::gui::{
    self as shell, AppMenu, HelpLink, MenuSpec, RecentMenu, Shortcut, appearance_init_script, perf,
};
use ledgeline_shell::locked_books::{BooksEvent, Launch, Page, is_protected_file};
use muda::{
    IsMenuItem, MenuEvent, MenuItem,
    accelerator::{Accelerator, Code},
};
#[cfg(target_os = "linux")]
use tao::{
    event::ElementState,
    keyboard::{Key, ModifiersState},
};
use tao::{
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopProxy},
};

use crate::{AppError, Cli};

// File → Export → QIF… / CSV (posting rows)….
#[path = "gui_export.rs"]
mod export;

/// Ledgeline's window icon (Windows and Linux), cut from `assets/ledgeline.png`
/// and `assets/ledgeline-small.png` by `scripts/gen-icons.sh`. Beside the
/// source because only `src/` is published with the crate.
const WINDOW_ICON: shell::WindowIcon = shell::WindowIcon {
    large: include_bytes!("window-icon.png"),
    small: include_bytes!("window-icon-small.png"),
};

/// How many recent journals the File → "Open Recent" submenu shows (the on-disk
/// store keeps more; this is just the visible slice).
const RECENT_MENU_LIMIT: usize = 5;

/// The content types Ledgeline ▸ "Make Ledgeline the Default for Journal Files"
/// makes it the default for: every type in `assets/Info.plist.in`'s
/// `Owner`-ranked document type (a unit test holds the two lists together). The
/// `Alternate` ones (`.ledger`, `.j`) are left alone on purpose; see the
/// plist's comment.
#[cfg(target_os = "macos")]
const DEFAULT_CONTENT_TYPES: [&str; 2] = ["com.zmre.ledgeline.journal", "org.ledger-cli.journal"];

/// Ledgeline ▸ "Make Ledgeline the Default for Journal Files".
#[cfg(target_os = "macos")]
static MAKE_DEFAULT: shell::file_assoc::DefaultHandler = shell::file_assoc::DefaultHandler {
    app: &APP,
    menu_id: "make-default-for-journals",
    menu_label: "Make Ledgeline the Default for Journal Files",
    content_types: &DEFAULT_CONTENT_TYPES,
    done_title: "Ledgeline is now the default",
    done_text: "Double-clicking a .journal or .hledger file in Finder now opens it in Ledgeline.",
    failed_title: "Could not make Ledgeline the default",
};

/// The "Settings…" item's id.
const SETTINGS_ID: &str = "settings";

/// File → Open in Ledgeline Reporter: the open journal in
/// Reporter, which opens its folder.
const OPEN_REPORTER_ID: &str = "open-in-reporter";

/// What "Settings…" runs in the page: a `ledgeline:settings` event on
/// `window`, which the SPA (`web/src/lib/keys/settingsKeys.ts`) turns into the
/// same client-side navigation Cmd/Ctrl+, and `g ,` make. Not a `load_url`,
/// which would reload the SPA and refetch the journal. The page's keymap
/// takes Cmd+, itself on macOS (WKWebView offers the page a key equivalent
/// first) and Ctrl+, on Linux while the menu bar is hidden; on Windows the
/// menu's accelerator table takes Ctrl+, first. One route per press either way.
const SETTINGS_SCRIPT: &str = "window.dispatchEvent(new CustomEvent('ledgeline:settings'))";

/// Custom events routed through the tao event loop from other threads (the
/// global muda menu handler and the rfd file-picker thread).
enum UserEvent {
    Menu(MenuEvent),
    JournalPicked(PathBuf),
    // File → New: the server has already bound its editor to this journal
    // (File → New, or the sample); the shell only has to catch up.
    JournalAdopted(PathBuf),
    /// A journal somebody picked is open, by its canonical path, or couldn't be:
    /// the path they picked, and why.
    JournalOpened(Result<PathBuf, (PathBuf, AppError)>),
    /// Books in a protected file were opened or locked, by the unlock page
    /// or a menu.
    Books(BooksEvent),
    /// A protected file somebody picked: which page to show for it, or why it
    /// couldn't be opened.
    ProtectedAsked(PathBuf, Result<Page, String>),
}

/// The shell's side of File → New ([`DesktopHost`]): the folder picker, and
/// the notice that the server opened a journal on its own.
///
/// The proxy is behind a mutex because the server calls this from its
/// blocking pool, and tao's proxy is `Send` but not `Sync` on every platform.
struct GuiHost {
    proxy: Mutex<EventLoopProxy<UserEvent>>,
}

impl DesktopHost for GuiHost {
    fn pick_folder(&self) -> Option<PathBuf> {
        let dialog = rfd::FileDialog::new().set_can_create_directories(true);
        #[cfg(target_os = "macos")]
        let picked = dialog
            .set_title("Choose an empty folder or a protected file for the new ledger")
            .add_filter("Protected files", shell::PROTECTED_FILE_ENDINGS)
            .pick_file_or_folder();
        #[cfg(not(target_os = "macos"))]
        let picked = dialog
            .set_title("Choose an empty folder for the new ledger")
            .pick_folder();
        picked
    }

    fn journal_opened(&self, main: &Path) {
        let proxy = self.proxy.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = proxy.send_event(UserEvent::JournalAdopted(main.to_path_buf()));
    }

    // The Invoices page's "Open Ledgeline Invoicer": the desktops the shell
    // knows how to start it on (Launch Services on macOS, its executable
    // elsewhere).
    fn can_open_invoicer(&self) -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    }

    fn open_invoicer(&self, journal: &Path) -> Result<(), String> {
        shell::companion::open(&shell::companion::INVOICER, journal)
    }

    fn pick_report(&self, folder: Option<&Path>) -> Option<PathBuf> {
        let dialog = rfd::FileDialog::new()
            .set_title("Choose a report")
            .add_filter("Reports", &["md", "markdown"]);
        match folder {
            Some(folder) => dialog.set_directory(shell::dialog_folder(folder)),
            None => dialog,
        }
        .pick_file()
    }

    fn can_open_reporter(&self) -> bool {
        self.can_open_invoicer()
    }

    fn open_reporter(&self, books: &Path, report: Option<&Path>) -> Result<(), String> {
        shell::companion::open_at(&shell::companion::REPORTER, books, report)
    }
}

/// GUI entry point: stand up the in-process server, then run the window.
pub(crate) fn run(cli: &Cli, app_dirs: ledgeline::AppDirs) -> Result<(), AppError> {
    perf::start();
    // Same posture the headless server takes (token + Host guard, non-loopback
    // binds refused), decided before the journal is opened. The token is NOT
    // printed here, and it is not in the served shell either: the WebView gets
    // it out of band, from `token_init_script`.
    let (process_token, security_plan) = crate::plan_security(cli)?;
    ledgeline_core::import::stage::sweep_abandoned(&app_dirs.temp_dir);
    // Built before the server so the server's File → New routes can reach the
    // loop through a proxy. Still on the main thread.
    let event_loop = shell::build_event_loop::<UserEvent>();
    let host = Arc::new(GuiHost {
        proxy: Mutex::new(event_loop.create_proxy()),
    });
    // With no journal named and none recent — a first run —
    // the window opens on the New ledger wizard over an empty, read-only
    // state rather than on a sample journal.
    let launch = crate::resolve_launch(cli, &app_dirs);
    let journal_path = match &launch {
        Launch::Journal(path) => Some(path.clone()),
        // The unlock page opens the others.
        _ => None,
    };
    let protected = crate::protected_books(&security_plan, &app_dirs);
    let books_proxy = event_loop.create_proxy();
    protected.listen(move |event| {
        let _ = books_proxy.send_event(UserEvent::Books(event));
    });
    // Bind an editor to the file so the GUI's edit endpoints are live (this is
    // the primary mode). Canonicalize first — like `run_server_blocking` — so
    // the editor's save target and source name match the watcher's canonical
    // path.
    let opened = journal_path.as_deref().map(|journal_path| {
        let editor_path = journal_path
            .canonicalize()
            .unwrap_or_else(|_| journal_path.to_path_buf());
        AppState::from_journal_path(&editor_path)
            .map(|state| (state, editor_path))
            .map_err(|source| {
                startup_open_error(
                    journal_path,
                    &AppError::OpenEditor {
                        path: journal_path.display().to_string(),
                        source,
                    },
                )
            })
    });
    let startup_error = opened
        .as_ref()
        .and_then(|opened| opened.as_ref().err().cloned());
    let (state, editor_path) = match opened.and_then(Result::ok) {
        Some((state, editor_path)) => (state, Some(editor_path)),
        // No journal, or one that would not open: the window still comes up,
        // on the wizard over an empty state, with File → Open and Open Recent
        // live (a journal that failed stays in Open Recent, to retry once it
        // is fixed).
        None => (crate::no_journal_state()?, None),
    };
    let state = state
        .with_app_dirs(app_dirs)
        .with_protected_books(protected.clone())
        .with_desktop(host)
        .with_feed_fake_from_env()
        .with_ai_fake_from_env()
        .with_update_checker(ledgeline::UpdateChecker::for_this_install(env!(
            "CARGO_PKG_VERSION"
        )));
    let (page, protected_error) = match (&launch, &startup_error) {
        // The journal that failed.
        (Launch::Journal(_), Some(_)) => (Page::Books, None),
        _ => match protected.begin(&state, &launch) {
            Ok(page) => (page, None),
            Err(message) => (Page::Books, Some(message)),
        },
    };
    let startup_error = startup_error.or(protected_error);
    // It was closed again if it couldn't be kept track of.
    let editor_path = editor_path.filter(|_| state.location().is_some());
    if let Some(editor_path) = &editor_path {
        // Remember this journal as the most-recently-opened (canonical path).
        recents::record(state.app_dirs(), protected.recent(editor_path));
    }
    protected.lock_abandoned();
    perf::stamp("journal_loaded");

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(AppError::Runtime)?;

    let host = cli.host.clone();
    // GUI mode picks an ephemeral port unless one was explicitly requested.
    let port = cli.port.unwrap_or(0);

    // The Host guard has to name the port we actually got, which is only
    // knowable once bound (GUI mode binds an ephemeral port), so the router is
    // built there.
    let server_state = state.clone();
    let port_rx = shell::spawn_server(&APP, &runtime, &host, port, move |bound| {
        security_plan
            .build(bound)
            .map(|security| router_with_security(server_state, security))
            .map_err(|error| error.to_string())
    });

    // The background price updater, on the same runtime and the same
    // state, so it follows File → Open. Idle unless `autoPrices` is on.
    let _auto_prices = runtime.spawn(ledgeline::run_auto_prices(state.clone()));
    // Background recognition posting, idle unless `autoRecognize`.
    let _auto_recognize = runtime.spawn(ledgeline::run_auto_recognize(state.clone()));
    // Background bank sync, idle unless `autoSync` is on.
    let _auto_sync = runtime.spawn(ledgeline::run_auto_sync(state.clone()));
    // One check for a newer release, only when the user said yes
    // (`checkForUpdates = "on"`) and this isn't a nix install.
    let _update_check = runtime.spawn(ledgeline::run_update_check(state.clone()));

    let bound_port = runtime
        .block_on(port_rx)
        .ok()
        .flatten()
        .ok_or(AppError::ServerStart)?;
    let url = format!("http://{host}:{bound_port}/");
    // Live-reload watcher (re-pointed on File→Open); `None` just disables reload.
    let watcher = match &editor_path {
        Some(path) => {
            eprintln!("ledgeline: serving {} at {url}", path.display());
            crate::spawn_watcher(path, state.clone()).ok()
        }
        None => {
            eprintln!("ledgeline: serving at {url}, with no journal open yet");
            None
        }
    };
    // A first run starts on the wizard's page.
    let start = match page {
        Page::Unlock => unlock_url(&url),
        // A protected file without a password is open by now too.
        Page::Books if state.location().is_some() => url.clone(),
        Page::Books => wizard_url(&url),
    };

    run_event_loop(
        event_loop,
        GuiContext {
            url,
            start,
            token: process_token.token,
            state,
            watcher,
            current: editor_path.unwrap_or_default(),
            startup_error,
        },
    )
    // `runtime` and the server it spawned stay live on this frame while the
    // event loop runs.
}

/// The New ledger wizard's page under the app's base url.
fn wizard_url(base: &str) -> String {
    format!("{base}new")
}

/// The page that asks for the password of a protected file.
fn unlock_url(base: &str) -> String {
    format!("{base}{}", shell::UNLOCK_PATH)
}

/// Everything the event loop owns after startup.
struct GuiContext {
    url: String,
    /// The page the window opens on: `url` itself, or the wizard on a first
    /// run.
    start: String,
    /// The access token, handed to the WebView by [`token_init_script`].
    token: AccessToken,
    state: AppState,
    watcher: Option<crate::JournalWatcher>,
    /// Canonical path of the journal currently open (excluded from the recents
    /// submenu, and updated on each File→Open / Open Recent). Empty while a
    /// first run has none.
    current: PathBuf,
    /// The dialog text for a journal that failed to open at launch
    /// ([`startup_open_error`]), shown once the loop is running.
    startup_error: Option<String>,
}

/// The published docs site, one of the few places outside the app the SPA links to.
const DOCS_HOST: &str = "zmre.github.io";
const DOCS_PATH: &str = "/ledgeline/";

/// SimpleFIN's own sites: the Bridge, where a user makes a setup
/// token, fixes a bank sign-in or revokes access, and the protocol's home page.
/// Any path on these hosts.
const SIMPLEFIN_HOSTS: [&str; 4] = [
    "beta-bridge.simplefin.org",
    "bridge.simplefin.org",
    "www.simplefin.org",
    "simplefin.org",
];

/// `candidate`, re-serialized, when it is a page the webview may hand to the
/// system browser: the published docs site, SimpleFIN's, a page under
/// Ledgeline's GitHub releases (the update dialog's download
/// link, [`update_check::release_url_ok`]), or exactly one of
/// `saved` — the bank download pages saved for the open ledger. Both
/// sides of that last test are re-serialized, so a saved `https://bank.example`
/// matches the `https://bank.example/` a click produces. Everything else stays
/// blocked: a link the SPA did not mean to show (or one injected into it) must
/// not become a way to launch arbitrary URLs.
fn external_url(candidate: &str, saved: impl FnOnce() -> Vec<String>) -> Option<String> {
    let url = shell::plain_https(candidate)?;
    let host = url.host_str()?;
    let known = (host == DOCS_HOST && url.path().starts_with(DOCS_PATH))
        || SIMPLEFIN_HOSTS.contains(&host)
        || update_check::release_url_ok(url.as_str())
        || saved()
            .iter()
            .filter_map(|page| shell::plain_https(page))
            .any(|page| page == url);
    known.then(|| url.to_string())
}

/// Send `candidate` to the system browser when [`external_url`] allows it.
/// Returns whether it did. The page never loads in the app's own window.
fn open_if_external(state: &AppState, candidate: &str) -> bool {
    external_url(candidate, || ledgeline::saved_download_pages(state))
        .map(|url| shell::open_in_browser(&APP, &url))
        .is_some()
}

/// The endings File → Open lets through, beside those of protected files.
const JOURNAL_ENDINGS: [&str; 4] = ["journal", "hledger", "ledger", "j"];

/// Show the rfd file picker on a background thread (it blocks) and forward the
/// choice back into the event loop.
fn spawn_file_picker(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open journal")
            .add_filter(
                "hledger journal",
                &[&JOURNAL_ENDINGS[..], shell::PROTECTED_FILE_ENDINGS].concat(),
            )
            .add_filter("All files", &["*"])
            .pick_file()
        {
            let _ = proxy.send_event(UserEvent::JournalPicked(path));
        }
    });
}

/// Report a failed File→Open without disturbing the currently loaded journal.
fn show_open_error(path: &Path, error: &AppError) {
    shell::show_error(
        "Failed to open journal",
        format!(
            "Could not open {}:\n{error}\n\nThe current journal stays loaded.",
            path.display()
        ),
    );
}

/// Help → the manual's front page and a few of its most-used sections, then
/// the project on GitHub.
const HELP: [&[HelpLink]; 2] = [
    &[
        HelpLink {
            label: "Ledgeline Manual",
            url: "https://zmre.github.io/ledgeline/",
        },
        HelpLink {
            label: "Keyboard Shortcuts",
            url: "https://zmre.github.io/ledgeline/journal/keyboard/",
        },
        HelpLink {
            label: "Importing Transactions",
            url: "https://zmre.github.io/ledgeline/imports/",
        },
        HelpLink {
            label: "Reports",
            url: "https://zmre.github.io/ledgeline/reports/",
        },
    ],
    &[
        HelpLink {
            label: "Release Notes",
            url: "https://github.com/zmre/ledgeline/releases",
        },
        HelpLink {
            label: "Report an Issue",
            url: "https://github.com/zmre/ledgeline/issues",
        },
        HelpLink {
            label: "Ledgeline on GitHub",
            url: "https://github.com/zmre/ledgeline",
        },
    ],
];

/// Report a journal that failed to open at launch — the one named on the
/// command line, or the most recent one — returning the dialog text.
///
/// Failing the launch outright was right for a terminal, which shows the
/// error, and wrong for Finder, the Dock or Spotlight, which show nothing:
/// the app silently did not start, every time, until the journal was fixed
/// by some other means. So the error goes to stderr here (unchanged for the
/// terminal), the caller opens the window anyway, and the event loop shows
/// the returned text in a dialog once it is running.
///
/// Not shown from here: before the loop runs, macOS has no running
/// `NSApplication`, and rfd panics rather than show a dialog off the main
/// thread (measured — the dialog never appeared).
fn startup_open_error(path: &Path, error: &AppError) -> String {
    eprintln!("ledgeline: {error}");
    startup_open_message(path, error)
}

/// File → Open in Ledgeline Reporter: the open journal in Reporter, off the
/// loop (macOS waits for Launch Services' hand-off), an error in a dialog.
fn open_in_reporter(journal: PathBuf) {
    const TITLE: &str = "Open in Ledgeline Reporter";
    if journal.as_os_str().is_empty() {
        shell::show_error(TITLE, "Open a journal first.".to_string());
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("open-reporter".to_string())
        .spawn(move || {
            if let Err(message) = shell::companion::open(&shell::companion::REPORTER, &journal) {
                eprintln!("ledgeline: {message}");
                shell::show_error(TITLE, message);
            }
        });
    if let Err(error) = spawned {
        let message = format!("Couldn't open Ledgeline Reporter: {error}");
        eprintln!("ledgeline: {message}");
        shell::show_error(TITLE, message);
    }
}

/// The dialog text for [`report_startup_open_error`].
fn startup_open_message(path: &Path, error: &AppError) -> String {
    format!(
        "Could not open {}:\n{error}\n\nFix the file, then choose it from File → Open \
         Recent, or open or create another journal.",
        path.display()
    )
}

/// Ledgeline's menu bar: the shell's standard one, with Export after Open
/// Recent, and "Settings…" (Cmd/Ctrl+,) where each platform keeps it, as in
/// the invoicer: the app menu on macOS, ahead of "Make Ledgeline the Default",
/// and File, after Export, elsewhere. Returns the Settings item too, for the
/// loop to match its events against.
fn build_menu() -> (AppMenu, MenuItem) {
    let reporter = MenuItem::with_id(OPEN_REPORTER_ID, "Open in Ledgeline &Reporter", true, None);
    let settings = MenuItem::with_id(
        SETTINGS_ID,
        "&Settings…",
        true,
        Some(Accelerator::new(shell::COMMAND_MODIFIER, Code::Comma)),
    );
    let export = export::submenu();
    #[cfg(target_os = "macos")]
    let after_recent: &[&dyn IsMenuItem] = &[&export, &reporter];
    #[cfg(not(target_os = "macos"))]
    let after_recent: &[&dyn IsMenuItem] = &[&export, &reporter, &settings];
    #[cfg(target_os = "macos")]
    let make_default = MAKE_DEFAULT.menu_item();
    #[cfg(target_os = "macos")]
    let app_menu_items: &[&dyn IsMenuItem] = &[&settings, &make_default];
    #[cfg(not(target_os = "macos"))]
    let app_menu_items: &[&dyn IsMenuItem] = &[];
    let menu = AppMenu::build(
        &APP,
        &MenuSpec {
            version: env!("CARGO_PKG_VERSION"),
            new_label: "&New…",
            open_label: "&Open journal…",
            app_menu_items,
            after_recent,
            help: &HELP,
        },
    );
    (menu, settings)
}

/// Build the window + webview on the main thread and run the (diverging) event
/// loop until the window closes.
fn run_event_loop(
    event_loop: tao::event_loop::EventLoop<UserEvent>,
    ctx: GuiContext,
) -> Result<(), AppError> {
    // Route muda menu activations into the loop as user events.
    let menu_proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_proxy.send_event(UserEvent::Menu(event));
    })));

    let (menu, settings_item) = build_menu();
    let window = shell::build_window(&APP, &event_loop, &menu.menu_bar, &WINDOW_ICON)
        .map_err(|error| AppError::Gui(error.to_string()))?;

    perf::stamp("window_built");
    let appearance = boot_appearance(&ctx.state);
    let origin =
        shell::webview_origin(&ctx.url).map_err(|error| AppError::Gui(error.to_string()))?;
    let navigating = ctx.state.clone();
    let webview = shell::build_webview(
        &APP,
        ctx.state.app_dirs(),
        &window,
        &ctx.url,
        &ctx.start,
        vec![
            token_init_script(&origin, &ctx.token),
            appearance_init_script(&origin, &appearance),
        ],
        // A docs, SimpleFIN or saved download-page link leaves the webview
        // where it is and opens in the user's browser instead.
        move |candidate| open_if_external(&navigating, candidate),
    )
    .map_err(|error| AppError::Gui(error.to_string()))?;
    perf::stamp("webview_built");

    let recent = RecentMenu::new(menu.recent.clone(), RECENT_MENU_LIMIT, "No recent journals");

    // Linux: the in-window GtkMenuBar looks out of place on a modern desktop,
    // and under a tiling Wayland compositor there is no global menu bar to move
    // it to — so it starts HIDDEN, together with the window decorations, and
    // F10 toggles both.
    //
    // THE TRAP, and it is the opposite of what the obvious reading suggests:
    // hiding the bar disables every accelerator attached to it. muda adds its
    // GtkAccelGroup to the WINDOW, not to the bar, and `hide_for_gtk_window`
    // only calls `hide()` on the bar, so the shortcuts look like they must
    // survive. They do not — `gtk_menu_item_can_activate_accel` chains up the
    // widget ancestry and refuses when any ancestor is invisible. The accel
    // group stays attached and nothing on it activates. Measured both ways on a
    // running window; see the keyboard arm in the loop for the other half.
    //
    // Hence the keyboard route below, and hence it is gated on the bar being
    // hidden: exactly one route is live at a time.
    #[cfg(target_os = "linux")]
    let menu_bar = menu.menu_bar.clone();
    #[cfg(target_os = "linux")]
    let chrome_visible = std::cell::Cell::new(false);
    // tao reports modifiers as a separate event, so the keyboard arm needs the
    // last state rather than being able to read it off the key event.
    #[cfg(target_os = "linux")]
    let modifiers = std::cell::Cell::new(ModifiersState::empty());
    #[cfg(target_os = "linux")]
    {
        shell::disable_gtk_menu_bar_accel();
        shell::set_window_chrome_visible(&APP, &menu_bar, &window, false);
    }

    let picker_proxy = event_loop.create_proxy();

    // Session state owned by the loop. `url` is stable for the whole session
    // (the ephemeral port never changes), so reload/navigation always target it.
    // The live-reload watcher is pure RAII — held in a cell so File→Open can swap
    // it (dropping the old one) without an assignment the borrow checker reads as
    // dead across the `FnMut` boundary.
    let url = ctx.url;
    let state = ctx.state;
    let watcher: RefCell<Option<crate::JournalWatcher>> = RefCell::new(ctx.watcher);
    // Canonical path of the open journal (excluded from the recents submenu),
    // refreshed on every open.
    let current: RefCell<PathBuf> = RefCell::new(ctx.current);
    let mut startup_error = ctx.startup_error;
    {
        let current_ref = current.borrow();
        let protected = state.protected_books();
        let remembered = protected.recent(current_ref.as_path());
        recent.rebuild(&APP, state.app_dirs(), Some(&remembered));
        menu.set_can_lock(protected.can_lock());
    }

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;

        // Unified open path shared by File→Open and Open Recent: rebind the editor
        // to `raw` (opening a fresh editor, republishing its snapshot, swapping it
        // into the editor mutex) so edits target the new file, then re-point the
        // watcher, record it as most-recent, refresh the submenu, and reload the
        // page. Canonicalize to match the watcher's path, as at startup.
        //
        // `adopt` is the half that follows a successful rebind. File → New
        // (the wizard) runs it on its own: the server has already rebound
        // the editor, and the SPA navigates itself, so there is no page reload.
        let adopt = |editor_path: &Path| {
            let protected = state.protected_books();
            let remembered = protected.recent(editor_path);
            watcher.replace(crate::spawn_watcher(editor_path, state.clone()).ok());
            recents::record(state.app_dirs(), &remembered);
            current.replace(editor_path.to_path_buf());
            recent.rebuild(&APP, state.app_dirs(), Some(&remembered));
            menu.set_can_lock(protected.can_lock());
            eprintln!("ledgeline: opened {}", editor_path.display());
        };
        // The rebind is done on a thread, which answers with `JournalOpened`.
        let open_journal = |raw: &Path| {
            let (proxy, state, raw) = (picker_proxy.clone(), state.clone(), raw.to_path_buf());
            shell::open_off_the_loop(&APP, move || {
                let editor_path = raw.canonicalize().unwrap_or_else(|_| raw.clone());
                let opened = state
                    .protected_books()
                    .open_journal(&editor_path, |path| state.rebind_editor(path));
                let _ = proxy.send_event(UserEvent::JournalOpened(match opened {
                    Ok(()) => Ok(editor_path),
                    Err(error) => {
                        let error = AppError::not_opened(&raw, error);
                        Err((raw, error))
                    }
                }));
            });
        };

        // What anything the user picked goes through: a file with a password
        // answers with `ProtectedAsked`.
        let open_picked = |raw: &Path| {
            if is_protected_file(raw) {
                let proxy = picker_proxy.clone();
                shell::open_protected(&APP, state.clone(), raw.to_path_buf(), move |file, page| {
                    let _ = proxy.send_event(UserEvent::ProtectedAsked(file, page));
                });
            } else {
                open_journal(raw);
            }
        };

        // The ONE implementation of each action. Both the menu route and (on
        // Linux) the keyboard route call this, so the two cannot drift.
        //
        // Returns whether the app should exit, rather than touching
        // `control_flow` itself: `control_flow` is a `&mut` borrowed by the
        // enclosing `FnMut`, and capturing it here as well would not compile.
        let perform_shortcut = |shortcut: Shortcut| -> bool {
            match shortcut {
                Shortcut::New => {
                    let _ = webview.load_url(&wizard_url(&url));
                }
                Shortcut::Open => spawn_file_picker(picker_proxy.clone()),
                Shortcut::Reload => {
                    let _ = webview.load_url(&url);
                }
                Shortcut::Back => {
                    let _ = webview.evaluate_script("history.back()");
                }
                Shortcut::Forward => {
                    let _ = webview.evaluate_script("history.forward()");
                }
                Shortcut::Zoom(zoom) => {
                    let _ = webview.evaluate_script(shell::zoom_script(zoom));
                }
                Shortcut::LockBooks => {
                    let _ = webview.evaluate_script(shell::LOCK_BOOKS_SCRIPT);
                }
                #[cfg(target_os = "linux")]
                Shortcut::Quit => return true,
            }
            false
        };

        match event {
            // A journal that failed to open at launch: say so now that the
            // app is running and a dialog can show ([`startup_open_error`]).
            Event::NewEvents(StartCause::Init) => {
                if let Some(message) = startup_error.take() {
                    shell::show_error("Failed to open journal", message);
                }
            }
            Event::UserEvent(UserEvent::Menu(menu_event)) => {
                // File → Export: runs on its own thread, against the open journal.
                if export::handle(&menu_event.id, &current.borrow()) {
                    return;
                }
                #[cfg(target_os = "macos")]
                if MAKE_DEFAULT.handle(&menu_event.id) {
                    return;
                }
                if menu_event.id == *settings_item.id() {
                    let _ = webview.evaluate_script(SETTINGS_SCRIPT);
                    return;
                }
                if menu_event.id.as_ref() == OPEN_REPORTER_ID {
                    open_in_reporter(current.borrow().clone());
                    return;
                }
                if let Some(shortcut) = menu.shortcut_for(&menu_event.id) {
                    if perform_shortcut(shortcut) {
                        #[cfg(target_os = "linux")]
                        shell::stop_web_process(&webview);
                        *control_flow = ControlFlow::Exit;
                    }
                } else if let Some(url) = menu.help_url_for(&menu_event.id) {
                    shell::open_in_browser(&APP, url);
                } else if let Some(path) = recent.picked(&menu_event.id) {
                    // An Open Recent item; `picked` has released the map's
                    // borrow, so opening (which rebuilds the submenu) is safe.
                    open_picked(&path);
                }
                // PredefinedMenuItem events (quit, copy, …) are handled natively.
            }
            Event::UserEvent(UserEvent::JournalPicked(path)) => {
                open_picked(&path);
            }
            // Not if they were locked in the meantime.
            Event::UserEvent(UserEvent::JournalOpened(Ok(path))) => {
                if state.location().is_some() {
                    adopt(&path);
                    let _ = webview.load_url(&url);
                }
            }
            Event::UserEvent(UserEvent::JournalOpened(Err((raw, error)))) => {
                eprintln!("ledgeline: could not open {}: {error}", raw.display());
                show_open_error(&raw, &error);
            }
            Event::UserEvent(UserEvent::ProtectedAsked(file, page)) => match page {
                Ok(Page::Books) => {
                    let _ = webview.load_url(&url);
                }
                Ok(Page::Unlock) => {
                    let _ = webview.load_url(&unlock_url(&url));
                }
                Err(message) => shell::show_protected_error(&APP, &file, &message),
            },
            // The page that asked goes where it belongs by itself.
            Event::UserEvent(UserEvent::Books(event)) => match event {
                BooksEvent::Opened(main) => adopt(&main),
                BooksEvent::Closed => {
                    watcher.replace(None);
                    current.replace(PathBuf::new());
                    recent.rebuild(&APP, state.app_dirs(), None);
                    menu.set_can_lock(false);
                }
                BooksEvent::Changed => {
                    menu.set_can_lock(state.protected_books().can_lock());
                }
                BooksEvent::OpenOther => spawn_file_picker(picker_proxy.clone()),
            },
            Event::UserEvent(UserEvent::JournalAdopted(path)) => {
                adopt(&path);
            }
            // A document launch: Finder double-click, `open -a Ledgeline x.journal`,
            // or a drop on the Dock icon. macOS does NOT pass the document in argv
            // — it sends `application:openURLs:` — so this arm is the ONLY way that
            // path reaches us.
            //
            // Why the event is never missed, and why it still arrives "late": tao
            // installs this callback before it calls `NSApp run` (see its
            // `run_return`), and AppKit delivers `application:openURLs:` after
            // `applicationDidFinishLaunching`, so the ordering guarantees we are
            // listening by the time the document shows up. But `run()` above has by
            // then ALREADY resolved a journal from `$LEDGELINE_FIXTURE`/recents and
            // parsed it, which is why a Finder launch can flash the previous journal
            // before switching, and why the identity guard below is worth having.
            //
            // Not `cfg`-gated: only macOS emits `Opened`, but the variant exists on
            // every platform, so an unconditional arm compiles everywhere and is
            // simply dead elsewhere — cheaper than a `cfg` that can rot.
            Event::Opened { urls } => {
                // Never drop a requested document silently; say why it was skipped.
                for url in urls.iter().filter(|url| url.to_file_path().is_err()) {
                    eprintln!("ledgeline: ignoring {url}: not a file:// URL");
                }
                if let Some(path) = shell::first_file_path(&urls) {
                    for extra in urls
                        .iter()
                        .filter_map(|url| url.to_file_path().ok())
                        .skip(1)
                    {
                        eprintln!(
                            "ledgeline: ignoring {}: one journal per window",
                            extra.display()
                        );
                    }
                    // The COMMON case: the document double-clicked is the journal
                    // startup just parsed (it was the most-recent one), so opening
                    // it again would redo that work and needlessly reload the page.
                    // Compare canonically, the same normalization `open_journal`
                    // and the watcher use. The borrow ends with this block —
                    // `open_journal` re-borrows `current` and would panic otherwise
                    // (the Open Recent arm above drops its borrow for the same
                    // reason). This guard is deliberately ONLY here: File→Open and
                    // Open Recent are explicit user requests and keep their
                    // always-reload semantics, which double as a manual refresh.
                    let already_open = {
                        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                        canonical == *current.borrow()
                    };
                    if already_open {
                        eprintln!(
                            "ledgeline: {} is already open; keeping the parsed journal",
                            path.display()
                        );
                    } else {
                        open_picked(&path);
                    }
                }
            }
            // tao delivers modifier state as its own event, so it has to be
            // remembered for the key arm below to consult.
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::ModifiersChanged(state),
                ..
            } => {
                modifiers.set(state);
            }
            // The Linux keyboard route. Two decisions here were MEASURED on this
            // stack rather than reasoned about, and both are easy to get wrong:
            //
            // * Act on `Released`, NOT `Pressed`. WebKitGTK hands a key press to
            //   the web process and, when the page leaves it unhandled,
            //   RE-DISPATCHES the same press to the toplevel so that window
            //   accelerators still work. So a `Pressed` arm fires TWICE for
            //   exactly the keys nothing in the page claims — which is precisely
            //   the set this arm wants. The release arrives exactly once either
            //   way.
            //
            // * Match on `logical_key`, NOT `physical_key`. `logical_key` is the
            //   key's meaning — what the user reads off the keycap, and what
            //   survives a remapped layout. `physical_key` is tao's mapping of
            //   the raw hardware keycode, and any input source that synthesises
            //   events on a keymap of its own fills it with whatever slot it
            //   happened to use (`wtype` reports `Escape` for both `F10` and
            //   `f`, while `logical_key` stays correct for both).
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::KeyboardInput { event: key, .. },
                ..
            } if key.state == ElementState::Released => {
                if key.logical_key == Key::F10 {
                    // Deliberately NOT gated on visibility: the toggle is the one
                    // key that has to work in both states, so it gets its own arm.
                    let visible = !chrome_visible.get();
                    shell::set_window_chrome_visible(&APP, &menu_bar, &window, visible);
                    chrome_visible.set(visible);
                } else if !chrome_visible.get() {
                    // Gated. With the bar VISIBLE its GtkAccelGroup already fires
                    // these, so an ungated arm would run every shortcut twice the
                    // moment the bar came back.
                    if let Some(shortcut) =
                        shell::linux_shortcut_for(&key.logical_key, modifiers.get())
                        && perform_shortcut(shortcut)
                    {
                        shell::stop_web_process(&webview);
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                #[cfg(target_os = "linux")]
                shell::stop_web_process(&webview);
                *control_flow = ControlFlow::Exit;
            }
            // Every way of quitting ends here, and then in `process::exit`.
            Event::LoopDestroyed => {
                let state = state.clone();
                shell::run_quit_steps(
                    &APP,
                    vec![shell::QuitStep::new(
                        "remove staged statements",
                        move || {
                            state.close_staging();
                        },
                    )],
                );
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        DOCS_HOST, DOCS_PATH, HELP, SETTINGS_SCRIPT, WINDOW_ICON, external_url,
        startup_open_message,
    };
    use crate::AppError;
    use std::path::Path;

    /// A journal that fails at launch is reported, not fatal: the dialog says
    /// which file, why, and where to retry it once fixed.
    #[test]
    fn a_launch_open_failure_names_the_file_the_error_and_the_retry() {
        let error = AppError::Gui("malformed amount".into());
        let message = startup_open_message(Path::new("/books/main.journal"), &error);
        assert!(message.contains("/books/main.journal"), "{message}");
        assert!(message.contains("malformed amount"), "{message}");
        assert!(message.contains("Open Recent"), "{message}");
    }

    /// The event name is the SPA's `SETTINGS_EVENT`
    /// (`web/src/lib/keys/settingsKeys.ts`, whose test pins the same string).
    #[test]
    fn settings_hands_the_spa_its_menu_event() {
        assert_eq!(
            SETTINGS_SCRIPT,
            "window.dispatchEvent(new CustomEvent('ledgeline:settings'))"
        );
    }

    #[test]
    fn help_links_are_plain_https_and_docs_ones_pass_the_link_allowlist() {
        for link in HELP.iter().flat_map(|group| group.iter()) {
            let url = ledgeline_shell::gui::plain_https(link.url)
                .unwrap_or_else(|| panic!("{} is not plain https", link.url));
            assert_eq!(url.as_str(), link.url, "{} re-serializes", link.label);
            if url.host_str() == Some(DOCS_HOST) {
                assert!(url.path().starts_with(DOCS_PATH), "{}", link.url);
                assert_eq!(external_url(link.url, Vec::new), Some(url.to_string()));
            }
        }
    }

    #[test]
    fn the_window_icons_decode_at_their_sizes() {
        for (png, side) in [(WINDOW_ICON.large, 256), (WINDOW_ICON.small, 32)] {
            let (pixels, width, height) =
                ledgeline_shell::gui::decode_rgba(png).expect("an RGBA PNG");
            assert_eq!((width, height), (side, side));
            assert_eq!(pixels.len(), side as usize * side as usize * 4);
        }
    }

    #[test]
    fn only_docs_and_simplefin_pages_go_to_the_system_browser() {
        for allowed in [
            "https://zmre.github.io/ledgeline/journal/transfer-matching/",
            "https://zmre.github.io/ledgeline/",
            "https://beta-bridge.simplefin.org/",
            "https://bridge.simplefin.org/simplefin/create",
            "https://www.simplefin.org/protocol.html",
            "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
            "https://github.com/zmre/ledgeline/releases/latest",
        ] {
            assert_eq!(external_url(allowed, Vec::new).as_deref(), Some(allowed));
        }
        for refused in [
            "http://zmre.github.io/ledgeline/journal/",
            "https://zmre.github.io/other/",
            "https://zmre.github.io/ledgeline",
            "https://zmre.github.io.evil.example/ledgeline/",
            "https://evil.example/ledgeline/",
            "https://user@zmre.github.io/ledgeline/",
            "https://zmre.github.io:8443/ledgeline/",
            "http://beta-bridge.simplefin.org/",
            "https://beta-bridge.simplefin.org.evil.example/",
            "https://evil-beta-bridge.simplefin.org/",
            "https://user:secret@beta-bridge.simplefin.org/simplefin",
            "https://beta-bridge.simplefin.org:8443/",
            "file:///ledgeline/",
            "javascript:alert(1)",
            "not a url",
            // Only Ledgeline's own releases on GitHub.
            "https://github.com/zmre/other",
            "https://github.com/zmre/other/releases/tag/v1",
            "https://github.com/evil/ledgeline/releases/",
            "https://github.com/evil/ledgeline/releases/tag/v1",
            "https://github.com/zmre/ledgeline",
            "https://github.com/zmre/ledgeline/issues/1",
            "https://github.com/zmre/ledgeline/releases/../../evil/x",
            "http://github.com/zmre/ledgeline/releases/tag/v1",
            "https://user@github.com/zmre/ledgeline/releases/tag/v1",
            "https://github.com.evil.example/zmre/ledgeline/releases/tag/v1",
        ] {
            assert_eq!(external_url(refused, Vec::new), None, "{refused}");
        }
    }

    #[test]
    fn a_saved_download_page_goes_to_the_system_browser_and_nothing_near_it() {
        let saved = || {
            vec![
                "https://bank.example".to_string(),
                " https://card.example/statements?type=csv ".to_string(),
                "http://plain.example/".to_string(),
            ]
        };
        assert_eq!(
            external_url("https://bank.example/", saved).as_deref(),
            Some("https://bank.example/")
        );
        assert!(external_url("https://card.example/statements?type=csv", saved).is_some());
        for refused in [
            "https://bank.example/other",
            "https://card.example/statements",
            "https://bank.example.evil.example/",
            "https://user@bank.example/",
            "https://bank.example:8443/",
            "http://bank.example/",
            "http://plain.example/",
            "https://plain.example/",
        ] {
            assert_eq!(external_url(refused, saved), None, "{refused}");
        }
    }

    /// Ledgeline's WebView reads exactly this global; the shell builds it from
    /// [`ledgeline::APP`].
    #[test]
    fn the_token_script_hands_over_ledgelines_global() {
        let token = ledgeline::AccessToken::parse("token-for-unit-tests").expect("well-formed");
        assert_eq!(
            ledgeline::token_init_script("http://127.0.0.1:5000", &token),
            "if (window.location.origin === \"http://127.0.0.1:5000\") \
             { window.__LEDGELINE_TOKEN__ = \"token-for-unit-tests\"; }"
        );
    }
}

/// The "Make Ledgeline the Default" command against the app's real plist.
#[cfg(all(test, target_os = "macos"))]
mod file_assoc_tests {
    use std::path::Path;

    use super::{DEFAULT_CONTENT_TYPES, MAKE_DEFAULT};

    /// The plist template, read at run time: `include_str!` would reach outside
    /// the published crate. The Nix source filter keeps this one file.
    fn info_plist() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/Info.plist.in");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
    }

    /// Text between `<key>{key}</key>` and the next top-level key.
    fn section<'a>(plist: &'a str, key: &str, next_key: &str) -> &'a str {
        let start = plist
            .find(&format!("<key>{key}</key>"))
            .unwrap_or_else(|| panic!("{key} missing from Info.plist.in"));
        let end = plist[start..]
            .find(&format!("<key>{next_key}</key>"))
            .map_or(plist.len(), |offset| start + offset);
        &plist[start..end]
    }

    #[test]
    fn the_plist_claims_every_type_the_command_sets_at_owner_rank() {
        let plist = info_plist();
        let document_types = section(
            &plist,
            "CFBundleDocumentTypes",
            "UTExportedTypeDeclarations",
        );
        let owner = document_types
            .split("</dict>")
            .find(|dict| dict.contains("<string>Owner</string>"))
            .expect("an Owner-ranked document type");
        let claimed: Vec<&str> = owner
            .split("<string>")
            .skip(1)
            .filter_map(|rest| rest.split("</string>").next())
            .filter(|value| value.contains('.'))
            .collect();
        assert_eq!(claimed, DEFAULT_CONTENT_TYPES);
        assert_eq!(MAKE_DEFAULT.content_types, DEFAULT_CONTENT_TYPES);
    }

    #[test]
    fn the_plist_bundle_id_is_the_one_the_command_names() {
        assert!(info_plist().contains(&format!(
            "<key>CFBundleIdentifier</key>\n  <string>{}</string>",
            MAKE_DEFAULT.app.bundle_id
        )));
    }
}
