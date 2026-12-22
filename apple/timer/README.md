# Ledgeline Timer

The Invoicer's menu bar timer for macOS: a separate app, Swift and AppKit
only (no web view, no SwiftUI), shipped inside the Invoicer at
`Ledgeline Invoicer.app/Contents/Library/LoginItems/Ledgeline Timer.app`.
Bundle id `com.zmre.ledgeline.invoicer.timer`, `LSUIElement` (no Dock icon).

The logic is Rust: `TimerCore`, from `invoicer-ffi` built with
`--no-default-features --features timer` and linked as a staticlib. The Swift
here only calls it and shows what it returns.

The Invoicer opens it by its path with `/usr/bin/open`
(`invoicer/crates/ledgeline-invoicer/src/app/timer.rs`), one of two ways:

- Asked to (its "Open the menu bar timer" buttons, the app menu's Open Menu
  Bar Timer): `open <app> --args --open-panel`. A running Timer gets a reopen
  (`applicationShouldHandleReopen`) and opens its panel; a fresh one sees
  `--open-panel` and opens it once its status item has a frame.
- As the Invoicer's window starts, when `menuBarTimer` is `on` and no app with
  this bundle id is running: `open -g <app>`. The Timer starts behind the
  window, with no panel but the first-launch welcome.

## Layout

| Path | What |
|------|------|
| `Sources/AppDelegate.swift` | The app: status item, menu, toast, global keys, wiring to `TimerCore` |
| `Sources/PanelController.swift`, `PanelViews.swift` | The non-activating key panel under the status item |
| `Sources/AccountSearchView.swift` | Other… search, also the pin pickers in Settings |
| `Sources/SettingsWindowController.swift`, `KeyRecorder.swift` | Settings |
| `Sources/HotKeys.swift`, `KeyCombo.swift` | Carbon hotkeys; the `ctrl+alt+cmd+t` text form |
| `Sources/Toast.swift` | The click-through confirmation under the menu bar |
| `Sources/Places.swift` | The parent Invoicer, and Start at login (`SMAppService.mainApp`) |
| `build.sh` | Compiles and assembles the bundle; used by `just timer` and `flake.nix` |

The UniFFI bindings are compiled as their own module, `TimerFFI`, which the
app imports. `build.sh --ffi DIR` builds it from the bindings UniFFI
generates from the library in `DIR`. They are never committed (see
`invoicerTimerFfi` in `flake.nix`): both builds generate them from the very
library they link.

## Build and run

```sh
just timer   # Rust staticlib + bindings, then the app; runs it in the foreground
```

The app logs to the unified log (`subsystem == "com.zmre.ledgeline.invoicer.timer"`);
`just timer` runs it with `OS_ACTIVITY_DT_MODE=1`, so the log shows on stderr.
It reads and writes the real `ui-prefs.toml` (`[timer]`) and the books it is
given, like the installed app. To have a development Invoicer open this
build rather than its nested copy, start the Invoicer with
`LEDGELINE_TIMER_APP="$PWD/target/timer/Ledgeline Timer.app"`.

The release build is `nix build .#invoicerMacApp`; `.#invoicerTimerApp` is the
Timer alone.

### Toolchain traps

- nixpkgs' `swiftc` links through its cc-wrapper clang, which records its own
  SDK 14.4 in `LC_BUILD_VERSION` unless `DEVELOPER_DIR_arm64_apple_darwin`
  names the newer one. `build.sh` sets it and fails if the binary records any
  SDK but `TIMER_SDK`'s.
- `nix shell nixpkgs#swift` has no default SDK ("no such module AppKit"); the
  SDK is `apple-sdk_27`, the one swift 6.4 propagates.
- The ledgeline dev shell exports SDK 14.4's `SDKROOT` and `DEVELOPER_DIR`, so
  `just timer` runs `build.sh` under `env -i` in a `nix shell`.
- SwiftUI's `@State` is a macro only Xcode provides with this toolchain: AppKit only.

### macOS behaviours the code relies on

- A click on our own status item reaches the panel's global outside-click
  monitor (as a mouse-down) before the button's action; the monitor ignores
  points inside the status item's window, or the panel would reopen.
- The monitor sees no ⌘Tab, ⌘Space or click in a window of ours, so the
  panel also closes when it resigns key; with the pointer on the status item
  it doesn't, for the same reason.
- `NSCalendarDayChanged` and `NSSystemClockDidChange` arrive on any thread:
  observe with a block on the main queue, never a selector on a main-actor
  object (Swift 6 traps).
- The status item has no frame for about a second after it is created; the
  first-launch welcome, and the panel of a launch with `--open-panel`, open
  after that, and the panel falls back to the top right of the screen when
  the item has no place.
- The panel needs the hidden Edit menu for ⌘C/⌘V/⌘A in its fields.
- Every quit reaches `applicationShouldTerminate`, which asks before quitting
  while my timer runs, except at a logout, restart or shutdown, so it never
  holds those up: their quit Apple event carries a `kAEQuitReason`, and
  `NSWorkspace.willPowerOffNotification` comes first, counting for 60
  seconds (a cancelled logout doesn't silence the question for good). The
  running timer stays in the time file.
- Only an installed copy (its Invoicer in `/Applications` or
  `/Applications/Nix Apps`) touches `SMAppService`: reading the status from a
  development build re-points macOS's login item record at it.
