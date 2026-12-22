//! Ledgeline Timer: the macOS menu bar timer that ships inside the
//! Invoicer's bundle, at `Contents/Library/LoginItems/Ledgeline Timer.app`.
//! It is an app of its own, with its own settings (`[timer]` in
//! `ui-prefs.toml`); the Invoicer only opens it: from the tracker's
//! first-use card, from Settings and from the app menu's Open Menu Bar
//! Timer, and as its window starts.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/timer` | `{"available": bool}`: whether this process can open the Timer |
//! | `POST /api/timer/open` | `{"books": "<main journal>" \| null}`: gives the Timer the open books if it has none yet, then opens it with its panel showing, and answers an unanswered `menuBarTimer` `on` |
//!
//! The Timer is available only in the macOS desktop window, and only while
//! its bundle is there. Never under `--server` (a browser), in the iOS app,
//! in tests or on Windows and Linux: the window installs it
//! ([`TimerHelper::for_this_install`]), and every other process keeps
//! [`TimerHelper::unavailable`]. `LEDGELINE_TIMER_APP` points the window at
//! another `.app` instead (a development build).
//!
//! The Timer is opened by its path with `/usr/bin/open`. Never by bundle id,
//! which Launch Services may not know for a nested app before its first
//! run, and never by running its binary, which macOS would then count as
//! part of the Invoicer. The bundle id ([`BUNDLE_ID`]) only tells whether
//! it is running.
//!
//! It opens one of two ways ([`Opening`]):
//!
//! - [`Opening::Show`], when asked for (the route, the app menu's item): it
//!   comes forward with its panel showing. A running Timer opens its panel
//!   on the reopen `open` sends it; a fresh one is passed [`OPEN_PANEL_ARG`]
//!   and opens it once its status item has a place on screen.
//! - [`Opening::Background`], as the window starts ([`start_on_launch`]):
//!   `open -g`, behind the window and with no panel (except the welcome of
//!   its first launch ever). Only while `menuBarTimer` in `ui-prefs.toml`
//!   is `on` (a books folder's `ledgeline.toml` never chooses it), the
//!   Timer is available, and no app with its bundle id is running. A
//!   failure is logged, nothing more.
//!
//! Opening it sets `timer.books` to the open books' main journal (absolute)
//! when it is unset. The value lives in `ui-prefs.toml` only, never in a
//! books folder's `ledgeline.toml`, because the Timer reads it from there.
//! Once set it is the Timer's own: opening it again from other books leaves
//! it alone. With no books open, the Timer opens without books and asks for
//! them itself.
//!
//! The open answers `409` `timer-unavailable` when the Timer isn't available
//! here, and `500` when `open` fails.

// Only the macOS window (and the tests) ever makes a Timer that can open:
// elsewhere the launcher and the bundle's path are never built.
#![cfg_attr(
    not(any(
        all(target_os = "macos", feature = "gui", not(feature = "mobile")),
        test
    )),
    allow(dead_code)
)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use invoicer_core::prefs::{MenuBarTimer, menu_bar_timer};
use ledgeline_core::ui_prefs::Patch;
use ledgeline_shell::app_dirs::{CONFIG_DIR_ENV, DATA_DIR_ENV};
use serde_json::json;

use super::api::{ApiError, ApiResult, blocking};
use super::{AppState, prefs};

/// The environment variable that points the window at another Timer bundle
/// (an absolute path to a `.app`), for development builds.
#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
const APP_ENV: &str = "LEDGELINE_TIMER_APP";

/// The Timer's bundle name, inside the Invoicer's `Contents/Library/LoginItems`.
const BUNDLE_NAME: &str = "Ledgeline Timer.app";

/// The Timer's bundle id, its `CFBundleIdentifier` in
/// `apple/timer/Info.plist.in`: what [`Launcher::running`] looks for.
#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
const BUNDLE_ID: &str = "com.zmre.ledgeline.invoicer.timer";

/// The argument a fresh Timer opens its panel for
/// (`apple/timer/Sources/AppDelegate.swift`). A running one never sees it:
/// `open` reopens it instead, and the reopen opens the panel.
const OPEN_PANEL_ARG: &str = "--open-panel";

/// The routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/timer", get(status))
        .route("/api/timer/open", post(open))
}

/// How the Timer is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opening {
    /// Asked for (the route, the app menu's item): forward, with its panel
    /// showing, running or not.
    Show,
    /// The window's start ([`start_on_launch`]): behind the window, with no
    /// panel. Only for a Timer that isn't running: `open` would reopen a
    /// running one, and the reopen opens its panel.
    Background,
}

/// Opens Ledgeline Timer, and tells whether it is running. The window's
/// runs `/usr/bin/open`; the tests pass a fake, so they never launch
/// anything.
pub(crate) trait Launcher: Send + Sync {
    /// Open the app bundle at `app`, an absolute path to a `.app`, as
    /// `opening` says.
    ///
    /// # Errors
    /// A sentence for the user when it didn't open.
    fn open(&self, app: &Path, opening: Opening) -> Result<(), String>;

    /// Whether an app with the Timer's bundle id is running, from whatever
    /// path. Safe off the main thread.
    fn running(&self) -> bool;
}

/// Whether, and how, this process opens Ledgeline Timer.
pub(crate) struct TimerHelper {
    install: Option<Install>,
}

/// Where the Timer's bundle should be, and what opens it.
struct Install {
    app: PathBuf,
    launcher: Arc<dyn Launcher>,
}

impl TimerHelper {
    /// No Timer: every process but the macOS window.
    pub(crate) fn unavailable() -> Self {
        Self { install: None }
    }

    /// The Timer at `app`, opened by `launcher`. Available while `app` is a
    /// folder (a bundle).
    pub(crate) fn new(app: PathBuf, launcher: Arc<dyn Launcher>) -> Self {
        Self {
            install: Some(Install { app, launcher }),
        }
    }

    /// The macOS window's Timer: the bundle nested in this app's own
    /// (`LEDGELINE_TIMER_APP` instead, when set), opened with `/usr/bin/open`.
    /// Unavailable when this binary isn't inside an app bundle (a plain
    /// `cargo run`) and no override is set.
    #[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
    pub(crate) fn for_this_install() -> Self {
        let app = match std::env::var_os(APP_ENV).filter(|value| !value.is_empty()) {
            Some(value) => match override_app(Path::new(&value)) {
                Ok(app) => Some(app),
                Err(why) => {
                    eprintln!("{}: {APP_ENV} is ignored: {why}", super::APP.log_prefix);
                    None
                }
            },
            None => std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .ok()
                .and_then(|exe| nested_app(&exe)),
        };
        app.map_or_else(Self::unavailable, |app| {
            Self::new(app, Arc::new(OpenCommand))
        })
    }

    /// The bundle and its launcher, if the bundle is there now.
    fn ready(&self) -> Option<(&Path, &dyn Launcher)> {
        self.install
            .as_ref()
            .filter(|install| install.app.is_dir())
            .map(|install| (install.app.as_path(), &*install.launcher))
    }

    /// Whether the Timer can be opened now. Looks at the disk.
    pub(crate) fn available(&self) -> bool {
        self.ready().is_some()
    }
}

/// The Timer nested in the bundle whose binary is `exe` (canonical):
/// `…/Contents/MacOS/<binary>` → `…/Contents/Library/LoginItems/Ledgeline
/// Timer.app`. None when `exe` isn't in an app bundle's `Contents/MacOS`.
fn nested_app(exe: &Path) -> Option<PathBuf> {
    let macos = exe
        .parent()
        .filter(|dir| dir.file_name() == Some("MacOS".as_ref()))?;
    let contents = macos
        .parent()
        .filter(|dir| dir.file_name() == Some("Contents".as_ref()))?;
    Some(
        contents
            .join("Library")
            .join("LoginItems")
            .join(BUNDLE_NAME),
    )
}

/// `LEDGELINE_TIMER_APP`'s bundle: an absolute path to a `.app`.
///
/// # Errors
/// Why the value isn't one.
fn override_app(value: &Path) -> Result<PathBuf, String> {
    if !value.is_absolute() {
        return Err(format!("{} is not an absolute path", value.display()));
    }
    if value.extension() != Some("app".as_ref()) {
        return Err(format!("{} is not a .app bundle", value.display()));
    }
    Ok(value.to_path_buf())
}

/// `/usr/bin/open <bundle>` ([`open_args`]): Launch Services starts the
/// Timer, or reopens the running one, and `open` returns once it has handed
/// it over. And Launch Services' list of running apps, by bundle id.
#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
struct OpenCommand;

#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
impl Launcher for OpenCommand {
    fn open(&self, app: &Path, opening: Opening) -> Result<(), String> {
        let output = std::process::Command::new("/usr/bin/open")
            .args(open_args(app, opening, |name| std::env::var_os(name)))
            .output()
            .map_err(|e| format!("couldn't open Ledgeline Timer: {e}"))?;
        if output.status.success() {
            return Ok(());
        }
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if why.is_empty() {
            "Ledgeline Timer didn't open".to_string()
        } else {
            format!("Ledgeline Timer didn't open: {why}")
        })
    }

    /// `NSRunningApplication`, which is thread safe (objc2 marks it `Send`
    /// and `Sync` and asks no `MainThreadMarker` for the lookup), in a pool
    /// of its own: off the main thread nothing else drains one.
    fn running(&self) -> bool {
        use objc2_app_kit::NSRunningApplication;
        use objc2_foundation::NSString;
        objc2::rc::autoreleasepool(|_| {
            !NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
                BUNDLE_ID,
            ))
            .is_empty()
        })
    }
}

/// `/usr/bin/open`'s arguments for the bundle at `app`, opened as `opening`
/// says, with [`env_args`] (`lookup`, the environment): `-g` (stay behind)
/// for [`Opening::Background`], [`OPEN_PANEL_ARG`] after `--args` for
/// [`Opening::Show`].
fn open_args(
    app: &Path,
    opening: Opening,
    lookup: impl Fn(&str) -> Option<OsString>,
) -> Vec<OsString> {
    let (before, after): (&[&str], &[&str]) = match opening {
        Opening::Show => (&[], &["--args", OPEN_PANEL_ARG]),
        Opening::Background => (&["-g"], &[]),
    };
    before
        .iter()
        .map(OsString::from)
        .chain(env_args(lookup))
        .chain([app.as_os_str().to_os_string()])
        .chain(after.iter().map(OsString::from))
        .collect()
}

/// `open`'s `--env NAME=value` for each of the config and data folder
/// overrides set here (`lookup`, the environment): Launch Services starts
/// the Timer with its own environment, and without them it would read other
/// settings and last stops than the Invoicer that opened it. A Timer already
/// running keeps its own.
fn env_args(lookup: impl Fn(&str) -> Option<OsString>) -> Vec<OsString> {
    [CONFIG_DIR_ENV, DATA_DIR_ENV]
        .into_iter()
        .filter_map(|name| {
            let value = lookup(name).filter(|value| !value.is_empty())?;
            let mut pair = OsString::from(name);
            pair.push("=");
            pair.push(value);
            Some([OsString::from("--env"), pair])
        })
        .flatten()
        .collect()
}

/// `GET /api/timer`.
async fn status(State(state): State<AppState>) -> ApiResult {
    blocking(StatusCode::OK, move || {
        Ok(json!({"available": state.timer().available()}))
    })
    .await
}

/// `POST /api/timer/open`.
async fn open(State(state): State<AppState>) -> ApiResult {
    blocking(StatusCode::OK, move || {
        open_timer(&state, Opening::Show).map(|books| json!({"books": books}))
    })
    .await
}

/// Open the Timer as `opening` says, after handing it the open books if it
/// has none yet ([`hand_over_books`]): the route's open, the app menu's and
/// the window's start. Opened by hand ([`Opening::Show`]), it answers an
/// unanswered "Keep the timer in the menu bar?" `on` ([`answer_on`]).
/// Answers the Timer's books. Blocks (it may save `ui-prefs.toml`, and runs
/// `open`).
///
/// # Errors
/// `409` `timer-unavailable` when the Timer isn't available here; the
/// save's error; `500` with the launcher's sentence when it didn't open.
pub(crate) fn open_timer(state: &AppState, opening: Opening) -> Result<Option<String>, ApiError> {
    let (app, launcher) = state.timer().ready().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "timer-unavailable",
            "The menu bar timer comes with the Invoicer's macOS app, and isn't available here",
        )
    })?;
    let books = hand_over_books(state)?;
    launcher.open(app, opening).map_err(ApiError::internal)?;
    if opening == Opening::Show {
        answer_on(state);
    }
    Ok(books)
}

/// A Timer opened by hand while `menuBarTimer` is unanswered (`ask` in
/// `ui-prefs.toml`, as saved: never a value the web merely failed to read)
/// answers it `on`, so the Invoicer starts it from then on; an `on` or `off`
/// stays. A failed save is logged: the Timer is open either way.
fn answer_on(state: &AppState) {
    if menu_bar_timer(prefs::current_global(state).prefs()) != MenuBarTimer::Ask {
        return;
    }
    let saved = Patch::from_json(&prefs::SCHEMA, &json!({"menuBarTimer": "on"}))
        .map_err(|error| error.to_string())
        .and_then(|patch| prefs::apply_global(state, &patch).map_err(|error| error.to_string()));
    if let Err(error) = saved {
        eprintln!(
            "{}: the menu bar timer's answer wasn't saved: {error}",
            super::APP.log_prefix
        );
    }
}

/// The window's start: start the Timer behind it ([`Opening::Background`])
/// when the answer to "Keep the timer in the menu bar?" is `on` in
/// `ui-prefs.toml` ([`prefs::current_global`]: never a books folder's
/// `ledgeline.toml`), the Timer is available, and it isn't running. A
/// failure is logged, nothing more. Blocks: the window runs it off the main
/// thread.
pub(crate) fn start_on_launch(state: &AppState) {
    let wanted = state.timer().ready().is_some_and(|(_, launcher)| {
        menu_bar_timer(prefs::current_global(state).prefs()) == MenuBarTimer::On
            && !launcher.running()
    });
    if wanted && let Err(error) = open_timer(state, Opening::Background) {
        eprintln!(
            "{}: Ledgeline Timer didn't start: {}",
            super::APP.log_prefix,
            error.message
        );
    }
}

/// The Timer's books after this open: `timer.books` as saved, or, while it
/// is unset, the open books' main journal, saved there now. None with no
/// books open, or a main journal whose path can't be saved (not UTF-8, or
/// longer than a saved path may be): the Timer then asks for its books.
fn hand_over_books(state: &AppState) -> Result<Option<String>, ApiError> {
    let books_of = |wire: &ledgeline_core::ui_prefs::WireUiPrefs| {
        invoicer_core::prefs::timer_books(wire.prefs())
    };
    if let Some(books) = books_of(&prefs::current_global(state)) {
        return Ok(Some(books));
    }
    let Some(open) = state.books() else {
        return Ok(None);
    };
    let Some(journal) = open.journal().to_str() else {
        return Ok(None);
    };
    let Ok(patch) = Patch::from_json(&prefs::SCHEMA, &json!({"timer": {"books": journal}})) else {
        return Ok(None);
    };
    Ok(books_of(&prefs::apply_global(state, &patch)?))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::{Opening, env_args, nested_app, open_args, override_app};

    #[test]
    fn the_timer_sits_in_the_bundles_login_items() {
        assert_eq!(
            nested_app(Path::new(
                "/Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer"
            )),
            Some(
                Path::new(
                    "/Applications/Ledgeline Invoicer.app/Contents/Library/LoginItems/Ledgeline Timer.app"
                )
                .to_path_buf()
            )
        );
        assert_eq!(
            nested_app(Path::new(
                "/Applications/Nix Apps/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer"
            )),
            Some(
                Path::new(
                    "/Applications/Nix Apps/Ledgeline Invoicer.app/Contents/Library/LoginItems/Ledgeline Timer.app"
                )
                .to_path_buf()
            )
        );
    }

    #[test]
    fn a_binary_outside_a_bundle_has_no_timer() {
        for exe in [
            "/Users/pat/src/ledgeline/target/debug/ledgeline-invoicer",
            "/usr/local/bin/ledgeline-invoicer",
            "/Contents/ledgeline-invoicer",
            "/MacOS/ledgeline-invoicer",
            "ledgeline-invoicer",
            "/",
        ] {
            assert_eq!(nested_app(Path::new(exe)), None, "{exe}");
        }
    }

    #[test]
    fn the_timer_opens_with_the_config_and_data_overrides_set_here() {
        let set = |name: &str| match name {
            "LEDGELINE_CONFIG_DIR" => Some(OsString::from("/tmp/e2e/config")),
            "LEDGELINE_DATA_DIR" => Some(OsString::from("/tmp/e2e/data dir")),
            _ => None,
        };
        assert_eq!(
            env_args(set),
            [
                "--env",
                "LEDGELINE_CONFIG_DIR=/tmp/e2e/config",
                "--env",
                "LEDGELINE_DATA_DIR=/tmp/e2e/data dir"
            ]
            .map(OsString::from)
            .to_vec()
        );
        // Unset or empty: the Timer's own folders.
        let config_only = |name: &str| match name {
            "LEDGELINE_CONFIG_DIR" => Some(OsString::from("/c")),
            _ => Some(OsString::new()),
        };
        assert_eq!(
            env_args(config_only),
            ["--env", "LEDGELINE_CONFIG_DIR=/c"]
                .map(OsString::from)
                .to_vec()
        );
        assert!(env_args(|_| None).is_empty());
    }

    #[test]
    fn a_shown_timer_opens_its_panel_and_a_background_one_stays_behind() {
        let app =
            "/Applications/Ledgeline Invoicer.app/Contents/Library/LoginItems/Ledgeline Timer.app";
        let config = |name: &str| (name == "LEDGELINE_CONFIG_DIR").then(|| OsString::from("/c"));
        let args = |opening, lookup: &dyn Fn(&str) -> Option<OsString>| {
            open_args(Path::new(app), opening, lookup)
                .into_iter()
                .map(|arg| arg.into_string().expect("utf-8"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(Opening::Show, &config),
            [
                "--env",
                "LEDGELINE_CONFIG_DIR=/c",
                app,
                "--args",
                "--open-panel"
            ]
        );
        assert_eq!(
            args(Opening::Background, &config),
            ["-g", "--env", "LEDGELINE_CONFIG_DIR=/c", app]
        );
        assert_eq!(
            args(Opening::Show, &|_| None),
            [app, "--args", "--open-panel"]
        );
        assert_eq!(args(Opening::Background, &|_| None), ["-g", app]);
    }

    #[test]
    fn the_override_is_an_absolute_app_path() {
        // Absolute on every platform (`/tmp/…` isn't on Windows).
        let build = std::env::temp_dir().join("build");
        let app = build.join("Ledgeline Timer.app");
        assert_eq!(override_app(&app), Ok(app.clone()));
        for bad in [
            Path::new("build/Ledgeline Timer.app").to_path_buf(),
            build.join("ledgeline-timer"),
            app.join("Contents/MacOS/ledgeline-timer"),
        ] {
            assert!(override_app(&bad).is_err(), "{}", bad.display());
        }
    }
}
