# Ledgeline Reporter — Architecture

This file describes the code as it lands.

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
| `reporter/crates/reporter-core`        | built: report model, block grammar, `DataSpec`, `DataTable`, report root (journal resolution, pre-flight), engines (`hledger` feature; `NativeEngine` for Reporter's own commands), the SVG/HTML renderer for every built-in display, template blocks, snapshots, the Track core (`track`: trackers, entries, full entries and templates, tag index, goals, quick log), the editor's writers (`edit`) |
| `reporter/crates/ledgeline-reporter`   | built: CLI `query`, `check`, `render`, `embed`, `log`, `trackers`, `export --pdf`; the app (server, MBR embedding, watcher, GUI) |
| `reporter/web`                         | built: SvelteKit SPA (`/app`): top bar with the Reports and Metrics tabs, options bars, Browse and Problems drawers, Settings page, report frame, chooser, palette, expand, export, block editor, source view, new report |
| `reporter/web/widget`                  | built: script injected into MBR report pages                      |
| `reporter/spikes/`                     | spike inputs (hledger JSON capture script)                        |

## Data flow

```
report.md ──parse──▶ blocks ──validate──▶ DataSpec ──Engine──▶ DataTable ──BlockKind──▶ SVG / HTML / markdown
                                             │                          │
                               HledgerEngine (desktop v1)      cache keyed by (spec, journal revisions)
                               NativeEngine (Reporter commands) invalidated by the file watcher → SSE
```

### As built: tables and the engine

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
  stderr. Reporter's own commands go to its `NativeEngine`.

### As built: the renderer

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

### As built: snapshots and template blocks

**Template blocks** (`reporter_core::template`). A `Template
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
  re-serialised by cssparser; in it only `var(--name)` and
  `var(--name, #hex)` are kept, carried past ammonia, which refuses every
  `var()`; any attribute whose squeezed, lower-cased
  value holds `url(`, `expression`, `@import`, `javascript:`, `vbscript:`,
  `data:` or `\` is dropped whole; comments, `script` and `style` removed
  with their content.

**Snapshots** (`reporter_core::snapshot`).

```
embed(report, {id → Outcome}, Request{images, report_stem, now}) → Embedded{text, changed, files, referenced, warnings}
store::write(root, path, revision, &embedded, dry, &mut Changes{report, written, removed, folder_removed})
store::orphan_folders(root) / store::prune_folder(root, folder, dry, &mut Changes)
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
[--today D] [--root DIR] [--inside-only] [--json]`: runs every block
(hledger), renders snapshot colours, writes. A failed block is embedded as a
caution and printed as an error. Exit codes, the first that applies: 2 for
usage or no hledger; 1 for a report that failed, and under `--check` for
anything stale or a failed block; 4 for a report that changed on disk while
its blocks ran; 3 when all were embedded but a block failed; 0.
`--inside-only` runs on `ReportRoot::local_inside_only`, whose vault follows
nothing out of the root, so an outside file is refused before it is opened.
`--json` is read by other programs (MBR's update button is meant to): its
shape is in `docs/reporter/cli.md`, and keys are only ever added.

### As built: Reporter's own report commands

`reporter_core::native`. Pure Rust, no process, no clock of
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
  without hledger). The five `fixtures/business/reports/*.md` seed the
  business gallery groups.

### As built: Track core

`reporter_core::track` is what the Track area will call. Pure
Rust over core, iOS-safe: files go through a `Vault`, nothing spawns a
process, and today's date is the caller's.

```
account directives + postings ──Trackers::read──▶ Tracker { kind, unit, source, chips, file, from, scale, usage }
"3.1 run type:trail yesterday" ──quick::parse──▶ QuickLog ──.request()──▶ LogRequest
log(vault, main, &LogRequest, &LogOptions) ──▶ Logged { account, target { file, format, why }, text, moved, undeclared_commodity }
set_goal(vault, main, tracker, GoalPeriod, Option<Dec>, Outside) / goals(&journal, &tracker)
save_as_tracker(vault, main, account, Kind, unit, Outside)   → Declared { …, missing_commodity }
missing_commodity(&parsed, unit) / declare_commodity(vault, main, unit, near_account, Outside)
TagIndex::build(&journal) ──▶ .account(a) / .chips(&tracker)
```

**Trackers** (`track::model`). `track:`, `unit:`, `better:`, `target:`,
`tags:` (space-separated), `file:`, `from:`, `scale:` (`1-5`) are read from
`account` directives, each tag from the nearest ancestor that has it. Every
declared or posted account with an effective `track:` is a tracker
(`Source::Declared` or `Inherited { from }`). An untagged account whose
journal postings are all `(virtual)` is inferred (`Source::Inferred`):
assertions or assignments → level; time-file postings → duration, or check
when each is 1 or a dot; always `1` → check; else sum. An account with any
real posting is money and shows only when tagged. A bad value is a warning
and the tag is ignored. `unit` is `unit:`, else the latest posting's
commodity (`h` for timeclock). `Trackers::find` takes the account (any
case), an alias, or a `:`-boundary suffix, and refuses an ambiguous one.

**Entries** (`track::entry::log`). One writer per kind:

| Kind | On disk |
| --- | --- |
| sum | `(fitness:run)  3.1 mi  ; type:trail` |
| level | `(body:weight)  = 179.5 lb` (balance assignment) |
| check | `(habits:floss)  1`; in a timedot file `habits:stretch  1h` |
| duration | timedot `projects:writing  45m`; a start–end in a timeclock file `i …`/`o …`; in a journal `(projects:code)  1.5 h` (its unit) |
| score | `(mood)  4 pts`, refused outside `scale:` |
| money | `expenses:coffee  $4.50` and the `from:` leg, elided |

The note is the transaction's description (a timeclock session's
description, a timedot line's comment); tags go on the tracked posting.
The entry is written as text, read back through the parser with the
journal's styles, and handed to the editor, so the file says exactly what
was parsed. Target file: `file:` (relative to the declaring file, like
`include`; must be one of the journal's files) → the file of the latest
posting → the declaring file → main; a candidate that can't hold the entry
is skipped, a `file:` that can't is an error. Journal files go through
core's new `JournalEditor::add_transaction_to` (date-ordered within that
file), then `sort_sources` when `LogOptions::auto_sort`, then `save`
(revision-checked). Time files go through core's `time::write`
(`insert_entry`, `clock_in`/`clock_out`), the whole journal is re-parsed
with the new text and the tracker's hours on that date must grow by the
entry, then `Vault::replace` over the revision the editor read.
`Outside::WriteThrough` (the user's own entry, the default) writes through
a link out of the folder; `Outside::Refuse` (automatic) refuses.

**Tag index** (`track::tags`). Per account: tag names and values from each
posting and its transaction (hidden `_…`, `date`, `date2` and timedot's
`t` left out), ranked by last date used, then count, then name.
`chips(&tracker)` gives the `tags:` names in order (unused ones empty), or
every used name.

**Goals** (`track::goals`). A goal is a `~` rule's posting to the tracker's
account. Plain intervals are written through core's `periodic`
(`GoalRequest::Set`/`Remove`/`AddBlock`); `every weekday` (rest days) is
appended as a block, or its amount or line spliced, since `periodic` writes
headers only for bare intervals. Either way the journal is re-parsed and
the goal must read back as asked before `Vault::replace`. A new goal goes
to the file holding the tracker's other goals, else the first file with a
`~` rule, else main. A level's `target:` comes back as
`Goals::target` with a note that hledger can't express it. Goals of
several periods are allowed, but hledger adds every rule's goal for an
account, so `Goals::warning` (and `GoalWritten::warning`) names them and
says so.

**Units as commodities** (`track::commodity`). hledger takes an undeclared
unit silently, so Reporter reports it and never declares it on its own:
`missing_commodity` (a `commodity` line, styled or symbol-only, a `D`
directive or an alias declares it; bare numbers are never asked about),
`Logged::undeclared_commodity`, `Declared::missing_commodity`.
`declare_commodity` writes `commodity 1.0 mi` (the books' places, at least
one, two for a currency symbol) after the first file's last `commodity`
directive, else above the tracker's `account` directive, else at the end
of main; re-parsed, revision-checked, `Outside` as elsewhere.

**Save as tracker** (`track::declare`). Sets `track:` and `unit:` through
core's `upsert_tag`, on the directive line or on the indented `;` line that
already carries the tag (`JournalEditor::edit_lines`); an undeclared
account gets `account NAME  ; track:KIND, unit:UNIT` at the end of the main
journal (`append_directives`). Must read back as a declared tracker.

**Quick log** (`track::quick`). Words in any order: the tracker (the
longest run of words naming exactly one), a value (`3.1`, `3.1mi`,
`3.1 mi`, `45m`, `1h30m`, `9:00-10:30`; none for a check), `name:value`
tags, a date (`today`, `yesterday`, a weekday: the latest on or before
today, ISO) and a note (anything after `;`). Any other word is an error;
a word right after the number must be the unit or a plain alias of its
commodity.
`quick::value` and `quick::date` read a lone value and date for the CLI.

**CLI.** `log TRACKER VALUE [--date D] [--tag k:v]… [--note T] [--sort]
[--journal F] [--root DIR] [--today D]` and `trackers [ROOT] [--journal F]`
(columns: tracker, kind, unit, source, entries, last). The journal is
`--journal`, else `[reporter] journal` in a hand-made `ledgeline.toml`,
else the only standalone journal. `log` hints on stderr at an undeclared
unit and `--declare-commodity` declares it; `trackers` warns on stacked
goals. `log` never reads Ledgeline's settings;
`--sort` stands in for `autoSortJournal`. Exit 1 for a refused entry, 2
for usage.

**Core changes.** `JournalEditor::add_transaction_to` (shares
`add_transaction`'s body); `PeriodicDoc::verify` now matches each
surviving goal line by content and treats every unmatched line as an
append (adding a second period's goal for an account that already had one
in the file used to fail its round-trip check, in Ledgeline's budget
editor too); `time::accounts::check_tag_value` is `pub`.

**Tests.** `track/tests.rs` (every kind on disk, the target order, bad
requests write nothing, auto-sort, tag ranking, goals, save as tracker)
and `quick.rs`/`declare.rs` unit tests over `tests/fixtures/track/`
(invented books); `tests/track_hledger.rs` logs every kind and sets goals
in a scratch copy, then checks hledger 2.0's `bal`, `reg` with tag and
description queries, `bal --budget` and `check`; `tests/track_outside.rs`
(a link out: refused when automatic, written through otherwise);
`ledgeline-reporter/tests/track_cli.rs`.

### As built: the shared assistant

The assistant is `crates/ledgeline-assistant` (Rust) and
`packages/ui/src/assistant` (Svelte). Ledgeline hosts it; Reporter does
too. Ledgeline's behaviour is unchanged.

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
  layerchart) and optional `exportWorkbook` (Ledgeline's xlsx export);
- `AssistantSettingsPanel`'s `status` store.

The error classes (`ConflictError`, `NotFoundError`, `ValidationError`),
the decode primitives (`#ui/api/decode`), exact decimals (`#ui/money/dec`)
and `ExportButton` moved to packages/ui too; Ledgeline's old modules
re-export them, so there is one class per error.


### As built: the app

```
SPA (/app) ──token──▶ /api/*                       watcher (250 ms) ─▶ forget pre-flights
   │ iframe                                                          ─▶ MBR refresh (no MBR watcher)
   ▼                                                                 ─▶ SSE changed {paths}
MBR page (gate: cookie) ─ StripVault (snapshots out, view in)              │
   └ widget.js ──cookie──▶ /api/blocks/render-all ◀── SPA forwards ────────┘
```

- **Crate features** as the invoicer's: `server-core` (router, MBR),
  `server` (`--server`, watcher), `gui` (window, PDF). Default `gui`;
  `--no-default-features --features hledger` is the CLI.
- **`OpenFolder`** (`app/folder.rs`): `ReportRoot`, MBR's `LiveServer` built
  with `init_with` and a customiser (MD7) that installs the `StripVault`,
  the head HTML (theme meta, widget CSS and script), claims the
  `ledgeline-report` fence (MD2), keeps MBR's fold (MD3), turns MBR's page
  shortcuts off (MD9), turns per-note templates off for reports (MD8) and
  editing and tasks off. Swapped whole on open. Its pre-flight cache
  (`inputs`) parses a list of journals once however many requests want it,
  and never keeps a parse that a change overtook.
- **`StripVault`** (`app/vault.rs`): MBR's `LocalVault`; a `type: report`
  note reads with snapshots stripped and the picked view applied; markdown
  writes are refused.
- **Routes** (`app/api.rs`): see the module table. The gate and page CSP are
  in `app/mbr.rs`; rendering in `app/blocks.rs` (at most four blocks
  run at once, `side_by_side`; `generation` hashes what a block shows;
  `grid` is `DataTable::to_grid_json`, the expanded view's sheet).
- **Watcher** (`app/watch.rs`): the folder (hidden folders but `.mbr/`
  skipped) and the folders of outside journals. A burst drops the
  pre-flight cache (unless only reports' text or snapshot images changed, and
  no journal includes one), refreshes MBR, reloads `.mbr/` templates or config,
  and sends `changed`. A report edit reloads its page through MBR's live
  reload; a journal edit only re-renders blocks.
- **PDF** (`app/api.rs::export_report`, `app/desktop.rs`, `app/pdf.rs`): a
  one-time export link to the page in the document view, MBR's
  `ExportSession` on the tao loop. The window, `--server` (desktop builds)
  and the CLI `export --pdf` host it.
- **Ports.** `--server` 5180; the SPA's vite dev server 4373 (run the
  server with `--allow-origin http://127.0.0.1:4373`); e2e 5181–5182.

### As built: the block editor and new reports

```
SPA drawer ──inspect / source / preview / thumbnails──▶ /api/editor/* ──▶ reporter_core::edit
   │                                                         │
   └──PUT block {revision}──▶ store::save ──▶ Vault::replace (Revision) ──▶ watcher ─▶ SSE changed
                                   ├─ snapshot files the text stopped linking
                                   └─ reports (never deletes) args files nothing else names
```

**Text writers** (`reporter_core::edit`). Each is a minimal edit that is
parsed back and checked before it is returned (same blocks, expected order,
expected bodies; else `EditError::Verify` and nothing changes).

| Writer | Does |
| --- | --- |
| `rewrite_block(text, id, body) -> String` | the body between the fences (a fenced body is unwrapped; the fence and indentation kept; CRLF kept); the old snapshot region and image definition go when the id changes |
| `insert_block(text, after, body, Placement)` | inline after a block and its snapshot, or as a new `---` section (`Auto`: in dashboards and slides, or after a block alone in its section); the fence grows when the body has a fence line |
| `delete_block(text, id)` | the block, its snapshot, and its section once empty |
| `move_block(text, id, Up\|Down)` | past a neighbour in its section; across a section edge; or its whole section when alone |
| `move_section(text, from, to)` | sections reordered, each with its own rule line, so attributed rules travel; the images region stays last |
| `frontmatter::{set_key, remove_key}` | one key's lines |

Refusals: a nested or unclosed block, a body with a closing fence line, an
empty body, malformed snapshot markers (inserts and moves), an unusual
frontmatter layout.

**Builder** (`edit::source`). `read(source, resolver)` turns a source that
validates into a `SourceForm` (command, accounts, filters, begin, end,
period, interval, pivot, depth, valuation, budget, count, historical, the
native commands' `by`/`buckets`/`detail`, other flags, the args files it
used); `build(form)` writes the source and validates it; `with_source(body,
source)` swaps the source lines and keeps the displays. `schema()` is
everything the SPA's forms come from: commands with the flags each takes
(from the flag table), display kinds with their options (from the
registry), period and begin presets.

**Creation** (`edit::create`). `Preset` (document, one column, two columns,
KPI row + charts, hero + 2, slides) with blocks chosen from `Found` (the
books' expense and revenue roots by declared type, trackers, repo-journal
prefixes; a plain `bal` when there is nothing); `starters` and
`starter_text` (money, trackers, repo); `ready::ready_blocks` (top payees and
categories, biggest transactions, spending by a tag, from `Spending`);
`tracker_block` per kind (sum: Bar;
level: ValueChange + Line; check: Streak + Calendar; duration: Bar in
hours; score: Line of the register; money: monthly Bar); `GALLERY` (re-exported
from `reporter_core::samples`: every sample folder's report; MERGE
SEAM (samples)), and `gallery_copy`;
`duplicate_text`; `file_name_for`.

**Files** (`edit::store`). `open` (text and `Revision`), `save` (replace over
the revision read; then delete snapshot files the old text linked and the
new doesn't; args files the report stopped using that nothing in the
folder names are reported in `args_unused`, never deleted (decisions
2026-12-09)), `remove_unused_args` (the user's Delete: an `.args` regular
file inside the folder, no link, still named by nothing), `save_block`, `create` (inside the folder, never through a
link, `-2`… when taken), `duplicate`.

**Routes** (`app/editor.rs`, merged into the token routes): schema, report
source and its save, inspect, source build, preview and thumbnails of an
unsaved body (rendered in the report's context through
`blocks::render_report`), block save (with its snapshot when the block had
one or the report keeps them), add, delete, move, new report, duplicate,
tracker blocks, pivots (hledger's fields and the books' tags from
`TagIndex`), refresh snapshots, `args/delete`. Writes check the client's
revision token and answer 409 when the file changed — except when it
changed only where snapshot writes write (decisions 2026-12-09): the server
remembers the texts it handed the editors (`app/served.rs`, by path and
token, bounded) and `edit::rebase::differs_only_in_snapshots` (regions, the
images region, `modified:`) lets the edit go over the current text, the
block found by id; a whole-text save goes through `rebase_text` (the user's
text, the current snapshot parts wherever the user left the old ones). On a
real 409 the SPA (`editor/rebase.ts` `saveRebasing`) re-reads, and saves once
more when the block (source view: the whole text; layout: template, gap,
sections) is as the draft found it; else `SaveConflict.svelte` offers Reload
(lose my edits) and Copy my text.

**SPA** (`reporter/web/src/lib/editor`, `lib/components/editor`). One store
(`editor.svelte.ts`) and the overlays component the layout mounts, which
also provides the actions. The drawer composes the body (`body.ts`) and
asks the server to judge it; the preview is debounced. The widget's Edit
button arrives through `app.editHook`; after a write the frame reloads and
the written block is focused (`focus-block` message). The source view is
CodeMirror 6 (`codeView.ts`, its own chunk). Keys: `e`, `E`, `n`,
`alt+↑/↓`, `mod+Backspace`, `R`, `mod+n`; in the drawer `mod+1`, `mod+2`,
`mod+s`, Escape.

**Tests.** Unit tests per writer and proptests (rewrite round-trips and
touches only the body; insert then delete; moves keep every block; section
moves reverse) in `edit/tests.rs`, with file tests for revisions, args and
snapshot cleanup, creation and duplicates; `app/editor_tests.rs` drives the
routes; `body.test.ts`, `codeView.test.ts`; `e2e/editor.e2e.ts` (port 5183,
the `editor` fixture).

  server with `--allow-origin http://127.0.0.1:4373`); e2e 5181–5183
  (5183: Track's books, `tests/fixtures/track`).

### As built: reports authoring

```
New report ─┬─ GET /api/editor/folders, /api/editor/journals ─▶ ReportRoot::{standalone_journals, main_journals}
            └─ POST /api/editor/new {journals, name} ─▶ edit::journal::{entries_for, set_entries}
Choose…     ── PUT /api/editor/journals ─▶ set_entries (relative), checked by resolve_journals
Make relative ─ POST /api/editor/journals/relative ─▶ edit::journal::make_relative
Rename/move ── POST /api/editor/rename ─▶ edit::store::rename (rebase, all or nothing)
Builder     ── GET /api/editor/books ─▶ edit::create::Books + TagIndex + tracker_blocks
Expand      ── POST /api/blocks/entries ─▶ DataSpec::entries ─▶ from_words ─▶ Engine
every write ── OpenFolder::apply_changes (MBR refresh + SSE changed), not the watcher
```

- **Core.** `edit::journal`: `entries_for` (relative to the report, also for
  journals outside the root), `set_entries` (scalar or flow list, read
  back), `root_based` + `ROOT_BASED_WARNING` (`check` warns), `make_relative`,
  `rebase` (lexical; only report-relative entries). `ReportRoot::main_journals`.
  `store::rename` (+ `StoreError::Unmovable`). `create::Books`.
  `DataSpec::entries`.
- **Server.** `app/authoring.rs` (routes table in its header), merged into
  the editor's routes. `ReportInfo.noJournal`/`rootJournals`;
  `BlockResult.needs`. `OpenFolder::{apply_changes, wrote, export_dir,
  exported_to}`; the watcher's burst is `collect_burst` (quiet 250 ms, at
  most 1 s) and it skips `target/`, `node_modules/`, `build/`, `dist/`,
  `result/`. `POST /api/export/xlsx` `{path}` writes the workbook
  (`reporter_core::workbook`) through the save dialog, or answers with it.
- **SPA.** `lib/editor/authoring.ts` (file names, checklist logic, folders,
  tracker filter), `lib/editor/reportProblems.ts` (feeds
  `problems.set("reports", …)` from `EditorOverlays`), `lib/editor/builder.ts`
  and `components/editor/builder/` (the steps), `JournalChecklist`,
  `JournalChooser`, `RenameDialog`, reworked `NewReportDialog`,
  `AddBlockDialog`, `ExpandSheet`. Actions `report.rename`, `choose-journals`.
  `app.navigatingByKeys` rides on `focus-block` (`keys`).
- **Widget.** `stale.ts` (reload a page whose fences don't match, once per
  text), `navigation.ts` (`html[data-lr-nav]`), the `lr-needs` placeholder.
- **Tests.** Rust: `edit::journal` tests, rename file tests, `main_journals`,
  `Books`, `entries`, watcher burst/ignore, editor route tests (announce,
  journals, make relative, no journal, rename, folders/books/new, entries,
  commodity terms), `check` CLI warning, export folder. vitest: widget
  (stale reload, focus ring CSS and modality, needs-journal), `authoring`,
  `reportProblems`, `builder`, frame (focus-block keys, Excel save). e2e:
  `authoring.e2e.ts` (written, not run).

### As built: Track UI

```
SPA /app/track ──▶ /api/track …          summary::card (period value, goal, streak, 7 days)
   Today cards, detail, quick log          quick::parse, log, set_goal, save_as_tracker, declare_commodity
SPA /app/accounts ──▶ /api/accounts …    ledgeline_core::accounts::service (shared with Ledgeline)
detail ──▶ report::report_text ──Report::parse──▶ blocks::render_report (the same pipeline as a report)
```

- **Books.** Track and Accounts read the folder's default journals: a
  hand-made `[reporter] journal`, else the only standalone journal, else
  every standalone journal. Requests name one with `journal`.
- **Today** (`reporter_core::track::summary`). A card's period is its first
  goal's (goals of the same period add, as hledger adds them); with none, a
  check is daily, a level has no period, the rest are weekly from Monday.
  Done is reaching the goal (at most it, with an entry, for `better: down`),
  else any entry. `every weekday` makes weekends rest days. Streaks count
  back from the current period, which counts only once done. Amounts in a
  commodity other than the unit are left out. No hledger, no clock.
- **Writes.** Every entry, goal, directive and commodity is the user's
  own (`Outside::WriteThrough`); one lock orders the app's own writes.
  `autoSortJournal` (Ledgeline's, from `ui-prefs.toml`) sorts after an
  entry.
- **Undo** remembers, in memory, where each of the last 20 entries of this
  run went and the fingerprint of the file it left, and only when the write
  was an insertion (or a date sort, for which it keeps the file as it was).
  It takes the entry out only while the file still has that fingerprint,
  over the revision read (else 409: undo by hand). An undo that fails can
  be tried again.
- **Reads.** The list, the slots, the detail and the previews use the
  pre-flight's parse that the blocks share, once every file it read is
  checked to still hold the same bytes; a write parses for itself.
- **Detail.** `track::report` builds the blocks (summary, trend, goal,
  streaks with calendar, recent entries) by D/W/M/Y as `ledgeline-report`
  fences; the server renders that text in memory through
  `blocks::render_report`, and **Save as report** writes the same text as
  a new `type: report` file (`create_new`, `-2`… on a name taken, only
  where `ReportRoot::may_write` allows). A score is charted by day (hledger
  sums per period).
- **Accounts.** The routes and wire shapes moved from ledgeline-server into
  `ledgeline_core::accounts::service`; both servers wrap the same functions.
  Reporter's take `?journal=`. Dismissed suggestions last the session.
- **Keys.** A `track` scope (`1`–`9`, space, Enter, `t`, `y`, `mod+z`, `o`,
  `N`; in the detail `D W M Y`, `G`, `S`, Escape) beside `global` and
  `report`, which are never live together (`ACTIVE_TOGETHER`); report
  frames don't claim Track's keys. `g t`, `g a`, `l`/`mod+l` are global.



### As built: Metrics

```
MetricsOptions (filter, sort, New, Undo) ─▶ track.filter / track.sort ─▶ track.shown
TrackToday ── measured rects ──▶ spatial.readingOrder (1–9, card numbers) / spatial.neighbour (hjkl)
TrackerCard, TrackerDetail ──▶ LogControls (check off, value + Enter, tag chips) ──▶ POST /api/track/log
QuickLog (+ button, q, ⌘⌥1–0) ──▶ POST /api/track/quick {line, date?, pick?}
        ├─ quick::parse_with (a tracker's entry; pick fixes the tracker)
        └─ money::parse (cash $5 coffee; pick fixes the pair) ──▶ entry::log_money
GET/PUT /api/track/favourites ──▶ prefs "reporter.favourites" (ui-prefs.toml, [ledgers."<folder>"])
every Track write ──▶ announce(file) ──▶ SSE changed (before the watcher's 250 ms)
```

- **One parser per kind of line, both in reporter-core.** `quick` reads
  tracker lines (now with `Options { tracker, date }` and `MM-DD` dates);
  `money` reads money lines and shares `quick`'s date words. The server
  tries the tracker reading, then money; a failed money reading is the
  answer only when the line has an amount with its currency
  (`money::looks_like_money`).
- **Money entries** go through `entry::log_money`, which shares the
  journal-file writer with tracker entries (`write_transaction`:
  `add_transaction_to`, `sort_sources` under `autoSortJournal`, `save`,
  revision-checked; `Outside` honoured). `money_transaction` builds the
  text with the books' style for the commodity and reads it back, so the
  preview is the file's text. Undo works as for tracker entries.
- **Favourites** are a core ui-prefs kind (`Kind::Favourites`,
  `Favourite { account, commodity?, from? }`); Reporter's schema makes
  `reporter.favourites` per-ledger and server-side. Reporter's prefs context
  now always keys per-ledger values by the open folder's path, also when
  saving (the slot stays `NoLedger`, so `ledgeline.toml` is never written).
  The slots (`GET /api/track/favourites`) are the pins, then up to five
  trackers by latest entry that aren't pinned; a pin whose accounts are
  gone is `missing`.
- **Keys.** Track scope: `1`–`9`, `h` `j` `k` `l`, `f`, `s`, `space`, `i`,
  `o`/`Enter`, `mod+z`, `N`, and the detail's `D W M Y G S Escape`.
  Global: `q`/`mod+l` and `mod+alt+1`…`mod+alt+0` (`fields: true`). Inside
  the logger the dialog handles `⌘⌥digit` and `⌘⌥P` itself (it is modal).
- **Focus.** The filter takes focus on mount and on `f`; cards take focus
  only when a key asks (`track.cardFocus`), never on load, so loading
  doesn't steal the filter's focus. `focusGrid` waits a tick so a card the
  cleared filter remounts sees the request.
- **Problems.** `TrackStore.publishProblems` owns the `trackers` source:
  the load error and the list's warnings.

### As built: full entry and entry templates

```
QuickLog ──Tab / toggle / Q──▶ FullEntry (draft: description, tags, note, rows, saveAs)
   ▲  templates by name (Tab), ⌘⌥N template slots          │ debounced
   │                                                       ▼
GET /api/track/templates ◀── Templates::read + entry_accounts      POST /api/track/entry {…, log}
                                                           ├─ plan_full: check_rows (balance), full_transaction (read back), full_target
                                                           └─ log: with_undo(log_full ─▶ write_transaction)
TrackerDetail "Use as template…" / T ──▶ POST /api/track/template ──▶ mark_template (set_txn_tag, revision-checked)
```

- **Core** (`track::full`, `track::template`). A `FullEntry` is rows of
  `Row { account, amount?, commodity?, level, real, comment }`. Rows are
  `(virtual)` unless real; a level row writes `= AMOUNT` and must be
  virtual. `check_rows` refuses in words (row number and account): real
  rows that don't sum to zero per commodity unless exactly one is empty,
  a virtual row without an amount, a level on a real row. The text is
  built, read back with the books' styles, and compared with what was
  asked (description, tags, accounts, kinds, amounts), so a description
  like `* done` is refused rather than written as a status. The header
  comment is the note then the tags (`; felt strong, session:A`).
- **Which file.** A template's own file (when one of the journal's
  journal files), else the first row's account: a tracker by
  `entry::target_fitting` (the tracker rules, journal files only), else
  its latest posting's file, its declaration's, the main journal.
- **Templates** are transactions whose own tags hold `template:`; nothing
  is configured or cached. A template has its description, tags (not
  `template:` or `_…`), rows (account, its amount as a hint, commodity,
  level, real), file and line, and `last_used`: the latest other
  transaction with its description and account set (the recents read it;
  entries made from a template carry no marker). Two of a name: the latest
  by date wins, and a warning joins `GET /api/track`'s warnings (the
  Problems drawer). Untrusted: names trimmed, ≤ 64 characters, no
  `,` `;` or control characters; descriptions, tag values and accounts
  bounded; ≤ 200 templates and 40 rows; the SPA shows them as text.
- **Use as template** finds the transaction by file and header line and
  checks its date (a stale listing is `TrackError::Changed`, 409), then
  `set_txn_tag(index, "template", name)`: one header-comment edit.
- **Favourites.** `Favourite.template` (core `ui_prefs`) is a pinned
  template, `{template = "Lift"}`; the slots carry `template`, and a
  template's slot opens full entry prefilled. Recents mix trackers (latest
  entry) and templates (`last_used`).
- **Keys.** Global `Q` opens full entry. In the logger's modal layer, while
  the form shows: `mod+Enter`, `mod+Backspace`, `alt+↑`, `alt+↓`
  (`fields: true`, in `?` help). `Enter` writes the entry shown; `Tab` in a
  template's amount goes to the next hinted amount. Track scope `T`: Use as
  template….

### As built: Reporter's assistant

```
SPA mod+j ─▶ /api/ai/* (token) ─▶ ledgeline_assistant::routes ─▶ Host = ReporterHost(AppState)
                                                          │
          tools: shared book tools − hledger − ledgeline_report
                 + list_trackers, list_reports, run_source ──▶ BlockBody::data_spec ─▶ Engines::run
                 + suggest_account_setup ─▶ edits for propose_changes (declare_account, set_account_tag)
                 + propose_block / propose_report / propose_entries ─▶ ledgeline_assistant::files
```

**The books.** The folder's main journal: the journal it was opened by,
else what a report with no `journal:` reads. `Assistant` (in `AppState`)
keeps one `JournalEditor` over it in the folder's vault (following links
out), re-read when a file changed on disk or the folder changed, and the
served journal (auto postings applied). `snapshot()` never waits for the
editor: under an approval it serves what was last published. Writes go
through `save_and_publish`/`resync_from_disk`, which also drop the folder's
pre-flight cache so blocks re-run.

**Prompt and docs.** `ai/prompt.rs` (`PromptText` version 1, `app: "Ledgeline
Reporter"`, `docs: "reporter"`); `extra_facts` adds the trackers and reports
by name. `ai/docs.rs` builds Reporter's manual (blocks, every display type
and its options from `blocks::KINDS`, commands, trackers, account setup).

**Host words.** The shared tools' texts say `{app}` and `{docs}`;
`tools::spec_for` fills them from the host's `PromptText` when a turn's specs
are built, as do `search_docs`, the docs ids (`split_markdown_as`), the
proposal reference and two runtime messages. Ledgeline's specs come out
byte-identical.

**File proposals** (`ledgeline_assistant::files`). A host tool hands a
`FileStager` to `files::propose`. The stager reads each file with its
`Revision`, works out the new text and its checks, and returns
`FileStaging { lines, files, checks, report }`; `lines` has one entry per
item (all of them), `files` the picked items' change. The proposal is an
ordinary one with `files: Some(FileProposal)`, so the card, send back,
discard and undo are shared; its body adds `kind` and `report`. Approval
(`changeset::approve_files`) holds the editor lock, checks every file is
still what was read (a new one still absent), else restages; writes each
(`replace`, or `create_new_shared` for a new report), putting back what was
written on any failure; resyncs the books; records the changeset (`created`
files are removed by undo). A picked subset is staged again on its own
first, as for journal proposals.

| Tool | Stages with | Checks |
| --- | --- | --- |
| `propose_block` | the block editor's writers, `edit::rewrite_block_edit` and `edit::insert_block_under` (replace by id, or insert after an id / at the end, optional `##` heading, its own `---` section where the editor gives one) | `may_write`; is a report; the source passes the allowlist; the report reads back; the block runs (not run without hledger) |
| `propose_report` | frontmatter (`type`, `title`, `journal`) + body, a new file only | `may_write`; reads as a report; every block's source validates; journals resolve |
| `propose_entries` | `track::log` per entry over an `Overlay` vault (reads from the folder, `replace` kept in memory) | Track's own read-back; a note for units with no `commodity` |

**set_account_tag.** A `propose_changes` edit (`ledgeline_assistant`):
on a declared account, core's `directive_tag_edits` (the tag where it
already is, else the directive's own comment); on an undeclared one, one new
`account` directive with every tag the proposal sets. Read by every host,
offered (schema and prompt) only by Reporter
(`tools::proposal_tools_with_account_tags`); Ledgeline's shapes, messages and
reference don't list it.

**suggest_account_setup** (`ai/tools/setup.rs`). Over
`accounts::overview` and `Trackers::read`: S0 (posted, undeclared →
`declare_account`, with the type the name gives), S1 (type only from the
name → `set_account_tag type`), S2 (no type: ask), T1 (inferred tracker →
`track`, and `unit` when one commodity), T2 (no unit → `unit`), T3 (no
`better:`: ask up or down).

**Keys.** `ai/keychain.rs`: Ledgeline's service and account names, so a key
is shared between the apps; memory in browser mode and tests.

**Features.** `ai` (default; `server-core`, the assistant with
`external-tools`, `keychain`) and `test-fakes` (honours
`LEDGELINE_AI_FAKE`). Tests: `src/ai/tests.rs` drives the router with a
scripted model (`NEXT_SESSION` hands `Assistant::from_env` a scripted
session).

**SPA** (`reporter/web/src/lib/assistant/`). The live `AssistantApi` on
Reporter's origin, the store singletons (an approve or undo re-reads the
folder and the open report), `Assistant.svelte` (mounts the panel, `mod+j`
only while the assistant is on), `ResultsDialog.svelte` (Reporter has no
full assistant page), `DatasetChart.svelte` (plain SVG: no chart library in
reporter/web). The shared card shows "Proposed report block / report /
tracker entries" and, once applied, "Open report" (`chat.onOpenReport`).
Settings → Assistant is the shared profiles panel. e2e:
`e2e/assistant.e2e.ts` on a third server (5183) whose model is
`e2e/fixtures/assistant-script.json`.



### As built: the shell

```
TopBar ── tabs: /?tab=metrics (MetricsTab: Today, detail) | /?tab=reports (&report=) ── /settings?section=
  │         MetricsBar (Metrics options)  ReportsBar (breadcrumb, actions) + ReportView (frame)
  └─ icons: assistant · Problems (g p) ─▶ ProblemsDrawer ◀── problems.set(source, …)
                                                    reports (layout, reportProblems.ts) · journals (folder) · trackers (track store)
  b / breadcrumb ─▶ BrowseDrawer (shell.ts browseGroups)
MBR page = page_templates/index.html (template_folder) ─ no chrome; .mbr-grid-container → full width; slides via #/0
```

- **Routes.** `/` is both tabs (`shell.ts` `tabOf`: `?tab=`, else a named
  report or tracker, else Reports when the folder has reports). `/settings`
  is a page with General, Accounts and Assistant sections. `nav.ts` builds
  and follows these URLs; `shell.svelte.ts` holds the drawers and the URL
  Settings returns to.
- **Actions.** Every top-bar and options-bar button is an `ActionButton`
  (`settings`, `browse`, `problems`, `assistant`, `open-folder`, the view,
  export and editor actions); the tabs are links. `go-metrics`, `go-reports`
  and `go-accounts` live in the layout; `leave-slides` (Escape, report scope)
  in `ReportView`. Ids section B may add (rename, choose journals) are found
  by `isActionId` and shown once registered.
- **Problems.** `problems.svelte.ts` keeps each source's list; the drawer
  groups them in `PROBLEM_SOURCES` order, with a fix button and "Open the
  report" where they apply. Nothing else draws a warning wall.
- **Page template.** `app/page_templates.rs` writes
  `page_templates/index.html` (compiled in) to
  `<cache>/reporter-page-templates-<hash>/` (mode 0700) at `AppState::new`
  and `customize` sets `template_folder`; if it can't be written the pages
  keep MBR's defaults and the app logs why. MBR fills every other template
  from its defaults, and still serves `/.mbr/` assets from the folder's
  `.mbr/`. `report_pages_have_no_mbr_chrome` fails if MBR's chrome comes
  back through a partial we still include.
- **Slides.** The frame's `src` ends in `#/0` in the slides view (MBR plays
  a slide document whose hash names a slide). The widget forwards Escape
  while Reveal plays; the SPA claims it, so Reveal never sees it.


### As built: the dashboard layout editor

```
LayoutEditor.svelte ──POST /api/editor/layout/template {layout}──▶ to_template (compact text, live)
   │  GET /api/editor/layout?path= ──▶ read_layout (template, gap, layout | undrawable, sections)
   └─PUT /api/editor/layout {revision, layout, sections | raw} ──▶ apply_layout / apply_raw ──▶ store::save
```

**Core** (`reporter_core::layout`, pure, iOS-safe):

| Item | Does |
| --- | --- |
| `GridLayout::new(columns, rows, areas, gap)` | 1–12 tracks a side (`Track`: `Fr`/`Auto`/`Px`/`Rem`, numbers as exact thousandths), named rectangles that don't overlap, kept in first-appearance order; also the serde `try_from` for the wire form (`{columns: ["1fr"…], rows, areas: [{name,row,column,rows,columns}], gap: "1rem"}`) |
| `parse(template)` | untrusted text → layout, or `Undrawable(reason)`: MD1 refusals, `repeat()`/`minmax()`/other functions, line names, no area strings, uneven rows, >12 tracks, other units, non-rectangular areas, CSS keywords as names |
| `to_template(&layout)` | the compact text: drop empty `auto` tracks, merge identical neighbours of one kind, reduce frs by their gcd, omit `auto` row sizes |
| `check_md1`, `template_areas`, `mbr_area_name` | mirrors of mbr-core 0.9 `grid.rs` (held to it by the server's tests) |
| `mbr_areas(names, explicit)` | what MBR gives each section |
| `explicit_areas(names, wanted)` | the fewest `area=` to get `wanted` (`auto` for "after the areas") |
| `read_layout(text)` / `apply_layout(text, layout, wanted)` / `apply_raw(text, template, gap)` | the editor's read and minimal, read-back-checked writes |

**Server** (`app/layout.rs`): the three routes above over
`editor.rs`'s shared steps (`opened`, `write`, `store_error`, made
`pub(super)`). `400` with the core's reason for a layout or template it
refuses; `409` for a stale revision.

**SPA**: `src/lib/layout/` (`model.ts`: canvas geometry, keyboard
commands, names, assignment; `api.ts`; `store.svelte.ts`: `LayoutDraft`,
`layoutEditor`, `openAfterCreate`) and
`src/lib/components/layout/` (`LayoutOverlay` mounts the editor and
provides `report.layout`; `LayoutEditor`, `LayoutCanvas` (ARIA grid with
`aria-activedescendant`), `LayoutPreview`, `layout.css` area colours).
Seams: `actions.ts` (`report.layout`), `+layout.svelte` (mount),
`ReportView.svelte` (button), `NewReportDialog.svelte` (dashboard presets
call `layoutEditor.openAfterCreate()`).
