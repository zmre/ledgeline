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
| `reporter/crates/reporter-core`        | built: report model, block grammar, `DataSpec`, `DataTable`, report root (journal resolution, pre-flight), engines (`hledger` feature), the SVG/HTML renderer for every built-in display. Planned: template blocks, snapshots, trackers |
| `reporter/crates/ledgeline-reporter`   | built: CLI `query`, `check`, `render`. Planned: app server, MBR embedding, GUI shell |
| `reporter/web`                         | SvelteKit SPA                                                     |
| `reporter/web/widget`                  | script injected into MBR report pages                             |
| `reporter/spikes/`                     | Phase 0 spike inputs (S3 capture script)                          |

## Data flow

```
report.md ──parse──▶ blocks ──validate──▶ DataSpec ──Engine──▶ DataTable ──BlockKind──▶ SVG / HTML / markdown
                                             │                          │
                               HledgerEngine (desktop v1)      cache keyed by (spec, journal revisions)
                               NativeEngine (later)            invalidated by the file watcher → SSE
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
  stderr. Reporter commands answer `NotYet` until phase 7.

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
  `AccountHint`s (`better:`, `target:` tags, inherited by subaccounts). The
  CLI does not read the hints from the journal yet.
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
