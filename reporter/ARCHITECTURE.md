# Ledgeline Reporter — Architecture

The approved design is [plans/57-reporter.md](../plans/57-reporter.md). This
file describes the code as it lands; each phase updates it. The work order and
the build log are in [PLAN.md](PLAN.md).

## Principles

- **Plain text is the database.** Reports are markdown (`type: report`),
  trackers are hledger account tags, goals are hledger `~` budgets. Any cache is
  rebuilt from the files.
- **hledger-native.** A report block's source is hledger arguments a user can
  paste into a terminal. Reporter's own report commands exist only for what
  hledger can't compute (open items, aging).
- **Untrusted inputs.** Reports and journals travel in repos. Block sources are
  allowlisted, hledger runs with a scrubbed environment, and report pages run
  only MBR's scripts and our widget.
- **UI-agnostic core.** Logic lives in `reporter-core` (pure Rust, iOS-safe).
  The app, the CLI and, later, iOS are thin layers over it.
- **Shared with Ledgeline.** Shell, theme, prefs, keymap, assistant and
  accounts editor are shared code, not copies.

## Layout

| Path                                   | Role                                                              |
| -------------------------------------- | ----------------------------------------------------------------- |
| `reporter/crates/reporter-core`        | built: report model, block grammar, `DataSpec`, `DataTable`, report root (journal resolution, pre-flight), engines (`hledger` feature; `NativeEngine` for Reporter's own commands), the SVG/HTML renderer for every built-in display, template blocks, snapshots. Planned: trackers |
| `reporter/crates/ledgeline-reporter`   | built: CLI `query`, `check`, `render`, `embed`, `export --pdf`; the app (server, MBR embedding, watcher, GUI) |
| `reporter/web`                         | built: SvelteKit SPA (`/app`): sidebar, report frame, chooser, palette, expand, export |
| `reporter/web/widget`                  | built: script injected into MBR report pages                      |
| `reporter/spikes/`                     | Phase 0 spike inputs (S3 capture script)                          |

## Data flow

```
report.md ──parse──▶ blocks ──validate──▶ DataSpec ──Engine──▶ DataTable ──BlockKind──▶ SVG / HTML / markdown
                                             │                          │
                               HledgerEngine (desktop v1)      cache keyed by (spec, journal revisions)
                               NativeEngine (§3.1 commands)    invalidated by the file watcher → SSE
```

### As built (phase 1)

- **`DataTable`** (`reporter_core::table`) is the contract displays read.
  Columns are periods (`[start, end)`) or named value columns; every row,
  totals row and section totals row has exactly one `Cell` per column; a
  cell is an exact `Mixed` amount (one `Dec` per commodity, empty = zero)
  plus, in budget tables only, a goal. `Row::total`/`average` sit outside
  the grid and `Show` says whether `-T`/`-A`/`-N` asked for them. Detail
  tables (register, aregister, print) carry date, description and a
  transaction ordinal per row. `Styles` holds hledger's `astyle` per
  commodity, and `to_markdown`/`to_csv`/`to_json` write it out. Built from
  `ledgeline_core::hledger::json` only, never from floats.
- **`ReportRoot`** (`reporter_core::root`) wraps the folder's vault: it
  finds `type: report` files (dot-folders, `node_modules`, `target`,
  `build`, `dist` skipped; no symlinks), resolves a report's journals
  (`journal:` → the only standalone journal → hand-made `ledgeline.toml
  [reporter] journal` → error) and runs the pre-flight parse. Its local
  vault follows links and paths out of the folder exactly as Ledgeline's
  desktop does (`LocalVault::following_links_out`, core's guards reused:
  no hidden, system, network or non-regular targets). `Inputs` lists the
  files read from outside (`outside_files`, for the notice);
  `ReportRoot::may_write` keeps every write inside and off links out.
- **Engines** (`reporter_core::engine`). `Engine::run(&DataSpec, &Inputs)`.
  `HledgerEngine` (feature `hledger`) runs the canonical argv through
  core's runner with the root as working directory, 30 s, 8 MB, at most 4
  at once; caches by (argv, every source's content fingerprint from
  pre-flight, today's date); refuses tables over 5 000 cells; redacts
  stderr. Reporter's own commands go to its `NativeEngine` (phase 7).

### As built (phase 2a): the renderer

`reporter_core::render` turns a display block and a `DataTable` into SVG
(charts and figures) or HTML (tables). Pure Rust, no fonts, no clock: the
same bytes in the app, the CLI, snapshots and, later, iOS.

```
render(display, table, RenderContext) → Rendered { svg | html, alt_text, warnings, width, height }
render_block(body, table, ctx)        → each display, and their charts stacked into one SVG
```

- **Registry.** `BlockKind` gained `id: KindId`; `render::Options::parse`
  turns a display's options into `Common` plus the kind's typed options
  (`BarOptions`, `StreakOptions`, …). The grammar already warned about
  misfit values; the typed reading keeps the default for them and warns only
  about what it alone can see (`count=0`, a `colors=` word that names no
  colour). New options: `better=` on Value and ActualVsGoal, `week-start=`
  on Calendar.
- **`RenderContext`**: block id (prefixes the SVG's ids), width, height
  hint, `ThemeMode::Live | Snapshot`, today (`YYYY-MM-DD`), and
  `AccountHint`s (`better:`, `target:` tags, inherited by subaccounts).
  `render::account_hints` builds them from the pre-flight parse's `account`
  directives (`Inputs::account_hints`); the CLI's `render` and `embed` fill
  them.
- **`Frame`** (`render/data.rs`): one commodity's series over the x points.
  `commodity=` wins, else `DataTable::default_commodity`, with a warning
  naming the others (rows holding only other commodities drop out).
  Compound reports chart their sections; register/aregister chart the
  running total per date, print the amounts per date. Shared account
  prefixes are dropped from labels (full names stay in `data-series`).
  Every decision (ranking, folding, done/missed, verdicts, levels) is exact
  `Dec`; `f64` is pixels only.
- **SVG contract.** Root `<svg role="group" tabindex="0">` with `<title>`
  and `<desc>` (the alt text). Marks are `<g class="mark" role="img"
  tabindex="-1" aria-label data-series data-x data-value data-label>` with a
  transparent `.hit` area bigger than the mark, for the widget's hover and
  arrow keys. Colours are classes (`c3`, `l3`, `tx`, `tm`, `good`, …) and a
  `<style>` defines only the ones used: live = `var(--chart-3, #light)`;
  snapshot = default-light values, a `prefers-color-scheme: dark` block with
  default-dark, and its own surface rect. No `url()`, script, external
  reference or event attribute; all journal text is escaped with `(` and `=`
  encoded. Coordinates have at most two decimals, so output is byte-stable.
- **Text** is measured with a bundled advance table (`render/metrics.rs`,
  Helvetica + 6 %); labels truncate with an ellipsis, axis labels thin out,
  tip labels skip where they'd touch a bar or another label, line end labels
  drop where they'd collide.
- **Kinds** (`render/kinds/`): `tiles.rs` (Value, ValueChange, Average),
  `top.rs`, `bars.rs`, `line.rs`, `pie.rs`, `goal.rs` (ActualVsGoal),
  `streak.rs`, `calendar.rs`, `table.rs` (Table as HTML via
  `DataTable::to_html`; Template is a stub that warns and shows the table).
  The rules that a picture doesn't make obvious (Streak's states and Loop
  strength, ActualVsGoal's pace and verdicts, Calendar's window and levels)
  are in the `render` module docs.
- **Tests.** Unit tests per kind (options, empty, single point, negatives,
  commodities, long labels, streak and calendar edges, pie folding, themes,
  determinism) and a proptest over random tables with hostile names that
  checks every output's tag balance and that no script, `url(` or handler
  appears. `tests/render_goldens.rs` compares six snapshot SVGs byte for
  byte (`REPORTER_BLESS=1` rewrites them). `ledgeline-reporter`'s
  `tests/gallery.rs` writes `target/reporter-gallery/` (every kind, live in
  both default themes and as a snapshot image) when `LEDGELINE_HLEDGER` is set.

### As built (phase 2b): snapshots and template blocks

**Template blocks** (`reporter_core::template`, plan §11). A `Template
file=blocks/x.html` display renders a Tera 2 template over its table.

```
file= ──TemplatePath::resolve──▶ ReportRoot::template_source ──▶ RenderContext.templates
DataTable + options + theme ──template::context──▶ Tera (sandboxed) ──▶ sanitize_html ──▶ <div class="lr-template">…</div>
```

- Paths resolve as `@x.args` do (one shared `grammar::confined_path`):
  relative to the report, `/` = root, never out, `*.html`, read through the
  vault, 64 KiB cap. Rendering stays pure: the caller loads sources into
  `RenderContext.templates` (by `file=` as written); a missing or broken one
  shows the table with a warning.
- Context: `table` (kind, title, row_header, commodity, columns, rows,
  sections, totals, show), `rows`/`columns`/`totals` shortcuts, `options`,
  `theme` (`render::theme::token_value`: `var(--chart-1,#…)` live, plain
  colours in a snapshot) and `block.id`. A cell is `{value (float, the
  table's commodity), text (journal style), amounts (exact strings), goal,
  goal_text}`; a row adds `series` and a `total` (hledger's, else the sum).
- Helpers are filters: `format_amount sum avg sort_by group_by top percent
  sparkline_svg`; `range()` is capped at 1 000 items.
- Sandbox: Tera without `glob_fs` (no file or environment functions); the
  template is registered alone, so `include`/`import`/`extends` fail to
  compile; `for` nesting ≤ 3; output ≤ 256 KB (the writer refuses more);
  2 s on a worker thread (the writer refuses writes after the deadline; a
  loop that never prints is abandoned to finish on its own thread);
  `preserve_order` so the bytes are stable.
- Sanitiser: ammonia (MBR's, already in Invoicer's iOS build) with
  `Builder::empty()` and Reporter's allowlist: text, structure, tables and
  SVG basics; `class`, `style`, `title`, `role`, some `aria-*`; no `id`, no
  `href`/`src`, no URL scheme; `style` filtered to a property allowlist and
  re-serialised by cssparser; any attribute whose squeezed, lower-cased
  value holds `url(`, `expression`, `@import`, `javascript:`, `vbscript:`,
  `data:` or `\` is dropped whole; comments, `script` and `style` removed
  with their content.

**Snapshots** (`reporter_core::snapshot`, plan §5).

```
embed(report, {id → Outcome}, Request{images, report_stem, now}) → Embedded{text, changed, files, referenced, warnings}
store::write(root, path, revision, &embedded, dry)           → Changes{report, written, removed, folder_removed}
store::orphan_folders(root) / store::prune_folder(root, folder, dry)
```

- `embed` is pure text. A region goes directly after the block's closing
  fence line (no blank line), so `strip_snapshots` returns exactly the text
  it went into. Chart: `![alt][id]`, blank, `<!-- ledgeline-report:data -->`,
  table, blank, `<!-- /ledgeline-report:data -->`. Template: its HTML block,
  blank, the table as data. Table only: the table and a blank line. Error:
  `> [!CAUTION]` with the message (markdown escaped, backticks kept). One
  `ledgeline-report:images` region of definitions, rebuilt in place or
  appended at the end: `data:image/svg+xml;base64,…` or
  `<stem>.snapshots/<id>.svg` (percent-encoded). SVGs over 200 KB: table
  only, with a warning. Regions are replaced in place by id, dead and
  repeated ones removed; a block with no outcome keeps its region and its
  definition. Nested blocks and unterminated fences get no snapshot (a
  warning). Malformed markers (`SnapshotScan::malformed`) stop the whole
  edit. CRLF files get CRLF regions. `modified:` is replaced or inserted
  before the closing `---` only when the body changed; the clock is the
  caller's (`Request::now`).
- `store::write`: `may_write` before every write and delete; SVGs written
  only when their bytes differ (new ones with ordinary permissions via
  `create_new_shared`, existing ones keep theirs); then the report through
  `Vault::replace` with the read's `Revision` (`StoreError::Changed`: "changed
  on disk … try again", nothing after it runs); then cleanup of the report's
  own `<stem>.snapshots/`: regular files named `lr-<id>.svg` not in
  `Embedded::referenced` are deleted, links and other names are left, the
  folder goes once empty. A link where the folder or a file would be is
  refused, never followed. `dry` computes the same `Changes` and touches
  nothing.
- Image mode: `--images` (CLI) → frontmatter `snapshot-images:` →
  `ledgeline.toml [reporter] snapshot-images` (read only) → `inline`.
- Orphans: `<stem>.snapshots/` holding `lr-*.svg` with no `<stem>.md`
  beside it, found by the report scan's walk (no links). Listed by `check`
  as notes, removed only by `embed --prune` (the same `lr-*.svg`-only rule).
- `Report::parse` ignores fences and rules inside snapshot regions, so
  `query` and `check` read only the source.
- Core: `Vault::remove_dir` (empty folders only; default "unsupported", so
  wrappers that don't forward it leave an empty folder), implemented for
  `LocalVault` (refuses a link) and `MemVault`.

**CLI** `embed FILE.md… [--check] [--prune] [--images inline|files]
[--today D] [--root DIR]`: runs every block (hledger), renders snapshot
colours, writes. Exit 0; 1 for problems, or anything stale under
`--check`; 2 for usage or no hledger. A failed block is embedded as a
caution and printed as an error, but still exits 0 (the callout is the
result).

### As built (phase 7): Reporter's own report commands

`reporter_core::native` (plan 57 §3.1). Pure Rust, no process, no clock of
its own (`NativeEngine::new(clock)` / `::fixed(today)`; the default is
core's `today_utc`, the desktop passes the local date). `HledgerEngine`
hands `DataSpec::Native` to its own `NativeEngine`; the CLI's `Session`
runs native blocks without resolving hledger, and `check --run` asks for
hledger only when some block is an hledger report.

```
DataSpec::Native ──Ctx::new (flags, window, query, pivot, styles)──▶ open_items | statements | summaries ──▶ DataTable
       Inputs::parsed() (the pre-flight's own parse; several journals merged as hledger's -f's)
```

| Command | Kind | Rows × columns (fields) | Reuses |
| --- | --- | --- | --- |
| `aging receivable\|payable` | Summary | party × Current, 1–30 … 91+ (`--buckets`), row total | core `accrual::receivables::Receivables` |
| `aging … --detail` | OpenItems | item, sections per bucket × Amount, Open balance (Number, Due, Days) | same |
| `balances …` / `--detail` | Summary / OpenItems | party × Balance / item, sections per party × Amount, Open, running Balance | same |
| `statement cashflow` | Compound | Operating (net income first), Investing, Financing, [Exchange rates], Cash × periods; net = change in cash | `reports::cash_flow_statement` |
| `ledger [QUERY]` | Ledger | posting, section per account (opening row with `-b`) × Amount, Balance | `assertions::posting_order` |
| `trial-balance` | Summary | account × Debit, Credit, at cost | `reports::{AccountTypes, AccountSection}` |
| `insights` | Summary | metric × Previous, Current, Change | `reports::insights` |
| `saas` | Periodic | metric × month | `reports::saas` |
| `subscriptions` | Summary | payee × Typical, Per year, Charges (Cadence, Last, Next) | `reports::subscriptions` |
| `holdings`, `gains` | Summary | security × basis/value/unrealized/realized (Shares, Price); × Unrealized, Realized, Total | `holdings::compute_holdings` |
| `unbilled time` | Summary | customer × Hours (Oldest, Newest) | `time::{TimeBook, query::unbilled}` |

- **`DataTable` grew** `fields` (text columns after the row header, on the
  table and each row; empty for every hledger table) and three kinds:
  `Summary` (read like a balance report), `OpenItems` and `Ledger` (detail
  tables that may have sections; OpenItems charts sum the open balance per
  date, Ledger charts the running balance like a register). The text grid
  (markdown, CSV, HTML) prints fields and sectioned detail tables; template
  contexts carry `fields`.
- **Open items live in core.** Invoicer's open-item engine was already
  core's (`accrual::receivables`, links only). It gained `Matching`
  (`Links` default: Invoicer unchanged; `Tagged`; `Fifo`) and
  `ReceivablesOptions::as_of`, plus `match_number` (`bill:` before
  `invoice:` for payables) and `fifo_party`. reporter-core depends on core
  only, never on invoicer-core.
- **Flags.** Window from `-b -e -p --today` (`native::period`: hledger's
  smart dates without guesses; relative forms limited to today/yesterday/
  tomorrow, this/last/next unit, N units ago/ahead). Query terms and
  `-C -U -P -R` (as `status:`/`real:` terms, core `Query` with inherited
  account tags) filter aging, balances, ledger and trial-balance; `--pivot`
  (hledger fields or a tag: posting, transaction, account declaration)
  groups those four; an interval only for `statement cashflow`; `--date2`
  refused. Anything a command doesn't take is an error naming why.
- **Setting.** `[reporter] aging-match = "invoice-tag" | "fifo"` read from a
  hand-made `ledgeline.toml` at pre-flight (`Inputs::aging_match`); an
  unknown value is an error on aging/balances, never silently the default.
- **Reconciliation.** Open items always sum to the accounts' balance: what
  the engine can't itemise (multi-commodity, costed or virtual postings)
  is one "(not itemised)" current item.
- **Tests.** `native/tests.rs` (flag rules, errors, pivot, merging, and a
  proptest over random books in both matchings: aging = balances = ledger
  closing = trial-balance row = hand balance; debits = credits);
  `ledgeline-reporter/tests/native_commands.rs` (every command on the
  `fixtures/business` books against hand-computed figures; hledger
  cross-checks under `LEDGELINE_HLEDGER`: `bal --pivot customer`, payable
  balance, `bal -B -e` at three dates, ledger closings vs `bal -e`; CLI
  without hledger). The five `fixtures/business/reports/*.md` seed the §12
  business gallery groups.

### As built (R2): the shared assistant

The assistant is `crates/ledgeline-assistant` (Rust) and
`packages/ui/src/assistant` (Svelte). Ledgeline hosts it; Reporter will
in phase 8. Ledgeline's behaviour is unchanged.

```
app router ──merge──▶ ledgeline_assistant::routes::<AppState>()   (Host: FromRef<AppState>)
                                │
                      Host(Arc<dyn AssistantHost>) ──▶ agent loop, tools, proposals, recipes
```

**`AssistantHost`** (`ledgeline_assistant::host`) is everything the crate
takes from the app. Blocking methods run on the blocking pool.

| Group | Methods |
| --- | --- |
| App | `ai()` (the `AiSession` the app keeps), `app_dirs()`, `prompt()` (a `PromptText`), `tools()`, `app_docs()`, `blocking_slots()`, `internal_router()` |
| Settings | `is_browser()`, `global_settings_text()`, `edit_global_settings_text(edit)`, `ledger_settings_text()`, `auto_sort_journal()`, `secrets()` (a `Secrets` keychain) |
| Books | `snapshot()` (journal, raw journal and `Books` read together), `redact(text)`, `resolve_hledger()`, `lock_editor()`, `editing_disabled()`, `save_and_publish(slot)`, `resync_from_disk(slot)` |

What a second host supplies:

- **An `AiSession`**, made once and shared by every clone of its state.
  `AiSession::scripted` and `set_no_loopback` are the test and iOS
  switches.
- **Its prompt** as a `PromptText`: `version`, `base`, `tier(t)`,
  `guidance(t)`, `no_hledger`. The crate assembles it with the tools offered
  and the books' facts (`prompt::system`, `prompt::facts`).
- **Its tools.** `tools::catalog()` is every built-in tool: docs, books,
  results and proposals. A host filters it and adds its own `Tool`s.
  `ledgeline_report` reads Ledgeline's `/api/reports/*` routes in-process
  through `internal_router()`; a host without those routes leaves it out.
  `tools::reports::example_uris()` lets a host test that every entry answers.
- **Its docs** as `docs::Section`s (`docs::split_markdown`). The crate adds
  the hledger manual when hledger runs, and its own proposal reference.
- **Its books and editor.** `lock_editor` hands out the app's editor mutex;
  `save_and_publish` and `resync_from_disk` are the app's own write path, so
  an approved proposal goes through the same checks as any edit.
- **Settings and keys.** `[ai]` profiles live in the global settings text;
  the books' own file may pick one or turn the assistant off. Keys go to
  `secrets()`.

Errors are the crate's `AiError`. It mirrors Ledgeline's `AppError` variant
for variant and renders the same way (status, `text/plain`, `Retry-After`
for a file not yet downloaded). A host converts at the boundary.

Features follow the host: `external-tools` (the `hledger` and
`hledger_usage` tools, hledger-backed `totals`, proposal checks that run
hledger) and `test-fakes` (the scripted model). Ledgeline's `external-tools`
and `test-fakes` turn them on. Its `ai` feature is now just
`dep:ledgeline-assistant`; the iOS build (`ledgeline-ffi/mobile`) keeps `ai`
and leaves `external-tools` off, so the phone gets native totals and no
hledger tools, as before.

What stayed in `ledgeline-server/src/ai/`: `LedgelineHost` over `AppState`,
Ledgeline's prompt text (`prompt.rs`, version 7), its embedded docs
(`docs.rs`, `docs-embed/`), and the test that runs the reports catalog on
the fixtures.

**Web.** The panel, chat, results, proposals, settings panel, stores,
decoders and types are in `packages/ui/src/assistant`. The host supplies:

- the live client, an `AssistantApi` (Ledgeline's `liveAssistantApi` in
  `web/src/lib/assistant/live.ts`, on `LedgelineApi`);
- the store singletons (`web/src/lib/assistant/app.svelte.ts`), with a
  callback that reloads its books after an approve or undo;
- `AssistantPanel`'s `onOpenFullView`;
- `ResultsPane`'s `chart` component (Ledgeline's `DatasetChart`, on
  layerchart) and optional `exportWorkbook` (Ledgeline's xlsx export, until
  R6 moves it);
- `AssistantSettingsPanel`'s `status` store.

The error classes (`ConflictError`, `NotFoundError`, `ValidationError`),
the decode primitives (`#ui/api/decode`), exact decimals (`#ui/money/dec`)
and `ExportButton` moved to packages/ui too; Ledgeline's old modules
re-export them, so there is one class per error.


### As built (phase 4): the app

```
SPA (/app) ──token──▶ /api/*                       watcher (250 ms) ─▶ forget pre-flights
   │ iframe                                                          ─▶ MBR refresh (no MBR watcher)
   ▼                                                                 ─▶ SSE changed {paths}
MBR page (gate: cookie) ─ StripVault (snapshots out, view in)              │
   └ widget.js ──cookie──▶ /api/blocks/render-all ◀── SPA forwards ────────┘
```

- **Crate features** as the invoicer's: `server-core` (router, MBR),
  `server` (`--server`, watcher), `gui` (window, PDF). Default `gui`;
  `--no-default-features` is the CLI.
- **`OpenFolder`** (`app/folder.rs`): `ReportRoot`, MBR's `LiveServer` built
  with `init_with` and a customiser (MD7) that installs the `StripVault`,
  the head HTML (theme meta, widget CSS and script), claims the
  `ledgeline-report` fence (MD2), keeps MBR's fold (MD3), turns MBR's page
  shortcuts off (MD9), turns per-note templates off for reports (MD8) and
  editing and tasks off. Swapped whole on open.
- **`StripVault`** (`app/vault.rs`): MBR's `LocalVault`; a `type: report`
  note reads with snapshots stripped and the picked view applied; markdown
  writes are refused.
- **Routes** (`app/api.rs`): see the module table. The gate and page CSP are
  in `app/mbr.rs`; rendering in `app/blocks.rs` (blocks run in parallel,
  hledger at most four at once; `generation` hashes what a block shows;
  `grid` is `DataTable::to_grid_json` for Excel).
- **Watcher** (`app/watch.rs`): the folder (hidden folders but `.mbr/`
  skipped) and the folders of outside journals. A burst drops the
  pre-flight cache, refreshes MBR, reloads `.mbr/` templates or config,
  and sends `changed`. A report edit reloads its page through MBR's live
  reload; a journal edit only re-renders blocks.
- **PDF** (`app/api.rs::export_report`, `app/desktop.rs`, `app/pdf.rs`): a
  one-time export link to the page in the document view, MBR's
  `ExportSession` on the tao loop. The window, `--server` (desktop builds)
  and the CLI `export --pdf` host it.
- **Ports.** `--server` 5180; the SPA's vite dev server 4373 (run the
  server with `--allow-origin http://127.0.0.1:4373`); e2e 5181–5182.
