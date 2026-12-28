---
title: The iOS app
description: "Building, running and installing the iOS/iPadOS shell in apple/ios: the build script, the simulator, a device, and the gotchas."
order: 15
tags: [development]
---

# The iOS app

`apple/ios/` is a SwiftUI shell around the same SPA the desktop app embeds.
The Rust core (`crates/ledgeline-ffi`, `mobile` feature) runs
in-process, linked as a static library. The app's web view loads
`ledgeline://localhost/`, and a URL scheme handler passes every request to the
core's router. There's no socket and no port. The contract between Swift and
Rust is in `crates/ledgeline-ffi/README.md`.

The Swift is split so all three apps can share it:

- `apple/ios/Shared/` is the shell: the scheme handler, the native bridge,
  the saved-books list and its App Group storage, the session, the list and
  ledger screens, Face ID, pinch, share sheet and pickers. It never names
  `LedgelineApp`. It calls an `Engine` (`Shared/Model/Engine.swift`).
- `apple/ios/Ledgeline/` is Ledgeline's own: the `App` entry,
  `LedgelineShell.swift` (the `LedgelineApp` adapter, the sample and the
  `ShellConfig`: scheme, start page, names, icons) and
  `LedgelineSections.swift` (the section ids the bridge contract test reads).
- `apple/ios/Invoicer/` is the invoicer's: its `App` entry, `InvoicerShell.swift`
  (the `InvoicerApp` adapter, its sample and its `ShellConfig`) and the native
  host.
- `apple/ios/Reporter/` is Reporter's: its `App` entry, `ReporterShell.swift`
  (the `ReporterApp` adapter from `reporter/crates/reporter-ffi`), the log
  sheet (`LogSheet`, `LogDesk`, `TrackClient`, `LogLine`) and the requests that
  arrive from outside the page (`AppRequest`, `ReporterDesk`). The log sheet
  calls the same `/api/track` routes as the web page, in-process, so Rust stays
  the one parser and the one writer.

Reporter also has a widget extension, `apple/ios/ReporterWidgets/`, with its
widgets and the Log control. It has no Rust and never opens the books: the app
writes small JSON files to the App Group (`write_widget_files` in
`reporter-ffi`), and the widgets draw them. `ReporterWidgetKit/` (reading the
files, the views) and `ReporterIntents/` (what a button or a control asks) are
compiled into both. An intent that writes runs in the app, through
`ReporterOutside`: iOS grants access to the books' folder to the app only.

Reporter also reads Apple Health, once the user sets it up (`HealthDesk`). The
Rust side (`reporter_core::health`, through reporter-ffi's `HealthBooks`) knows
the files and has no HealthKit in it; `HealthTypes.swift` maps its ids to
HealthKit's types, and a Rust test compares the two lists. `HealthReader` reads,
`HealthNights` turns sleep samples into nights. The app needs the HealthKit
entitlement with background delivery, and the widget extension HealthKit alone,
since the Tracker widgets read today's total themselves (`HealthToday`). The
simulator has the Health app: add samples there to try it.

Reporter's page also says when to hide the native bar. A dashboard or slides
posts `{type: "chrome", immersive, hidden}`
(`reporter/web/src/lib/native/controls.svelte.ts`), and `BooksScreen` hides
the bar, the status bar and the home indicator, unless VoiceOver is on, the
menu is open or a refresh failed. The page starts under the notch then, so
Swift hands it the screen's edges as `--ll-native-top`, `-right`, `-bottom`
and `-left`, and the page passes them to the report's frame.

Each app lists a sample on its first launch and rewrites it on every open, so
it is always fresh and dated to this month. Ledgeline and the Invoicer write the same sample books
(`write_sample_books()`, `ledgeline_core::sample_books`), each into its own
`Documents/Sample` folder: Ledgeline's sample journal plus a small side
business, with a company note, four customers (one with a purchase order, one
on the Modern template), a catalog, a payment snippet, eight invoices (paid,
part paid against a deposit, voided and reissued, overdue with deferred
revenue, not yet due, a draft), unbilled time and a contractor's bill. The
files are checked in under `crates/ledgeline-core/src/sample_books/`, generated
by the invoicer's own code (`just sample-books`, `ledgeline_invoicer::sample`);
Rust moves every date by whole months into the device's current month. The
apps don't share one folder (each sample is in its app's own container), so
Ledgeline's Invoices page still offers no **Open Ledgeline Invoicer** on its
sample.

Reporter writes its own (`write_sample_reports`):
the health sample, every date moved so it ends today.

All three apps are in the App Group `group.com.zmre.ledgeline`
(`Ledgeline/Ledgeline.entitlements`). The saved list is stored in the group's
defaults and the config folder (`ui-prefs.toml`) in the group container, so
the apps share them. Bookmarks are per app, so an entry this app has no grant
for shows "Allow access". On its first launch after the update, Ledgeline
copies its old list and config folder into the group once and leaves the old
copies in place. Without the group (a build signed without it), the app falls
back to its own list and folder, and the log says so.

An include outside the granted folder (a symlink out of it, a broken link, a
file iCloud didn't sync, or a path out of the folder: `../shared/x.journal`,
`/Users/me/x.journal`, `~/x.journal`) fails the open with
`MobileError.NeedsLocate`. A `LocateItem.path` is the in-folder name, or for a
path out of the folder its spelling from the folder (`..`-relative when it
shares a folder with the grant, else absolute; `~/` as written, since the
phone has no home folder), and a glob out of the folder is one `Folder` item
for its base. Swift treats the path as an opaque key and label.
`BooksScreen` offers **Locate…** per item; `BooksStore.locate` keeps the pick
as a per-app bookmark in the entry's `located` map (that key → bundle id
→ bookmark, decoded as empty from older entries), `BooksSession.open`
resolves and accesses the picks for the session's lifetime and passes their
paths as `located`. The long-press menu's **Located Files** forgets one. The
Rust side is `ledgeline_ffi::located` and `mobile::locate`; the contract is in
`crates/ledgeline-ffi/README.md`. Both apps pass the picks: they're stored on
the shared entry.

[Mobile apps](../mobile/index.md#building-and-installing) has the steps for installing
the apps on your own device with your own team. This page is for working on them.

You need macOS with Xcode 26, the Nix dev shell (it includes the iOS Rust
targets), and `bun`.

## Commands

| Command | What it does |
|---|---|
| `just ios-build` | Builds the SPA, the release staticlibs, the Swift bindings, the xcframework and the simulator app. |
| `just ios-run` | Does the same, then boots the "iPhone 17" simulator, installs the app and launches it. |
| `just ios-test` | Runs the Swift unit tests on the simulator. |
| `just ios-device` | Builds a signed Release app for a device. |
| `just ios-install` | Installs the last device build on `$LEDGELINE_IOS_DEVICE` and launches it. |

Each recipe calls `apple/ios/build.sh [--app ledgeline|invoicer|reporter] <mode>`, and
the modes are `rust`, `build`, `run`, `device`, `install` and `test`.
`--app` defaults to `ledgeline`; `--app invoicer` builds the invoicer's app
(`invoicer-ffi`, `apple/ios/Generated/Invoicer/`), and `--app reporter`
builds Reporter's (`reporter-ffi`, `apple/ios/Generated/Reporter/`). Each app
has its own build folder, `target/ios-derived-data/<app>`. The script's header
lists its environment variables. These are the ones you'll use most:

- `LEDGELINE_IOS_DEVICE=<udid>`: the phone to build for and install on. Get
  the UDID from `xcrun devicectl list devices`. A development profile needs a
  registered device, and naming the phone lets Xcode register it.
- `LEDGELINE_SIM_DEVICE`: a simulator other than "iPhone 17".
- `LEDGELINE_IOS_SKIP_SPA=1`: reuses `web/build` as it is, which saves the SPA
  build when only Swift changed.

## How the build fits together

1. `bun run build` in `web/`. `crates/ledgeline-server/build.rs` mirrors
   `web/build` into the crate's `spa/`.
2. `scripts/ios-check.sh build` cross-compiles `ledgeline-ffi` for
   `aarch64-apple-ios` and `aarch64-apple-ios-sim`. It always uses the
   **release** profile, whatever the Swift configuration, because rust-embed
   bakes the SPA into release builds only. A debug staticlib would read
   `spa/` from disk at run time, and that path doesn't exist on a phone. The
   script's shims send only the target-side C compiles to Xcode's SDK.
3. The crate's `uniffi-bindgen` bin (feature `bindgen`) writes the Swift
   bindings to `apple/ios/Generated/`, which is checked in. It replaces
   files only when they change.
4. `xcodebuild -create-xcframework` produces `LedgelineFFI.xcframework`.
5. XcodeGen produces `Ledgeline.xcodeproj` from `project.yml`. It comes from
   `nix run nixpkgs#xcodegen` unless one is on `PATH`.
6. `xcodebuild` runs with the Nix shell scrubbed from its environment
   (`env -i`, `DEVELOPER_DIR` set to Xcode's).

The project file, the xcframework and `target/ios-*` are build products and
aren't committed.

## Gotchas

- The Nix shell sets `DEVELOPER_DIR` to a Nix macOS SDK. Never export Xcode's
  `DEVELOPER_DIR` or `SDKROOT` globally, because that breaks Nix's host
  linker. Run `xcrun` and `xcodebuild` for iOS with
  `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`.
- A global `*.sw*` ignore pattern would hide the Swift sources. The repo's
  `.gitignore` re-includes `apple/ios/**/*.swift`.
- `simctl` can't tap. In Debug builds,
  `SIMCTL_CHILD_LEDGELINE_OPEN_SAMPLE=1 xcrun simctl launch booted
  com.zmre.ledgeline.ios` opens the sample ledger at launch, which helps
  with screenshots (`com.zmre.ledgeline.invoicer.ios` opens the invoicer's
  sample books). Two more Debug-only variables go with it:
  `SIMCTL_CHILD_LEDGELINE_START_PATH="/reports?tab=bs"` opens that route
  first, and `SIMCTL_CHILD_LEDGELINE_DEBUG_JS='…'` runs a script about 1.5 s
  after the first load, for example to click a button or open the problems
  drawer. The script is a function body, so `return` hands a value back to the
  log. Take the screenshot with `xcrun simctl io booted screenshot out.png`.
- The web view runs under the native bar. `env(safe-area-inset-top)` is
  116 px on an iPhone 17 and `innerHeight` is the whole screen. Anything
  `position: fixed` near the top has to use `--ll-top-inset` (`app.css`).
- App logs go to stderr under `simctl launch --console-pty` and to the
  unified log (subsystem `com.zmre.ledgeline.ios`). Logging never writes
  journal contents. At launch the log says whether the App Group container
  resolved (`app group: …`) and what the migration copied.
- `xcrun simctl openurl booted "ledgeline-app://open?books=<id>"` tests the
  invoicer's Open in Ledgeline link, after a tap on the system's "Open in
  Ledgeline?" prompt. Without a tap, in Debug builds:
  `SIMCTL_CHILD_LEDGELINE_OPEN_URL="ledgeline-app://open?books=<id>"`. The id
  is the saved entry's, from the group's defaults.
- The other way, Ledgeline's Invoices page links to
  `ledgeline-invoicer-app://open?books=<id>` (the Invoicer's URL type).
  Ledgeline hands the link to Rust (`LedgelineApp.setInvoicerLink`) only for
  a folder entry, and only once `canOpenURL` says the Invoicer is installed;
  the page follows it and the web view opens it outside the app. Test it
  the same way, with the Invoicer installed:
  `xcrun simctl openurl booted "ledgeline-invoicer-app://open?books=<id>"`.
- Reporter's links work the same way:
  `xcrun simctl openurl booted "ledgeline-reporter-app://log?account=body:weight"`.
  In Debug builds, `LEDGELINE_OPEN_SAMPLE` and `LEDGELINE_OPEN_URL` together
  open the sample and then the link.
- SwiftUI's `Menu` never says that it opened, and hiding the bar closes it. So
  the hamburger is a `UIButton` (`Shared/Views/LedgerMenu.swift`).
- Opening a ledger asks for Face ID or the passcode (per-ledger, on by
  default). A simulator with a passcode shows the passcode sheet. To use
  Face ID instead, enroll it with `xcrun simctl spawn booted notifyutil -s
  com.apple.BiometricKit.enrollmentChanged 1` then `notifyutil -p
  com.apple.BiometricKit.enrollmentChanged`, and answer each prompt with
  `notifyutil -p com.apple.BiometricKit_Sim.pearl.match` (or
  `pearl.nomatch`). With neither, the ledger opens and the log says so.
- `simctl` can't swipe or pinch either. A `LEDGELINE_DEBUG_JS` script can
  dispatch `PointerEvent`s with `pointerType: "touch"` on a journal card
  to drive its swipes and long press. A pinch sends the page's
  `ledgeline:zoom` event, which a script can dispatch directly.
