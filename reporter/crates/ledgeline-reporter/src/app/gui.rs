//! The desktop window (`gui`): the shell's boot pieces strung together
//! around Reporter's state, in the invoicer's order:
//!
//! 1. Open the folder (the positional folder, journal or protected file, else the most
//!    recent books' folder from the shared recents, else none).
//! 2. [`shell::spawn_server`]: the server on `127.0.0.1:0`.
//! 3. Menus, window, webview at `/app/` with the token and the shared theme
//!    and scale handed over by initialization script.
//! 4. The event loop: File → Open Folder… / Open Recent swap the folder (MBR
//!    server and watcher included) without restarting the server; PDF
//!    exports run on it ([`super::desktop`]). Menu items for app actions
//!    (Export, Settings) are dispatched into the SPA as
//!    a `ledgeline-reporter:action` event, so the keymap's one registration
//!    of each action is what runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_shell::AppDirs;
use ledgeline_shell::gui::{
    self as shell, AppMenu, HelpLink, MenuSpec, RecentMenu, Shortcut, appearance_init_script, perf,
};
use ledgeline_shell::locked_books::{BooksEvent, BooksHost as _, Launch, Page, is_protected_file};
use ledgeline_shell::security::token_init_script;
use ledgeline_shell::update_check::UpdateChecker;
use muda::accelerator::{Accelerator, Code};
use muda::{IsMenuItem, MenuEvent, MenuItem};
#[cfg(target_os = "linux")]
use tao::{
    event::ElementState,
    keyboard::{Key, ModifiersState},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopProxy},
};

use super::desktop::{self, DesktopHost, LoopNative, NativeEvent};
use super::folder::Target;
use super::native::Native;
use super::serve::{plan_security, protected_books_of};
use super::vault::is_markdown;
use super::{APP, AppState, SPA_BASE, prefs, router};
use crate::AppCli;

/// Reporter's window icon (Windows and Linux), cut from
/// `assets/reporter/ledgeline-reporter{,-small}.png` by
/// `scripts/gen-icons.sh`. Beside the source because only `src/` is
/// published with the crate.
const WINDOW_ICON: shell::WindowIcon = shell::WindowIcon {
    large: include_bytes!("window-icon.png"),
    small: include_bytes!("window-icon-small.png"),
};

/// How many recent books File → Open Recent shows.
const RECENT_MENU_LIMIT: usize = 5;

/// Events from other threads (the menu handler, the folder picker).
enum UserEvent {
    Menu(MenuEvent),
    Picked(PathBuf),
    /// The folder somebody picked is open, or why it isn't.
    Opened(PathBuf, Result<(), String>),
    Native(NativeEvent),
    /// Books in a protected file were opened or locked, by the unlock page
    /// or a menu.
    Books(BooksEvent),
    /// A protected file somebody picked: which page to show for it, or why it
    /// couldn't be opened.
    ProtectedAsked(PathBuf, Result<Page, String>),
}

/// GUI entry point.
pub(crate) fn run(args: &AppCli, app_dirs: AppDirs) -> Result<(), String> {
    perf::start();
    let (process_token, security_plan) = plan_security(args)?;
    let event_loop = shell::build_event_loop::<UserEvent>();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("building the async runtime: {e}"))?;
    let native: Arc<dyn Native> = Arc::new(LoopNative::new(
        event_loop.create_proxy(),
        UserEvent::Native,
        desktop::capabilities(true),
    ));
    let launch = Launch::new(args.path.clone(), &app_dirs);
    let protected = protected_books_of(&security_plan, &app_dirs);
    let state = AppState::new(app_dirs, Some(native), true)
        .with_update_checker(UpdateChecker::for_this_install(env!("CARGO_PKG_VERSION")))
        .with_protected_books(protected, runtime.handle().clone());
    let books_proxy = event_loop.create_proxy();
    state.protected().listen(move |event| {
        let _ = books_proxy.send_event(UserEvent::Books(event));
    });
    let page = match &launch {
        Launch::Journal(path) => {
            let _entered = runtime.enter();
            match Target::of(path).and_then(|target| state.open(&target)) {
                Ok(folder) => {
                    if let Some(report) = &args.report {
                        state.reopen_at(&folder, report);
                    }
                }
                Err(error) => show_open_error(path, &error),
            }
            Page::Books
        }
        _ => state
            .protected()
            .begin(&state, &launch)
            .unwrap_or_else(|message| {
                if let Launch::Protected(file) = &launch {
                    shell::show_protected_error(&APP, file, &message);
                }
                Page::Books
            }),
    };
    state.protected().lock_abandoned();
    perf::stamp("folder_opened");
    // The auto sync loop, and what an earlier run's left in the temp folder.
    #[cfg(feature = "sync")]
    {
        super::sync::sweep_abandoned(&state);
        super::sync::spawn(&state, runtime.handle());
    }
    // One check for a newer release, only when the user said yes
    // (`checkForUpdates = "on"`) and this isn't a nix install.
    let _update_check = runtime.spawn(super::update::run_at_startup(state.clone()));

    let host = args.host.clone();
    let port = args.port.unwrap_or(0);
    let server_state = state.clone();
    let token = process_token.token.clone();
    let extra = args.allow_origin.clone();
    let port_rx = shell::spawn_server(&APP, &runtime, &host, port, move |bound| {
        security_plan
            .build(bound)
            .map(|security| router(server_state, security, token, bound, extra))
            .map_err(|error| error.to_string())
    });
    let bound = runtime
        .block_on(port_rx)
        .ok()
        .flatten()
        .ok_or("the in-process server did not report a bound port")?;
    let url = format!("http://{host}:{bound}/");
    run_event_loop(
        event_loop,
        Context {
            url,
            token: process_token.token,
            state,
            runtime,
            page,
        },
    )
}

/// Everything the event loop owns.
struct Context {
    url: String,
    token: ledgeline_shell::security::AccessToken,
    state: AppState,
    runtime: tokio::runtime::Runtime,
    /// The page the window opens on.
    page: Page,
}

/// A link the window may hand to the browser: plain https only (a report's
/// own links).
fn open_if_external(candidate: &str) -> bool {
    shell::plain_https(candidate)
        .map(|url| shell::open_in_browser(&APP, url.as_str()))
        .is_some()
}

/// The folder picker, on its own thread (it blocks).
fn spawn_folder_picker(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        if let Some(path) = desktop::pick_books() {
            let _ = proxy.send_event(UserEvent::Picked(path));
        }
    });
}

fn show_open_error(path: &Path, error: &str) {
    shell::show_error(
        "Failed to open the folder",
        format!("Could not open {}:\n{error}", path.display()),
    );
}

/// The app's own menu items: each dispatches one SPA action. (Open in
/// Ledgeline is gone for now.)
const ACTIONS: [(&str, &str, &str); 4] = [
    ("settings", "&Settings…", "settings"),
    ("export-pdf", "Export as &PDF…", "export-pdf"),
    ("export-xlsx", "Export as &Excel…", "export-xlsx"),
    ("open-sample", "Open &Sample…", "open-sample"),
];

/// File → New, the shell's own item (⌘N, as in the page): the New report
/// dialog.
const NEW_LABEL: &str = "&New Report…";
const NEW_ACTION: &str = "new-report";

/// The script that runs SPA action `action` (one of [`ACTIONS`]' names or [`NEW_ACTION`],
/// never anything a request named).
fn action_script(action: &str) -> String {
    format!(
        "window.dispatchEvent(new CustomEvent(\"ledgeline-reporter:action\", {{detail: \"{action}\"}}));"
    )
}

/// Help → the docs and the project.
const HELP: [&[HelpLink]; 2] = [
    &[HelpLink {
        label: "Ledgeline Manual",
        url: "https://zmre.github.io/ledgeline/",
    }],
    &[
        HelpLink {
            label: "Release Notes",
            url: "https://github.com/zmre/ledgeline/releases",
        },
        HelpLink {
            label: "Report an Issue",
            url: "https://github.com/zmre/ledgeline/issues",
        },
    ],
];

/// The menus and the app's items.
fn build_menu() -> (AppMenu, Vec<MenuItem>) {
    let items: Vec<MenuItem> = ACTIONS
        .iter()
        .map(|(id, label, _)| {
            let accelerator = match *id {
                "settings" => Some(Accelerator::new(shell::COMMAND_MODIFIER, Code::Comma)),
                "export-pdf" => Some(Accelerator::new(shell::COMMAND_MODIFIER, Code::KeyE)),
                _ => None,
            };
            MenuItem::with_id(*id, *label, true, accelerator)
        })
        .collect();
    let by_id = |id: &str| -> &dyn IsMenuItem {
        items
            .iter()
            .find(|item| item.id().as_ref() == id)
            .map_or(&items[0] as &dyn IsMenuItem, |item| item as &dyn IsMenuItem)
    };
    let file: Vec<&dyn IsMenuItem> = if cfg!(target_os = "macos") {
        ["open-sample", "export-pdf", "export-xlsx"]
            .into_iter()
            .map(by_id)
            .collect()
    } else {
        ["open-sample", "export-pdf", "export-xlsx", "settings"]
            .into_iter()
            .map(by_id)
            .collect()
    };
    let app_menu: Vec<&dyn IsMenuItem> = if cfg!(target_os = "macos") {
        vec![by_id("settings")]
    } else {
        Vec::new()
    };
    let menu = AppMenu::build(
        &APP,
        &MenuSpec {
            version: env!("CARGO_PKG_VERSION"),
            new_label: NEW_LABEL,
            open_label: "&Open Folder…",
            app_menu_items: &app_menu,
            after_recent: &file,
            help: &HELP,
        },
    );
    (menu, items)
}

/// Have the menus follow what is open now.
fn show_open(state: &AppState, recent: &RecentMenu, menu: &AppMenu) {
    let current = state
        .folder()
        .and_then(|folder| folder.journal().map(|path| state.protected().recent(path)));
    recent.rebuild(&APP, state.app_dirs(), current.as_deref());
    menu.set_can_lock(state.protected().can_lock());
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
    let (menu, items) = build_menu();
    let window = shell::build_window(&APP, &event_loop, &menu.menu_bar, &WINDOW_ICON)
        .map_err(|e| e.to_string())?;
    perf::stamp("window_built");

    let appearance = prefs::boot_appearance(&ctx.state);
    let origin = shell::webview_origin(&ctx.url).map_err(|e| e.to_string())?;
    let home = format!("{}{}/", ctx.url, SPA_BASE.trim_start_matches('/'));
    let unlock_page = format!("{home}{}", shell::UNLOCK_PATH);
    let first_page = match ctx.page {
        Page::Unlock => &unlock_page,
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
    let Context { state, runtime, .. } = ctx;
    show_open(&state, &recent, &menu);

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        // File → Open Folder… and Open Recent: open, swap in, reload, at `report` if
        // there is one. It is opened on a thread, which answers with `Opened`.
        let open_at = |raw: &Path, report: Option<&Path>| {
            let (proxy, state) = (picker_proxy.clone(), state.clone());
            let (runtime, raw) = (runtime.handle().clone(), raw.to_path_buf());
            let report = report.map(Path::to_path_buf);
            shell::open_off_the_loop(&APP, move || {
                let _entered = runtime.enter();
                let opened =
                    Target::of(&raw)
                        .and_then(|target| state.open(&target))
                        .map(|folder| {
                            if let Some(report) = &report {
                                state.reopen_at(&folder, report);
                            }
                        });
                let _ = proxy.send_event(UserEvent::Opened(raw, opened));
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
                open_at(raw, None);
            }
        };

        let perform = |shortcut: Shortcut| -> bool {
            match shortcut {
                Shortcut::New => {
                    let _ = webview.evaluate_script(&action_script(NEW_ACTION));
                }
                Shortcut::Open => spawn_folder_picker(picker_proxy.clone()),
                Shortcut::Reload => {
                    let _ = webview.load_url(&home);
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
            Event::UserEvent(UserEvent::Menu(menu_event)) => {
                if let Some((_, _, action)) = ACTIONS
                    .iter()
                    .find(|(id, _, _)| menu_event.id.as_ref() == *id)
                {
                    let _ = webview.evaluate_script(&action_script(action));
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
                let _ = &items;
            }
            Event::UserEvent(UserEvent::Picked(path)) => open_picked(&path),
            Event::UserEvent(UserEvent::Opened(_, Ok(()))) => {
                show_open(&state, &recent, &menu);
                // Not if they were locked in the meantime.
                if state.has_books() {
                    let _ = webview.load_url(&home);
                }
            }
            Event::UserEvent(UserEvent::Opened(raw, Err(error))) => {
                eprintln!(
                    "{}: could not open {}: {error}",
                    APP.log_prefix,
                    raw.display()
                );
                show_open_error(&raw, &error);
            }
            Event::UserEvent(UserEvent::ProtectedAsked(file, page)) => match page {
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
                BooksEvent::Opened(main) => {
                    state.remember(&main);
                    show_open(&state, &recent, &menu);
                }
                BooksEvent::Closed | BooksEvent::Changed => show_open(&state, &recent, &menu),
                BooksEvent::OpenOther => spawn_folder_picker(picker_proxy.clone()),
            },
            Event::UserEvent(UserEvent::Native(event)) => host.handle(target, event),
            // A document launch (Finder, `open -a`, Ledgeline's "Open in
            // Ledgeline Reporter"): macOS sends it as an event. Ledgeline
            // sends a report along with the books it is in.
            Event::Opened { urls } => {
                let (reports, books): (Vec<PathBuf>, Vec<PathBuf>) = urls
                    .iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .partition(|path| path.to_str().is_some_and(is_markdown));
                let report = reports.first().map(PathBuf::as_path);
                match books.first() {
                    Some(file) if is_protected_file(file) => open_picked(file),
                    books => {
                        if let Some(path) = books.map(PathBuf::as_path).or(report) {
                            open_at(path, report);
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::ModifiersChanged(mods),
                ..
            } => modifiers.set(mods),
            #[cfg(target_os = "linux")]
            Event::WindowEvent {
                event: WindowEvent::KeyboardInput { event: key, .. },
                ..
            } if key.state == ElementState::Released => {
                if key.logical_key == Key::F10 {
                    let visible = !chrome_visible.get();
                    shell::set_window_chrome_visible(&APP, &menu_bar, &window, visible);
                    chrome_visible.set(visible);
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
            Event::LoopDestroyed => shell::run_quit_steps(&APP, quit_steps(&state)),
            _ => {}
        }
    });
}

/// What Reporter puts away as it quits.
fn quit_steps(state: &AppState) -> Vec<shell::QuitStep> {
    #[cfg(feature = "sync")]
    {
        let state = state.clone();
        vec![shell::QuitStep::new(
            "remove staged statements",
            move || {
                state.sync().close_staging();
            },
        )]
    }
    #[cfg(not(feature = "sync"))]
    {
        let _ = state;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{ACTIONS, NEW_ACTION, action_script};

    /// The menu's items name SPA actions with plain ids: no quote or
    /// backslash can reach the script.
    #[test]
    fn menu_actions_are_plain_ids() {
        for (id, _, action) in ACTIONS.into_iter().chain([("new-report", "", NEW_ACTION)]) {
            assert!(
                action.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "{action}"
            );
            assert!(!["new", "open", "quit", "reload"].contains(&id), "{id}");
            assert!(action_script(action).contains(&format!("detail: \"{action}\"")));
        }
    }
}
