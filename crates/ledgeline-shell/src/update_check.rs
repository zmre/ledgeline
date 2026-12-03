//! The opt-in check for a newer release (plan 53), shared by Ledgeline and
//! Ledgeline Invoicer: one tag on GitHub releases both apps, and one answer in
//! the shared `ui-prefs.toml` covers both.
//!
//! - [`channel_for`] / [`install_channel`] — how this build was installed
//!   (U5/U10). Nix installs, `$LEDGELINE_UPDATE_CHECK=off`, iOS and a build
//!   without the `update-check` feature never check.
//! - [`latest_release`] — one `GET` of GitHub's "latest release" (U3): no auth,
//!   no cookies, no query string, `User-Agent: Ledgeline`, 10 s, https only,
//!   no redirects.
//! - [`is_newer`] / [`is_skipped`] — semver compares (U4/U8), and
//!   [`release_url_ok`] — the download link's check (U9), shared with
//!   Ledgeline's link allowlist.
//! - [`UpdateChecker`] — the per-launch result, in memory only (U7), and the
//!   two operations behind `GET /api/update` and `POST /api/update/check`.
//!   Each app binds them to its own routes and error envelope.
//!
//! Nothing here reads the preferences: the app reads `checkForUpdates` and
//! `skippedUpdateVersion` from its own context and hands them over as
//! [`UpdatePrefs`], every call, so a change applies at once.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// Where a release's download page must live (U9). The API's `html_url` is
/// untrusted; anything else is replaced by [`LATEST_RELEASE_PAGE`].
pub const RELEASES_PREFIX: &str = "https://github.com/zmre/ledgeline/releases/";

/// The download page when the API's link fails [`release_url_ok`].
pub const LATEST_RELEASE_PAGE: &str = "https://github.com/zmre/ledgeline/releases/latest";

/// GitHub's latest published release: never a draft or a prerelease.
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/zmre/ledgeline/releases/latest";

/// The env switch for packagers (U5): `off` (any case) turns the check off.
pub const UPDATE_CHECK_ENV: &str = "LEDGELINE_UPDATE_CHECK";

/// The `User-Agent` GitHub requires. No version, so the request carries
/// nothing beyond the IP address and the time (U3).
pub const USER_AGENT: &str = "Ledgeline";

/// The largest answer read. A release with its assets and notes is tens of KiB.
#[cfg(feature = "update-check")]
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// How this build was installed, which decides whether it checks at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Run from the Nix store: nix manages the version, so no check (U5).
    Nix,
    /// `cargo install` (`$CARGO_HOME/bin`): checks, and says how to update (U10).
    Cargo,
    /// A DMG, an MSI or anything else: checks.
    Packaged,
    /// Turned off: `$LEDGELINE_UPDATE_CHECK=off`, iOS, or no `update-check`.
    Disabled,
}

impl Channel {
    /// Whether this channel may check for updates at all.
    #[must_use]
    pub fn can_check(self) -> bool {
        matches!(self, Self::Cargo | Self::Packaged)
    }
}

/// The channel of the executable at `exe` (canonical), given cargo's home
/// (`$CARGO_HOME`, else `~/.cargo`) and whether the env switch says `off`.
/// Pure, for the tests; [`install_channel`] is the real lookup.
#[must_use]
pub fn channel_for(exe: &Path, cargo_home: Option<&Path>, env_off: bool) -> Channel {
    if env_off {
        Channel::Disabled
    } else if exe.starts_with("/nix/store") {
        Channel::Nix
    } else if cargo_home.is_some_and(|home| exe.starts_with(home.join("bin"))) {
        Channel::Cargo
    } else {
        Channel::Packaged
    }
}

/// This process's [`Channel`]: [`channel_for`] over `current_exe`, resolved
/// through symlinks (a nix profile's or `/Applications` link's real target is
/// in the store). An exe that can't be found or resolved is
/// [`Channel::Packaged`]: macOS App Translocation and Windows network drives
/// land there, which is right for both.
#[must_use]
pub fn install_channel() -> Channel {
    if cfg!(any(target_os = "ios", not(feature = "update-check"))) {
        return Channel::Disabled;
    }
    let env_off =
        std::env::var(UPDATE_CHECK_ENV).is_ok_and(|value| value.trim().eq_ignore_ascii_case("off"));
    let exe = std::env::current_exe()
        .and_then(dunce::canonicalize)
        .unwrap_or_default();
    let cargo_home = std::env::var_os("CARGO_HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".cargo")))
        .map(|home| dunce::canonicalize(&home).unwrap_or(home));
    channel_for(&exe, cargo_home.as_deref(), env_off)
}

/// `text` as a version: trimmed, one leading `v` dropped.
#[must_use]
pub fn parse_version(text: &str) -> Option<Version> {
    let text = text.trim();
    Version::parse(text.strip_prefix('v').unwrap_or(text)).ok()
}

/// Whether `latest` is a release this build should be told about (U4):
/// semver-greater than `current`, and not a prerelease.
#[must_use]
pub fn is_newer(current: &Version, latest: &Version) -> bool {
    latest.pre.is_empty() && latest > current
}

/// Whether the user skipped `latest` (U8): it is no newer than the version
/// they chose to skip. A skipped value that isn't a version skips nothing.
#[must_use]
pub fn is_skipped(latest: &Version, skipped: Option<&str>) -> bool {
    skipped
        .and_then(parse_version)
        .is_some_and(|skipped| *latest <= skipped)
}

/// Whether `url` is a page under Ledgeline's GitHub releases (U9). Exact
/// prefix, so `…/releases.evil` or another owner's repository never match;
/// no `..`, query or fragment to bend the path.
#[must_use]
pub fn release_url_ok(url: &str) -> bool {
    url.strip_prefix(RELEASES_PREFIX).is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && !rest.contains(['?', '#', '\\'])
            && !rest.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}

/// Why a check failed. Shown inline after **Check now**; only logged at
/// startup.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpdateCheckError {
    #[error("couldn't reach GitHub: {0}")]
    Network(String),
    #[error("GitHub answered HTTP {0}")]
    Status(u16),
    #[error("GitHub's answer couldn't be read: {0}")]
    Parse(String),
}

/// The latest release, as far as this app cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The tag without its `v` (`0.5.0`), as shown to the user.
    pub tag: String,
    /// The tag as a version; `None` when it isn't one, which is never newer.
    pub version: Option<Version>,
    /// The download page, checked ([`release_url_ok`]) or the fallback.
    pub url: String,
}

/// The two fields read from GitHub's release object.
#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    /// `releases/latest` never answers one, but a prerelease is never newer.
    #[serde(default)]
    prerelease: bool,
}

/// GitHub's release JSON as a [`Release`].
///
/// # Errors
/// [`UpdateCheckError::Parse`] when it isn't a release object.
pub fn parse_release(body: &[u8]) -> Result<Release, UpdateCheckError> {
    let api: ApiRelease =
        serde_json::from_slice(body).map_err(|error| UpdateCheckError::Parse(error.to_string()))?;
    let tag = api.tag_name.trim();
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    if tag.is_empty() || tag.len() > 64 || tag.chars().any(char::is_control) {
        return Err(UpdateCheckError::Parse("the tag isn't a version".into()));
    }
    let version = parse_version(tag).filter(|_| !api.prerelease);
    let url = api
        .html_url
        .filter(|url| release_url_ok(url))
        .unwrap_or_else(|| LATEST_RELEASE_PAGE.to_string());
    Ok(Release {
        tag: tag.to_string(),
        version,
        url,
    })
}

/// The client the check uses (U3): `User-Agent: Ledgeline`, https only, no
/// redirects, 10 s for the whole request. No cookie store (reqwest's
/// `cookies` feature is off).
///
/// # Errors
/// When no client builds, not even over the bundled roots.
#[cfg(feature = "update-check")]
pub fn client() -> Result<reqwest::Client, reqwest::Error> {
    use std::time::Duration;
    crate::http_client::build(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(10))
    })
}

/// One `GET` of [`LATEST_RELEASE_API`] over `client` ([`client`]).
///
/// # Errors
/// [`UpdateCheckError`]: offline, a non-200 answer (a rate limit is 403), or a
/// body that isn't a release or is larger than 1 MiB.
#[cfg(feature = "update-check")]
pub async fn latest_release(client: &reqwest::Client) -> Result<Release, UpdateCheckError> {
    let network = |error: reqwest::Error| UpdateCheckError::Network(error.to_string());
    let mut response = client
        .get(LATEST_RELEASE_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(network)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(UpdateCheckError::Status(response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(UpdateCheckError::Parse("the answer is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    parse_release(&body)
}

/// The `checkForUpdates` answer (U1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheckMode {
    /// Not answered yet: the SPA asks; the server never checks on its own.
    #[default]
    Ask,
    On,
    Off,
}

/// The update preferences, as the app read them for this call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatePrefs {
    pub mode: CheckMode,
    /// `skippedUpdateVersion`.
    pub skipped: Option<String>,
    /// The session keeps preferences in the browser
    /// (`$LEDGELINE_UI_PREFS_IN_BROWSER`), which can't remember an answer:
    /// the check is unavailable there (WP2).
    pub in_browser: bool,
}

impl UpdatePrefs {
    /// From the effective preferences' wire JSON
    /// ([`ledgeline_core::ui_prefs::WireUiPrefs::prefs`]).
    #[must_use]
    pub fn from_prefs(prefs: &Json, in_browser: bool) -> Self {
        let key = ledgeline_core::ui_prefs::CHECK_FOR_UPDATES.key;
        let mode = match prefs.get(key).and_then(Json::as_str) {
            Some("on") => CheckMode::On,
            Some("off") => CheckMode::Off,
            _ => CheckMode::Ask,
        };
        let skipped = prefs
            .get(ledgeline_core::ui_prefs::SKIPPED_UPDATE_VERSION.key)
            .and_then(Json::as_str)
            .map(str::to_string);
        Self {
            mode,
            skipped,
            in_browser,
        }
    }
}

/// `state` on the wire (`GET /api/update`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateState {
    /// This install never checks: nix, the env switch, iOS, browser prefs.
    Unavailable,
    /// No check has run this launch.
    Idle,
    Pending,
    UpToDate,
    Available,
    Failed,
}

/// The `GET /api/update` and `POST /api/update/check` body. The optional
/// fields are left out when they don't apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This build's version.
    pub current: String,
    pub state: UpdateState,
    /// The latest release (`upToDate`, `available`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// Its download page (`available`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `available`, but no newer than `skippedUpdateVersion`.
    pub skipped: bool,
    /// Installed under `$CARGO_HOME/bin` (U10).
    pub cargo: bool,
    /// Why the check failed (`failed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Why `POST /api/update/check` refused to run (both `409`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CheckRefused {
    #[error("this install doesn't check for updates")]
    Unavailable,
    #[error("checking for updates is not turned on")]
    NotOn,
}

/// What a check runs: [`latest_release`] for real, a canned answer in tests.
pub type Fetch = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Release, UpdateCheckError>> + Send>>
        + Send
        + Sync,
>;

/// The last check's progress.
#[derive(Debug, Clone)]
enum Progress {
    Idle,
    Pending,
    Done(Result<Release, String>),
}

/// One launch's update check: the channel, how to fetch, and the last result,
/// in memory only (U7). Share it (`Arc`) through the app's state.
pub struct UpdateChecker {
    current: String,
    channel: Channel,
    fetch: Option<Fetch>,
    progress: Mutex<Progress>,
}

impl std::fmt::Debug for UpdateChecker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateChecker")
            .field("current", &self.current)
            .field("channel", &self.channel)
            .field("fetch", &self.fetch.is_some())
            .finish_non_exhaustive()
    }
}

impl UpdateChecker {
    /// A checker that never checks: the default for every state the desktop
    /// boot didn't set up (tests, iOS, embedders).
    #[must_use]
    pub fn unavailable(current: &str) -> Self {
        Self::with_fetch(current, Channel::Disabled, None)
    }

    /// The real checker for this process: [`install_channel`], fetching from
    /// GitHub. Without the `update-check` feature, [`Self::unavailable`].
    #[must_use]
    pub fn for_this_install(current: &str) -> Self {
        #[cfg(feature = "update-check")]
        {
            let fetch: Fetch = Arc::new(|| {
                Box::pin(async {
                    let client =
                        client().map_err(|error| UpdateCheckError::Network(error.to_string()))?;
                    latest_release(&client).await
                })
            });
            Self::with_fetch(current, install_channel(), Some(fetch))
        }
        #[cfg(not(feature = "update-check"))]
        {
            Self::unavailable(current)
        }
    }

    /// A checker over a given channel and fetch: for tests and fakes.
    #[must_use]
    pub fn with_fetch(current: &str, channel: Channel, fetch: Option<Fetch>) -> Self {
        Self {
            current: current.to_string(),
            channel,
            fetch,
            progress: Mutex::new(Progress::Idle),
        }
    }

    /// Whether this install checks at all. The SPA's `updateCheck`
    /// capability; browser-prefs mode is unavailable on top of this.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.channel.can_check() && self.fetch.is_some()
    }

    fn usable(&self, prefs: &UpdatePrefs) -> bool {
        self.is_available() && !prefs.in_browser
    }

    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `GET /api/update`: the last result, against today's prefs. Never
    /// touches the network.
    #[must_use]
    pub fn status(&self, prefs: &UpdatePrefs) -> UpdateStatus {
        let mut status = UpdateStatus {
            current: self.current.clone(),
            state: UpdateState::Unavailable,
            latest: None,
            url: None,
            skipped: false,
            cargo: self.channel == Channel::Cargo,
            error: None,
        };
        if !self.usable(prefs) {
            return status;
        }
        status.state = match &*self.progress() {
            Progress::Idle => UpdateState::Idle,
            Progress::Pending => UpdateState::Pending,
            Progress::Done(Err(error)) => {
                status.error = Some(error.clone());
                UpdateState::Failed
            }
            Progress::Done(Ok(release)) => {
                status.latest = Some(release.tag.clone());
                let newer = release.version.as_ref().filter(|latest| {
                    parse_version(&self.current).is_some_and(|current| is_newer(&current, latest))
                });
                match newer {
                    Some(latest) => {
                        status.url = Some(release.url.clone());
                        status.skipped = is_skipped(latest, prefs.skipped.as_deref());
                        UpdateState::Available
                    }
                    None => UpdateState::UpToDate,
                }
            }
        };
        status
    }

    /// `POST /api/update/check`: run one check now and answer with the
    /// status after it. Only when this install checks, and the pref is `on`
    /// or the user asked for this one (`manual`, **Check now**: U2).
    ///
    /// # Errors
    /// [`CheckRefused`] when it may not run; nothing is fetched then. A failed
    /// fetch is not an error: it is the status's `failed`.
    pub async fn check(
        &self,
        prefs: &UpdatePrefs,
        manual: bool,
    ) -> Result<UpdateStatus, CheckRefused> {
        let Some(fetch) = self.fetch.as_ref().filter(|_| self.usable(prefs)) else {
            return Err(CheckRefused::Unavailable);
        };
        if !manual && prefs.mode != CheckMode::On {
            return Err(CheckRefused::NotOn);
        }
        *self.progress() = Progress::Pending;
        let result = fetch().await.map_err(|error| error.to_string());
        *self.progress() = Progress::Done(result);
        Ok(self.status(prefs))
    }
}

/// The `POST /api/update/check` body. A missing `manual` is `false`.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct CheckRequest {
    #[serde(default)]
    pub manual: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(text: &str) -> Version {
        Version::parse(text).expect("test version")
    }

    #[test]
    fn the_channel_follows_where_the_exe_lives() {
        let cargo_home = Path::new("/Users/me/.cargo");
        let cases: &[(&str, Option<&Path>, bool, Channel)] = &[
            (
                "/nix/store/abc-ledgeline-0.4.0/bin/ledgeline",
                Some(cargo_home),
                false,
                Channel::Nix,
            ),
            // A nix-darwin `Applications` link, already resolved to its target.
            (
                "/nix/store/xyz-ledgeline/Applications/Ledgeline.app/Contents/MacOS/ledgeline",
                None,
                false,
                Channel::Nix,
            ),
            (
                "/Users/me/.cargo/bin/ledgeline",
                Some(cargo_home),
                false,
                Channel::Cargo,
            ),
            (
                "/Users/me/.cargo/bin/ledgeline",
                None,
                false,
                Channel::Packaged,
            ),
            (
                "/Applications/Ledgeline.app/Contents/MacOS/ledgeline",
                Some(cargo_home),
                false,
                Channel::Packaged,
            ),
            (
                r"C:\Program Files\Ledgeline\ledgeline.exe",
                Some(Path::new(r"C:\Users\me\.cargo")),
                false,
                Channel::Packaged,
            ),
            // Not a component prefix: `/nix/storefront` is not the store.
            ("/nix/storefront/ledgeline", None, false, Channel::Packaged),
            (
                "/Users/me/.cargo/binaries/ledgeline",
                Some(cargo_home),
                false,
                Channel::Packaged,
            ),
            (
                "/Applications/Ledgeline.app/Contents/MacOS/ledgeline",
                None,
                true,
                Channel::Disabled,
            ),
            (
                "/nix/store/abc/bin/ledgeline",
                None,
                true,
                Channel::Disabled,
            ),
            ("", None, false, Channel::Packaged),
        ];
        for (exe, home, off, expected) in cases {
            assert_eq!(
                channel_for(Path::new(exe), *home, *off),
                *expected,
                "{exe} {home:?} off={off}"
            );
        }
        assert!(Channel::Cargo.can_check() && Channel::Packaged.can_check());
        assert!(!Channel::Nix.can_check() && !Channel::Disabled.can_check());
    }

    #[test]
    fn newer_is_a_semver_greater_full_release() {
        let current = v("0.4.0");
        let cases = [
            ("0.4.0", false),
            ("0.3.9", false),
            ("0.4.1", true),
            ("1.0.0", true),
            ("0.5.0-rc.1", false),
        ];
        for (latest, expected) in cases {
            assert_eq!(is_newer(&current, &v(latest)), expected, "{latest}");
        }
        // A dev build ahead of the latest release never prompts.
        assert!(!is_newer(&v("0.5.0-dev"), &v("0.4.0")));
        assert!(is_newer(&v("0.5.0-dev"), &v("0.5.0")));
    }

    #[test]
    fn versions_parse_with_or_without_a_v() {
        assert_eq!(parse_version("v0.5.0"), Some(v("0.5.0")));
        assert_eq!(parse_version(" 0.5.0 "), Some(v("0.5.0")));
        for bad in ["", "v", "latest", "0.5", "vv0.5.0", "nightly-2026"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_skip_covers_that_version_and_older() {
        let latest = v("0.5.0");
        let cases = [
            (None, false),
            (Some("0.5.0"), true),
            (Some("v0.5.0"), true),
            (Some("0.6.0"), true),
            (Some("0.4.9"), false),
            (Some("garbage"), false),
            (Some(""), false),
        ];
        for (skipped, expected) in cases {
            assert_eq!(is_skipped(&latest, skipped), expected, "{skipped:?}");
        }
    }

    #[test]
    fn only_ledgeline_release_pages_pass() {
        for ok in [
            "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
            "https://github.com/zmre/ledgeline/releases/latest",
        ] {
            assert!(release_url_ok(ok), "{ok}");
        }
        for bad in [
            "https://github.com/zmre/ledgeline/releases/",
            "https://github.com/zmre/ledgeline/releases",
            "https://github.com/zmre/other/releases/tag/v1",
            "https://github.com/evil/ledgeline/releases/tag/v1",
            "http://github.com/zmre/ledgeline/releases/tag/v1",
            "https://github.com.evil.example/zmre/ledgeline/releases/tag/v1",
            "https://github.com/zmre/ledgeline/releases/../../evil",
            "https://github.com/zmre/ledgeline/releases/tag/v1?x=1",
            "https://github.com/zmre/ledgeline/releases/tag/v1#x",
            "https://github.com/zmre/ledgeline/releases/tag/v 1",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!release_url_ok(bad), "{bad}");
        }
    }

    /// A recorded `releases/latest` answer. Read at run time, not embedded:
    /// the fixture is outside this (published) crate's package.
    #[test]
    fn a_recorded_answer_parses() {
        let fixture = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/github/releases-latest.json"),
        )
        .expect("the recorded fixture");
        let release = parse_release(&fixture).expect("the fixture parses");
        assert_eq!(release.tag, "0.4.0");
        assert_eq!(release.version, Some(v("0.4.0")));
        assert_eq!(
            release.url,
            "https://github.com/zmre/ledgeline/releases/tag/v0.4.0"
        );
    }

    #[test]
    fn an_untrusted_answer_is_checked() {
        let release = parse_release(
            json!({"tag_name": "v9.0.0", "html_url": "https://evil.example/ledgeline"})
                .to_string()
                .as_bytes(),
        )
        .expect("parses");
        assert_eq!(
            release.url, LATEST_RELEASE_PAGE,
            "a foreign link is replaced"
        );
        let release = parse_release(br#"{"tag_name": "v9.0.0"}"#).expect("parses");
        assert_eq!(release.url, LATEST_RELEASE_PAGE, "a missing link too");
        let release =
            parse_release(br#"{"tag_name": "v9.0.0", "prerelease": true}"#).expect("parses");
        assert_eq!(release.version, None, "a prerelease is never newer");
        let release = parse_release(br#"{"tag_name": "nightly"}"#).expect("parses");
        assert_eq!(release.version, None, "an unparsable tag is never newer");
        for bad in [
            &b"not json"[..],
            br#"{"message": "API rate limit exceeded"}"#,
            br#"{"tag_name": ""}"#,
            br#"{"tag_name": "v1\u0007"}"#,
        ] {
            assert!(
                matches!(parse_release(bad), Err(UpdateCheckError::Parse(_))),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    fn canned(answer: Result<Release, UpdateCheckError>) -> Fetch {
        Arc::new(move || {
            let answer = answer.clone();
            Box::pin(async move { answer })
        })
    }

    fn release(tag: &str) -> Release {
        Release {
            tag: tag.to_string(),
            version: parse_version(tag),
            url: format!("{RELEASES_PREFIX}tag/v{tag}"),
        }
    }

    fn prefs(mode: CheckMode, skipped: Option<&str>) -> UpdatePrefs {
        UpdatePrefs {
            mode,
            skipped: skipped.map(str::to_string),
            in_browser: false,
        }
    }

    #[tokio::test]
    async fn a_check_runs_only_when_allowed() {
        let checker = UpdateChecker::with_fetch(
            "0.4.0",
            Channel::Packaged,
            Some(canned(Ok(release("0.5.0")))),
        );
        let on = prefs(CheckMode::On, None);
        assert_eq!(checker.status(&on).state, UpdateState::Idle);
        for mode in [CheckMode::Ask, CheckMode::Off] {
            assert_eq!(
                checker.check(&prefs(mode, None), false).await,
                Err(CheckRefused::NotOn)
            );
        }
        assert_eq!(checker.status(&on).state, UpdateState::Idle, "nothing ran");
        let manual = checker
            .check(&prefs(CheckMode::Off, None), true)
            .await
            .expect("Check now runs with the pref off");
        assert_eq!(manual.state, UpdateState::Available);
        let browser = UpdatePrefs {
            in_browser: true,
            ..on.clone()
        };
        assert_eq!(
            checker.check(&browser, true).await,
            Err(CheckRefused::Unavailable)
        );
        assert_eq!(checker.status(&browser).state, UpdateState::Unavailable);
        for channel in [Channel::Nix, Channel::Disabled] {
            let checker =
                UpdateChecker::with_fetch("0.4.0", channel, Some(canned(Ok(release("0.5.0")))));
            assert_eq!(
                checker.check(&on, true).await,
                Err(CheckRefused::Unavailable)
            );
            assert_eq!(checker.status(&on).state, UpdateState::Unavailable);
        }
        let none = UpdateChecker::unavailable("0.4.0");
        assert_eq!(none.check(&on, true).await, Err(CheckRefused::Unavailable));
    }

    #[tokio::test]
    async fn the_status_reports_each_outcome() {
        let on = prefs(CheckMode::On, None);
        let checker =
            UpdateChecker::with_fetch("0.4.0", Channel::Cargo, Some(canned(Ok(release("0.5.0")))));
        let status = checker.check(&on, false).await.expect("runs");
        assert_eq!(
            serde_json::to_value(&status).expect("serializes"),
            json!({
                "current": "0.4.0",
                "state": "available",
                "latest": "0.5.0",
                "url": "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
                "skipped": false,
                "cargo": true,
            })
        );
        let skipped = checker.status(&prefs(CheckMode::On, Some("0.5.0")));
        assert!(skipped.skipped, "the skip is read per call");
        assert_eq!(skipped.state, UpdateState::Available);

        let same = UpdateChecker::with_fetch(
            "0.4.0",
            Channel::Packaged,
            Some(canned(Ok(release("0.4.0")))),
        );
        let status = same.check(&on, false).await.expect("runs");
        assert_eq!(
            serde_json::to_value(&status).expect("serializes"),
            json!({"current": "0.4.0", "state": "upToDate", "latest": "0.4.0",
                   "skipped": false, "cargo": false})
        );

        let failing = UpdateChecker::with_fetch(
            "0.4.0",
            Channel::Packaged,
            Some(canned(Err(UpdateCheckError::Status(403)))),
        );
        let status = failing.check(&on, false).await.expect("runs");
        assert_eq!(status.state, UpdateState::Failed);
        assert_eq!(status.error.as_deref(), Some("GitHub answered HTTP 403"));
        assert_eq!(status.latest, None);

        let unavailable = UpdateChecker::unavailable("0.4.0").status(&on);
        assert_eq!(
            serde_json::to_value(&unavailable).expect("serializes"),
            json!({"current": "0.4.0", "state": "unavailable", "skipped": false, "cargo": false})
        );
    }

    #[test]
    fn prefs_read_from_the_wire_json() {
        let read = UpdatePrefs::from_prefs(
            &json!({"checkForUpdates": "on", "skippedUpdateVersion": "0.5.0"}),
            false,
        );
        assert_eq!(read, prefs(CheckMode::On, Some("0.5.0")));
        let read = UpdatePrefs::from_prefs(
            &json!({"checkForUpdates": "off", "skippedUpdateVersion": null}),
            true,
        );
        assert_eq!(read.mode, CheckMode::Off);
        assert_eq!(read.skipped, None);
        assert!(read.in_browser);
        assert_eq!(
            UpdatePrefs::from_prefs(&json!({}), false).mode,
            CheckMode::Ask
        );
    }

    #[test]
    fn a_check_request_defaults_to_not_manual() {
        let parsed: CheckRequest = serde_json::from_str("{}").expect("parses");
        assert!(!parsed.manual);
        let parsed: CheckRequest = serde_json::from_str(r#"{"manual": true}"#).expect("parses");
        assert!(parsed.manual);
    }
}
