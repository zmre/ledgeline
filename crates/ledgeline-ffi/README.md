# ledgeline-ffi

The UniFFI library an iOS app links to run Ledgeline. It runs the desktop
server's router in-process behind a custom URL scheme, over a folder (or one file)
the user granted from Files or iCloud Drive. Not published; internal to this
workspace. Plan: `plans/26-platform-readiness.md` (A3).

The Swift shell is `apple/ios/` (plan 42), modelled on mbr's iOS shell
(`mbr-markdown-browser/apple/ios/`, with `design/ios-architecture-research.md`
for the reasoning). This crate is modelled closely on mbr's `crates/mbr-ffi`
(`src/mobile/`).

## Building

- Host tests: `cargo test -p ledgeline-ffi --features mobile` (part of
  `just engine-test` and the flake's `tests` check).
- iOS type-check: `just ios-check` (`scripts/ios-check.sh`). It needs macOS,
  Xcode, and the dev shell's iOS std targets (`rustToolchainDev` in
  `flake.nix`). `scripts/ios-check.sh build` builds the release staticlib,
  `target/aarch64-apple-ios[-sim]/release/libledgeline_ffi.a`. The script
  sends only the target-side C compiles (rustls' `aws-lc-sys`) to Xcode's
  SDK. Everything else keeps the nix toolchain.
- Bindings: proc-macros only, so there's no UDL and no build script. The
  crate's own `uniffi-bindgen` bin (feature `bindgen`, which adds uniffi's
  `cli`) generates the Swift from the built library: `cargo run -p
  ledgeline-ffi --features bindgen --bin uniffi-bindgen -- generate --library
  target/aarch64-apple-ios/release/libledgeline_ffi.a --language swift
  --out-dir …`. `apple/ios/build.sh` does all of this (see
  `docs/development/ios.md`).

The UniFFI exports compile on Apple targets only (`target_vendor = "apple"`,
which includes macOS, so the host tests exercise them there). Elsewhere the
crate is plain Rust.

## Exported API

```text
LedgelineApp.open(rootPath, mainFile, cacheDir?, configDir?, coordinator?, located: [String: String]) throws -> LedgelineApp
LedgelineApp.openFile(path, configDir?, coordinator?) throws -> LedgelineApp
app.handle(method, url, headers: [Header], body: Data) async throws -> LedgelineResponse
app.refresh() async throws -> RefreshSummary
app.accessToken() -> String
app.tokenInitScript(origin?) -> String
app.rootPath() / mainFile() / isSingleFile() / isEditable()
response.status() / headers() / nextChunk() async / readAll() async
setMaterializeDatalessFiles(Bool) / materializesDatalessFiles()   // debug toggle
```

Errors are `MobileError`: `Open`, `NotDownloaded { paths }`, `NeedsFolder`,
`NeedsLocate { items, message }`, `InvalidRequest` and `Internal`. HTTP failures (401, 409, 503 and so on) come
back as responses, not errors.

## The Swift-side contract

### Scheme handler → `handle()`

- Register a `WKURLSchemeHandler` for `ledgeline` and load the SPA from
  `ledgeline://localhost/` (the `MOBILE_ORIGIN`).
- For each `WKURLSchemeTask`, pass the method, full URL, headers and body to
  `handle()`. Send `status` and `headers` back as an `HTTPURLResponse`, then
  stream `nextChunk()` until it returns `nil`. If a chunk errors, fail the
  task.
- `Accept-Encoding` is stripped, so bodies are never compressed. WebKit doesn't
  decode a scheme handler's bodies.

### The token

The bearer token is still required in-process (`Security::in_process`). A
scheme handler receives every request its web view makes, including one from
a foreign page that ends up loaded in it. Install `tokenInitScript()` as a
`WKUserScript` (`.atDocumentStart`, main frame only). It sets
`window.__LEDGELINE_TOKEN__` only on the Ledgeline origin, exactly as the
desktop WebView gets it. Also keep the web view on `ledgeline://localhost` in
`decidePolicyFor` and open other links externally.

### `FileCoordinator`: writes, conditionally

Implement it with `NSFileCoordinator`. Reads never cross the boundary, because
Rust reads with `std::fs`. Every call comes from a Ledgeline background thread
and may block. Paths are absolute.

- **`coordinatedReplace(path, contents, expectedLen, expectedHash)` is
  conditional.** Inside the coordinated `.forReplacing` write block:
  1. Refuse with `CoordinatorError.Changed` if `path` is missing, is a
     symlink, or isn't a regular file.
  2. Read the file, then compare its byte length to `expectedLen` and its hash
     to `expectedHash`. On any mismatch, throw `Changed` and write nothing.
  3. Otherwise, replace the file atomically (item-replacement directory, then
     `replaceItemAt`).

  The hash is **FNV-1a 64-bit** as **16 lowercase hex digits**, zero-padded.
  Start with `h = 0xcbf29ce484222325`. For each byte: `h ^= UInt64(b);
  h = h &* 0x100000001b3`. Test vectors:

  | Input      | Hash               |
  |------------|--------------------|
  | `""`       | `cbf29ce484222325` |
  | `"a"`      | `af63dc4c8601ec8c` |
  | `"foobar"` | `85944171f73967e8` |

  This is how Ledgeline's external-change guarantee crosses the seam: an edit
  synced in from another device between the app's read and its write gets a
  409, never a silent overwrite. Rust runs the same check first, so a stale
  edit is usually refused before Swift is called. Only the coordinated block
  makes the check atomic with the write. Identity (inode) is not compared on
  this path, because providers replace inodes when they sync.
- **`coordinatedCreate(path, contents)`** is exclusive. If anything already
  exists at `path`, throw `AlreadyExists`.
- **`coordinatedCreateDirectory`** and **`coordinatedRemove`** do what their
  names say.
- **`requestDownload(paths)`** starts the downloads and returns at once. For
  iCloud use `startDownloadingUbiquitousItem(at:)`; for other providers, a
  coordinated read on a background queue.

`coordinator: nil` writes with plain `std::fs`. That's only right for a folder
inside the app's own container.

### Not-downloaded files

Dataless files (`SF_DATALESS`) and legacy `.Name.icloud` stubs are reported as
not downloaded. Ledgeline's runtime threads also set `setiopolicy_np(…
MATERIALIZE_DATALESS_FILES_OFF)`, so a read never blocks on the network. How
it shows up:

- **At open:** `MobileError.NotDownloaded(paths)`. The downloads have been
  requested, so open again when they land.
- **During a request:** a `503` with `Retry-After: 2`.
- **On refresh:** `RefreshOutcome.Pending` with `notDownloaded`. The open
  editor isn't disturbed.

### Bookmarks and opening

- Keep a security-scoped bookmark for the granted folder (or file). Resolve
  it, call `startAccessingSecurityScopedResource()`, then `open()` or
  `openFile()`. Stop accessing only after the `LedgelineApp` is dropped.
- `openFile()` sees only that file. A journal with `include`s fails with
  `NeedsFolder`: ask for the folder and `open()` it instead.
- A folder's journal that includes files outside the folder (a symlink out
  of it, a broken link, or an included file that isn't there, such as a link
  iCloud didn't sync) fails with `NeedsLocate`. Each `LocateItem` names one
  unit by its place in the folder (`path`: `shared.journal`, or `archive` for
  a folder link on the way to `archive/2026.journal`), says whether to pick a
  file or a folder (`kind`), and may carry the last component of where the
  link pointed (`hint`). An include that leaves the folder by a path
  (`include ../shared/rules.journal`, an absolute path, `~/x.journal`) is
  named by that path from the folder (`../shared/rules.journal`; absolute when
  it shares nothing with the folder; `~/x.journal` as written), and a glob
  out of the folder by its base folder (`kind: Folder`). Treat `path` as an
  opaque key. One failed open lists all of them: Rust re-parses
  with each found item standing in as an empty file to reach the next (at
  most 16 re-parses). Keep each pick as a security-scoped bookmark, resolve
  and `startAccessingSecurityScopedResource()` them before the next `open()`,
  and pass `located: [path: pick's file path]`. Keep accessing them until the
  `LedgelineApp` is dropped. Rust reads and conditionally replaces those
  includes at the picks, through the `FileCoordinator` with the pick's own
  path; it never creates, removes or unconditionally writes there. A pick
  counts only while the folder has nothing of its own at that name (the name
  is missing or is a link), and a pick in a hidden (dot-named) folder is
  refused.
- Precedence when an open fails for several reasons: `NotDownloaded`, then
  `NeedsFolder` (a file opened on its own), then `NeedsLocate`, then `Open`.
- The Rust recents store (`ledgeline::recents`) holds opaque tokens. To have
  Ledgeline remember journals, store the bookmark *id* there with
  `RecentLocation::new(id)`. The bookmark data itself stays with the app.

### Refresh on foreground

There's no file watcher. Call `refresh()` on `scenePhase == .active`, on
pull-to-refresh, and a few seconds after a `Pending` outcome:

- `Unchanged` is cheap: each file is read and compared, and nothing is
  reparsed.
- `Reloaded` means a new snapshot is live. The SPA's own 30 s poll picks it
  up, or reload the page (`evaluateJavaScript("location.reload()")`).
- `Failed` means the journal no longer parses (a bad edit synced in). The last
  good snapshot is still served. A later clean refresh rebinds the editor;
  `editable` says whether writes are live. When the cause is an include
  outside the folder, `needsLocate` lists it as `NeedsLocate` would: open
  again to ask for it.

### App directories

- `cacheDir` (the app's `Caches/`, per ledger) holds the staging area for
  dropped statements.
- `configDir` is where the app-wide stores live, `ui-prefs.toml` (the view
  settings) above all. Pass the app's `Application Support/Ledgeline`, the
  same for every ledger; it's created on first write. With `nil` the view
  settings are kept in memory only and the SPA warns that there's no config
  folder.
