---
title: Reporter code layout
description: "Where Ledgeline Reporter's code lives: the reporter-core and ledgeline-reporter crates, the reporter/web SPA and its report-page widget, how a block becomes an SVG, building, the test suites, fixtures and just recipes."
order: 16
tags: [development, reporter]
---

# Reporter code layout

Ledgeline Reporter is under `reporter/`, in the same Cargo and bun workspaces as Ledgeline and the invoicer. The user manual is the [Reporter](../reporter/index.md) section.

The design documents are in the repository:

- [`reporter/ARCHITECTURE.md`](https://github.com/zmre/ledgeline/blob/main/reporter/ARCHITECTURE.md): the code as built, phase by phase, with the decisions taken while building;
- [`reporter/MBR-CHANGES.md`](https://github.com/zmre/ledgeline/blob/main/reporter/MBR-CHANGES.md): what Reporter needed from mbr.

```text
reporter/
  crates/
    reporter-core/        lib (ledgeline-reporter-core): reports, blocks, the allowlist, engines,
                          the renderer, snapshots, Excel workbooks, templates, Track, the editor's
                          writers, layouts
    ledgeline-reporter/   bin: the CLI, the app (server, mbr embedding, watcher, window, PDF), the assistant host
  web/                    the SvelteKit SPA, served under /app
    widget/               the script injected into report pages
  docs-gallery/           the invented books and report behind docs/reporter/images
  spikes/                 spike inputs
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
- `spec` is the allowlist. It turns source words into a typed `DataSpec` or a reason. The flag table lists every flag with its arity and the commands it applies to, read off hledger 2.0 itself. It lives in `ledgeline_core::report_options::flags` (re-exported as `spec::flags`), beside the interpreter that gives each flag its meaning: `HledgerSpec::report_options(today)` resolves a block into core's typed `ReportOptions` for a native engine. See [Report options](#report-options).
- `root` resolves a report's journals and runs the pre-flight parse through core's `LocalVault::following_links_out`, so the guards match Ledgeline's desktop.
- `engine::HledgerEngine` runs the canonical argv through `ledgeline_core::hledger` (scrubbed environment, timeout, output cap, at most four at once) and decodes the JSON into a `DataTable` (`table`). `native::NativeEngine` computes aging, balances, the cash-flow statement, the ledger, the trial balance and the rest from the parsed journal.
- `blocks` is the display-type registry: names, options, `option_help`. The grammar, the editor's forms, the renderer, the CLI and the assistant's docs all read it.
- `render` draws each kind to SVG with a bundled font-metrics table and no clock, so the bytes are the same everywhere. `template` runs Tera templates in a sandbox and sanitises the output. `snapshot` writes and strips snapshot regions.
- `show` finds a folder's reports, lists their blocks and runs and draws them for a page, titles and reasons included. Reporter's app and Ledgeline's Custom report both use it. The caller passes the engine, so each decides what may run.
- `track` is the Metrics side: trackers from account tags, entries for each kind, quick log and money parsing, full entries, templates, goals, the tag index.
- `edit` holds the editor's minimal text writers, each parsed back and checked before it returns. `layout` parses and writes `grid-template`.

`reporter-core` is pure Rust over `ledgeline-core`: it starts no process unless the `hledger` feature is on, reads and writes files through a `Vault`, and takes today's date from its caller. That keeps it iOS-safe for later.

## Report options

A block such as `bal expenses -M --depth 2 -H` is an hledger command line. On the desktop hledger decides what it means; a native engine has to know. `ledgeline_core::report_options` works that out for every caller and returns a typed `ReportOptions`: the requested period and interval, depth, accumulation, calculation, cost and valuation, layout, totals, pivot, statuses and the rest. `ReportOptions::span` then gives the report's columns over a journal. The rules come from hledger's manual, its own tests, and what hledger 2.0.99 answered on small journals, and each one is recorded in a test.

| Path | What it is |
| --- | --- |
| `crates/ledgeline-core/src/report_options/flags.rs` | The flag table, re-exported as `spec::flags` |
| `report_options/mod.rs` | `ReportOptions`, `interpret()` and the precedence rules |
| `report_options/dates.rs` | Smart dates and period expressions, with today passed in |
| `report_options/depth.rs` | `--depth N`, `-N`, `depth:N` and per-account `REGEX=N` depths |
| `report_options/span.rs` | The report span: the columns a report has over a journal |
| `reporter-core/tests/oracle_flags.rs`, `fixtures/oracle/flags/` | Every report case's columns and depth against hledger's JSON |

Reporter calls it through `HledgerSpec::report_options(today)`. An error doesn't invalidate the block, since hledger can still run it; it says what the native engine can't read yet. `HledgerEngine` still runs the canonical argv. The assistant's `hledger_argv` (`crates/ledgeline-assistant/src/tools/books.rs`) still builds its own argv: to share the interpreter it can build `FlagUse`s from its structured arguments and call `interpret`. Import flags can do the same.

```rust
let options = interpret(command, &flags, &query_terms, today)?;
let data = DataRange::of_journal(&journal, options.date2); // after --auto/--forecast
let columns = options.span(data.as_ref())?;
```

Argument syntax (attached values, combined short flags, `-NUM`, `--budget=`/`--forecast=`, `--`) is the validator's job, documented and tested in `spec/mod.rs`. The interpreter reads flags in order, and these rules were checked against hledger (tests in `report_options/tests.rs`, cases in `fixtures/oracle/flags/cases.toml`):

| Rule | hledger 2.0.99 |
| --- | --- |
| `-b`, `-e`, `-p` | For each bound, the last flag that sets it wins. `-p` sets only the bounds it names: `-e 2026-04 -p "from 2026-02"` keeps the end. |
| `date:` terms | Intersect with the flags' period and each other, wherever written. |
| Interval | The last of `-D/-W/-M/-Q/-Y` and an interval in `-p`; a `-p` without one keeps it. A `date:` interval beats every flag, and the last such term wins. |
| `--today` | Applies wherever written; the last wins. |
| `-H`, `--cumulative`, `--change` | The last wins; `bs` and `bse` default to historical. |
| `--sum`, `--budget`, `--count`, `--valuechange`, `--gain` | The last wins. `--valuechange` and `--gain` value at period end unless told otherwise; `--valuechange` refuses any other valuation and shows changes unless `-H` or `--cumulative` is given (in `bs` too); `--gain` refuses `-B` and `--value=cost|transacted`. |
| Cost and value | Two axes. `-B`, `--value=cost|transacted` convert to cost, and a later `-V` doesn't undo it (`-B -V` = `-V -B`). Of `-B`, `--value=cost` and `--value=transacted` the last wins. `--value=cost,COMM` (or `transacted,COMM`) is cost then `-X COMM`. Of `-V`, `-X`, `--value=then|end|now|DATE[,COMM]` the last wins. `--value` words are case-sensitive, with `c t e n` abbreviations and exact dates only. |
| `--infer-costs`, `--infer-equity` | Change how the journal reads, for every command. `-B` (and `--value=cost`) drops `--infer-equity`; `--value=transacted` keeps it, then drops the conversion postings it added, which have no cost. |
| `--lots` | Changes how the journal reads, for every command: each posting to a lot becomes one posting per lot, to its subaccount (`assets:broker:{2026-01-01, $50}`; `{2026-01-05}` under `AVERAGE`), and a balance assertion on the parent moves to a zero posting after them. `register` hides that posting unless `-E`. |
| Intervals on a custom day | `every 15th day`, `every 2nd monday`, `every 11/29`, `every tue`, `every mon,fri`, `every weekday`: each form starts its first column by its own rule (`dates.rs` lists them). `every 15th day` and `every 11/29` move the start forward, so the report can begin after the journal's first date, or be empty; weekdays move it back; `every 2nd monday` moves back when the start is inferred, forward when given. hledger applies the rule twice, which shows only for a fifth weekday that runs into the next month. |
| `date2:`, `--date2` | Three kinds of date term stay apart: `-b`/`-e`/`-p` (read by secondary dates with `--date2`), `date:` (primary) and `date2:` (secondary). `balance`, the statements and `--budget` add `date2:` to the period only with `--date2`, and drop it without. `print` and `aregister` match each term on its own kind of date; `aregister` with `--date2` matches `-b`/`-e`/`-p` on both kinds. `register` makes its span from every term and selects by one kind: secondary when its one term is a `date2:` (or every term is primary and `--date2` is given), else primary. Its rows keep their own date order, and every row from the first one in the span is shown, so `reg date2:2026-02` can list an entry whose dates are both in January. |
| Depth | Flags: the last wins. `depth:` terms: the smallest. Together: the smaller. A `REGEX=N` rule beats the flat depth where it matches; of several, the one whose first match is the deepest prefix of the account wins, then the later one. Rules from flags and from `depth:` terms count together, the query's after the flags', so of two equally specific ones the query's wins. An account at depth 0 counts in the total and has no row: only a plain `--depth 0` shows the `...` row. A negated `depth:` term limits nothing. `aregister` ignores depth entirely and lists the other accounts in full. |
| `not:date:` | Drops the postings (in `print`, the entries) dated in the period; the report span stays as it would be without it. |
| `expr:`, `any:`, `all:` | A boolean query: `and`, `or`, `not` (any case; `not` binds tightest, then `and`, then `or`) and parentheses; words side by side combine as a query's words do. Text it can't read as a term (`expr:'and food'`) ends it, the rest unread, as hledger's parser stops. `any:` matches a posting when one posting of its entry matches, `all:` when every one does (at least one); under `--pivot` a sibling goes by its pivoted name too, and in an `=` rule the siblings are the entry as the earlier rules left it. |
| `find:`, `::` | A case-insensitive pattern over a posting's account names (pivoted and own), comment, tag names and values (inherited and hidden ones included) and amount as hledger shows it on one line (each commodity's style at the amount's own precision, with its cost, `, ` between commodities), and its entry's description, code, comment and tags. A pattern that also reads as a period (`::2024`, `::lastmonth`) matches the posting's date in it too, and doesn't set the report span. `print` matches the entry's date and every posting's texts. |
| `change:`, `balance:` | Taken out of the query and tested after adding up; only as AND-ed terms (negated or not), else refused as hledger refuses. Balance reports keep the accounts (clipped to the depth) whose own change, or balance at the end from the start, passes, valued at the report's end when it values after adding up, and before `--invert` or a statement's signs; `balance:` keeps an account with only earlier postings. `--budget` hides the rows whose actual amount with subaccounts fails, totals unchanged. `register` tests each row (posting or period) and the running balance from the start, `aregister` each entry's change and the balance after it; hidden rows still count. `print` tests each entry's sum at cost, before valuation. |
| `--flat`, `--tree` | The last wins; flat by default. |
| `-C`, `-P`, `-U` | Combine; `status:` narrows further (several `status:` terms are ORed). In `aregister`, the flags, `-R` and the positive `status:` and `real:` terms narrow the account postings that pick its entries; negated ones only filter the rows. |
| `-r` | In each entry where a posting matches, the postings that don't. The report's dates, statuses and `--real` are part of the match, so a sibling dated outside the report still counts (after the end it lands in the last column); `cur:` and `amt:` then trim the siblings' amounts. A `type:` term matches by account type; under `-r` hledger matches no posting by a `type:` term and every one by `not:type:` (the oracle's `related-bal-type` and `related-reg-not-type` cases). `--budget` with `-r` is refused. |
| Repeated flags | `--alias` accumulates; `--pivot`, `--drop`, `--forecast`: the last wins. |

Dates: `2 months ago` is that whole month and `3 weeks ago` that whole week; `thismonth` needs no space; `qN`, month names, `M/D` and a bare day are in today's year or month. `last|this|next MONTHNAME` is that whole month in the nearest year on that side of today (`this` counts as `next`); `last|this|next WEEKDAY` is one day, 1–7 days back or ahead; a bare weekday is refused, as hledger refuses it.

The span (`span.rs`): a missing bound comes from the journal's first transaction or posting date, or the day after its last (with `--date2`, secondary dates count instead), not from what the query matches. `P` directive dates count only when amounts are valued at period end (`-V`, `-X`, `--value=end`, `--market`), and only for the end: the day after the latest `P` dated today or earlier, if that is later. Prices implied by `@` costs never count. With no interval there is one column, or none. With an interval an explicit start stays as given; an inferred one moves back to the start of its unit (Monday, or the 1st of the month, quarter or year). Columns step from that start until one reaches the end, so the last column runs past an explicit `-e` to a whole interval, and there is always at least one. A requested period with no day in it is empty.

Refused as "not supported by the native engine yet", never guessed: years over four digits (dates are compared as `YYYY-MM-DD` text, so a later year would sort first), `inacct:` and `inacctonly:` terms (hledger reads them as options for its UIs, not filters), and a `date:`, `date2:` or `depth:` inside `expr:`, `any:` or `all:` (hledger also reads it as the report's period or depth). The flags oracle counts a report-corpus case refused this way as pending; a hand-made flags case must be read unless it says `refused = true`.

Found along the way: hledger 2.0.99 uses price dates for the report end only when valuing at period end, rejects the manual's `-p "1/1 4/1"`, reads `-p 2026-03-10..12` as the 12th of the current month, and shows only the matched row for `--depth 0 --depth expenses=1`. It values amounts with the commodity's style but every digit of the value: `print -V` shows `€100` at `P € $1.25` as `$125`, even under `commodity $1,000.00`, while `balance` rounds to the style. A commodity's style comes from its `commodity` directive, else `D`, then `P` prices, then posting amounts, and costs last.

To add a rule: probe hledger (`-O json` shows `prDates`, or `cbrDates` for `bs` and friends), add a case to `fixtures/oracle/flags/cases.toml` with `--today` for any relative date, run `scripts/gen-report-corpus.sh fixtures/oracle/flags`, and record the observation in `report_options/tests.rs`.

## The app

`ledgeline-reporter`'s features follow the invoicer's: `server-core` (router, mbr), `server` (`--server`, the watcher, the update check), `gui` (the window, PDF export), `ai` (the assistant), `hledger` (running the hledger program; `server` turns it on) and `mobile` (the app served in-process for iOS, with no hledger). `--no-default-features --features hledger` is the CLI alone.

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
