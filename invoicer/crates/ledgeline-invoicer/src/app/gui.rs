//! The desktop window (`gui`): the shell's boot pieces
//! ([`ledgeline_shell::gui`]) strung together around the invoicer's state,
//! in Ledgeline's order (see `crates/ledgeline-server/src/gui.rs`):
//!
//! 1. Open the books (the positional journal, then recents) and reconcile.
//!    On macOS, start Ledgeline Timer behind the window when it is kept in
//!    the menu bar ([`super::timer::start_on_launch`], off the main thread).
//! 2. [`shell::spawn_server`]: the server on `127.0.0.1:0`, the router
//!    built for the port actually bound.
//! 3. On the main thread: menus (with "Settings…", ⌘, / Ctrl+, opening
//!    `/app/settings`, and on macOS "Open Menu Bar Timer" while the Timer is
//!    available), window, webview at `/app/` (at `/app/settings` when
//!    a problem in `ledgeline.toml` kept the books shut), with the token and
//!    the shared theme and scale handed over by initialization script.
//! 4. The event loop: File → Open / Open Recent / Open Sample Books swap the
//!    books (MBR server and watcher included) without restarting the
//!    server; PDF exports, Share… and Copy file run on it
//!    ([`super::desktop`]).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::sample_books::{self, SampleError};
use ledgeline_shell::AppDirs;
use ledgeline_shell::gui::{
    self as shell, AppMenu, HelpLink, MenuSpec, RecentMenu, Shortcut, appearance_init_script, perf,
};
use ledgeline_shell::locked_books::{
    BooksEvent, BooksHost as _, Launch, OpenJournalError, Page, is_protected_file,
};
use ledgeline_shell::recents;
use ledgeline_shell::security::token_init_script;
use ledgeline_shell::update_check::UpdateChecker;
use muda::accelerator::{Accelerator, Code};
use muda::{IsMenuItem, MenuEvent, MenuItem};
use notify::RecommendedWatcher;
#[cfg(target_os = "linux")]
use tao::{
    event::ElementState,
    keyboard::{Key, ModifiersState},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopProxy},
};

use super::books::{OpenBooks, OpenFailure};
use super::desktop::{self, DesktopHost, LoopNative, NativeEvent};
use super::native::Native;
use super::serve::{plan_security, protected_books_of};
use super::{
    APP, AppArgs, AppState, SPA_BASE, Unopened, prefs, protected_books, router, timer, watch,
};

/// The invoicer's window icon (Windows and Linux), cut from
/// `assets/invoicer/ledgeline-invoicer{,-small}.png` by
/// `scripts/gen-icons.sh`. Beside the source because only `src/` is
/// published with the crate.
const WINDOW_ICON: shell::WindowIcon = shell::WindowIcon {
    large: include_bytes!("window-icon.png"),
    small: include_bytes!("window-icon-small.png"),
};

/// How many recent journals File → Open Recent shows.
const RECENT_MENU_LIMIT: usize = 5;

/// Events from other threads (the menu handler, the file picker).
enum UserEvent {
    Menu(MenuEvent),
    JournalPicked(PathBuf),
    /// The journal somebody picked is open, or why it isn't.
    JournalOpened(PathBuf, Result<(), OpenFailure>),
    /// A PDF, Share… or Copy file request from the API, or an export's
    /// progress ([`desktop`]).
    Native(NativeEvent),
    /// Books in a protected file were opened or locked, by the unlock page
    /// or a menu.
    Books(BooksEvent),
    /// A protected file somebody picked: which page to show for it, or why it
    /// couldn't be opened.
    ProtectedAsked(PathBuf, Result<Page, String>),
}

/// GUI entry point.
pub(crate) fn run(args: &AppArgs, app_dirs: AppDirs) -> Result<(), String> {
    perf::start();
    let (process_token, security_plan) = plan_security(args)?;
    let event_loop = shell::build_event_loop::<UserEvent>();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("building the async runtime: {e}"))?;

    let launch = Launch::new(args.journal.clone(), &app_dirs);
    let mut unopened = None;
    let books = match &launch {
        Launch::Journal(journal) => match open_books(runtime.handle(), journal, &app_dirs) {
            Ok(books) => Some(books),
            // A problem in `ledgeline.toml`: the window opens on the
            // Settings page, which says what it is.
            Err(OpenFailure {
                message,
                in_settings: Some(problem),
            }) => {
                eprintln!("{}: the books didn't open: {message}", APP.log_prefix);
                unopened = Some(Unopened {
                    journal: journal.clone(),
                    problem,
                });
                None
            }
            Err(error) => {
                show_open_error(journal, &error.message);
                None
            }
        },
        // The unlock page opens them.
        _ => None,
    };
    let native: Arc<dyn Native> = Arc::new(LoopNative::new(
        event_loop.create_proxy(),
        UserEvent::Native,
        desktop::capabilities(true),
    ));
    let state = AppState::with_native(books.clone(), app_dirs.clone(), Some(native))
        .with_update_checker(UpdateChecker::for_this_install(env!("CARGO_PKG_VERSION")))
        .with_protected_books(
            protected_books_of(&security_plan, &app_dirs),
            runtime.handle().clone(),
            true,
        );
    crate::pdf::own_temp_pdfs(state.protected(), state.app_dirs(), true);
    // Ledgeline Timer, nested in this app's bundle: only the macOS window
    // opens it.
    #[cfg(all(target_os = "macos", not(feature = "mobile")))]
    let state = state.with_timer(timer::TimerHelper::for_this_install());
    if let Some(unopened) = unopened {
        state.set_unopened(unopened);
    }
    let books_proxy = event_loop.create_proxy();
    state.protected().listen(move |event| {
        let _ = books_proxy.send_event(UserEvent::Books(event));
    });
    let page = match &launch {
        // The journal that failed.
        Launch::Journal(_) if !state.has_books() => Page::Books,
        _ => state
            .protected()
            .begin(&state, &launch)
            .unwrap_or_else(|message| {
                match &launch {
                    Launch::Journal(journal) => show_open_error(journal, &message),
                    Launch::Protected(file) => shell::show_protected_error(&APP, file, &message),
                    _ => {}
                }
                Page::Books
            }),
    };
    // They were closed again if they couldn't be kept track of.
    let books = books.filter(|_| state.has_books());
    if let Some(books) = &books {
        remember(&state, books.journal());
    }
    state.protected().lock_abandoned();
    perf::stamp("journal_loaded");
    // Ledgeline Timer behind the window, when the user keeps it in the menu
    // bar (`menuBarTimer = "on"`) and it isn't running.
    #[cfg(all(target_os = "macos", not(feature = "mobile")))]
    let _timer_start = {
        let state = state.clone();
        runtime.spawn_blocking(move || timer::start_on_launch(&state))
    };
    // One check for a newer release, only when the user said yes
    // (`checkForUpdates = "on"`) and this isn't a nix install.
    let _update_check = runtime.spawn(super::api::run_update_check(state.clone()));

    let host = args.host.clone();
    let port = args.port.unwrap_or(0);
    let server_state = state.clone();
    let token = process_token.token.clone();
    let port_rx = shell::spawn_server(&APP, &runtime, &host, port, move |bound| {
        security_plan
            .build(bound)
            .map(|security| router(server_state, security, token, bound))
            .map_err(|error| error.to_string())
    });
    let bound = runtime
        .block_on(port_rx)
        .ok()
        .flatten()
        .ok_or("the in-process server did not report a bound port")?;
    let url = format!("http://{host}:{bound}/");
    let watcher = books.as_ref().and_then(|books| {
        eprintln!(
            "{}: serving {} at {url}",
            APP.log_prefix,
            books.journal().display()
        );
        start_watcher(books, &state)
    });
    let current = books.map(|b| b.journal().to_path_buf()).unwrap_or_default();
    run_event_loop(
        event_loop,
        Context {
            url,
            token: process_token.token,
            state,
            runtime,
            watcher,
            current,
            page,
        },
    )
}

/// Open the books at `journal` for the window.
fn open_books(
    runtime: &tokio::runtime::Handle,
    journal: &Path,
    app_dirs: &AppDirs,
) -> Result<Arc<OpenBooks>, OpenFailure> {
    protected_books::open(runtime, journal, app_dirs, true)
}

/// Record the open books at `journal` as the most recent, by what Open Recent
/// lists them as: the protected file they are in, or the journal.
fn remember(state: &AppState, journal: &Path) -> PathBuf {
    let recent = state.protected().recent(journal);
    recents::record(state.app_dirs(), &recent);
    recent
}

/// Watch `books`, and this computer's `ui-prefs.toml` (Ledgeline Timer and
/// Ledgeline save it while the window is open) unless `state` keeps its
/// preferences in the browser.
fn start_watcher(books: &Arc<OpenBooks>, state: &AppState) -> Option<RecommendedWatcher> {
    match watch::spawn_with_prefs(Arc::clone(books), watch::prefs_file(state)) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            eprintln!("{}: live reconcile disabled: {error}", APP.log_prefix);
            None
        }
    }
}

/// Everything the event loop owns.
struct Context {
    /// `http://127.0.0.1:<port>/`, stable for the session.
    url: String,
    token: ledgeline_shell::security::AccessToken,
    state: AppState,
    /// Kept alive (and used for File → Open) for the whole session.
    runtime: tokio::runtime::Runtime,
    watcher: Option<RecommendedWatcher>,
    /// The open journal (excluded from Open Recent); empty with none.
    current: PathBuf,
    /// The page the window opens on.
    page: Page,
}

/// A link the window may hand to the system's default app, re-serialized:
/// any plain https page (the browser), an addressed `mailto:` (the mail
/// app) or a plain `tel:` number (the customer page's Call: FaceTime or the
/// phone app). Notes and invoices are the user's own content, so their web
/// and email links open; everything else (http, ports, credentials,
/// `file:`, scripts) stays blocked.
fn external_url(candidate: &str) -> Option<String> {
    shell::plain_https(candidate)
        .map(String::from)
        .or_else(|| shell::plain_mailto(candidate).map(String::from))
        .or_else(|| plain_tel(candidate))
}

/// A `tel:` link that is only a number: an optional leading `+`, digits
/// (at least three), and the dial-string pause and wait characters
/// (`,` `;` `p` `w`), as the customer page writes one. Anything else
/// (spaces, letters, parameters, an empty number) is refused.
fn plain_tel(candidate: &str) -> Option<String> {
    let number = candidate.trim().strip_prefix("tel:")?;
    let digits = number.trim_start_matches('+');
    let plain = digits.chars().filter(char::is_ascii_digit).count() >= 3
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | ';' | 'p' | 'w'))
        && digits.starts_with(|c: char| c.is_ascii_digit());
    plain.then(|| format!("tel:{number}"))
}

/// The window's `open_external` ([`shell::build_webview`]): hand an
/// [`external_url`] to the default app and answer whether it did. The frame
/// or window the link was clicked in never leaves our origin. From the note
/// and invoice frames, an https link reaches this as the frame's own
/// navigation, which the SPA's CSP lets through (`APP.spa_frame_src`;
/// WebKit would refuse it before the navigation handler otherwise). A
/// mailto link arrives through the same-origin hand-off instead
/// (`security::HANDOFF_PATH`, unwrapped by the shell's navigation handler):
/// WebKit refuses custom protocols from a sandboxed frame, so the SPA
/// rewrites the frames' mailto links to it (`invoicer/web/src/lib/frameLinks.ts`).
fn open_if_external(candidate: &str) -> bool {
    external_url(candidate)
        .map(|url| shell::open_in_browser(&APP, &url))
        .is_some()
}

/// The endings File → Open lets through, beside those of protected files.
const JOURNAL_ENDINGS: [&str; 4] = ["journal", "hledger", "ledger", "j"];

/// The rfd picker, on its own thread (it blocks).
fn spawn_file_picker(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open the books' main journal")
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

/// File → Open Sample Books: a fresh copy of the sample books as of
/// `today`, in the folder Ledgeline's "Try with sample data" writes too
/// ([`AppDirs::sample_books_dir`]), replacing an earlier sample there.
/// Returns the main journal, which is then opened as File → Open opens one.
fn write_sample_books(app_dirs: &AppDirs, today: &str) -> Result<PathBuf, SampleError> {
    let folder = app_dirs.sample_books_dir();
    let main = sample_books::write(&folder, today)?;
    Ok(folder.join(main))
}

/// Whether the open journal `current` is inside the sample folder, whose
/// files a rewrite removes.
fn is_in_sample(current: &Path, app_dirs: &AppDirs) -> bool {
    let folder = app_dirs.sample_books_dir();
    let folder = folder.canonicalize().unwrap_or(folder);
    !current.as_os_str().is_empty() && current.starts_with(folder)
}

fn show_open_error(path: &Path, error: &str) {
    shell::show_error(
        "Failed to open the books",
        format!("Could not open {}:\n{error}", path.display()),
    );
}

/// Open Menu Bar Timer: Ledgeline Timer with its panel showing, as the
/// SPA's buttons open it ([`timer::Opening::Show`]), or a dialog saying why
/// not. Blocks (`open`): never on the main thread.
fn open_timer_from_menu(state: &AppState) {
    if let Err(error) = timer::open_timer(state, timer::Opening::Show) {
        eprintln!("{}: {}", APP.log_prefix, error.message);
        shell::show_error("Failed to open the menu bar timer", error.message);
    }
}

/// The "Settings…" item's id.
const SETTINGS_ID: &str = "settings";

/// The "Open Sample Books" item's id.
const OPEN_SAMPLE_ID: &str = "open-sample";

/// The "Open Menu Bar Timer" item's id.
const OPEN_TIMER_ID: &str = "open-timer";

/// The custom items [`build_menu`] adds, matched against menu events.
struct AppItems {
    /// "Settings…" (⌘, / Ctrl+,).
    settings: MenuItem,
    /// File → "Open Sample Books" (no shortcut).
    open_sample: MenuItem,
    /// "Open Menu Bar Timer" (no shortcut), placed only where
    /// [`item_placement`] puts it.
    open_timer: MenuItem,
}

/// Where [`build_menu`] puts the app's own items, by id: the macOS app
/// menu's, then File's right after Open Recent. "Open Sample Books" is in
/// File on every platform; "Settings…" is in the app menu on macOS and
/// after Open Sample Books in File elsewhere. "Open Menu Bar Timer" follows
/// "Settings…" in the macOS app menu when the Timer is available (`timer`),
/// and is nowhere otherwise.
fn item_placement(macos: bool, timer: bool) -> (&'static [&'static str], &'static [&'static str]) {
    match (macos, timer) {
        (true, true) => (&[SETTINGS_ID, OPEN_TIMER_ID], &[OPEN_SAMPLE_ID]),
        (true, false) => (&[SETTINGS_ID], &[OPEN_SAMPLE_ID]),
        (false, _) => (&[], &[OPEN_SAMPLE_ID, SETTINGS_ID]),
    }
}

/// Help → the invoicer's manual and a few of its most-used pages, then the
/// project on GitHub.
const HELP: [&[HelpLink]; 2] = [
    &[
        HelpLink {
            label: "Invoicer Manual",
            url: "https://zmre.github.io/ledgeline/invoicer/",
        },
        HelpLink {
            label: "Keyboard Shortcuts",
            url: "https://zmre.github.io/ledgeline/invoicer/keyboard/",
        },
        HelpLink {
            label: "Templates",
            url: "https://zmre.github.io/ledgeline/invoicer/templates/",
        },
        HelpLink {
            label: "Settings",
            url: "https://zmre.github.io/ledgeline/invoicer/settings/",
        },
        HelpLink {
            label: "Ledgeline Manual",
            url: "https://zmre.github.io/ledgeline/",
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

/// The menus, and the app's own items, placed by [`item_placement`]; with
/// Open Menu Bar Timer when the Timer is available (`timer`).
fn build_menu(timer: bool) -> (AppMenu, AppItems) {
    let items = AppItems {
        open_sample: MenuItem::with_id(OPEN_SAMPLE_ID, "Open &Sample Books", true, None),
        settings: MenuItem::with_id(
            SETTINGS_ID,
            "&Settings…",
            true,
            Some(Accelerator::new(shell::COMMAND_MODIFIER, Code::Comma)),
        ),
        open_timer: MenuItem::with_id(OPEN_TIMER_ID, "Open Menu Bar Timer", true, None),
    };
    let by_id = |id: &&str| -> &dyn IsMenuItem {
        match *id {
            SETTINGS_ID => &items.settings,
            OPEN_TIMER_ID => &items.open_timer,
            _ => &items.open_sample,
        }
    };
    let (app_ids, file_ids) = item_placement(cfg!(target_os = "macos"), timer);
    let app_menu_items: Vec<&dyn IsMenuItem> = app_ids.iter().map(by_id).collect();
    let after_recent: Vec<&dyn IsMenuItem> = file_ids.iter().map(by_id).collect();
    let menu = AppMenu::build(
        &APP,
        &MenuSpec {
            version: env!("CARGO_PKG_VERSION"),
            new_label: "&New Invoice…",
            open_label: "&Open Books…",
            app_menu_items: &app_menu_items,
            after_recent: &after_recent,
            help: &HELP,
        },
    );
    (menu, items)
}

/// Build the window and webview, then run the (diverging) event loop.
fn run_event_loop(
    event_loop: tao::event_loop::EventLoop<UserEvent>,
    ctx: Context,
) -> Result<(), String> {
    let menu_proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_proxy.send_event(UserEvent::Menu(event));
    })));
    let (menu, items) = build_menu(ctx.state.timer().available());
    let window = shell::build_window(&APP, &event_loop, &menu.menu_bar, &WINDOW_ICON)
        .map_err(|e| e.to_string())?;
    perf::stamp("window_built");

    let appearance = prefs::boot_appearance(&ctx.state);
    let origin = shell::webview_origin(&ctx.url).map_err(|e| e.to_string())?;
    let home = format!("{}{}/", ctx.url, SPA_BASE.trim_start_matches('/'));
    // The SPA's Settings page (`/app/settings`).
    let settings_page = format!("{home}settings");
    let unlock_page = format!("{home}{}", shell::UNLOCK_PATH);
    let first_page = match ctx.page {
        Page::Unlock => &unlock_page,
        // Books a problem in `ledgeline.toml` kept shut open on that page.
        Page::Books if ctx.state.unopened().is_some() => &settings_page,
        Page::Books => &home,
    };
    let webview = shell::build_webview(
        &APP,
        ctx.state.app_dirs(),
        &window,
        &ctx.url,
        first_page,
        vec![
            token_init_script(&APP, &origin, &ctx.token),
            appearance_init_script(&origin, &appearance),
        ],
        open_if_external,
    )
    .map_err(|e| e.to_string())?;
    perf::stamp("webview_built");

    let recent = RecentMenu::new(menu.recent.clone(), RECENT_MENU_LIMIT, "No recent books");

    #[cfg(target_os = "linux")]
    let menu_bar = menu.menu_bar.clone();
    #[cfg(target_os = "linux")]
    let chrome_visible = std::cell::Cell::new(false);
    #[cfg(target_os = "linux")]
    let modifiers = std::cell::Cell::new(ModifiersState::empty());
    #[cfg(target_os = "linux")]
    {
        shell::disable_gtk_menu_bar_accel();
        shell::set_window_chrome_visible(&APP, &menu_bar, &window, false);
    }

    let picker_proxy = event_loop.create_proxy();
    let mut host = DesktopHost::new(
        desktop::export_sink(event_loop.create_proxy(), UserEvent::Native),
        ctx.state.app_dirs(),
    );
    let Context {
        state,
        runtime,
        watcher,
        current,
        ..
    } = ctx;
    let watcher: RefCell<Option<RecommendedWatcher>> = RefCell::new(watcher);
    let current: RefCell<PathBuf> = RefCell::new(current);
    recent.rebuild(
        &APP,
        state.app_dirs(),
        Some(&state.protected().recent(&current.borrow())),
    );
    menu.set_can_lock(state.protected().can_lock());

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        // Follow `books`, which the state holds already.
        let adopt = |books: &Arc<OpenBooks>| {
            // The old watcher first: it holds the old books.
            watcher.replace(None);
            watcher.replace(start_watcher(books, &state));
            current.replace(books.journal().to_path_buf());
            let remembered = remember(&state, books.journal());
            recent.rebuild(&APP, state.app_dirs(), Some(&remembered));
            menu.set_can_lock(state.protected().can_lock());
            eprintln!("{}: opened {}", APP.log_prefix, books.journal().display());
        };
        // Open Sample Books, and a journal from File → Open or Open Recent:
        // open the new books, swap them in (the old MBR server stops once its
        // last request ends), re-point the watcher, and reload the page. The
        // books are opened on a thread, which answers with `JournalOpened`.
        let open = |raw: &Path| {
            let (proxy, state) = (picker_proxy.clone(), state.clone());
            let (runtime, raw) = (runtime.handle().clone(), raw.to_path_buf());
            shell::open_off_the_loop(&APP, move || {
                let opened = state.protected().open_journal(&raw, |raw| {
                    open_books(&runtime, raw, state.app_dirs())
                        .map(|books| state.replace_books(books))
                });
                let opened = opened.map_err(|error| match error {
                    OpenJournalError::Protected(message) => OpenFailure::other(message),
                    OpenJournalError::Journal(failure) => failure,
                });
                let _ = proxy.send_event(UserEvent::JournalOpened(raw, opened));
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
                open(raw);
            }
        };

        let perform = |shortcut: Shortcut| -> bool {
            match shortcut {
                // The invoice editor's page; the SPA routes it.
                Shortcut::New => {
                    let _ = webview.load_url(&format!("{home}new"));
                }
                Shortcut::Open => spawn_file_picker(picker_proxy.clone()),
                // Books a problem in `ledgeline.toml` kept shut: try again
                // (it may be fixed now).
                Shortcut::Reload => match state.unopened().filter(|_| state.books().is_none()) {
                    Some(unopened) => open(&unopened.journal),
                    None => {
                        let _ = webview.load_url(&home);
                    }
                },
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

        // File → Open Sample Books: rewrite the sample folder, then open its
        // journal as File → Open would (recents, title, watcher). The sample
        // may be what is open: its watcher stops first, so nothing
        // reconciles the old books against a half-written folder.
        let open_sample = || {
            let stopped = is_in_sample(&current.borrow(), state.app_dirs())
                && watcher.replace(None).is_some();
            match write_sample_books(state.app_dirs(), &super::api::local_today()) {
                Ok(main) => open(&main),
                Err(error) => {
                    eprintln!("{}: the sample books: {error}", APP.log_prefix);
                    if stopped && let Some(books) = state.books() {
                        watcher.replace(start_watcher(&books, &state));
                    }
                    shell::show_error(
                        "Failed to open the sample books",
                        format!("Could not write the sample books:\n{error}"),
                    );
                }
            }
        };

        match event {
            Event::UserEvent(UserEvent::Menu(menu_event)) => {
                if menu_event.id == *items.settings.id() {
                    let _ = webview.load_url(&settings_page);
                } else if menu_event.id == *items.open_sample.id() {
                    open_sample();
                } else if menu_event.id == *items.open_timer.id() {
                    let state = state.clone();
                    // Detached: it reports its own failure.
                    runtime.spawn_blocking(move || open_timer_from_menu(&state));
                } else if let Some(shortcut) = menu.shortcut_for(&menu_event.id) {
                    if perform(shortcut) {
                        #[cfg(target_os = "linux")]
                        shell::stop_web_process(&webview);
                        *control_flow = ControlFlow::Exit;
                    }
                } else if let Some(url) = menu.help_url_for(&menu_event.id) {
                    shell::open_in_browser(&APP, url);
                } else if let Some(path) = recent.picked(&menu_event.id) {
                    open_picked(&path);
                }
            }
            Event::UserEvent(UserEvent::JournalPicked(path)) => open_picked(&path),
            Event::UserEvent(UserEvent::JournalOpened(_, Ok(()))) => {
                // Not if they were locked in the meantime.
                if let Some(books) = state.books() {
                    adopt(&books);
                    let _ = webview.load_url(&home);
                }
            }
            Event::UserEvent(UserEvent::JournalOpened(raw, Err(error))) => {
                eprintln!(
                    "{}: could not open {}: {error}",
                    APP.log_prefix,
                    raw.display()
                );
                match error.in_settings {
                    // The Settings page says what is wrong in `ledgeline.toml`;
                    // Reload tries again once it is fixed.
                    Some(problem) => {
                        watcher.replace(None);
                        state.set_unopened(Unopened {
                            journal: raw,
                            problem,
                        });
                        let _ = webview.load_url(&settings_page);
                    }
                    None => show_open_error(&raw, &error.message),
                }
            }
            Event::UserEvent(UserEvent::ProtectedAsked(file, page)) => match page {
                Ok(Page::Books) if state.unopened().is_some() => {
                    let _ = webview.load_url(&settings_page);
                }
                Ok(Page::Books) => {
                    let _ = webview.load_url(&home);
                }
                Ok(Page::Unlock) => {
                    let _ = webview.load_url(&unlock_page);
                }
                Err(message) => shell::show_protected_error(&APP, &file, &message),
            },
            // The page that asked goes where it belongs by itself.
            Event::UserEvent(UserEvent::Books(event)) => match event {
                BooksEvent::Opened(_) => match state.books() {
                    Some(books) => adopt(&books),
                    // Their `ledgeline.toml` has a problem.
                    None => {
                        watcher.replace(None);
                        let _ = webview.load_url(&settings_page);
                    }
                },
                BooksEvent::Closed => {
                    watcher.replace(None);
                    current.replace(PathBuf::new());
                    recent.rebuild(&APP, state.app_dirs(), None);
                    menu.set_can_lock(false);
                }
                BooksEvent::Changed => menu.set_can_lock(state.protected().can_lock()),
                BooksEvent::OpenOther => spawn_file_picker(picker_proxy.clone()),
            },
            Event::UserEvent(UserEvent::Native(event)) => host.handle(target, event, Some(&window)),
            // A document launch (Finder, `open -a`): macOS sends it as an
            // event, never in argv.
            Event::Opened { urls } => {
                if let Some(path) = shell::first_file_path(&urls) {
                    let already =
                        path.canonicalize().unwrap_or_else(|_| path.clone()) == *current.borrow();
                    if !already {
                        open_picked(&path);
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::ModifiersChanged(state),
                ..
            } => modifiers.set(state),
            // Linux: act on release, match the logical key (see Ledgeline's
            // gui.rs for why both were measured, not guessed).
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::KeyboardInput { event: key, .. },
                ..
            } if key.state == ElementState::Released => {
                let ctrl_only = modifiers.get().control_key()
                    && !modifiers.get().alt_key()
                    && !modifiers.get().super_key();
                if key.logical_key == Key::F10 {
                    let visible = !chrome_visible.get();
                    shell::set_window_chrome_visible(&APP, &menu_bar, &window, visible);
                    chrome_visible.set(visible);
                } else if !chrome_visible.get()
                    && ctrl_only
                    && key.logical_key == Key::Character(",")
                {
                    // The menu's accelerator is dead with the bar hidden.
                    let _ = webview.load_url(&settings_page);
                } else if !chrome_visible.get()
                    && let Some(shortcut) =
                        shell::linux_shortcut_for(&key.logical_key, modifiers.get())
                    && perform(shortcut)
                {
                    shell::stop_web_process(&webview);
                    *control_flow = ControlFlow::Exit;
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
            Event::LoopDestroyed => shell::run_quit_steps(
                &APP,
                vec![shell::QuitStep::new(
                    "remove temporary PDFs",
                    crate::pdf::remove_temp_pdfs,
                )],
            ),
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use ledgeline_core::sample_books::{MAIN_FILE, MARKER, SampleError};
    use ledgeline_shell::{AppDirs, recents};

    use super::{
        OPEN_SAMPLE_ID, OPEN_TIMER_ID, SETTINGS_ID, WINDOW_ICON, external_url, is_in_sample,
        item_placement, open_books, remember, write_sample_books,
    };
    use crate::app::AppState;

    /// The ids the shell's own File, View and Open Recent items use.
    const SHELL_IDS: [&str; 9] = [
        "new",
        "open",
        "quit",
        "reload",
        "back",
        "forward",
        "zoom-in",
        "zoom-out",
        "actual-size",
    ];

    #[test]
    fn open_sample_books_is_in_file_on_every_platform() {
        let (app_menu, file) = item_placement(true, false);
        assert_eq!(app_menu, [SETTINGS_ID]);
        assert_eq!(file, [OPEN_SAMPLE_ID]);
        let (app_menu, file) = item_placement(false, false);
        assert!(app_menu.is_empty());
        assert_eq!(file, [OPEN_SAMPLE_ID, SETTINGS_ID]);
        for id in [OPEN_SAMPLE_ID, SETTINGS_ID, OPEN_TIMER_ID] {
            assert!(!SHELL_IDS.contains(&id), "{id}");
            assert!(!id.starts_with("recent-"), "{id}");
        }
    }

    #[test]
    fn open_menu_bar_timer_follows_settings_on_a_mac_with_the_timer() {
        let (app_menu, file) = item_placement(true, true);
        assert_eq!(app_menu, [SETTINGS_ID, OPEN_TIMER_ID]);
        assert_eq!(file, [OPEN_SAMPLE_ID]);
        // Without the Timer, or off macOS: nowhere.
        for (macos, timer) in [(true, false), (false, true), (false, false)] {
            let (app_menu, file) = item_placement(macos, timer);
            assert!(
                !app_menu.contains(&OPEN_TIMER_ID) && !file.contains(&OPEN_TIMER_ID),
                "macos {macos}, timer {timer}"
            );
        }
    }

    #[test]
    fn open_sample_writes_the_shared_folder_and_opens_books_journal() {
        let root = tempfile::TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(root.path());
        let main = write_sample_books(&dirs, "2026-12-01").expect("the sample");
        let folder = dirs.sample_books_dir();
        assert_eq!(main, folder.join(MAIN_FILE));
        assert!(main.is_file());
        assert!(folder.join(MARKER).is_file());
        assert!(folder.join("invoices").is_dir());

        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let books = open_books(runtime.handle(), &main, &dirs).expect("the sample opens");
        let state = AppState::new(Some(Arc::clone(&books)), dirs.clone());
        remember(&state, books.journal());
        let canonical = main.canonicalize().expect("canonical");
        assert_eq!(books.journal(), canonical);
        assert!(is_in_sample(books.journal(), &dirs));
        // Recorded in the shared recent list, as Ledgeline records its sample.
        assert_eq!(recents::most_recent(&dirs), Some(canonical));

        // Opening it again replaces the earlier sample, even while open.
        let again = write_sample_books(&dirs, "2026-12-01").expect("rewritten");
        assert_eq!(again, main);
        drop(books);
    }

    #[test]
    fn open_sample_never_overwrites_books_that_are_not_the_sample() {
        let root = tempfile::TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(root.path());
        let folder = dirs.sample_books_dir();
        std::fs::create_dir_all(&folder).expect("folder");
        let real = "2026-11-02 Rent\n    expenses:rent  $1,000\n    assets:checking\n";
        std::fs::write(folder.join(MAIN_FILE), real).expect("real books");

        let refused = write_sample_books(&dirs, "2026-12-01");
        assert!(
            matches!(refused, Err(SampleError::NotASample)),
            "{refused:?}"
        );
        assert_eq!(
            std::fs::read_to_string(folder.join(MAIN_FILE)).expect("still there"),
            real
        );
        assert!(!folder.join(MARKER).exists());
    }

    #[test]
    fn open_sample_refuses_a_date_that_is_not_one() {
        let root = tempfile::TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(root.path());
        assert!(matches!(
            write_sample_books(&dirs, "December"),
            Err(SampleError::BadDate(_))
        ));
        assert!(!dirs.sample_books_dir().join(MAIN_FILE).exists());
    }

    #[test]
    fn only_a_journal_inside_the_sample_folder_is_the_sample() {
        let root = tempfile::TempDir::new().expect("temp dir");
        let dirs = AppDirs::under(root.path());
        let main = write_sample_books(&dirs, "2026-12-01").expect("the sample");
        let canonical = main.canonicalize().expect("canonical");
        assert!(is_in_sample(&canonical, &dirs));
        assert!(!is_in_sample(&root.path().join("books.journal"), &dirs));
        // No books open.
        assert!(!is_in_sample(Path::new(""), &dirs));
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
    fn help_links_are_plain_https() {
        for link in super::HELP.iter().flat_map(|group| group.iter()) {
            let url = ledgeline_shell::gui::plain_https(link.url)
                .unwrap_or_else(|| panic!("{} is not plain https", link.url));
            assert_eq!(url.as_str(), link.url, "{} re-serializes", link.label);
        }
    }

    #[test]
    fn plain_https_and_mailto_links_go_to_the_default_apps() {
        for (link, opened) in [
            (
                "https://zmre.github.io/ledgeline/invoicer/",
                "https://zmre.github.io/ledgeline/invoicer/",
            ),
            ("https://example.com", "https://example.com/"),
            (
                "mailto:ap@example.com?subject=Invoice 108&body=Hi",
                "mailto:ap@example.com?subject=Invoice%20108&body=Hi",
            ),
            ("tel:+15551234567", "tel:+15551234567"),
            ("tel:3035550142,12", "tel:3035550142,12"),
        ] {
            assert_eq!(external_url(link).as_deref(), Some(opened), "{link}");
        }
    }

    #[test]
    fn other_links_stay_blocked() {
        for refused in [
            "http://example.com/",
            "https://example.com:8443/",
            "https://user@example.com/",
            "https://user:secret@example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<p>hi</p>",
            "tel:",
            "tel:+",
            "tel:12",
            "tel:+1 555 0100",
            "tel:555-0100",
            "tel:+1555;phone-context=x",
            "tel:call me",
            "mailto:",
            "mailto:?subject=hi",
            "not a url",
        ] {
            assert_eq!(external_url(refused), None, "{refused}");
        }
    }
}
