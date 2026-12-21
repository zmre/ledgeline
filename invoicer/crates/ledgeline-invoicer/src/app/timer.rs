//! Ledgeline Timer: the macOS menu bar timer that ships inside the
//! Invoicer's bundle, at `Contents/Library/LoginItems/Ledgeline Timer.app`.
//! It is an app of its own, with its own settings (`[timer]` in
//! `ui-prefs.toml`); the Invoicer only opens it, from the tracker's
//! first-use card and from Settings.
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/timer` | `{"available": bool}`: whether this process can open the Timer |
//! | `POST /api/timer/open` | `{"books": "<main journal>" \| null}`: gives the Timer the open books if it has none yet, then opens it |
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
//! part of the Invoicer.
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

/// The routes (merged into the token routes).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/timer", get(status))
        .route("/api/timer/open", post(open))
}

/// Opens an app bundle. The window's runs `/usr/bin/open`; the tests pass a
/// fake, so they never launch anything.
pub(crate) trait Launcher: Send + Sync {
    /// Open the app bundle at `app`, an absolute path to a `.app`.
    ///
    /// # Errors
    /// A sentence for the user when it didn't open.
    fn open(&self, app: &Path) -> Result<(), String>;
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

/// `/usr/bin/open <bundle>`: Launch Services starts the Timer, or brings the
/// running one forward, and `open` returns once it has handed it over.
#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
struct OpenCommand;

#[cfg(all(target_os = "macos", feature = "gui", not(feature = "mobile")))]
impl Launcher for OpenCommand {
    fn open(&self, app: &Path) -> Result<(), String> {
        let output = std::process::Command::new("/usr/bin/open")
            .args(env_args(|name| std::env::var_os(name)))
            .arg(app)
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
        let (app, launcher) = state.timer().ready().ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "timer-unavailable",
                "The menu bar timer comes with the Invoicer's macOS app, and isn't available here",
            )
        })?;
        let books = hand_over_books(&state)?;
        launcher.open(app).map_err(ApiError::internal)?;
        Ok(json!({"books": books}))
    })
    .await
}

/// The Timer's books after this open: `timer.books` as saved, or, while it
/// is unset, the open books' main journal, saved there now. None with no
/// books open, or a main journal whose path can't be saved (not UTF-8, or
/// longer than a saved path may be): the Timer then asks for its books.
fn hand_over_books(state: &AppState) -> Result<Option<String>, ApiError> {
    let books_of = |wire: &ledgeline_core::ui_prefs::WireUiPrefs| {
        wire.prefs()["timer"]["books"].as_str().map(str::to_string)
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

    use super::{env_args, nested_app, override_app};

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
    fn the_override_is_an_absolute_app_path() {
        assert_eq!(
            override_app(Path::new("/tmp/build/Ledgeline Timer.app")),
            Ok(Path::new("/tmp/build/Ledgeline Timer.app").to_path_buf())
        );
        for bad in [
            "build/Ledgeline Timer.app",
            "/tmp/build/ledgeline-timer",
            "/tmp/build/Ledgeline Timer.app/Contents/MacOS/ledgeline-timer",
        ] {
            assert!(override_app(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
