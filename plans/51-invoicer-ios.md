# Plan 51: Invoicer iOS / iPadOS app

Status: Phase 1 (Rust) built 2026-11-29, with spike S1 as its tests (see
the build log at the end); S2–S4 and phases 2–4 next. Not for the App Store: a
development-signed build installed straight onto Patrick's devices, as with
Ledgeline's (plan 42).

## Goal

The invoicer on iPhone and iPad, built the way Ledgeline's iOS app is
([plan 42](42-mobile-app.md)): a native SwiftUI shell around the existing
invoicer SPA, running the whole invoicer server in-process behind a URL
scheme handler. Invoicer PLAN Phase 7 item 11 / decision J14; ARCHITECTURE §7
("iOS") sketched it.

- **Home screen** (SwiftUI) lists the saved books, the **same list Ledgeline's
  app shows** (V2). Tapping one opens it in the invoicer.
- **Native navigation bar** replaces the SPA's sidebar/top bar (collapsed in
  native mode). Title = the current section; subtitle = the books' name.
- **Top-left back** and **top-right hamburger** as in plan 42: the menu holds
  the sections (Home, Invoices, To bill, Time, Customers, Catalog, Snippets,
  Templates, Settings), the page's actions (New …, Send, PDF, …), then
  native items (Switch books, Open in Ledgeline).
- **Screen size decides layout, not platform** (plan 42, plan 39): the
  invoicer already meets J12 (usable in a narrow window); phase 4 audits it
  at phone widths and zoom levels.

## Decisions

| #   | Decision                                                                                                                                                                                                                                                                                                 |
|-----|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| V1  | **A separate app**, as on the desktop (Patrick, 2026-11-29): "Invoicer", bundle id `com.zmre.ledgeline.invoicer.ios`, its own icon (`assets/LedgelineInvoicer.icon`). A second target in the same XcodeGen project (`apple/ios/project.yml`); the Swift shell is shared (V4).                              |
| V2  | **One books list for both apps, through an App Group** (Patrick, 2026-11-29): `group.com.zmre.ledgeline`. The saved-books list and the config dir (`ui-prefs.toml`: themes, scale, prefs) move into the group container, so books added in either app show in both, and a theme chosen in one applies in both (as on the desktop, ARCHITECTURE §2.3). Ledgeline's existing list migrates once (V3). |
| V3  | **Access is per app.** A security-scoped bookmark made by one app may not resolve in the other (unverified: spike S3). Each saved entry keeps one bookmark per app (`bookmarks: {bundleID: Data}`); when this app has none or it won't resolve, the row says "Allow access" and opens the folder picker at the saved folder (`directoryURL`). Picking it once stores this app's bookmark. |
| V4  | **Shared Swift**: `apple/ios/Shared/` (scheme handler, native bridge, page chrome, file coordinator, books store, lock, pinch, share sheet, pickers) is compiled into both targets. Each app supplies an `Engine` (opening, `handle`, `refresh`, token script, sections) and its own `App` entry. `apple/ios/Ledgeline/` and `apple/ios/Invoicer/` hold only app-specific files. |
| V5  | **Rust**: a new crate `invoicer/crates/invoicer-ffi` (staticlib, UniFFI) mirroring `ledgeline-ffi`. ledgeline-ffi's app-agnostic pieces (the transport, the background runtime, `CoordinatedVault`, `FileCoordinator`, the IO policy) become reusable behind a `transport` feature; `mobile` = `transport` + Ledgeline's server. `ledgeline-invoicer` gains a lib target and a `mobile` feature (the server without `notify`, MBR without its watcher). |
| V6  | **Scheme**: `ledgeline-invoicer://localhost/`; the SPA at `/app/`, MBR at the root, exactly as on the desktop server.                                                                                                                                                                                  |
| V7  | **MBR's gate on iOS**: WebKit does not store cookies a custom-scheme response sets, so the session cookie (`POST /api/session`) can't reach MBR's frames. The scheme handler, which only this app's web view can reach, adds `Authorization: Bearer <token>` to every request that has none. The gate itself is unchanged (it already accepts the bearer token). Verified or replaced in spike S2. |
| V8  | **No watcher.** As Ledgeline's app: `refresh()` on foreground, pull-to-refresh and the menu's Refresh re-reads changed files and runs the reconciler (`paid:` mirror, problems) the desktop watcher would have run, then the SPA re-fetches (`/api/events` gets the same `Changed` event the watcher sends). |
| V9  | **Native side = the desktop's `Native` trait** (app/native.rs), implemented by a UniFFI callback interface `InvoicerHost` the Swift app supplies: **PDF** (an offscreen `WebPage` loads the one-time export link and `exported(as: .pdf)` writes the file: ARCHITECTURE §7's "WKWebView createPDF"), **Share…** (share sheet, from the button's anchor on iPad), **open file** (Quick Look), **pick file** (document picker → a books-relative path or an outside-the-books `file://`, as the desktop's contract picker), **open URL** (Safari), **open in Ledgeline** (V10). **Copy file** = `UIPasteboard` with the file. |
| V10 | **Open in Ledgeline**: Ledgeline's app registers `ledgeline-app://open?books=<id>` (the shared list's id, V2); the invoicer's capability is on only when Ledgeline is installed (`canOpenURL`).                                                                                                                 |
| V11 | **Dataless files**: MBR reads the books folder with `std::fs`, not through the `Vault`. On open and on refresh, the app requests downloads of every not-downloaded file under `invoices/`, `customers/` and the template folder (one `NSFileCoordinator` pass, `startDownloadingUbiquitousItem`), and invoicer-core's own reads fail fast on a dataless file as Ledgeline's do (`iopolicy`). A page MBR can't read yet shows MBR's error until the refresh after the download. |
| V12 | **Hidden in the app**: nothing the desktop needs a host for that iOS lacks. Everything in the SPA stays (the template editor included: usable on an iPad, awkward on a phone, not hidden). Revisit after phase 4's audit.                                                                                       |
| V13 | **Face ID, pinch zoom, edge-swipe back, privacy cover**: the shared Swift (V4), so both apps behave alike. Face ID is per books entry (shared list, V2), so a lock set in one app applies in the other.                                                                                                       |

## Architecture

| Piece        | Choice                                                                                                                                                                                       |
|--------------|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Project      | `apple/ios/project.yml`: targets `Ledgeline`, `Invoicer`, `LedgelineTests`; `.xcodeproj`, xcframeworks, build dirs git-ignored                                                               |
| Rust         | `invoicer-ffi` staticlib → `InvoicerFFI.xcframework` (device + sim). It links `ledgeline-ffi` (`transport`), so UniFFI generates both crates' Swift in library mode into `apple/ios/Generated/Invoicer/` |
| Web          | the shared `WebPage` + `URLSchemeHandler` (V4) for `ledgeline-invoicer://localhost/`                                                                                                     |
| SPA assets   | embedded in the staticlib (rust-embed, release only), as Ledgeline's                                                                                                                         |
| Min iOS      | 26.0; device family 1,2; team `X2SAY6ACE6`; App Group `group.com.zmre.ledgeline` on both targets                                                                                            |
| Build driver | `apple/ios/build.sh [--app invoicer] {rust,build,run,device,install,test}`; `just ios-invoicer-*`. `scripts/ios-check.sh` checks both FFI crates                                            |
| Saved books  | the group's `UserDefaults(suiteName:)` JSON list `{id, name, mainFile, scope, faceID, bookmarks}`; caches stay per app (`Caches/ledgers/<id>`)                                                |

## The native bridge contract

The plan 42 contract, unchanged in shape (`page` / `share` / `haptic`
messages; `window.ledgelineNative.{navigate, action, back, state, refresh}`),
with the section ids per app:

- packages/ui's bridge takes the app's section ids instead of hard-coding
  Ledgeline's (`installNativeBridge({navigate, sections})`).
- Invoicer `sections[].id` ∈ `home invoices to-bill time customers catalog
  snippets templates settings`. `to-bill` and `time` only once time tracking
  is set up (as the sidebar shows them).
- Invoicer page actions: the New menu's choices (`new-invoice`,
  `new-deposit-invoice`, `new-customer`, …), then the page's own (Save,
  Discard, Send, PDF, Share, Apply payment …), `destructive` where the
  desktop asks to confirm.
- The contract tests (`web/src/lib/native/contract.test.ts`) gain an
  invoicer twin that reads `apple/ios/Invoicer/…Sections.swift`.

## What changes in native mode / at narrow widths

| Area                          | Change                                                                                          | Keyed on |
|-------------------------------|-------------------------------------------------------------------------------------------------|----------|
| Sidebar / narrow top bar      | collapsed; its sections, New menu, Settings and the tracker's lamp move to the hamburger         | native   |
| Keyboard hints, `?` help      | hidden without a fine pointer (packages/ui keys already does this for Ledgeline)                 | pointer  |
| PDF, Share…, Copy file        | through `InvoicerHost` (V9); the Send panel's capabilities come from it                          | native   |
| Contract picker               | the document picker (V9)                                                                         | native   |
| Open in Ledgeline             | `ledgeline-app://` (V10)                                                                         | native   |
| Bottom inset, page zoom, pinch | as plan 42 (`--ll-native-bottom`, `user-scalable=no`, `ledgeline:zoom`)                         | native   |
| Lists, bill table, editors    | phase 4's audit at 390/744/1024 pt and 100/150/200 %                                             | narrow   |

## Phases

### Phase 0: spike (prove the risky parts)

- **S1** `invoicer-ffi` opens a fixture books folder in-process and serves
  `/app/`, `/api/dashboard` and an MBR invoice page (a Rust test, like
  ledgeline-ffi's `mobile/tests.rs`). Already known: the server stack
  type-checks for `aarch64-apple-ios-sim` unchanged (2026-11-29).
- **S2** In the simulator: MBR frames load with V7's injected header; check
  whether WebKit keeps custom-scheme cookies at all (if it does, V7 is
  unnecessary).
- **S3** Does a bookmark made by Ledgeline's app resolve in the invoicer's,
  through the App Group? Decides whether V3's "Allow access" row is the
  common case or the rare one.
- **S4** `WebPage.exported(as: .pdf)` on an export link: paper size and
  margins from MBR's `[pdf]` / the template's `@page`, against the desktop's
  PDF for the same invoice (`pdftotext` diff of the text).

### Phase 1: Rust

- ledgeline-ffi: `transport` feature (runtime, transport, coordinated vault,
  coordinator, iopolicy); `mobile` builds on it. No behaviour change; its
  tests stay green.
- ledgeline-invoicer: lib target (`src/lib.rs`: the app module, `run` still
  `main.rs`'s); `mobile` feature (server minus `notify` and MBR's watcher);
  `OpenBooks::open_in(vault, main)` over a given `Vault`; a `refresh()` that
  diffs the books folder's files and applies them through the same
  `apply_changes` the watcher calls.
- invoicer-ffi: `InvoicerApp::{open, handle, refresh, access_token,
  token_init_script, books_name}`, `InvoicerHost` callback interface (V9)
  adapted to `Native`; tests over a fixture copy.
- `scripts/ios-check.sh` checks and builds both crates.

### Phase 2: Swift shell

- Move the shared Swift into `apple/ios/Shared/` (V4); Ledgeline's app
  unchanged in behaviour (its Swift tests pass, hand-check on the phone).
- App Group (V2), the shared books store with per-app bookmarks (V3) and the
  one-time migration of Ledgeline's saved list and config dir.
- The `Invoicer` target: home screen, `InvoicerSession`, the native bar,
  refresh, privacy cover, Face ID; `build.sh --app invoicer`; install on
  Patrick's iPhone ("Lumenaria") and iPad ("Xanth").

### Phase 3: SPA native mode + native host

- invoicer/web: `lib/native` over packages/ui's bridge; collapse the
  sidebar in native mode; sections, New menu and page actions published.
- Swift `InvoicerHost`: PDF, share, Quick Look, document picker, Safari,
  pasteboard, Open in Ledgeline (V10, plus Ledgeline's URL type).

### Phase 4: narrow layouts + gestures

Audit every invoicer screen at 390 / 744 / 1024 pt and 100 / 150 / 200 %
(plan 42's lesson: zoom found most overflow bugs): dashboard, lists, the
invoice editor's bill table, customer form, catalog/snippets, templates,
time (Track, Timesheet, To bill), settings. Swipe actions on list rows where
they earn their keep (e.g. invoices: swipe = Send / PDF), long-press = open.

## Known gaps / deferred

- Single-file providers stay out of scope (plan 42): the invoicer needs the
  whole books folder anyway.
- No new-books creation on the device (pick an existing books folder).
- Keyboard shortcuts work with a hardware keyboard on iPad (the SPA's
  keymap); nothing extra is planned for them.

## Phase 1 build log (2026-11-29)

Built on branch `2026-11-29-invoicer-ffi`. What differs from the plan above,
and why:

- **ledgeline-ffi `transport`**: the shared pieces stay in
  `ledgeline_ffi::mobile` (`MobileError`, `RefreshOutcome`, the helpers) and
  its `runtime`/`tracking`/`transport` submodules, compiled with `transport`;
  only `LedgelineApp`, `RefreshSummary` and `sample_journal` need `mobile`.
  Not crate-level modules: UniFFI's checksums cover each item's module path,
  and moving them changed eight checksums in Ledgeline's Swift. As built,
  `apple/ios/Generated/ledgeline_ffi.swift` regenerates byte for byte.
- **One error and outcome type for both apps**: `InvoicerApp` throws
  ledgeline-ffi's `MobileError` (never `NeedsFolder`) and its refresh reports
  ledgeline-ffi's `RefreshOutcome`, so the shared Swift (V4) handles one of
  each. Its summary record is its own (`InvoicerRefreshSummary`: `changed`,
  `notDownloaded`, `message`, `durationMs`).
- **Redirects**: WebKit ignores a scheme handler's 3xx, and the invoicer has
  two (MBR's trailing-slash 301, the PDF export link's 303). A page load
  answered with one is replayed as a page that navigates itself
  (`transport::redirect_as_document`, mbr's approach, plus a `<meta
  refresh>`). Neither runs in a frame sandboxed without `allow-scripts`, so
  the SPA's MBR frames must keep using trailing-slash URLs (S2 to confirm).
- **MBR without a watcher**: `OpenBooks::open_in` builds MBR on embedded
  storage (MBR's own `LocalVault` on `std::fs` at the root, V11, with a
  dataless probe) instead of the desktop's `LiveServer`, which can't take
  one. The refresh runs MBR's own stat diff (`Server::refresh`, after its
  first scan); a change under `.mbr/` reloads the templates, or rebuilds the
  server when the settings changed.
- **Refresh** (`app/refresh.rs`): a stamp of the books folder (size, time,
  identity, downloaded; hidden folders skipped as the watcher skips them)
  picks the candidates, which go through the watcher's own `apply_changes`;
  the journal is also compared by content on every refresh. Not-downloaded
  files the books read are never applied: their download is requested and
  the refresh is `Pending`. Books whose `ledgeline.toml` kept them closed are
  served as on the desktop and reopened by a refresh.
- **The app's own writes** are followed 250 ms later by a refresh, as the
  desktop watcher sees them (paid mirror, MBR's index, `/api/events`).
- **The PDF link**: the route builds it as `http://localhost/…`; the host
  adapter moves it onto `ledgeline-invoicer://localhost/` before Swift sees it.

