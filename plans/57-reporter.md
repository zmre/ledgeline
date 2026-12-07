# Plan 57 — Ledgeline Reporter

Status: approved 2026-12-07 (after review notes 1–14). Nothing is built yet.
This file goes into the repo as `plans/57-reporter.md`, and into `reporter/{ARCHITECTURE,PLAN,MBR-CHANGES}.md` the way Invoicer's docs are.

## Context

Ledgeline is a complete Quicken/QuickBooks replacement. Custom reports were left to the AI assistant, and that isn't enough.

hledger can already track *anything* over time (money, workouts, weight, habits, commits, tokens, kWh) and pivot, filter, budget and convert it with prices. What's missing is:
- a friendly way to ask for data and save the question;
- a way to present the answer beautifully, mixed with prose;
- a way to export it;
- fast data entry.

**Ledgeline Reporter** is a third focused app beside Ledgeline and Invoicer, and it is plain-text-backed. The first release is for mac, Windows and Linux; iOS comes later. It has two areas over the same files:

- **Reports.** Markdown files with `type: report`, mixing prose, tables and charts. A `ledgeline-report` fenced block holds a data source (hledger arguments, or one of Reporter's own report commands) and a display spec.
  - A report can be viewed as a **document**, a **dashboard** (CSS grid), or **slides**. The dashboard layout is just one way to show a report.
  - Reports export to PDF and Excel.
  - Reports can embed table and SVG snapshots of their results, so any markdown viewer, MBR especially, shows them.
  - Reports cover money (QuickBooks-style AR/AP aging and P&L variants) as much as non-money tracking.
- **Track.** Quick entry for whatever is tracked, with streaks, goal rings and check-offs, after habit trackers.

### Decisions so far

| #   | Decision                                                                                                                                                       |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Q1  | One app, two areas: Reports and Track.                                                                                                                         |
| Q2  | Our own Rust engine executes the typed data spec, gated by a parity corpus against hledger. **Phasing:** v1 ships desktop-only on hledger. The native engine and mobile are a later plan; once that engine has parity, Reporter uses it everywhere and hledger stays as the test oracle. |
| Q3  | Tracker definitions are hledger account-directive tags (`track:` …). An untagged account gets an inferred kind and a one-click save.                          |
| Q4  | One Rust SVG renderer for all built-in block types. The app adds hover and expand through a small TS layer.                                                    |
| N1  | Name: **Ledgeline Reporter**. Bin `ledgeline-reporter`, folder `reporter/`, logo is a script **"r"**, notes are `type: report`, the fence language is `ledgeline-report`. |
| N2  | Every hledger call scrubs its environment, **in Ledgeline too** (R1).                                                                                          |
| N3  | Our current theme is passed to MBR so prose and charts match; MBR's custom-style overrides still win.                                                          |
| N4  | Plain MBR shows a `type: report` file's `ledgeline-report` blocks collapsed behind a "Show query" button, with the snapshot visible.                           |
| N5  | The accounts editor is redesigned and shared by Ledgeline and Reporter, with a design pause with Patrick before it is built.                                    |
| N6  | Calendar (heatmap) block is in v1.                                                                                                                             |
| N7  | Snapshot images can be inline `data:` URIs or SVG files beside the report (`snapshot-images: inline \| files`). Reporter removes the files it no longer references when it updates. |

## 0. Branch and sequencing

1. **Rebase after approval.** Rebase `2026-12-06-explorer` onto `2026-12-06-gh-tracker`.
   - Note: as of 2026-12-06 that branch's work (repo-journal, `git.journal`, counting units, `AccountMetricsChart`) was *uncommitted* in its worktree, and its head (`649b0753`) is already in `main`. The rebase only makes sense once that work is committed.
   - We need these pieces from it: `counting_units()`, `scripts/repo-journal`, and `git.journal` for the GitHub sample.
2. **Execution.** Follow the usual playbook:
   - an integration branch, with each phase PR'd into it;
   - worktrees created from HEAD with a warm `target/` clone;
   - agents commit, the lead pushes;
   - agents never run Playwright.

## 1. Shape of the product

```
<root>/                          ← the folder the user opens (or a journal → its folder)
  main.journal  fitness.journal  habits.timedot  github/zmre-ledgeline.journal
  reports/health.md              ← type: report   (found anywhere under root)
  business/ar-aging.md
  shared/spending.args           ← reusable arg files (@shared/spending.args)
  blocks/kpi-cards.html          ← optional template blocks (§11)
```

- **Discovery.**
  - Reports are `*.md` with `type: report`, found with `mbr_core::site::Site::notes_of_type` (MBR ignore rules apply).
  - Journals are `.journal/.j/.hledger/.ledger/.timedot/.timeclock`. "Standalone" means not included by another file, which the native parse works out.
  - The sidebar is the user's own folder tree.
- **Journal linking.**
  - Frontmatter `journal:` is a string or a list, relative to the `.md` (or `/`-rooted). Each entry becomes one input file.
  - **Files outside the folder are read as Ledgeline reads them** (Patrick, 2026-12-07; #157, PR #164). An entry, and every include, may leave the folder: `../shared/x.journal`, `~/x.journal`, a drive-absolute path on Windows, or a symlink out. (A leading `/` still means the root, as `@/x.args` does, so a Unix absolute path is written `~/…` or `../…`.) The same vault and guards as the desktop apply: no hidden targets; no system folders (`/etc`, `/usr`, `/var`, `/System`, `/Library`, `C:\Windows`…; `~/Library` is fine) at any hop of a link chain; no network or device paths; regular files only; the glob budget; no include inside a symlinked file that lands outside where the folder can't name it. An outside file's text never reaches an error. Each refusal says which guard refused it (core's `IncludeRefusal`).
  - Reading out is never silent: a notice lists the files read from outside the folder (`check` prints a note, `query` prints it to stderr, the app shows it). Reporter never writes outside the folder or through a link out (`ReportRoot::may_write`), so snapshots and entries stay in it.
  - Fallbacks, in order: a hand-made `ledgeline.toml [reporter] journal` (an explicit setting beats a guess, Patrick 2026-12-07); then the root's only standalone journal; then a "Choose journal…" prompt that writes `journal:` (an explicit action).
  - The docs warn that sibling input files don't share directives. The samples use an `all.journal` with includes.
- **Views.**
  - Frontmatter picks the default view: a `grid-template:` means dashboard, `style: slides` means slides, and anything else is a document.
  - The app's view switcher changes the view in memory only.
- **Track area.** Track covers the `track:`-tagged accounts, plus inferred ones, across the root's standalone journals. A hand-set `[reporter] journals` can narrow it.

## 2. The `ledgeline-report` block

````markdown
---
type: report
title: Health
journal: [../fitness.journal, ../habits.timedot]
grid-template: '"kpi kpi kpi" "runs runs weight" / 1fr 1fr 1fr'
modified: 2026-12-06T09:12:00-07:00
---

Prose works anywhere in the report.

## Miles this month
```ledgeline-report
bal fitness:run -M -b "this month"

Value
  goal=60
```

---

```ledgeline-report
bal fitness:run -W -b "12 weeks ago" --budget

ActualVsGoal

Streak
  of=goal
```
````

### Grammar
- **Source lines.** The first non-blank lines, up to a blank line, are the **source**.
  - They are joined and split shell-style (`shell-words`). A `#` at the start of a line makes a comment.
  - `@path.args` inlines an args file from inside the root. The path is relative to the `.md` (like `journal:`); `@/path.args` is from the root (Patrick, 2026-12-07). It has one argument per line, as hledger expects, but **we** expand it; hledger never sees the `@`.
  - The first word is either an hledger command (§3) or a Reporter report command (§3.1).
- **Display blocks.** After a blank line come zero or more display blocks: a `TypeName` line, then indented `key=value` lines (several pairs per line allowed; quoting is allowed).
  - No display block means a table.
  - Several display blocks stack inside the block.
- **Leniency.** Type names are case-insensitive. An unknown type or option shows a warning on the block, never an error.
- **Block id.** The id is `lr-<8 hex>`, a hash of the normalised text (plus an ordinal if two blocks are identical). An explicit `id=` pins it. Snapshots and edits use the id.

### Block types (v1)
Every type maps the normalised `DataTable` (§4).

Common options: `title`, `height`, `colors`, `legend=yes|no|bottom|right`, `labels`, `format=number|duration|percent`, `precision`, `unit`, `commodity`, `invert`, `limit`.

| Type           | Reads                                             | Own options                                              |
| -------------- | ------------------------------------------------- | -------------------------------------------------------- |
| (none) / Table | whole table                                       | `totals`, `transpose`, `group` (detail reports)          |
| Value          | grand total of last column                        | `of=last\|total\|average\|first`, `goal=N`              |
| ValueChange    | last vs previous column                           | `compare=previous\|year-ago`, `show=abs\|pct\|both`, `better=up\|down` |
| Average        | per-period values: min–max bar filled to the mean | `range=minmax\|p10p90`                                   |
| Top            | rows by total                                     | `count=5`, `by=total\|last`, `others=yes`                |
| Bar            | periods × rows                                    | `stacked`, `horizontal`, `goal-line=N`                   |
| Line           | periods × rows                                    | `area`, `cumulative`, `points`, `goal-line=N`            |
| Pie            | row totals                                        | `donut`, `others-after=N`                                |
| ActualVsGoal   | `--budget` table, Ledgeline-style bars with a pace tick | `pace=yes`, `better=up\|down`, `span=current\|all` |
| Streak         | `-D/-W/-M`, consecutive periods back from now     | `of=nonzero\|goal`, `show=current\|best\|both`, `score=yes` |
| Calendar       | `-D` heatmap (GitHub/Loop style)                  | `weeks=26`, `goal=N`                                     |
| Template       | rendered by a template block (§11)                | `file=blocks/x.html` + its own options                   |

- **Streak.** The current period counts if it's done and doesn't break the streak if not yet. `of=goal` counts only periods whose `~` goal is above 0, so scheduled rest days are fine. `score=yes` gives Loop-style habit strength.
- **`better=`.** It defaults to the account's `better:` tag, and it colours ValueChange and Goal as good or bad.

## 3. Security boundaries

Reports travel in repos and are treated as untrusted. Validation is an **allowlist**: anything not named is refused with "not supported in reports".

### hledger commands
- **Allowed:** `balance|bal`, `register|reg`, `aregister|areg`, `print`, `balancesheet|bs`, `balancesheetequity|bse`, `incomestatement|is`, `cashflow|cf`.
- **Refused by construction:** all writers and launchers — `add`, `import`, `get` (it runs `data/getdata`), `run`, `repl` (it has `!SHELLCMD`), `ui`, `web`, `setup`, `help`, `check`, `close`, `rewrite`.
- **Unknown words are refused.** hledger would run `hledger-<word>` add-ons from PATH.

### Flags
Flags are table-driven with arity.

Allowed:
- **Period and interval:** `-p -b -e -D -W -M -Q -Y --today`
- **Calculation and accumulation:** `-H --cumulative --change --valuechange --gain --budget[=DESC] --count`
- **Valuation and cost:** `-B -V -X --value --infer-costs --infer-equity`
- **Layout and filtering:** `-l -t --depth --drop -S -% --invert -T -A -E --pivot --alias --auto --forecast[=P] --related --transpose --summary-only --declared -C -U -P -R --real --date2 --empty`
- **Also allowed (Patrick, 2026-12-07):** `-N/--no-total` and `--sum` (bal and compound reports only, as hledger 2.0 takes them), `--lots` (every command). `--layout` stays refused.

Refused, each with a reason:
- **Inputs and config:** `-f/--file --rules -o/--output-file --view --conf -n`. We set `-f`, `--conf` and `-n` ourselves.
- **Output and terminal:** `-O` (we set it), `--pager --color --debug`
- **Help and meta:** `--write-lang --test --version -h --help --man --info --webman --examples --base-url --chart -w`

### Query terms
Query terms may not start with `-` or `@`. Control characters and terms over 300 characters are refused. These are the rules shared with the AI's `query_terms()`.

### Running hledger (R1, applies everywhere — Ledgeline too)
- Always `--no-conf --pager=n --color=n -O json`, plus one `-f` per journal.
- argv only, never through a shell.
- **The environment is cleared** except for an allowlist: `PATH`, `HOME`, and the locale variables. Ledgeline's `LC_ALL=C.UTF-8` fallback is kept.
- Working directory is the root.
- Limits: 30 s timeout, 8 MB stdout cap, at most 4 concurrent hledger processes.
- stderr is redacted (`redact::Redactor`, `conceal_outside`).

### Pre-flight gate
- Before hledger runs, the native parse (`parse_journal_in` on the desktop's links-out-following `LocalVault`) applies Ledgeline's outside-folder guards (§1): files outside the folder are followed exactly as Ledgeline follows them, and refused exactly where it refuses them.
- A refused include means hledger never runs, because hledger itself follows any include. The refusal names its guard (hidden, system folder, network path, beyond a linked folder).
- The pre-flight result lists the files read from outside the folder, by their spelling from it, for the notice. hledger gets each journal by its absolute path.

### Caps and tests
- Results are capped (for example 5 000 cells). Past the cap, the block asks the user to narrow the query.
- Proptests check that no accepted spec yields a refused token, and that parse → print → parse is lossless.

### 3.1 Reporter report commands (native, core-computed)
QuickBooks has reports hledger can't produce, mainly anything that needs open items. These are first-word commands disjoint from hledger's. They take the same query, period and `--pivot` flags, and they are computed only by core. Their "copy hledger command" button is replaced by "computed by Reporter".

| Command                                    | QuickBooks equivalent                                                         | Built from                                                          |
| ------------------------------------------ | ----------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| `aging receivable [--by customer] [--buckets 30,60,90] [--detail]` | A/R aging summary/detail, Collections, Open invoices        | open items matched by `invoice:` tag (Invoicer's convention), FIFO by `customer:` as fallback — a setting (`[reporter] aging-match = invoice-tag \| fifo`) |
| `aging payable [--by vendor] …`            | A/P aging summary/detail, Unpaid bills                                        | same, `bill:` tag / payee                                           |
| `balances receivable\|payable [--by customer\|vendor] [--detail]` (default: customer for receivable, vendor for payable) | Customer/Vendor balance summary/detail                    | the open-item engine                                                |
| `statement cashflow`                       | Statement of cash flows (operating/investing/financing)                       | `reports/cash_flow_statement`                                       |
| `ledger [ACCTS]`                           | General ledger, Transaction detail by account                                 | per-account running register (`view/running.rs`)                    |
| `trial-balance`                            | Trial balance                                                                 | `account_report`                                                    |
| `insights`, `saas`, `subscriptions`, `holdings`, `gains` | Business snapshot, startup metrics, realized/unrealized gains   | existing `reports/*`, holdings and lots                             |
| `unbilled time`                            | Unbilled time / Uninvoiced charges                                            | `time/query.rs` (billable, unbilled)                                |

Refined while building (phase 7, 2026-12-07; details in `reporter/PLAN.md`):
- Matching `invoice-tag` reads a valid `match:` link first, then the payment's number (`invoice:`; a payable's `bill:` before `invoice:`), then first in, first out by account, commodity and party (`customer:`/`vendor:` tag, else payee). An overpayment of a named invoice stays a credit. `fifo` ignores links and numbers.
- Unapplied credits are negative items in Current. Payables are positive amounts owed. Anything the open-item engine can't itemise is one "(not itemised)" item, so aging always equals the accounts' balance.
- `trial-balance` is at cost, Debit/Credit; with `-b`, earlier profit is one retained-earnings row.
- Query terms and `--pivot` apply to aging, balances, ledger and trial-balance; an interval only to `statement cashflow`; anything else a command doesn't take is refused with the reason.

**Accounting defaults (Patrick, 2026-12-07)**
- Overpaying a named invoice leaves the extra as the customer's credit (not applied to the next invoice).
- Unapplied credits show as negatives in Current; payables show as positive amounts owed (QuickBooks style).
- What the open-item engine can't itemise (multi-commodity, costed or virtual postings) is one "(not itemised)" row, so aging always equals the account balance.
- Query terms choose which items show; matching always sees the whole book.
- Payables read a payment's `bill:` tag, then `invoice:`; both stay supported.
- Trial balance with `-b`: balance-sheet accounts at their full balance, revenue and expenses for the window only, earlier profit as one retained-earnings row.
- Trial balance is at cost, so debits always equal credits.

Plain hledger already covers the rest of QuickBooks' list, so those become **gallery reports** (§12):

| QuickBooks report                     | hledger source                                   |
| ------------------------------------- | ------------------------------------------------ |
| P&L, by month, YTD comparison         | `is -M`, `is -Y` with two periods                |
| P&L by % of income                    | `is -%`                                          |
| P&L by customer / class / location    | `is --pivot customer` (or the class/location tag)|
| Balance sheet, comparison, detail     | `bs`, `bs -Q`, `bs -t`                           |
| Budget vs actuals                     | `bal --budget`                                   |
| Sales by customer / product           | `bal revenue --pivot customer` / `item`          |
| Expenses by vendor                    | `bal expenses --pivot payee`                     |
| Deposit detail                        | `reg assets:bank amt:>0`                         |
| Journal, transaction list by date     | `print`, `reg`                                   |
| 1099 contractor summary               | `bal expenses tag:1099 --pivot payee`            |
| Sales tax liability                   | `bal liabilities:sales-tax -M`                   |

Out of scope: payroll and inventory, and the audit log (git covers that).

## 4. Architecture

New top-level `reporter/`, mirroring `invoicer/`:

| Crate / dir                          | Role                                                                                                                                                                    |
| ------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `reporter/crates/reporter-core` (lib, published as `ledgeline-reporter-core`) | Pure Rust, iOS-safe: report model (frontmatter, sections, blocks, grid areas, views), block grammar, `DataSpec` parse+validate (§3), `DataTable` from hledger JSON, `Engine` trait (`HledgerEngine` desktop-only, `NativeEngine`), report commands (§3.1), block renderers → SVG/markdown, template blocks (§11), snapshot embed/strip, tracker model/inference/entry writers, tag index. |
| `reporter/crates/ledgeline-reporter` (bin + lib) | Axum server, MBR embedding, SSE, ledgeline-shell GUI, PDF export, settings, assistant host, CLI. Features like Invoicer: `server-core`, `server`, `mobile`, `gui`. |
| `reporter/crates/reporter-ffi`       | iOS staticlib on `ledgeline-ffi/transport`.                                                                                                                             |
| `reporter/web`                       | SvelteKit SPA (`paths.base "/app"`), bun workspace member (also add it to flake `spaWorkspaceManifests` and re-pin).                                                    |
| `reporter/web/widget`                | Small TS bundle injected into MBR report pages (§4.2).                                                                                                                  |

### 4.1 Reuse, and the refactors it needs (shared with Ledgeline)

- **R1 — hledger runner.**
  - Move `crates/ledgeline-server/src/hledger.rs` (`Hledger`, `Invocation`, `HledgerError`, binary resolution, `--no-conf`, timeouts) into `ledgeline-core::hledger`, behind a `process` feature (off for iOS).
  - Add **env scrubbing** and an output cap, applied to **every** call site: Ledgeline's imports, AI, `manual()`, the version probe, and Invoicer if it uses it.
  - Move the AI's `HledgerArgs`/`query_terms()` (`ai/tools/books.rs`) and `datasets::from_hledger_json` (`ai/datasets.rs`) into core, so there is one validator and one decoder.
- **R2 — assistant extraction.**
  - Create a `crates/ledgeline-assistant` crate holding the provider, agent loop, `Tool` trait, datasets, verify, proposals, recipes and the `/api/ai/*` router.
  - It is generic over an `AssistantHost` trait: base prompt, facts, tool catalog, books access (journal snapshot, vault, optional hledger).
  - Ledgeline's **book tools** (transactions, totals, reports catalog, `propose_changes` with `declare_account`, `rename_account`, account `set_tag`, `add_transaction`, `edit_line`…) move into it, so Reporter gets them.
  - Move `web/src/lib/assistant/` into `packages/ui/src/assistant`.
  - Also move frontmatter parsing (locate rule + YAML alias-bomb guard), now copied in invoicer-core and reporter-core, into one shared copy in `ledgeline-core` (Patrick, 2026-12-07). Invoicer's tests guard it.
  - Ledgeline's behaviour must not change; its `ai_endpoints` tests and e2e must pass unmodified.
- **R3 — live events.** Promote Invoicer's SSE (`app/api.rs` `GET /api/events` and `invoicer/web/src/lib/events.ts`) into ledgeline-shell and packages/ui.
- **R4 — companions.** Add a `REPORTER` const in `ledgeline-shell/src/gui/companion.rs`, with "Open in Ledgeline" in both directions.
- **R5 — shared accounts editor** (N5, §6.1). Move `web/src/lib/accounts/` (`AccountsPanel.svelte`, `model.ts`) into `packages/ui/src/accounts` and redesign it there.
- **R6 — Excel export.** Move `web/src/lib/export/xlsx.ts` (exceljs) into packages/ui.
- **Reused as-is:**
  - core: `parse_journal_in`, `Query`, `reports/*`, `PriceGraph`, `report_styles`, `display.rs`;
  - writers: `JournalEditor` (Revision-checked, `DateOrdered`, `sort_sources`), `time/{write,files}.rs`, `periodic.rs`;
  - settings and shell: `ui_prefs.rs` (a new `SCHEMA` with `[reporter]` keys; theme and scale shared), ledgeline-shell, packages/ui keymap and components;
  - Invoicer's `MbrGate`, watcher, `OpenBooks` swap and MBR PDF `ExportSession`.

### 4.2 Rendering
- **A report is an MBR page.** It is served by an embedded `mbr-server` as in Invoicer, so it keeps MBR's sections, mermaid, math and **slides**.
- **Report-page CSP** (not Invoicer's no-script sandbox):
  - `script-src` limited to the `/.mbr/` and `/.ledgeline-reporter/` path prefixes (a per-note `template:` could otherwise load repo JS; spike S2). MBR emits no inline scripts, so no hash is needed. `img-src 'self' data:`, `connect-src 'self'` plus the live-reload `ws:`, `frame-ancestors 'self'`. Full policy in `reporter/PLAN.md` S2.
  - The raw-HTML floor stays `Sanitize`, so authors can't run script.
- **Theme (N3).**
  - Reporter maps the active theme's tokens (packages/ui `theme/` CSS variables, `--chart-N`) into MBR's host `theme_vars` (M8), so prose, tables and charts use one palette.
  - It reapplies on theme change through `LiveServer::rebuild()` (MD7), or else a host stylesheet the widget swaps.
  - MBR's override rules still apply: `.mbr` custom CSS must beat host vars (MD5 checks the ordering).
- **Widget** (injected through `ServerConfig.extra_head_html`):
  - It replaces each `code.language-ledgeline-report` and fetches `POST /api/blocks/render {path, id, width}` → `{svg|html, table, warnings, command, generation}`.
  - It adds hover, crosshair and tooltips, and arrow-key focus across marks with ARIA labels.
  - Expand and Edit buttons `postMessage` to the parent SPA, which forwards unhandled keys to the keymap.
  - It exposes a "settled" promise so PDF export waits for the charts (MBR's `_export_ready` pattern).
- **Snapshots in-app.** A `StripVault` wrapping MBR's vault drops snapshot regions (§5) on read (spike S1). MBR edit/tasks stay off and MBR may never write report files.
- **Layout.**
  - Document view: sections stack.
  - Dashboard view: grid (MD1).
  - Below a container width, every view stacks in source order.
- **SVG renderer (Q4).**
  - Marks carry `data-series/x/value`.
  - Colours are `var(--chart-N, fallback)`. Snapshots fall back to built-in colours plus a `prefers-color-scheme` dark `<style>`.
  - Commodity styles come from hledger's JSON `astyle` or from core's `report_styles`. Figures are tabular. The dataviz skill guides the design.
  - Text width comes from a bundled metrics table, so the CLI needs no fonts.
- **Live updates.**
  - A `notify` watcher (250 ms debounce, Access events dropped) covers every journal source, the includes and the `.md` files.
  - Results are cached by `(spec, journal revisions)`. Only affected blocks re-run, and an SSE `changed` event triggers a flicker-free swap.
  - A background importer appending to a journal shows up in about 300 ms.
- **Export.**
  - PDF goes through MBR's `ExportSession` (as Invoicer does): document view, sections as page-break hints.
  - Excel produces one sheet per block table plus a cover sheet (title, period, journal, timestamp), through the shared xlsx module.
  - The CLI's `export --pdf` runs only where a webview exists (desktop). A CLI `--xlsx` needs a Rust writer, deferred to "maybe later".

### 4.3 CLI (`ledgeline-reporter`)

| Command                                         | Does                                                                     |
| ----------------------------------------------- | ------------------------------------------------------------------------ |
| (none) / `--server`                             | GUI / headless server (ports 5180–5184, SPA dev 4373)                    |
| `query FILE.md [--block ID] [-O md\|csv\|json]` | prints a block's table                                                   |
| `render FILE.md [--block ID] -o OUT.svg`        | writes SVG/HTML                                                          |
| `embed FILE.md… [--check] [--prune]`            | writes snapshots; `--check` exits 1 if stale; `--prune` removes orphan `.snapshots/` folders |
| `export FILE.md --pdf OUT.pdf`                  | PDF (desktop)                                                            |
| `check [ROOT]`                                  | validates all reports without writing                                    |
| `log TRACKER VALUE [--date D] [--tag k:v] [--note T]` | quick entry for scripts and importers (same writers as the GUI)    |
| `trackers [ROOT]`                               | lists trackers                                                           |

## 5. Snapshots embedded in markdown

````markdown
```ledgeline-report
balance expenses --pivot color -b "last month"

Pie
  legend=no
```

<!-- ledgeline-report:begin lr-3f2a91c0 -->
![Expenses by color][lr-3f2a91c0]

<!-- ledgeline-report:data -->
| Color | Amount |
| ----- | -----: |
| blue  | $120   |
<!-- /ledgeline-report:data -->
<!-- ledgeline-report:end lr-3f2a91c0 -->
…
<!-- ledgeline-report:images -->
[lr-3f2a91c0]: data:image/svg+xml;base64,PHN2Zy…
<!-- /ledgeline-report:images -->
````

- **Chart first, table hidden in MBR (Patrick, 2026-12-07).** When a block has a chart, the snapshot puts the image first and wraps its table in `<!-- ledgeline-report:data -->` … `<!-- /ledgeline-report:data -->`. In a `type: report` note, MBR renders that region closed behind a "Show data" toggle (MBR change MD3b), so MBR views and MBR PDF exports show what the author intended. A block with no chart (Table display) writes its table with no markers, so it always shows. Other markdown viewers ignore the comments and show both, which is fine.
- **Budget cells** read as hledger writes them: `$451.90 [113% of $400.00]` (whole percent; no percent when commodities differ or the goal is zero).
- **Format.**
  - The MIME type is `image/svg+xml`. MBR passes `data:image/…` markdown images through.
  - Template blocks embed their sanitised HTML inline instead of an image.
  - An error becomes a `> [!CAUTION]` callout with redacted stderr.
- **Writing.**
  - `modified:` is updated with a minimal text edit.
  - Only changed regions are written, and identical results mean no write.
  - Writes are Revision-conditional.
- **When.**
  - The CLI writes on `embed`.
  - The GUI setting `[reporter] snapshots = off | on-save | auto` defaults to `off`. Frontmatter `snapshots:` overrides it per report.
  - `auto` writes at most once per N minutes per file.
- **Size.** An SVG over ~200 KB embeds the table only, with a warning.
- **Image mode (N7)** — `snapshot-images: inline | files`, set globally in `[reporter]` and per report in frontmatter. Spike S4: inline SVG `data:` images render in MBR, Obsidian and Typora, but not on github.com or in markdown-it viewers (VS Code preview, Marp). `files` renders in all of them and keeps the markdown small.
  - **Layout.** `files` writes `<report-stem>.snapshots/lr-XXXXXXXX.svg` beside the report and links it relatively (`[lr-XXXXXXXX]: report.snapshots/lr-XXXXXXXX.svg`). The name is the block id, so a changed result overwrites the same file. A file is written only when its bytes change.
  - **Cleanup on every update.** After writing, Reporter deletes any `lr-*.svg` in that report's `.snapshots/` folder that the report no longer references (removed blocks, or a switch back to `inline`). It removes the folder once it is empty. Deletion is limited to `lr-*.svg` names inside the report's own snapshots folder, and anything else there is left alone. Writes and deletes go through the vault, never outside the folder, and never through symlinks.
  - **Orphans.** A renamed or deleted report leaves its folder behind. `check` lists orphan `.snapshots/` folders, and `embed --prune` (or the app's "Clean up snapshots") removes them. Reporter never deletes these on its own, because the report may only have moved.
  - **Switching modes** rewrites the references and cleans up in the same update.

## 6. Track area — patterns, entry, goals

Trackers are defined with account-directive tags (Q3). hledger ignores them, and subaccounts inherit them.

```journal
commodity 1.0 mi
account fitness:run        ; track: sum, unit: mi, tags: type route, better: up
account body:weight        ; track: level, unit: lb, better: down, target: 175
account habits:meditate    ; track: check
account mood               ; track: score, unit: pts, scale: 1-5
account projects:writing   ; track: duration, file: time/2026.timedot
account expenses:coffee    ; track: money, from: assets:cash
```

Tag values can't contain commas, so lists are space-separated.

| Kind       | Entry written                                                    | Default aggregation and blocks                         |
| ---------- | ---------------------------------------------------------------- | ------------------------------------------------------ |
| `sum`      | `(fitness:run)  3.1 mi` (unbalanced virtual)                     | sum per period: Bar, Value, Streak, Goal               |
| `level`    | `(body:weight)  = 181.0 lb` (balance assignment; delta inferred — verified on hledger 2.0) | `-H` level and readings: Line, ValueChange, Average |
| `check`    | `(habits:meditate)  1`, or a timedot line when the account lives in `.timedot` | count per day: Streak, Calendar, completion % |
| `duration` | timedot `projects:writing  0.75`; start–end → timeclock `i`/`o` when the file is timeclock | hours: Bar, Value `format=duration` |
| `score`    | `(mood)  4 pts`                                                  | mean per period (sum ÷ count, in core)                 |
| `money`    | balanced two-leg transaction; `from:` gives the other leg        | standard money reports                                 |

- **Conversions use prices.** For example `P 2026-01-01 g_protein 4 kcal` with `-X kcal`, as calories-ledger does.
- **Inference** when there is no `track:` tag:

  | Evidence                                     | Inferred kind                              |
  | -------------------------------------------- | ------------------------------------------ |
  | assertions or assignments                    | `level`                                    |
  | timedot or timeclock source                  | `duration`, or `check` if always 1 or a dot |
  | virtual-only postings, always `1`            | `check`                                    |
  | other virtual-only postings                  | `sum`                                      |

  - Money accounts appear in Track only when tagged.
  - "Save as tracker" writes the tag, as an explicit user action.
- **Target file.** Checked in this order:
  1. the `file:` tag;
  2. the file holding the account's latest posting;
  3. the file declaring the account;
  4. the main journal.

  Entries are inserted date-ordered, and `autoSortJournal` is honoured. The user's own entries may write through to outside files; automatic writes never do.
- **Tag index.** It is native and iOS-safe. Tag names and values are ranked per account by recency, then frequency, and the `tags:` account tag picks which chips to show. Pivot pickers use the same index.
- **Goals are hledger budgets.**
  - `~ weekly  (fitness:run)  20 mi`, written through `periodic.rs`. `--budget` on virtual accounts is verified on 2.0.
  - `~ every weekday` gives rest days.
  - A level `target:` is flagged as something hledger can't express.
- **UI** (Streaks, Loop, HabitKit, Apple Health; logging must take under 10 seconds):
  - **Today:** tracker cards with a ring toward the period goal, the streak, 7-day dots, `space` to check off, and an inline number field (`Enter` logs). Also tag chips, a date chip and undo.
  - **Quick log** (`⌘L`/`l`): parses `3.1 run type:trail yesterday` with autocomplete.
  - **Tracker detail:** auto-generated, with a D/W/M/Y switcher, trend, average with range, calendar, streaks and recent entries. "Save as report" turns it into a file.
  - **New tracker:** a guided flow that writes the `account` and `commodity` directives and an optional goal.

### 6.1 Accounts editor overhaul (N5, shared with Ledgeline)

Today's `AccountsPanel.svelte` is a wall of form fields. The new one is used by both apps and is built for setting tags (money tags, `track:` tags, `type:`, `customer:` and so on).

- **Summary first.** A header says what the account *is*:
  - its type, and the tracker kind if any (declared or inferred);
  - postings count, first and last use;
  - which file declares it;
  - its current balance or level.
- **Progressive sections.** Basics (name, type) is always open. Money (type/subtype, cash, closing), Tracking (kind, unit, better, goal, suggested tags) and Advanced (raw tags, directive text) open only when they're relevant or already set.
- **Suggestions.**
  - Each section suggests tags relevant to the account's kind.
  - It explains why a field matters ("needed for the balance sheet", "turns this into a habit with streaks").
  - It shows a preview of the `account` directive it will write.
- **Bulk.** You can tag several accounts at once.
- **Process.** **Pause before building it:** present mockups and hold a design session with Patrick, then build it in `packages/ui`, then switch Ledgeline to it (its e2e and screenshots move).

## 7. Reports area — browse, edit, create

- **Sidebar.** The folder tree, `g r` for reports, `j/k`, and the `⌘P` switcher.
- **New report.**
  - It starts from presets: document; dashboard layouts (1 column, 2 columns, KPI row + charts, hero + 2); slides.
  - **Or "From gallery…"** (§12): pick a sample, and Reporter **copies it into your folder** with `journal:` rewritten to your books. The copy opens in edit mode.
  - **Duplicate** works on any report.
- **Block chrome.**
  - **Expand** (`f`): a full-screen sheet with the chart, the table and the copyable hledger command line.
  - **Edit** (`e`): a drawer with live preview and two tabs:
    - **Source:** a structured builder (command, including the report commands; accounts; period presets and interval; pivot from the tag index; filters; depth; valuation; budget/count/historical). It stays two-way synced with the raw args field and shows errors inline.
    - **Display:** a type gallery with thumbnails, plus option forms generated from each type's schema.
  - Saving rewrites only that block and its snapshot region, Revision-checked.
- **Editing the report.**
  - Add a block (`n`), including one-click blocks from a tracker.
  - Reorder with `⌥↑/↓` or drag, which moves `---` sections.
  - Edit the source in CodeMirror 6, or the prose in `<mbr-markdown-field>`.
- **Export.** PDF and Excel live in the File menu and the toolbar.
- **First run.** When no reports exist, offer starters from what's found: a money set, one card per tracker, and a repo set when `github:` accounts exist.

### 7.1 Keyboard (Patrick, 2026-12-07: shortcuts for everything)

**Rule: every action has a keyboard path.**
- Each action is registered once in the shared keymap (`packages/ui/src/keys`) with a label and a group.
- That one registration feeds four places: `?` help, the command palette, the native menus (accelerators via ledgeline-shell) and button tooltips.
- A contract test fails if any toolbar button, menu item or context action has no binding and no palette entry. The same test idea already covers the iOS section ids.

**Report chooser** (`/` or `mod+k`, from anywhere in the open folder):
- A dialog in the SPA backed by MBR's search API, `POST /.mbr/search`. That gives MBR's ranking, fuzzy matching, snippets and `field:value` facets.
- The `type:report` facet is pre-set as a locked chip. Backspace in an empty query removes the chip, which widens the search to every note.
- With an empty query it lists recent reports first, then the folder tree order.
- `Tab` toggles "current folder only". `↑/↓` and `ctrl+n/p` move. `Enter` opens, `mod+Enter` opens in a new window, `Esc` closes.
- `/` means "search the list here" in Ledgeline and Invoicer. In Reporter, the list is your reports.

**Command palette** (`mod+shift+p`): every registered action, searchable, each with its key.

| Where     | Keys |
| --------- | ---- |
| Global    | `?` help · `mod+shift+p` palette · `/` or `mod+k` report chooser · `g r` Reports · `g t` Track · `g a` accounts · `mod+,` settings · `mod+j` assistant · `l` or `mod+l` quick log · `mod+n` new report · `mod+o` open folder · `H`/`L` previous/next report in the folder |
| Report    | `j`/`k` next/previous block (scrolls into view) · `ctrl+d/u/f/b` scroll · `g g`/`G` top/bottom · `f` expand block · `e` edit block (report source when no block is focused) · `E` edit report source · `n` new block after this one · `alt+↑/↓` move block · `mod+backspace` delete block (confirm) · `y` copy the hledger command · `v` cycle view (document, dashboard, slides) · `p` present slides · `R` refresh snapshots · `mod+e` export (PDF, Excel) |
| In a chart | arrow keys move between marks (values announced) · `Enter` expands at that mark · `Esc` leaves |
| Block editor | `mod+1`/`mod+2` Source/Display tab · `mod+s` save · `Esc` cancel (asks if there are changes) |
| Track     | `1`–`9` focus a tracker card · `space` check off · `Enter` log the typed value · `t`/`y` set today/yesterday · `mod+z` undo the last entry · `o` open tracker detail · `N` new tracker |

**Key ownership inside report frames.** Report pages are MBR pages, and MBR binds single keys of its own (`/`, `e`, `f`, `r`, `t`, `c`, `-`, `=`, `d`, `j/k`, `g g`).
- In a report frame, Reporter owns every key. The widget forwards each keydown to the SPA keymap.
- The SPA calls back into the frame for the reading keys it keeps: scrolling, and `g g`/`G`.
- Reveal's own keys keep working while slides play, and so do MBR panels that are open.
- The clean mechanism is MBR change **MD9**: let a host turn off MBR's page-level shortcuts.
- Until MD9 lands: the widget's script is in `extra_head_html`, so its capture-phase `window` keydown listener is registered before MBR's components load. It can claim keys with `stopImmediatePropagation`. Spike this in Phase 4.

## 8. AI sidebar

- **Shared machinery (after R2).** The panel, profiles, tiers and verification are shared with Ledgeline; `mod+j` opens it.
- **Reporter's own system prompt.** It knows:
  - the block grammar and the report commands;
  - the tracker kinds;
  - the root's trackers and reports;
  - money **and** non-money use.
- **Tools.**
  - Inherited from Ledgeline (after R2): the book tools (transactions, totals, reports catalog) and `propose_changes` (`declare_account`, `rename_account`, account `set_tag`, `add_transaction`, `edit_line`, …).
  - New: `list_trackers`, `list_reports`, and `run_source` (goes through the §3 validator; there is no other hledger path).
  - New: `propose_block`, `propose_report` (a staged `.md` diff), `propose_entries` ("log 3 miles yesterday").
  - New: **`suggest_account_setup`**, which returns the inference results and the missing tags for chosen accounts (for example "these 14 expense accounts have no `type:`"; "`habits:*` look like check trackers"). It feeds `propose_changes` with account `set_tag` and `declare_account` ops, approved in the UI as now.
- **Rules unchanged.** Loopback profiles are filtered on the phone, and there is no web fetch.

## 9. Engine and mobile (Q2): design for the "Later" phase, not v1

- **NativeEngine** runs the same `DataSpec`:
  - postings, including `Journal::time_transactions`;
  - core `Query`;
  - pivot (tag, payee, description, code, status) — new code;
  - D/W/M/Q/Y buckets;
  - change, `-H`, cumulative, count;
  - depth and drop;
  - budget (`reports/budget.rs`);
  - `-X`/`-V` (`PriceGraph`);
  - `--auto`;
  - compound bs, is and cf;
  - all the report commands (§3.1, which are native only).
- **Parity corpus.** `reporter-core/tests/parity.rs`, modelled on `basis_corpus.rs`:
  - It runs every gallery block, plus a generated grid of argument combinations, through both engines and compares the resulting `DataTable`s.
  - hledger comes from the runtime `LEDGELINE_HLEDGER`.
  - Every divergence is asserted and documented.
- **Switching over.**
  - Until parity: desktop uses hledger, and mobile uses native for the supported subset. Anything unsupported on mobile shows its last snapshot with "needs desktop".
  - **At parity**, native becomes the only runtime engine everywhere. hledger stays the oracle in tests, and the `process` feature can be dropped from Reporter's build.
  - Ledgeline keeps its current hledger uses; that is a separate decision.
- **iOS target.**
  - Target "Reporter" (`com.zmre.ledgeline.reporter.ios`), using App Group `group.com.zmre.ledgeline`, `apple/ios/Shared`, and `build.sh --app reporter`.
  - Widgets and quick-log intents come later.

## 10. MBR changes (one MBR release; MBR never runs hledger)

| Item | Change                                                                                                                                                                       |
| ---- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| MD1  | Frontmatter `grid-template` (+ `grid-gap`) on any note → `<main class="mbr-grid" style="grid-template:…">`, validated grammar (no `;`, `url(`, braces). Sections are grid items; named areas assigned to sections in first-appearance order; `--- {area=x}` overrides. Stacks in source order below a container width. Print/PDF aware. |
| MD2  | Host-claimed fence languages: `<pre data-mbr-claimed>`, and `mbr-hljs` skips them. Today `(language\|lang)-(\w+)` matches `ledgeline` and tries to load it from a CDN.          |
| MD3  | **Collapsed fences (N4):** when a note's `type` is `report`, `ledgeline-report` fences render as `<details class="mbr-fence-collapsed"><summary>Show query</summary>…</details>`, open on click. The language list and types are configurable in `.mbr/config.toml`, with `ledgeline-report` on `report` as the default. The snapshot that follows the fence stays visible. |
| MD3b | **Needed (§5):** in configured note types (default `report`), comment-delimited regions (`<!-- ledgeline-report:data -->`…`<!-- /ledgeline-report:data -->`) render closed behind "Show data"; closed regions don't print. |
| MD4  | **Dropped** after spike S1: a `StripVault` wrapping MBR's vault (`ServerConfig.embedded`) strips snapshot regions on read. MBR edit/tasks stay off and MBR writes to report files are refused. |
| MD5  | **Confirmed needed (spike S2):** emit the host theme `<style>` before the user.css link, so `.mbr` custom CSS (with `!important`) overrides host `theme_vars` (N3). |
| MD6  | (Nice to have.) M12: default page template by `type`.                                                                                                                        |
| MD7  | **Needed (spike S1):** `LiveServer::init_with(…, customize)` applied in `init` and `swap`, and `LiveServer::rebuild()` for theme changes. Today `LiveServer` drops `extra_head_html`, `theme_vars` and `embedded`. |
| MD8  | Defence in depth (spike S2): ignore per-note `template:` for given note types. |
| MD9  | **Needed (§7.1):** a host switch that turns off MBR's page-level single-key shortcuts. Keys inside MBR's open panels and Reveal's slide keys keep working. |

- **Docs gotcha:** a `---` directly under a line of text is a setext H2. Leave a blank line before every separator.
- **MBR pins:** we're on `=0.8.0` and MBR is at 0.8.1. Bump together with wry and tao.

## 11. Extension: template blocks now, script plugins later (note 12)

- **Built-ins share one interface.** Every built-in type is a `BlockKind` in a registry (`name`, option schema, `validate`, `render`, output SVG *or* HTML). The editor gallery, the forms and the CLI all read the registry.
- **Template blocks (v1.x)** — user-defined, *HTML-generating*, with no code execution:
  - `blocks/<name>.html` is a **Tera** template. Tera is already in the stack through MBR.
  - Input:
    - the `DataTable` (rows, columns, totals);
    - the block options;
    - theme tokens;
    - helpers: `format_amount`, `sum`, `avg`, `sort_by`, `group_by`, `top`, `percent`, `sparkline_svg`.
  - Use it with `Template` and `file=blocks/kpi-cards.html`, plus the template's own options.
  - Output is sanitised by MBR's ammonia allowlist, extended with `class`, a CSS-property allowlist for `style`, and inline SVG basics. There is no script, no `url()`, and no external fetch.
  - Because rendering is pure Rust, it works the same in the app, the CLI, snapshots (inline HTML), PDF and iOS.
  - Good for transforms and presentation: KPI card rows, styled league tables, invoice-like summaries, narrative sentences ("You ran 12% more than last month").
- **Script plugins (later).** Web components in `blocks/<name>/block.js`:
  - They run in a sandboxed iframe (`allow-scripts`, opaque origin, `connect-src 'none'`) and get `{options, table, theme}` by `postMessage`.
  - They may return HTML or SVG for snapshots; otherwise the snapshot is the table.
  - They need a per-folder trust prompt (global ui-prefs, keyed by folder + content hash). They never run in the CLI.
- **Importers.** Follow hledger 2.0's `data/getdata` + `import` convention. Reporter never runs them automatically; any later "Run importer" button needs explicit action and a trust prompt.

## 12. Gallery and samples

The samples are generated by a script with date-shifted data and no real data. They are regenerated deliberately, because generated fixtures churn.

- **Sample folders** in `reporter/samples/`, each with journals and reports, can be opened via "Open sample…".
- **The gallery** in the New-report flow is the same set: "Use this" **copies the report into the user's folder**, rewriting `journal:`, and opens it for editing.

| Group                    | Reports                                                                                                    |
| ------------------------ | ---------------------------------------------------------------------------------------------------------- |
| Business overview        | P&L (monthly, YTD comparison, % of income, by customer/class); balance sheet (+ comparison); statement of cash flows; budget vs actuals; business snapshot dashboard (Ledgeline Insights equivalents) |
| Who owes you             | A/R aging summary and detail; open invoices; customer balance summary; collections                         |
| What you owe             | A/P aging summary and detail; unpaid bills; vendor balance summary; 1099 contractor summary                |
| Sales and expenses       | sales by customer/product; expenses by vendor; deposit detail; sales tax liability                         |
| For my accountant        | trial balance; general ledger; journal; transaction detail by account                                      |
| Personal finance         | net worth, spending by category, top payees, savings rate, subscriptions                                   |
| Health                   | fitness (runs by `type:`, lifts by `muscle:`), body (weight level, average, goal)                          |
| Habits                   | timedot habits: streaks, calendars, weekly completion                                                       |
| GitHub                   | repo-journal: commits per week, open issues level, merged PRs, stars, LOC by extension, commits by user, AI co-author share |
| Time                     | hours by project, week vs goal, unbilled time                                                              |
| Nutrition                | prices as conversions (`-X kcal`)                                                                          |
| Slides                   | weekly standup deck mixing business and GitHub                                                             |

The money samples use Ledgeline's `sample.journal`, extended with invoice and bill tags so aging has data. Check the sample-journal ripple list before editing it, or use a separate copy.

## 13. Branding, packaging, docs

- **Logo.** Ledgeline's artwork recoloured to a red complementary to Ledgeline's indigo.
  - Rotate the hue in OKLCH (Invoicer's green was made the same way) to about 25°, keeping L and C.
  - The mark is a script **"r"** from `graphics-sources/reporter-script-r.py`, adapted from `invoicer-script-i.py`.
  - Assets: `assets/LedgelineReporter.icon`, `assets/reporter/*`, `assets/windows/ledgeline-reporter.ico`.
  - Generated with `just icons`. Patrick reviews before merge.
- **Packaging.** Bundle id `com.zmre.ledgeline.reporter`. Copy every Invoicer touchpoint:
  - flake: `reporterSpaBuild`, `cargoArtifactsReporter`, `reporterMacApp`, `macDist`, `linuxDist`, workspace manifests + re-pin;
  - `release.yml`: mac leg, Windows MSI + portable zip, asset assertions;
  - `ci.yml`;
  - `release.sh` and `publish-crates.sh`;
  - justfile: `build-reporter`, `reporter-server`, `reporter-e2e`, `ios-check app=reporter`.
  - Desktop bundles hledger until the native switch-over.
- **Docs.**
  - `docs/reporter/`: index, block grammar reference, block types gallery (rendered SVGs), report commands, trackers and entry patterns, goals, views and export, snapshots and CLI, template blocks, security, gallery walkthrough.
  - `docs/development/reporter.md`.
  - Prose goes through the unslop skill.

## 14. Phases

Each phase lands as one or more PRs to the integration branch `2026-12-xx-reporter`.

| Phase | Work | Done when |
| ----- | ---- | --------- |
| 0 | Rebase onto gh-tracker; commit plan and `reporter/` docs. Spikes: **S1** MBR render-from-source keeps template, scripts and slides; **S2** report CSP with MBR components + widget, in an iframe and over the iOS scheme, with the theme passed through; **S3** hledger 2.0 JSON goldens for every allowed command and flag; **S4** data-URI images on github.com, Obsidian, VS Code | spike notes in plan build log |
| 1 | R1 (runner into core, env scrub applied in Ledgeline too, shared validator and decoder). `reporter-core`: model, grammar, `DataSpec` and proptests, `DataTable`, `HledgerEngine`, cache. CLI `query` and `check` | goldens; security proptests; Ledgeline suites unchanged |
| 2 | SVG renderer for all types including Calendar; template blocks; snapshot embed/strip; CLI `render` and `embed --check` | Patrick reviews the gallery visually; embed is idempotent |
| 3 | MBR MD1–MD3, MD5, MD7, MD9 (MD8 defence in depth) → MBR release → pin bump | published |
| 4 | App shell (Invoicer pattern, R3 SSE, R4, settings schema); SPA chrome; **keymap, report chooser, command palette, frame key routing (§7.1)**; report view with widget, live updates, expand, view switcher; PDF and Excel export (R6) | external journal edit updates the block; PDF matches the screen |
| 5 | Block editor, new-report presets, **gallery copy**, reorder, source view, starters | keyboard-only walkthrough |
| 6a | **Design pause:** accounts editor mockups → Patrick session (N5) | design approved |
| 6b | R5 shared accounts editor (both apps); Track: tracker model and inference, writers, tag index, Today, quick log, detail, goals, Streak/Calendar | each kind logs in under 10 s; `log` CLI; Ledgeline accounts e2e updated |
| 7 | Report commands §3.1 (aging with configurable matching, balances, statement, ledger, trial balance, unbilled) + business gallery | numbers reconciled against hand-computed fixtures |
| 8 | R2 assistant extraction + Reporter host, prompt and tools (incl. `suggest_account_setup`) | Ledgeline AI tests unchanged; Reporter AI e2e with a scripted model |
| 9 | Samples, logo "r", packaging, docs, release wiring → **first release (desktop, hledger engine)** | release dry run green; released and in use |
| Later | Separate plan(s) after the desktop release is in use. **(a)** NativeEngine to parity, parity corpus, then switch the runtime to native at parity. **(b)** reporter-ffi and the iOS target, which depend on (a). **(c)** Script plugins, importer runner, iOS widgets, CLI xlsx, i18n | each gets its own plan and risk review |

The first release is desktop-only and uses hledger. Until the "Later" work lands:
- Native report commands (§3.1) are native already, so they work on desktop.
- §9 is design guidance for the later plan, not v1 scope.
- To keep the later switch cheap, v1 still puts the `Engine` trait and the typed `DataSpec` in `reporter-core`, and keeps the JSON shapes captured in spike S3 as the future parity baseline.

## 15. Verification

- **Rust:**
  - `cargo test -p ledgeline-reporter-core -p ledgeline-reporter`, and the workspace tests.
  - `cargo clippy --workspace -- -D warnings`. Watch the Linux dead_code trap on macOS-only code paths.
  - The parity, golden and proptest suites.
  - `just test-integration` after R1, R2 and any `/api` change.
- **Web:** `bun run check`, lint and unit tests in `reporter/web` and `packages/ui`.
  - Ledgeline's web and e2e suites must pass after R2, R5 and R6.
- **e2e** (lead only, own ports, never agents):
  - Open a sample and see blocks render.
  - Run `ledgeline-reporter log` from another process and watch the block update over SSE.
  - Edit a block and see the block rewritten in the file.
  - Copy a gallery report and see the copy open.
  - Quick-log each tracker kind.
  - Export PDF.
  - Keyboard-only flows: open a report through the chooser, edit and move a block, log each tracker kind, export, all without the mouse. The keymap contract test passes. Narrow-width stacking.
- **CLI:**
  - `embed samples/health/*.md`, then plain `mbr` on the folder shows the grid, the snapshots and the collapsed "Show query" blocks.
  - A second `embed --check` exits 0.
  - `snapshot-images: files`: removing a block deletes its SVG on the next update; switching to `inline` empties and removes the folder; files other than `lr-*.svg` survive; `check` lists an orphan folder after a rename and `embed --prune` removes it.
- **Security:**
  - Hostile blocks are refused: `-o`, `--rules`, `@../../x`, add-on command words, `repl`, `get`.
  - Hostile journals (`include ../../etc`, hidden targets, network paths, an include inside a symlinked file that lands outside) are stopped at pre-flight; a plain `../shared/x.journal` is read, with the notice.
  - Hostile markdown and templates are inert: raw `<script>`, `on*` attributes, `grid-template` with `url(`, `style` with `url(`.
  - A test proves Ledgeline's hledger calls get a scrubbed environment.
- **Gates:** `just pre-push` (with SSH keepalives) before every push. iOS checks (simulator at 100, 150 and 200% scale, then the phone) belong to the later mobile plan.
- **Data:** fixtures only, never Patrick's real journals.

## Open items (not blocking)

- Default for `snapshots` (proposed `off`) and the `auto` throttle.
- Aging default match: the `invoice:`/`bill:` tag first with FIFO fallback, as proposed. The other method is a setting, per the accounting-flows rule.
