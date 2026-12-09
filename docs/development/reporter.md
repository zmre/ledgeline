---
title: Reporter code layout
description: "Where Ledgeline Reporter's code lives: the reporter-core and ledgeline-reporter crates, the reporter/web SPA and its report-page widget, how a block becomes an SVG, building, the test suites, fixtures and just recipes."
order: 16
tags: [development, reporter]
---

# Reporter code layout

Ledgeline Reporter is under `reporter/`, in the same Cargo and bun workspaces as Ledgeline and the invoicer. The user manual is the [Reporter](../reporter/index.md) section.

The design documents are in the repository:

- [`plans/57-reporter.md`](https://github.com/zmre/ledgeline/blob/main/plans/57-reporter.md): the approved design and its decisions, with [plan 58](https://github.com/zmre/ledgeline/blob/main/plans/58-reporter-ux.md) (the shell rework) and [plan 59](https://github.com/zmre/ledgeline/blob/main/plans/59-reporter-full-entry.md) (full entry and templates);
- [`reporter/ARCHITECTURE.md`](https://github.com/zmre/ledgeline/blob/main/reporter/ARCHITECTURE.md): the code as built, phase by phase, with the decisions taken while building;
- [`reporter/PLAN.md`](https://github.com/zmre/ledgeline/blob/main/reporter/PLAN.md): the phases and the build log. Where it differs from the plans, the build log is right;
- [`reporter/MBR-CHANGES.md`](https://github.com/zmre/ledgeline/blob/main/reporter/MBR-CHANGES.md): what Reporter needed from mbr.

```text
reporter/
  crates/
    reporter-core/        lib (ledgeline-reporter-core): reports, blocks, the allowlist, engines,
                          the renderer, snapshots, templates, Track, the editor's writers, layouts
    ledgeline-reporter/   bin: the CLI, the app (server, mbr embedding, watcher, window, PDF), the assistant host
  web/                    the SvelteKit SPA, served under /app
    widget/               the script injected into report pages
  docs-gallery/           the invented books and report behind docs/reporter/images
  spikes/                 phase 0 spike inputs
packages/ui/              theme, keymap, accounts editor, assistant panel, xlsx export (shared)
crates/ledgeline-core/    journal engine, hledger runner, vault, ui-prefs (shared)
crates/ledgeline-shell/   desktop and server shell, live events (shared)
crates/ledgeline-assistant/  the assistant, hosted by Ledgeline and Reporter
```

## How a block becomes a chart

```text
report.md ─parse─▶ blocks ─validate─▶ DataSpec ─Engine─▶ DataTable ─BlockKind─▶ SVG / HTML / markdown
                                         │                     │
                           HledgerEngine (hledger 2)   cache keyed by argv and every source's fingerprint
                           NativeEngine (Reporter's own commands)
```

- `report` reads the frontmatter, sections, blocks and snapshot regions. `grammar` parses a block body and gives it an id.
- `spec` is the allowlist. It turns source words into a typed `DataSpec` or a reason. The flag table in `spec/flags.rs` lists every flag with its arity and the commands it applies to, read off hledger 2.0 itself.
- `root` resolves a report's journals and runs the pre-flight parse through core's `LocalVault::following_links_out`, so the guards match Ledgeline's desktop.
- `engine::HledgerEngine` runs the canonical argv through `ledgeline_core::hledger` (scrubbed environment, timeout, output cap, at most four at once) and decodes the JSON into a `DataTable` (`table`). `native::NativeEngine` computes aging, balances, the cash-flow statement, the ledger, the trial balance and the rest from the parsed journal.
- `blocks` is the display-type registry: names, options, `option_help`. The grammar, the editor's forms, the renderer, the CLI and the assistant's docs all read it.
- `render` draws each kind to SVG with a bundled font-metrics table and no clock, so the bytes are the same everywhere. `template` runs Tera templates in a sandbox and sanitises the output. `snapshot` writes and strips snapshot regions.
- `track` is the Metrics side: trackers from account tags, entries for each kind, quick log and money parsing, full entries, templates, goals, the tag index.
- `edit` holds the editor's minimal text writers, each parsed back and checked before it returns. `layout` parses and writes `grid-template`.

`reporter-core` is pure Rust over `ledgeline-core`: it starts no process unless the `hledger` feature is on, reads and writes files through a `Vault`, and takes today's date from its caller. That keeps it iOS-safe for later.

## The app

`ledgeline-reporter`'s features follow the invoicer's: `server-core` (router, mbr), `server` (`--server`, the watcher), `gui` (the window, PDF export), `ai` (the assistant). The default is `gui` and `ai`; `--no-default-features` is the CLI alone.

- `app/folder.rs` builds an `OpenFolder`: the report root and mbr's `LiveServer`, customised with a `StripVault` (snapshots out, the picked view in, markdown writes refused), the widget, the claimed `ledgeline-report` fence, mbr's shortcuts and per-note templates off, and Reporter's own page template (`app/page_templates.rs`) with no mbr chrome.
- `app/mbr.rs` sets each page's content security policy from the request's checked origin.
- `app/blocks.rs` renders blocks for the widget. `app/editor.rs`, `app/authoring.rs` and `app/layout.rs` are the editor's routes; `app/track/` is Metrics.
- `app/watch.rs` watches the folder and any outside journals' folders, drops the pre-flight cache, refreshes mbr and sends `changed` on `/api/events`. Writes from the app announce their own changes without waiting for the watcher.
- `src/ai/` is the assistant host: its prompt, docs built from the registry, and its tools.

`reporter/web` is the SPA. `src/lib/keys/actions.ts` registers every action once, with its label, group, scope and keys; that one list feeds `?`, the palette, tooltips, the desktop menus and the keymap contract test. The report itself is an mbr page in an iframe. `web/widget` replaces each block's code with its chart, adds hover and arrow-key focus, and forwards keys to the SPA.

## Building and running

```sh
just build-reporter                 # the SPA and widget (reporter/web/build)
cargo build -p ledgeline-reporter   # the binary, with the SPA embedded
just reporter-server PATH           # headless on 5180
```

For SPA work, run `just reporter-server PATH --allow-origin http://127.0.0.1:4373` and `bun run dev` in `reporter/web` (port 4373).

Reporter needs hledger 2 for hledger blocks: `$LEDGELINE_HLEDGER`, an `hledger` beside the binary, else `PATH`. The dev shell has it.

## Tests

| Suite | Runs |
| --- | --- |
| `cargo test -p ledgeline-reporter-core -p ledgeline-reporter` | Unit tests and proptests (the allowlist, the grammar round trip, renderer output with hostile names, the editor's writers, layout assignment against brute force, the native commands against random books), CLI tests, route tests. |
| `tests/render_goldens.rs` | Byte-for-byte SVGs in `reporter-core/tests/fixtures/render/`. `REPORTER_BLESS=1` rewrites them. |
| `tests/track_hledger.rs`, `tests/native_commands.rs` | Entries and goals read back by hledger 2.0, and the report commands against hand-computed figures. The hledger checks need `LEDGELINE_HLEDGER`. |
| `tests/gallery.rs` | Writes every display kind to `target/reporter-gallery/` for a visual check, when `LEDGELINE_HLEDGER` is set. |
| `just test` | vitest for `reporter/web` along with the other workspaces. |
| `just check`, `just lint` | svelte-check and the linters, including `reporter/web`. |
| `just reporter-e2e` | Playwright. Builds the SPA, then the binary with `test-fakes`, and starts servers on ports 5181 to 5188 over scratch copies of the fixtures, one with a scripted assistant model. |

Run `just test-integration` after any change to a shared `/api` shape, as for Ledgeline.

## Fixtures

All invented, never real books:

- `reporter/crates/ledgeline-reporter/tests/fixtures/`: `books` (money, tracking, timedot habits), `business` (invoices, bills, payments, holdings, billable time, for the report commands), `editor`, `track`, `shell`, `hostile` (refused blocks and journals) and `outside` (a folder reading files outside it).
- `reporter/crates/reporter-core/tests/fixtures/`: `track`, the render goldens, and `s3` (hledger 2.0 JSON shapes).
- `reporter/crates/reporter-core/gallery/`: the reports the New report gallery offers.

## The manual's images

`docs/reporter/images/lr-*.svg` come from `reporter/docs-gallery/`. `generate.py` writes the invented `books.journal`, and `render.sh` builds the binary, checks `gallery.md` and renders it with the date pinned to 2026-12-08. Run both after a renderer change that should show in the manual, look at the images, and commit them.

```sh
python3 reporter/docs-gallery/generate.py
reporter/docs-gallery/render.sh
```
