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

## Layout (planned)

| Path                                   | Role                                                              |
| -------------------------------------- | ----------------------------------------------------------------- |
| `reporter/crates/reporter-core`        | report model, block grammar, `DataSpec`, `DataTable`, engines, renderers, snapshots, trackers |
| `reporter/crates/ledgeline-reporter`   | app server, MBR embedding, GUI shell, CLI                         |
| `reporter/web`                         | SvelteKit SPA                                                     |
| `reporter/web/widget`                  | script injected into MBR report pages                             |
| `reporter/spikes/`                     | Phase 0 spike inputs (S3 capture script)                          |

## Data flow (planned)

```
report.md ──parse──▶ blocks ──validate──▶ DataSpec ──Engine──▶ DataTable ──BlockKind──▶ SVG / HTML / markdown
                                             │                          │
                               HledgerEngine (desktop v1)      cache keyed by (spec, journal revisions)
                               NativeEngine (later)            invalidated by the file watcher → SSE
```
