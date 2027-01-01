//! The shell Ledgeline's apps share: everything between "a router of API
//! routes plus a built SPA" and "a hardened local server in a desktop window".
//!
//! - [`security`] — the per-process bearer token, the `Host` guard, the
//!   exact-origin CORS allowlist and the security headers (CSP included), plus
//!   [`security::harden`] / [`security::protect`], which put them on a router.
//! - [`spa`] — serving an app's `RustEmbed`-ed SPA same-origin, with the
//!   embedded-mode marker injected and a per-response CSP.
//! - [`client_log`] — `POST /api/client-log`, the SPA's uncaught errors on
//!   the server's stderr.
//! - [`cloud`] — which cloud a folder syncs with.
//! - [`logging`] — the stderr log (`-v`, `--debug`, `$LEDGELINE_LOG`), the
//!   panic hook, and the server-error lines [`security::harden`] writes.
//! - [`app_dirs`] — where an app keeps its own state ([`AppDirs`]).
//! - [`locked_books`] — books in a file that needs a password: unlocking them,
//!   and locking them again when the last app has finished.
//! - [`recents`] — the recently-opened store, shared by every app.
//! - [`http_client`] (the `http-client` feature) — the outbound `reqwest`
//!   client builder, with a bundled-roots fallback.
//! - [`events`] (the `events` feature) — live change events, `GET /api/events`
//!   as server-sent events.
//! - [`external_editor`] — opening a book's file at a line in the user's own
//!   editor; unsupported on iOS.
//! - [`child`] — starting a helper program without waiting for it.
//! - [`update_check`] — the opt-in check for a newer release; it
//!   only ever makes a request with the `update-check` feature.
//! - [`gui`] (the `gui` feature) — the desktop boot pieces: the in-process
//!   server on an ephemeral port, the window, the standard menus, the wry
//!   webview with its navigation policy, and the platform glue.
//!
//! The UI-preferences data model lives one layer down, in
//! [`ledgeline_core::ui_prefs`], because it is data, not runtime.
//!
//! Nothing here knows which app it is serving: an app describes itself once
//! with an [`AppIdentity`] and hands it to the pieces that need a name.

// Not std's, which panics once nobody reads stderr.
#[macro_use(eprintln)]
extern crate ledgeline_core;

pub mod app_dirs;
pub mod child;
pub mod client_log;
pub mod cloud;
#[cfg(feature = "events")]
pub mod events;
pub mod external_editor;
#[cfg(feature = "gui")]
pub mod gui;
#[cfg(feature = "http-client")]
pub mod http_client;
pub mod locked_books;
pub mod logging;
pub mod recents;
pub mod security;
pub mod spa;
pub mod update_check;

pub use app_dirs::AppDirs;

/// Who the shell is serving: the names an app shows, logs under and hands to
/// its SPA.
///
/// The SPA reads the two globals at startup, so they are part of the app's
/// contract with its own web build and must never change for an app that has
/// shipped (Ledgeline's are `__LEDGELINE_TOKEN__` and
/// `__LEDGELINE_EMBEDDED__`). The shell embeds them in scripts after checking
/// nothing, so they must be plain JavaScript identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppIdentity {
    /// The product name: the window title, the macOS app menu, About.
    pub name: &'static str,
    /// The macOS bundle identifier (`CFBundleIdentifier`).
    pub bundle_id: &'static str,
    /// The prefix of every line the shell writes to stderr (`ledgeline: …`).
    pub log_prefix: &'static str,
    /// The environment variable a caller-chosen access token is read from.
    pub token_env: &'static str,
    /// The `window` global the access token is handed to the SPA in.
    pub token_global: &'static str,
    /// The `window` global that tells the SPA it is served embedded.
    pub embedded_global: &'static str,
    /// The path the app's SPA is served under, with a leading and a trailing
    /// slash: `/` when the SPA is the whole origin (Ledgeline), `/app/` when
    /// other content shares it (the invoicer, beside MBR's pages).
    ///
    /// The desktop window shows only documents under it
    /// ([`gui::build_webview`]), and only they are handed the token
    /// ([`security::token_init_script`]). [`security::in_spa`] is the test.
    pub spa_base: &'static str,
    /// The sources of a `frame-src` directive added to the SPA shell's CSP
    /// ([`security::shell_csp`]), or `None` for none: then `default-src
    /// 'self'` governs the shell's frames, as it does for Ledgeline, which
    /// frames nothing.
    ///
    /// The invoicer's note and invoice frames need `https:` here: WebKit
    /// checks a frame's navigation against the parent's `frame-src` before
    /// the desktop window's navigation handler sees it, so without it an
    /// https link clicked in a frame dies silently instead of reaching
    /// [`gui::build_webview`]'s handler, which keeps the frame on our origin
    /// and opens the link in the browser. (`mailto:` does not belong here:
    /// WebKit refuses it from a sandboxed frame whatever the CSP says, so it
    /// goes through [`security::HANDOFF_PATH`].) A static source list, with
    /// no `;`.
    pub spa_frame_src: Option<&'static str>,
}
