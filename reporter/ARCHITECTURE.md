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
| `reporter/crates/reporter-core`        | built: report model, block grammar, `DataSpec`, `DataTable`, report root (journal resolution, pre-flight), engines (`hledger` feature). Planned: renderers, snapshots, trackers |
| `reporter/crates/ledgeline-reporter`   | built: CLI `query`, `check`. Planned: app server, MBR embedding, GUI shell |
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
