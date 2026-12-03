# 53 — Update checker (opt-in)

Requested by Patrick 2026-12-02. Branch `2026-12-02-update-checker`.
Status: **built** 2026-12-02, uncommitted (see Build log). Patrick: invoicer in this branch, one shared setting.

## Goal

Tell people when a newer Ledgeline is out, and point them to the release
download page. Ledgeline does not install updates itself.

People are wary of a finance app that goes online on its own. So the app
**asks first** and makes no request until the user says yes. The answer is
saved in settings and can be changed there later.

Flow:

1. **First launch after this ships.** A small dialog asks:
   "Okay to check for newer versions on startup? No data leaves your machine."
   The buttons are **Yes, check** and **No**. Either answer is saved.
2. **Every later startup, when the answer is yes.** One request goes to
   GitHub. If a newer release exists, a dialog shows the version you have, the
   newest version, and **Open download page** / **Not now** /
   **Skip this version**.
3. **Settings.** A toggle changes the answer, and a **Check now** button runs
   one check on demand, which works even when the toggle is off.
4. **Nix installs** never ask, never check, and don't show the setting. Nix
   manages their version.

## Today (traced 2026-12-02)

- **Entry point.** Package `ledgeline` is `crates/ledgeline-server`. GUI boot
  is `gui.rs:140`. Background tasks are spawned at `gui.rs:206-211` (auto
  prices, recognition, sync), and headless `--server` does the same at
  `main.rs:817`. iOS runs none of these.
- **The SPA doesn't know the app version.** `CARGO_PKG_VERSION` is only used
  by the About menu (`gui.rs:363`) and the SimpleFIN User-Agent
  (`sync/client.rs:35`). There is no `/api/version`. The invoicer already has
  one (`invoicer/…/app/api.rs:342`).
- **HTTP.** `reqwest 0.13` (rustls) is used through the shared
  `http_client::build()` (`http_client.rs:15`), which is also what Yahoo, SimpleFIN and the AI
  code use. Its User-Agent pattern is in `sync/client.rs:35`.
- **Consent today** is a default-off toggle in Settings (`autoPrices`,
  `autoSync`, `ui_prefs/ledgeline.rs:138,145`). No first-run consent dialog
  exists yet. This plan adds the first one.
- **Prefs.** `ui_prefs` has `Flag(bool)`, which can't tell "not asked" from
  "no". `Choice` can (the `recognitionRows` pattern,
  `ui_prefs/ledgeline.rs:164`). `FORBIDDEN_LEDGER_KEYS` (`ui_prefs.rs:163`)
  keeps app-level keys out of `ledgeline.toml`, which can come from an
  untrusted repo.
- **External links** go through the allowlist in `gui.rs:301`
  (`external_url`): docs site, SimpleFIN, saved bank pages.
  `github.com/zmre/ledgeline/releases` is **not** on it.
- **Releases.** Tag `vX.Y.Z` creates one GitHub Release, "Ledgeline X.Y.Z".
  It holds both apps' DMGs and MSIs (`release.yml:897`). Ledgeline and Invoicer
  share the workspace version. Other channels: `cargo install ledgeline` (Linux,
  Intel Mac) and nix. Homebrew isn't one.
- **The DMG's app is itself built by nix** (`macDist`, `flake.nix:971`). So a
  compile-time "built by nix" flag would also mark every DMG and silence the
  checker for exactly the people it is for. Nix detection must be done at
  runtime (U5).

## Decisions

| #   | Decision |
| --- | -------- |
| U1  | **Pref `checkForUpdates`: `Choice { "ask", "on", "off" }`, default `"ask"`.** It lives in the global `ui-prefs.toml`. Add it to `FORBIDDEN_LEDGER_KEYS` so a cloned repo's `ledgeline.toml` can't turn network calls on. `"ask"` shows the consent dialog once. Any answer replaces `"ask"`, so the dialog doesn't come back. Dismissing with Escape or clicking outside counts as **No** (the privacy-safe reading), and the user can change it in Settings. |
| U2  | **No request without `"on"`.** The server re-checks the pref before any request, and its endpoint refuses while the pref is `ask`/`off` (409), so a UI bug can't cause a call. The single exception is the explicit **Check now** button in Settings (`?manual=1`), which counts as consent for that one request. |
| U3  | **Source: `GET https://api.github.com/repos/zmre/ledgeline/releases/latest`.** It skips drafts and prereleases. Read `tag_name` and `html_url`. The request has no auth, no cookies and no query string. The User-Agent is `Ledgeline` (GitHub requires one). It doesn't include our version, so the request carries nothing beyond what any HTTP request does: IP address and the time. Timeout 10 s, `https_only`, no redirects. Any failure (offline, rate limit, bad JSON) is **silent** on startup, written only to the log. **Check now** shows the error inline. Unauthenticated GitHub allows 60 requests/hour per IP, plenty for one call per startup. |
| U4  | **Newer = semver greater**, via the `semver` crate (already in Cargo.lock, made a direct dependency). Strip a leading `v`. If the tag doesn't parse as semver, or is a prerelease, it counts as "not newer". A dev build ahead of the latest release never prompts. |
| U5  | **Nix detection at runtime:** `std::env::current_exe()`, canonicalized, starts with `/nix/store/`. That covers `nix run`, nix profiles, home-manager and nix-darwin `Applications` symlinks, whose real target is in the store. The DMG copied to `/Applications` and the MSI don't match. The server reports `updateCheck: "unavailable"` and the SPA hides the dialog and the Settings row. An env override `LEDGELINE_UPDATE_CHECK=off` gives packagers of other distros the same switch. |
| U6  | **Where it runs.** Desktop GUI and headless `--server` (same binary, same user). **Not iOS**: the App Store/TestFlight handles that, and the FFI build has no background tasks. The SPA gets an explicit `updateCheck` capability from the server instead of inferring "desktop" from the injected token. |
| U7  | **One check per launch.** It is a fire-and-forget task spawned next to auto prices (`gui.rs:206`, `main.rs:817`). The result is held in `AppState` (memory only). The SPA polls it once, then fetches again ~15 s later if it was still pending. There's no daily throttle: one request per launch matches "on startup", and a desktop app doesn't restart often. Nothing is cached on disk. |
| U8  | **Update dialog.** It shows "Ledgeline X.Y.Z is available. You have A.B.C." with **Open download page** (default focus, Enter), **Not now** (Escape), and **Skip this version**. Skip writes `skippedUpdateVersion = "X.Y.Z"` (global ui-prefs, also forbidden in ledgeline.toml), and that version and older never prompt again. A later release prompts as usual. It is keyboard-only friendly per the keymap rules, and it never shows over the New-ledger wizard or another modal. It waits for them to close. |
| U9  | **Download link** = the GitHub `html_url` for the tag (`https://github.com/zmre/ledgeline/releases/tag/vX.Y.Z`). The SPA never builds the URL itself. Add `github.com` + path prefix `/zmre/ledgeline/releases/` to `external_url`'s allowlist, using the same host+prefix check as the docs site. Treat the API's `html_url` as untrusted: the server checks it against that same prefix, and falls back to `…/releases/latest` if it doesn't match. |
| U10 | **`cargo install` users** get the same dialog. One extra line: "Installed with cargo? Run `cargo install ledgeline --locked`." It shows when the exe is under `$CARGO_HOME/bin` (default `~/.cargo/bin`). The download page still opens, since it lists the release notes. |
| U11 | **Consent dialog timing.** Show it after the first ledger opens (not on the empty first-run screen and not on top of the wizard). The New-ledger flow already has plenty for a first-time user. It shows once, sticks, and is never repeated. |
| U12 | **Invoicer: same branch, same setting** (Patrick 2026-12-02). The fetch/compare/nix-detect logic and the status holder live in `ledgeline-shell` behind a new `update-check` feature, and both apps use them. Both apps' schemas list `checkForUpdates`/`skippedUpdateVersion` (shared spec constants in `ledgeline_core::ui_prefs`), and they share `ui-prefs.toml`, so one answer covers both apps: answer in either, and the other never asks. The dialogs live in `packages/ui` and both SPAs mount them. The invoicer's `external_url` already accepts any plain https link, so it needs no allowlist change. |
| U13 | **Copy.** Until Patrick says otherwise, use the suggested consent body below (it doesn't claim "no data leaves"). |
| U14 | **Settings home.** Ledgeline: new **General** tab, appended last. Invoicer: a section on its existing settings screen. |

### Consent copy (needs Patrick's eye)

The requested line is **"Okay to check for newer versions on startup? No data
leaves your machine."** Strictly, the request does reveal the user's IP
address to GitHub, and the time of the request. A privacy-minded reader might
call "no data leaves" overstated. Suggested body, keeping the question as is:

> **Check for newer versions on startup?**
> Ledgeline asks GitHub for the latest version number. Nothing about you or
> your books is sent.
> [Yes, check] [No]
> You can change this in Settings → General.

## API contract (both apps)

- `GET /api/update` → status. It reads the prefs on every call and never touches the network.
  ```json
  {"current": "0.4.0",
   "state": "unavailable" | "idle" | "pending" | "upToDate" | "available" | "failed",
   "latest": "0.5.0",          // upToDate | available
   "url": "https://github.com/zmre/ledgeline/releases/tag/v0.5.0", // available
   "skipped": false,           // available: latest <= skippedUpdateVersion
   "cargo": false,             // installed under $CARGO_HOME/bin (U10)
   "error": "…"}               // failed
  ```
  `unavailable` = nix / `LEDGELINE_UPDATE_CHECK=off` / ui-prefs in browser (U5, WP2). `idle` = no check has run this launch.
- `POST /api/update/check`, body `{"manual": bool}` → runs one check and returns
  the same status body when it finishes. 409 when the pref isn't `on` and
  `manual` is false (U2); 409 when `unavailable`.
- Prefs (via the existing `/api/ui-prefs`): `checkForUpdates`
  (`"ask"|"on"|"off"`) and `skippedUpdateVersion` (string or null).

## Work packages

### WP1 — Engine: `update_check` module (ledgeline-shell, feature `update-check`)

- `fn install_channel() -> Channel { Nix, Cargo, Packaged, Disabled }`
  (U5/U10). Pure core: `channel_for(exe: &Path, cargo_home: Option<&Path>, env_off: bool)`
  so it's unit-testable.
- `async fn latest_release(client) -> Result<Release, UpdateCheckError>`
  (U3). `Release { version: semver::Version, url: String }`. `thiserror`
  errors: `Network`, `Status(u16)`, `Parse`.
- `fn newer(current, latest, skipped) -> bool` (U4/U8). Pure.
- `fn release_url_ok(&str) -> bool` (U9). Shared with the allowlist.
- Tests: channel detection table (store path, symlinked app, `~/.cargo/bin`,
  `/Applications`, Windows `Program Files`); `newer` table (equal, older,
  prerelease, unparsable, skipped, `v` prefix); JSON parse of a recorded API
  fixture (`fixtures/github/releases-latest.json`); URL validation. No live
  network in tests.

### WP2 — Prefs schema

- `checkForUpdates` Choice (`ask`/`on`/`off`, default `ask`) and
  `skippedUpdateVersion` (string, default empty) in
  `ui_prefs/ledgeline.rs` SPECS. Not in `PINNABLE`/`PER_LEDGER`.
- Add both to `FORBIDDEN_LEDGER_KEYS`. Test: a `ledgeline.toml` setting
  `checkForUpdates = "on"` is ignored, with the usual issue message.
- SPA: `UI_PREF_KEYS`, defaults in `web/src/lib/settings/uiPrefs.ts`.
- In `$LEDGELINE_UI_PREFS_IN_BROWSER` mode nothing persists, so treat the pref
  as `off` there (never ask in a mode that can't remember the answer).

### WP3 — Server: task, state, endpoints

- `AppState.update: Mutex<UpdateStatus>` with
  `UpdateStatus = Unavailable | Idle | Pending | UpToDate | Available{current, latest, url, cargo} | Failed(msg)`.
- Startup task (U7) spawned in `gui.rs` and `main.rs` headless: no-op unless
  channel ≠ Nix/Disabled and the pref is `on`.
- `GET /api/app` → `{version, updateCheck: "available"|"unavailable"}`. This is
  the general version endpoint the SPA lacks today, matching the invoicer's.
- `GET /api/update` → current `UpdateStatus` (no network).
- `POST /api/update/check` → runs a check now. Allowed when the pref is `on`
  or the body says `{manual: true}` (U2). Otherwise 409.
- Live-integration test of the shapes (remember `just test-integration`; the
  unit run skips live-engine tests).

### WP4 — SPA: dialogs and Settings

- `web/src/lib/update/` (`store.svelte.ts`, `ui/UpdateConsentDialog.svelte`,
  `ui/UpdateAvailableDialog.svelte`), mounted in `+layout.svelte` next to
  `ServerSetupModal`. daisyUI `modal` pattern, keyboard defaults per U8.
- Consent shows when `updateCheck === "available"`, the pref is `ask`, a
  ledger is open, and no other modal is up (U11). The answer is PATCHed to ui-prefs.
  If the answer is Yes, call `POST /api/update/check` straight away, so the
  first check happens without a restart.
- Available dialog per U8. Open uses the existing external-link path
  (`/.ledgeline/open?url=`).
- Settings: new **General** tab, appended LAST to `TAB_ORDER` so number keys
  keep their tabs. It has a "Check for newer versions on startup" toggle
  (on/off, writes `on`/`off`), a **Check now** button with an inline result
  ("You're up to date (0.4.0)" / "0.5.0 is available — Open download page" /
  the error), and the privacy sentence. Hidden when `updateCheck` is
  `unavailable` (nix, iOS); if General ends up empty, hide the tab entirely.
  (Alternative: put it in Appearance. A General tab gives later app-wide
  options a home.)
- vitest for the store's gating logic. Playwright e2e with a stub
  `/api/update` (no real network): consent → yes → available dialog → skip;
  consent → Escape = off; nix = nothing shown.

### WP5 — Allowlist and docs

- `external_url`: allow `github.com/zmre/ledgeline/releases/*` (U9), plus a
  unit test that `github.com/zmre/other` and `github.com/evil/ledgeline` stay
  blocked.
- Docs: new `docs/settings/updates.md` (what is sent, when, how to turn it
  off, nix behaviour, `LEDGELINE_UPDATE_CHECK=off`). Add a line to
  `docs/settings/settings-files.md` for the two keys. Qualify `docs/index.md:12`
  and `docs/assistant.md:449` ("no telemetry") so they mention this opt-in
  check. Add one line to `docs/development/releasing.md`: drafts and
  prereleases are invisible to the checker, and publishing a release notifies
  every opted-in user.

### WP6 — Invoicer (this branch)

- Turn on `ledgeline-shell/update-check` for the invoicer, add the two keys to
  its schema, and add the same endpoints and dialog components (move the dialogs
  to `packages/ui` if both apps use them). The invoicer's
  allowlist gets the same releases prefix.

## Out of scope

- Self-update / download / install.
- Release notes in the dialog (the GitHub page has them).
- Checking on a timer while the app stays open.
- iOS, Homebrew (none exists).

## Risks

- **GitHub API rate limit** (60/h/IP) behind a shared NAT. Startup failures
  are silent, so the worst case is a missed notice.
- **Publishing = notifying.** A bad release that is tagged and published reaches every
  opted-in user on their next launch. Publish as draft first if unsure
  (drafts are invisible to `releases/latest`).
- **Exe path quirks:** Windows `current_exe` on network drives, and macOS
  App Translocation (a quarantined app run from Downloads gets a random path)
  only fall through to `Packaged`, which is the right answer for both.

## Open questions for Patrick

1. Consent copy: built with the suggested body (U13); swap if wanted.
2. ~~General tab vs. Appearance~~: General (U14).
3. ~~Invoicer~~: this branch, shared setting (U12).

## Build log (2026-12-02)

Built in one pass: Rust (shell module, both servers) and UI (packages/ui, both SPAs) in parallel, docs alongside.

Deviations from the decisions above:

- **Wire:** `latest`/`url`/`error` are omitted when they don't apply; `skipped`/`cargo` are always present. A failed fetch is `200` with `state: "failed"`. Ledgeline also has `GET /api/app` (`version`, `updateCheck`); the invoicer's existing `GET /api/version` gained `updateCheck`. The routes exist in every server mode (iOS answers `unavailable`), so the SPA never gets a 404.
- **U4:** an unparsable or prerelease tag gives `upToDate`, not `failed`. `newer` is split into `is_newer` + `is_skipped`, because the wire reports `skipped` separately.
- **U12:** each app has its own thin handlers (their error envelopes differ) over the shell's `UpdateChecker`. `http_client.rs` moved to `ledgeline-shell` (feature `http-client`); `update-check` builds on it. The iOS/FFI build gets `http-client` only.
- **Headless cargo feature list** (`--features watcher,external-tools[,ai]`) does not include `update-check`; `docs/headless.md` tells people to add it.
- **SPA reachability:** the SPA asks `/api/update` when it is served embedded *or* ui-prefs reports `storage: "files"` (so `just dev` and e2e work); plain hledger-web is never asked.
- **Check now** shows its result inline; no dialog follows. The available dialog also waits for an open ledger.
- **Invoicer settings home** is an Updates section on Settings → Appearance (where its shared prefs live); its consent footnote says so.
- "Another modal is open" is a DOM check (`.modal-open`, `dialog[open]`, `[aria-modal="true"]`, excluding our own).
