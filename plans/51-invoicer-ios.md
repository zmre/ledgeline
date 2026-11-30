# Plan 51: Invoicer iOS / iPadOS app

Status (2026-11-29): phases 1–3 built and installed on Patrick's iPhone;
sample books (V14) built; phase 4's horizontal-overflow sweep done (393 /
744 pt at 100–200 %, `invoicer/web/e2e/narrow.e2e.ts`); swipe actions
built (see the phase 4 swipe build log); the 1024 pt sweep still to do. Spikes: S1 = invoicer-ffi's tests; S2 holds
(MBR frames render with the injected token); S3 = a bookmark does NOT
resolve across apps, so "Allow access" (V3) is the normal path; S4: Patrick
checked the phone's PDF by eye and found it the same as, or close enough
to, the desktop's (2026-11-29). Not for the App
Store: a development-signed build installed straight onto Patrick's devices,
as with Ledgeline's (plan 42).

Phone invoices reflow to the screen (the templates' own narrow rule); a
page that can't get narrow enough is scaled down whole. Patrick kept that
over a scaled 8.5 in sheet (2026-11-29).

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
| V11 | **Dataless files** (built 2026-11-29, [build log](#dataless-files-build-log-2026-11-29)): only the journal, its includes, `ledgeline.toml` and MBR's `.mbr/` keep the books from opening (`MobileError::NotDownloaded`, as Ledgeline's app; the open retries). Any other note, template, catalog or time file that is not downloaded is **never silently dropped**: the books open without it, its download is requested (one coordinator call), `InvoicerApp::not_downloaded()` / `GET /api/books` `downloading` name it and the SPA shows a quiet "Downloading N files from iCloud: …" line until the refresh that finds it downloaded reads it in. The Swift session refreshes after such an open and after every `Pending`, backing off 3 s → 30 s, until nothing is pending or the session closes. While a note is missing, **New invoice and Send answer `503 downloading`** (a missing draft's number could be reused; a Send needs the company and customer notes); the time routes answer the same while a time file is missing. MBR keeps its own `LocalVault` on `std::fs`, wrapped so its download requests reach the coordinator and it never reads a file the probe calls not downloaded; its "Downloading" page (`Refresh: 2`) stands in for a page it can't read yet. |
| V12 | **Hidden in the app**: nothing the desktop needs a host for that iOS lacks. Everything in the SPA stays (the template editor included: usable on an iPad, awkward on a phone, not hidden). Revisit after phase 4's audit.                                                                                       |
| V13 | **Face ID, pinch zoom, edge-swipe back, privacy cover**: the shared Swift (V4), so both apps behave alike. Face ID is per books entry (shared list, V2), so a lock set in one app applies in the other.                                                                                                       |
| V14 | **Sample books** (Patrick, 2026-11-29: "much like with Ledgeline, we should have a default example repo — the same repo, but enriched with invoices"). The invoicer's sample is Ledgeline's sample journal, moved into this month as Ledgeline's is, plus Juniper Studio, the household's side business: a company note, four customers, a catalog, a payment snippet, the Classic starter, eight invoices (1001–1008) and a week of unbilled time. **Generated, not checked in**: `ledgeline_invoicer::sample::write_sample_books(folder, today)` (FFI `write_sample_books`) runs the invoicer's own code (customer and snippet creates, drafts, Send, Apply deposit, Void, the reconciler, time setup and entries), every date relative to `today`; one `today` always writes the same bytes. Payments are what a bank import plus Ledgeline's Match leave. Accrual books (the declared `kpi: receivable` turns the gate on; no `[books]` keys). Rewritten on every open, as Ledgeline's sample is: only the entries the sample writes are removed, and only in a folder holding its `.invoicer-sample` marker. Listed on the invoicer's first launch ("Sample books"), as Ledgeline's. |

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
  Ledgeline's (`installNativeBridge({sections, navigate, refresh})`;
  Ledgeline passes `SECTION_IDS`, which stays in packages/ui as its list).
- Invoicer `sections[].id` ∈ `home invoices to-bill time customers catalog
  snippets templates settings` (`INVOICER_SECTION_IDS`,
  invoicer/web/src/lib/native/menu.ts): exactly the sidebar's links that are
  sections, in its order, Settings last. `to-bill` and `time` come and go
  with the sidebar's; today it always shows both (Time's page is where
  tracking is set up), so the menu does too (built 2026-11-29; the plan had
  "only once time tracking is set up"). Time accounts is no section (Time's
  pages link it); its page is titled "Time accounts" with none active.
- Title: the current sidebar link's label, else the page's own (New invoice,
  New customer, Note), else "Invoicer".
- Invoicer actions, in menu order: a running timer (`time-tracker`,
  "Timer: <account> running", opens Track); the New menu's choices
  (`new-invoice`, `new-deposit-invoice`, `new-customer`, `new-catalog-item`,
  `new-snippet`, `new-template`, `bill-time` once tracking is set up); a
  page's own, coming and going with its state (`save`, `discard`, `send`,
  `rebook`, `export-pdf`, `share`, `edit`, `apply-payment`,
  `update-from-company`, `cancel-edit`, `new-invoice-for-customer`, `email`,
  `open-portal`, `duplicate`, `customize`, `delete`), then `void`,
  `delete-draft` (`destructive`: each confirms); the stopped lamp last
  (`time-tracker`, "Time tracker" / "Set up time tracking"). Catalog,
  Snippets and Templates register their New under the menu's id with a
  lower order, so the in-place New wins the dedupe.
- In the app the sidebar is not drawn at all (rather than collapsed like
  Ledgeline's header): nothing else is anchored in it, and its own keys (`N`,
  `T`) would open a menu or panel nobody could see.
- Overlays: ConfirmDialog, DialogShell and the time dialogs close on `back()`
  through `dismissible`; SaveDiscardDialog, AddCustomerDialog,
  ContractPicker, DeferralPopover and the Send panel's and Totals notice's
  inline prompts register with `registerNativeOverlay`.
- The contract tests (`web/src/lib/native/contract.test.ts`) gain an
  invoicer twin (`invoicer/web/src/lib/native/contract.test.ts`) that reads
  `apple/ios/Invoicer/InvoicerSections.swift` (`enum InvoicerSectionID`).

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
- Built 2026-11-29 (branch `2026-11-29-ios-shared-shell`): the split
  (`Shared/` + `Ledgeline/{LedgelineMobileApp,LedgelineShell,
  LedgelineSections}.swift`), the App Group, per-app bookmarks with "Allow
  access", the migration, `ledgeline-app://open?books=<id>` and
  `build.sh --app`. An app plugs in with an `Engine` adapter
  (`Shared/Model/Engine.swift`), a `ShellConfig`, a `NativeSections` enum and
  an `App` whose root is `RootView()` over `AppModel(config:)`. Deviations
  from the table above: the Face ID field kept its plan 42 name
  (`requireUnlock`), and entries also carry `location` (the picker's start,
  V3) and `owner` (a sample shows only in its own app).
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


## Sample books build log (2026-11-29)

Built on branch `2026-11-29-invoicer-sample` (V14).

- **Where**: `invoicer/crates/ledgeline-invoicer/src/sample.rs` (a public
  module in every build, so a desktop hook can reuse it), exported as
  `invoicer_ffi::write_sample_books(folder, today_iso) -> books.journal`
  (`MobileError::InvalidRequest` for a bad date or a folder with other
  books, `Internal` for a failed write). Swift: `InvoicerShell.sample`
  ("Sample books", scopes `[.folder, .sample]`); `localToday()` moved to
  the shared `SampleBooks` so both apps date their samples the same way.
- **The journal** is `ledgeline-server`'s `sample.journal` itself
  (`include_str!` across crates; this crate isn't published, and flake.nix
  already keeps the file), shifted by `date_shift`, with the business's
  three account declarations appended. One file: Send books date-ordered,
  so an included copy of the sample would have received the invoices
  anyway. The sample's header comments keep their authored dates, as in
  Ledgeline's sample.
- **The story** (T = today): 1001 Bluebird Bakery T-110, $2,750, paid T-101;
  1002 Northwind Traders deposit T-80, $3,000, paid T-73; 1003 Maya Patel
  T-64, voided T-62; 1004 its reissue T-62, $950, paid T-50; 1005 Harbor
  Dental T-55, $830, unpaid, 25 days overdue; 1006 Northwind final T-21,
  $6,570 less the $3,000 deposit = $3,570, $2,000 paid T-6; 1007 Bluebird
  T-12, $340, due T+3; 1008 Harbor Dental draft dated T, $150. Dashboard:
  $2,740 outstanding ($830 overdue, $1,910 not yet due), $2,000 paid in
  30 days, 9.3 days to pay over 3 invoices. Time: six unbilled entries over
  the last nine days (customers' time accounts bill as `DEV`).
- **Payments** are written as a bank import plus Match would leave them
  (`JournalEditor::add_transaction`, date-ordered; `match:` on both legs),
  with fixed ids `pd<number>`: `Loaded::link_payments` draws random ids, as
  does Void's reversal link, which is renamed to `vd<number>`. That keeps
  the output byte-identical for one `today` (tested).
- **Rewrite safety**: `OWNED` (the marker, `books.journal`, `ledgeline.toml`,
  `company/`, `customers/`, `invoices/`, `time/`, `time.journal`,
  `time-accounts.journal`, `recognition.journal`, `.ledgeline-invoicer/`)
  is all that is ever removed, and only when `.invoicer-sample` is there.
- **Desktop**: no hook. The invoicer has no onboarding or "Try with sample
  data" (it opens a journal or the last books); left for when it gets one.
- **Simulator (iPhone 17, iOS 27)**: listed on first launch; opens in 15 ms
  after the write; dashboard, list and invoice 1006 as designed. **S2**:
  the SPA's MBR frame (`/invoices/…%201006/`, `sandbox="allow-same-origin"`)
  renders the Classic template over `ledgeline-invoicer://` with the
  injected bearer token, so V7 holds. Not checked: whether WebKit keeps a
  custom-scheme cookie (V7 makes it moot). The sample entry asks for Face ID
  like every entry (`requireUnlock` defaults on), Ledgeline's sample too.

## Phase 4 swipe build log (2026-11-29)

Built on branch `2026-11-29-invoicer-swipe`: the same gesture vocabulary as
Ledgeline's journal cards (plan 42 phase 3).

- **Shared machinery** moved from `web/src/lib/journal/` to
  `packages/ui/src/components/swipe/`: `swipe.ts` (thresholds, pure; its
  tests moved with it), `swipeOpen.svelte.ts` (one card open at a time,
  across every list; ids are now `string | number`), `SwipeCard.svelte`
  (leading action, trailing buttons, long press, haptics) and `touch.ts`
  (`touchOnly()` = no `any-pointer: fine`; `swipeCards()` = touch-only and
  below `md`). Additions, none of which Ledgeline's journal uses, so it is
  unchanged: `SwipeAction.ariaLabel` (VoiceOver's reading of a revealed
  button), `SwipeAction.destructive` (a tap ticks the `warning` haptic), and
  a card with no trailing actions no longer opens leftward.
  `testing/swipe.ts` is a synthetic finger for component tests.
- **Cards, not swiped tables**: the invoice and customer tables scroll
  sideways on a phone, and a row can't both scroll the table and swipe. So
  on a touch-only device below `md` those two lists render two-line cards
  (the number / name stays the card's one link, a tap opens it, the cursor
  keys still work); with a mouse, or at `md` and up (an iPad), the tables
  are as before and nothing swipes.
- **How a step runs**: every swipe action is something the row's page
  already does, reached the way that page reaches it. A step needing a
  dialog or panel navigates with `?do=<step>` (as the New menu's `?new=1`);
  the page drops the parameter (replace), then opens its own confirmation.
  The map is `invoicer/web/src/lib/rowSwipes.ts` (pure, tested per status).

| List              | Row                         | Swipe right                         | Swipe left reveals                           | Long press |
|-------------------|-----------------------------|-------------------------------------|----------------------------------------------|------------|
| Invoices          | draft                       | Send… (editor's Send dialog)        | Edit, Delete… (editor's Delete draft dialog) | Edit       |
| Invoices          | sent, owed (open/partly/overdue) | Share… (invoice page's Send panel)  | Edit, Void… (editor's Void dialog)           | Edit       |
| Invoices          | sent, paid                  | Open                                | Edit, Share…, Void…                          | Edit       |
| Invoices          | void                        | Open                                | nothing                                      | Open       |
| Invoices          | no status                   | Open                                | Edit                                         | Edit       |
| Customers         | any                         | New invoice (`/new?customer=`)      | Edit (`?do=edit`), Email (`?do=email`, only with a billing email) | Open |
| To bill           | a period / Everything unbilled | Bill… (the row's own dialog)     | nothing                                      | none       |

  Share… shares the current PDF through the app's share sheet as the menu's
  Share… does; with no PDF yet, or no share sheet (a browser), it runs
  Export PDF as Shift+P does, and Share… follows from the panel. Void… is
  offered on sent invoices only (the editor also offers it on drafts, where
  Delete draft… is the swipe's choice).
- **Haptics**: as Ledgeline's, light on crossing the commit line and on a
  long press, success when the leading action runs; warning when a
  destructive revealed button (Void…, Delete…) is tapped.
- **Skipped**: Dashboard (its recent invoices are a sideways-scrolling row
  of cards, so a swipe would fight the scroll; its figures are links);
  time entries (a table with pick boxes, an inline editor and visible
  Edit/Delete buttons per row: it would need a card layout of its own;
  revisit if the phone audit wants one); To pay, catalog, snippets,
  templates (no single obvious, safe step).
- **Accessibility**: every action is also on the item's page and in the
  app's menu (`edit`, `send`, `void`, `delete-draft`, `export-pdf`, `share`,
  `new-invoice-for-customer`, `email`); the revealed buttons carry labels
  such as "Void invoice 1005"; the leading band is `aria-hidden`.
- **Checked**: unit and component tests (packages/ui, invoicer/web, web);
  by hand in mobile WebKit (393 pt, no fine pointer, native markers) against
  the sample books: cards, reveal, one open at a time, Void… and Send…
  dialogs, long press, tap, customer Edit and New invoice, To bill's Bill…,
  no sideways scroll. `invoicer/web/e2e/swipe.e2e.ts` (WebKit, read-only,
  "pages" project) not yet run. Not checked: a real finger on the device,
  and Share… through the real share sheet.




## Dataless files build log (2026-11-29)

Built on branch `2026-11-29-invoicer-dataless` (V11, Patrick: "do we show
the templates, customers, etc., properly?"). A dataless file is one a
provider lists (name, size) without its bytes; on the app's runtime threads
a read of one fails at once (`iopolicy`), and `CoordinatedVault` refuses it
from the stat before reading.

### Before (as of `da4359cd`)

| File | What happened when it was not downloaded |
|------|------------------------------------------|
| journal + includes | Fine (a): open failed `NotDownloaded`, the open screen retried every 2 s for 2 min; a refresh held the journal back (`Pending`). |
| `ledgeline.toml` | (d) The books "opened" unopened: every page `409` "ledgeline.toml can't be read.", Settings showed it as a problem. Reopened only by the next refresh (foreground or menu). |
| `.mbr/` (config, MBR templates) | (d) The open failed "MBR configuration: …" with no retry (read with `std::fs`, not through the tracking vault: inferred, not run). A refresh never requested a dataless `.mbr/` file (its filter skipped hidden paths). |
| `customers/*.md`, company note, catalog, snippets | (b) Silently missing: the scan skipped an unreadable note with a log line. The tracking vault had requested its download, but the open cleared that record and scheduled no refresh, so the customer, catalog items or snippet stayed missing until the app came back to the foreground or the menu's Refresh. With the company note missing, a Send froze no company details. |
| `invoices/*.md` | (b) Missing from the list, the dashboard and the counts. A missing **draft's number could be handed out again** by New invoice (numbering reads the index, and drafts aren't booked). |
| templates (`invoices/tpl/*.html`) | (b) The books' copy of a starter (Classic) listed as a starter "not copied in"; a custom one missing from the list and the dropdown. An invoice page using it: MBR polled 3 s for the download, then its "Downloading" page, but MBR's `LocalVault::request_download` is a no-op, so only the next invoicer refresh asked for it. |
| an invoice's MBR page | MBR's "Downloading" page (`503`, `Refresh: 2`), same no-op request. |
| time files | (d) Time routes `422` "the time roll-up does not parse: /private/var/…/time/2026-11.timedot: …not downloaded…" (a full local path in the message). |
| kept PDFs, contracts, images | Not read by the invoicer: listed with `read_dir`, handed to Quick Look / the share sheet by path (the system downloads them). MBR's static route: `503` + the same no-op request. |
| MBR's scan | (c) Risk, inferred from MBR's code (not reproducible without a provider): MBR reads frontmatter on rayon's threads, which don't have the fail-fast policy, through a `LocalVault` that doesn't check availability before reading, so a dataless note blocks the scan on its download; the refresh waits for the scan. |
| Swift retry | `Pending` retried every 3 s forever; a retry landing during another refresh was dropped (and the chain with it); a refresh in flight at close could schedule another. |

### After

| File | Open | Until downloaded | Once downloaded |
|------|------|------------------|-----------------|
| journal + includes | `NotDownloaded` (unchanged) | open screen retries | opens |
| `ledgeline.toml`, `.mbr/**` | `NotDownloaded` naming them, downloads requested (`opening_not_downloaded`, looked for only after a failed open); a refresh of unopened books says `Pending` | open screen retries | opens |
| notes (customers, invoices, company, catalog, snippets), templates, time files | opens without them; downloads requested at once; `not_downloaded()` and `/api/books` `downloading` name them | notice in the SPA; New invoice and Send `503 downloading` while a note is missing; time routes `503 downloading` while a time file is; the refresh says `Pending` and asks again | the refresh reads them in (`Reloaded`, the page reloads), the notice goes |
| an MBR page or its template | MBR's "Downloading" page, `Refresh: 2`; its request now reaches the coordinator (`MbrVault`) | page retries itself | renders |

- **Where**: `app/refresh.rs` (`FolderStamp::not_downloaded` includes
  `.mbr/`; `OpenBooks::needed`, shared by the open and the refresh; the
  pending list in `RefreshState`; `MbrVault`; `opening_not_downloaded`),
  `app/books.rs` (`open_in` requests and records; `downloading`,
  `downloading_notes`), `app/api.rs` (`downloading`, `downloadingFrom` on
  `/api/books`, from the folder's location as MBR tells the provider;
  `wait_for_downloads`, `wait_for_time_downloads`), `mobile.rs`
  (`Served::open` → `OpenRefused { message, not_downloaded }`;
  `Served::downloading`), invoicer-ffi (`InvoicerApp::not_downloaded`,
  `with_vault_probed`), the SPA (`DownloadingNotice` in the layout,
  `lib/downloads.ts`), Swift (`Engine.pendingDownloads`, default 0 so
  Ledgeline's app is unchanged; `BooksSession`: refresh after such an open,
  back-off, a refresh asked for during another runs once more after it,
  nothing scheduled after close).
- **Why block New and Send, not every write**: those two read what a
  missing note would change (the next number, the company's and customer's
  details). Editing a downloaded draft, payments and time entries don't.
- **No placeholder rows** in the lists: a not-downloaded note's type is in
  its frontmatter, so a list can't know it is a customer or an invoice. The
  notice names the files instead. The templates page still shows the
  books' Classic as a starter "not copied in" while it downloads (copying
  it in is refused: the file exists).
- **Tests** (`invoicer-ffi/src/dataless_tests.rs`, every platform): nothing
  but a provider can set `SF_DATALESS`, so a file whose mtime is a magic
  2001 date stands in, for the books' vault (`EvictableVault`, refusing its
  reads as `CoordinatedVault` does, recording download requests) and for
  MBR (the same rule as its probe). Over the sample books: a customer, an
  invoice, the Classic template, the catalog, the company note and a time
  file not downloaded → opens, all six requested and named, counts short,
  New/Send/time `503 downloading`, MBR's page "Downloading", refresh
  `Pending`; "downloaded" → `Reloaded`, every count as before, the page
  renders, New works. A template evicted under an open page: MBR's request
  reaches the books' vault. The journal and `ledgeline.toml`: `NotDownloaded`
  naming them, then open once downloaded.
- **Not verified**: on a device (the recipe below); whether WebKit honours
  MBR's `Refresh` header inside the SPA's sandboxed frame (otherwise the
  frame refreshes on the next change event); the `.mbr/` open failure and
  the rayon stall (both inferred from code); the simulator (no iCloud
  account signed in, so no dataless files).

### Trying it on the iPhone or iPad

`brctl evict` on the Mac evicts the Mac's copy only: each device keeps its
own, so the phone still has the file. Evict on the device:

1. Swipe the Invoicer away (so its next open is the first read).
2. Files → iCloud Drive → the books folder. Long-press a customer note
   (`customers/…md`) → **Remove Download**; the same for an invoice note,
   `invoices/tpl/classic.html` and the company note. Each shows the cloud
   icon. (Remove Download on a folder evicts everything in it.)
3. Optional: Airplane Mode, so the downloads wait and there is time to look.
4. Open the Invoicer and the books. Expected: they open; every page has a
   line "Downloading 4 files from iCloud: …. They appear here as they
   arrive."; the customers and invoices lists are one short; New invoice
   says "3 notes of these books are still downloading; start the invoice
   once they're here" (the template is not a note); the evicted invoice's page (from a link) shows MBR's
   "Downloading from iCloud…".
5. Airplane Mode off: within 3–30 s the line goes, the page reloads and
   everything is back. Xcode's console: `coordinator: download requested
   for N file(s)`, `refresh (downloads): pending`, then `reloaded`.
6. The journal or `ledgeline.toml`: Remove Download, then open the books:
   the open screen's "downloading" state until it lands, then the books.

