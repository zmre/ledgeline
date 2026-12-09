# Ledgeline Reporter — Plan

[plans/57-reporter.md](../plans/57-reporter.md) holds the approved design and the
decisions (Q1–Q4, N1–N6). [ARCHITECTURE.md](ARCHITECTURE.md) describes the code
as it is built. [MBR-CHANGES.md](MBR-CHANGES.md) is the hand-off for MBR. This
file orders the work and keeps the build log.

## Phase map

| Phase | Work                                                                                          | Status      |
| ----- | --------------------------------------------------------------------------------------------- | ----------- |
| 0     | Plan, docs, spikes S1–S4                                                                      | done        |
| 1     | R1 hledger runner into core (env scrub everywhere); reporter-core model, grammar, `DataSpec`, `DataTable`, `HledgerEngine`; CLI `query`, `check` | done |
| 2     | SVG renderer (all types, Calendar); template blocks; snapshots; CLI `render`, `embed --check` | done (gallery approved by Patrick 2026-12-07) |
| 3     | MBR changes → MBR release → pin bump                                                          | done (MBR 0.9.0 released; pins bumped 2026-12-07) |
| 4     | App shell, report view, widget, live updates, PDF/Excel export                                | done 2026-12-07 (e2e 12/12) |
| 5     | Block editor, presets, gallery copy, reorder, source view, starters                          | done 2026-12-08 (e2e green) |
| 6a    | Design pause: accounts editor with Patrick (mockups: `reporter/design/accounts-editor/`)       | done (Patrick chose layout B, 2026-12-07) |
| 6b    | Shared accounts editor; Track area                                                            | done 2026-12-08: shared accounts editor (R5), Track core, Track UI, Reporter Accounts area |
| 7     | Report commands (aging, balances, statement, ledger, trial balance, unbilled)                | done (trial-balance defaults confirmed by Patrick 2026-12-07) |
| 8     | Assistant extraction (R2) and Reporter's assistant                                           | done 2026-12-08: R2 + Reporter host, prompt, tools, panel |
| 59    | Full entry and entry templates (`plans/59-reporter-full-entry.md`), before phase 9          | built 2026-12-08 (e2e written, not yet run) |
| 9     | Samples, logo, packaging, docs → first release (desktop, hledger)                            | —           |
| Later | Native engine to parity → native everywhere; iOS; script plugins; importers                  | own plan    |

## Phase 0 — spikes

### S3 — hledger 2.0 JSON shapes (done 2026-12-07)

Captured with hledger 2.0 (`--no-conf --pager=n --color=n -O json`) on an
invented journal mixing money, virtual counters, a balance-assigned level and an
included timedot file. All 16 runs exit 0. Phase 1 turns the capture script and
its outputs into goldens under `reporter/crates/reporter-core/tests/`.

| Command / flags                                   | Top-level JSON                                     | Notes                                                                 |
| ------------------------------------------------- | -------------------------------------------------- | --------------------------------------------------------------------- |
| `bal` (no interval), `bal -%`                     | `[rows, totals]`, row = `[name, display, indent, amounts]` | a different shape from the periodic one                        |
| `bal -M`/`-D`, `--pivot`, `-H`, `--count`, `-T -A` | `{prDates, prRows, prTotals}`                      | row has `prrName`, `prrAmounts` (one list per period), `prrTotal`, `prrAverage` |
| `bal --budget`                                    | same keys                                          | **each cell is a pair `[actual, budget \| null]`**                    |
| `bal -D --count`                                  | same keys                                          | days with nothing are present as empty amount lists → value 0 (good for streaks) |
| `reg`                                             | array of `[date, date2, description, posting, running]` |                                                                  |
| `areg`                                            | array of `[txn, txn, bool, amts, amts, amts]`     |                                                                       |
| `print`                                           | array of transactions (`tdate`, `tpostings`, `ttags`, …) |                                                                 |
| `bs`, `bse`, `is`, `cf`                           | `{cbrTitle, cbrDates, cbrSubreports, cbrTotals}`   | subreport = `[title, periodic report, increases-total?]`              |

Decoder rules this sets:
- Read amounts from `aquantity.decimalMantissa` and `decimalPlaces`, never
  `floatingPoint`. Each amount carries `astyle`, so display follows the
  journal's commodity style.
- An empty commodity (`""`) is a bare count (`--count`, timedot hours).
- `datasets::from_hledger_json` (Ledgeline AI) already reads balance, periodic
  and compound shapes; R1 moves it to core and adds the budget pair and
  `areg`.

### S4 — where `data:` SVG images render (done 2026-12-07)

| Viewer                                      | `data:image/svg+xml` in `![x][ref]` |
| ------------------------------------------- | ------------------------------------ |
| MBR                                         | yes (tested in MBR's link transform) |
| Obsidian, Typora                            | yes                                  |
| github.com                                  | **no**: the sanitiser drops `src`    |
| markdown-it (VS Code's built-in preview, Marp, Markdown Preview Enhanced) | **no**: `validateLink` only allows `data:image/(gif\|png\|jpeg\|webp);` |

**Decided (Patrick, 2026-12-07):** add `snapshot-images: inline | files`
(N7 in plan 57). See plan 57 §5 for the `files` layout and cleanup rules.

### S1 — strip snapshots, keep MBR's full served page (done 2026-12-07)

Scratch crate on mbr-core/mbr-server `=0.8.0`, embedded `Server`, pages fetched
with curl. No browser run.

- `Renderer::render_source` / `render_note_source` return a whole page, but
  not the served one. They force `server_mode=false`: no live reload, no
  `markdown_source`, no siblings or backlinks, and no host head, so no
  `theme_vars` and no widget script. **Not usable** for report pages.
- **Chosen: a `StripVault`.** MBR reads every note through its vault
  (`read_source_fingerprinted` → `vault.read_to_string`), and a host vault goes
  in through `ServerConfig.embedded`. Invoicer already wraps its vault this way
  (`app/refresh.rs` `MbrVault`).
  - The wrapper strips `ledgeline-report:begin/end` regions and the
    `ledgeline-report:images` block in `read`, `read_to_string` and
    `read_range` for report files.
  - Verified: the served page has none of the snapshot text, and it still has
    `serverMode: true`, live reload, the host theme `<style>`, the widget
    `<script>`, slides frontmatter and mermaid. Author `<script>` and `onerror`
    are gone (Sanitize).
- Rules that come with it:
  - Embedded storage turns MBR's watcher off. Reporter's watcher calls
    `server.refresh()`, then sends a `FileChangeEvent` on
    `server.file_changes()` for live reload, and calls
    `server.reload_templates()` after `.mbr/` changes.
  - **MBR must never write report files.** It would write back the stripped
    text and delete the snapshots. `edit_enabled` and `tasks_enabled` stay off,
    and the vault refuses `write_atomic`, `rename` and `remove_file` on report
    `.md` files. Reporter writes through its own vault.
  - MBR's `markdown_source` is right only when the root is absolute and
    canonical.
- MD4 (strip hook) is **not needed**. MD7 is **needed** instead:
  `LiveServer::init`/`swap` build `ServerConfig` themselves and can't carry
  `extra_head_html`, `theme_vars` or `embedded`. `Server::reinit` is
  `pub(crate)`, so the server can't be rebuilt on a theme change without
  losing live-reload channels and the index.

### S2 — report-page CSP (done 2026-12-07)

- MBR emits **no inline scripts**: only `data-mbr-globals` JSON blocks and the
  external `/.mbr/mbr-bootstrap.js`. `TEMPLATE_INLINE_SCRIPT_HASHES` is empty.
  The plan's "bootstrap hash" was wrong; none is needed.
- Per-class policies exist: `ContentSecurityPolicy { pages, user_files,
  mbr_assets }`. Headers were confirmed on a page, `site.json` and `user.css`.
- Mermaid 12.3, reveal, KaTeX and hljs core load from `/.mbr/`. None needs
  `'unsafe-eval'`.
- hljs fetches unbundled languages from jsDelivr. A `'self'` policy blocks that
  request (no highlighting, a console warning). It also tries to fetch
  `ledgeline` for `language-ledgeline-report`, so MD2 stays.
- `style-src` keeps `'unsafe-inline'` (mermaid SVG styles, reveal, host
  theme). Sanitize already strips author `style` attributes.
- **New finding:** a per-note `template:` page template can load
  `<script src="/reports/evil.js">` from the repo, and MBR serves `.js` as
  `text/javascript`. So `script-src 'self'` is not enough. Scripts must be
  limited to two path prefixes. Proposed `pages` (and `mbr_assets`) policy,
  built at runtime from the bound origin `O`:

  ```
  default-src 'self'; script-src O/.mbr/ O/.ledgeline-reporter/;
  style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:;
  connect-src 'self' ws://127.0.0.1:PORT; media-src 'self'; frame-src 'self';
  object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'
  ```

  `user_files` keeps `sandbox allow-same-origin`. In dev, `frame-ancestors`
  also lists the SPA origin. MD8 (turn off per-note `template:` for report
  notes) is defence in depth.
- **MD5 confirmed as needed.** `{{ host_head() }}` comes after
  `<link id="mbr-user-css">`, and every host variable is `!important`. Today
  `.mbr/user.css` cannot override Reporter's theme, which breaks N3.

## Build log

### 2026-12-07 — phase 1: `reporter-core` model, grammar, `DataSpec`

`reporter/crates/reporter-core` (`ledgeline-reporter-core`, `publish = false`):
`report` (frontmatter, sections, blocks, snapshot regions), `grammar` (block
body, `@file.args`, ids), `spec` (allowlist → `DataSpec`), `blocks`
(`BlockKind` registry). No engine, rendering or CLI yet. The query-term check
is a local stand-in marked `MERGE SEAM(R1)`.

hledger 2.0's argument parsing, checked on the binary, and what the validator
does with it:

| hledger 2.0 | Validator |
| --- | --- |
| `-MH`, `-MTA` combine; `-Tb2026-10` gives `-b` the rest; `-bM` is begin `M` | same |
| `-p=monthly`, `-X=mi`: one `=` after a short flag is dropped (`-p==x` → `=x`) | same |
| `-12` is `--depth=12`; `-MH2` is "Unknown flag: -2" | same |
| `--budget food`, `--forecast 2027`: the word is a query term (`=` required) | same |
| `--depth fitness=1` and `--depth=fitness=1` both work | both, canonical `--depth=fitness=1` |
| `-p -M` takes `-M` as the period, but `--period -M` and `-X -M` error; `--depth -1` errors after `-1` is rewritten | refused; write `--period=-M` |
| unambiguous long prefixes work (`--forec`, `--pi`) | refused, full names suggested |
| per-command flags: `reg`/`areg` reject `--budget -T -S -% -l -t --count…`; `print` also `-H -A --drop --related`; `bs/bse/is/cf` reject `--budget --invert --related --transpose` | refused up front with the reason |
| an argfile line is one argument, verbatim: `-b this month` is `-b` with ` this month` | same, plus trimmed lines, `#` comments and blank lines skipped; nested `@` refused |

### R1 — hledger runner into core (2026-12-07)

- `ledgeline_core::hledger` holds the runner (`Hledger`, `Invocation`,
  `Output`, `HledgerError`, `Version`, `MIN_HLEDGER`, `NO_CONF`,
  `check_executable`, `sibling_hledger`, `probe_answers_like_hledger`). The
  types always compile; spawning needs the new `process` feature, which
  `ledgeline`'s `external-tools` turns on and the iOS build leaves off.
  `Hledger::resolve(candidates)` takes the host's ordered list and appends the
  `$PATH` lookup; Ledgeline's order stays in `ledgeline::hledger::resolve`.
- Every run clears the environment and copies back `ENV_ALLOWLIST`
  (+ `WINDOWS_ENV_ALLOWLIST`). Added to the planned list: `LOCALE_ARCHIVE` and
  `LOCPATH` (a Nix-built hledger on Linux needs them to find any locale but
  `C.UTF-8`) and `HOMEDRIVE`/`HOMEPATH` on Windows.
- `Invocation::max_output(bytes)` → `HledgerError::OutputTooLarge { limit }`;
  no cap by default. Reporter passes 8 MB.
- `ledgeline_core::hledger::args`: `check_query_term`, `query_terms`,
  `plain_word` (pure). The assistant's `query_terms`/`plain_word` call them.
- `ledgeline_core::hledger::json`: typed decoders (`BalanceReport`,
  `PeriodicReport<C>`, `BudgetReport`, `CompoundReport`, `RegisterRow`,
  `AregisterRow`, `Transaction`), exact amounts with `model::AmountStyle`.
  Goldens from hledger 2.0 **and** 1.52 in
  `crates/ledgeline-core/tests/fixtures/hledger-json/` (`capture.sh`). 1.x
  differs in one key: the posting kind is `ptype` with `RegularPosting`
  (2.0: `preal`, `RealPosting`); both decode.
- The S3 table above misreads one shape: `areg`'s fourth element is the other
  accounts as a list of strings, and its two transactions are "as written" and
  "as seen from the account".

### 2026-12-07 — phase 1c: `DataTable`, engine, journals, CLI

- `reporter_core::table`: `DataTable` from every hledger JSON shape (goldens
  `v1/` and `v2/` both build, rectangular). Budget cells keep the goal;
  hledger's `null` actual reads as zero. `-T`, `-A`, `-N` and `--pivot`
  are read from the spec, because hledger computes row totals and
  averages whether or not they were asked for (and with `-H` the "total"
  is the last balance).
- `reporter_core::root`: journal resolution and pre-flight as plan §1/§3.
  The vault does **not** follow symlinks out of the folder (stricter than
  Ledgeline's desktop open; superseded the same day, below). Any parse
  error blocks the report, not only a refused include: a parse that stopped
  early has not checked the includes after the error.
- `reporter_core::engine`: `Engine`, `HledgerEngine` (feature `hledger`),
  `ResultCache`, `Limiter`. `DataSpec::hledger_argv` already ends in
  `--no-conf --pager=n --color=n -O json -f …`; the engine drops its
  `--no-conf` because core's runner prepends one to every argv.
- Core: `Invocation::current_dir` (plan §3: hledger runs in the root).
- `reporter_core::redact`: a path-only port of the server's `Redactor`,
  marked MERGE SEAM(R2).
- `ledgeline-reporter` (bin, `publish = false`): `query` and `check`; exit
  0 / 1 problems / 2 usage or I/O. The root for `query` is the nearest
  folder above the report with `ledgeline.toml`, `.mbr/` or `.git` (below
  `$HOME`), or `--root`. Report discovery uses core's `list_books_files`,
  not MBR's ignore rules yet (no MBR dependency until phase 4).

### 2026-12-07 — files outside the folder, as Ledgeline reads them

Patrick: Reporter treats files outside the opened folder the way Ledgeline
desktop does (#157, PR #164), replacing phase 1c's stricter rule.

- `ReportRoot::local` builds `LocalVault::new(root).following_links_out()`.
  `journal:` and `[reporter] journal` entries are judged by core's new
  `parse::admit_named_journal`, the include admission path itself
  (`~` expansion, network check, placement, `follow_link_out` guards, hidden
  entries), then must have a journal extension and be a regular file
  (through the link too). A leading `/` still means the root, so a Unix
  absolute path is not expressible except as `~/…` or `../…`.
- Core: `ParseError::IncludeRefused { refusal: IncludeRefusal, .. }` (same
  text as `Include`) and `Located.refusal`, so the guard that refused is a
  kind (`ParseError::include_refusal`) that survives locating and
  concealment. A concealed refusal inside an outside file now says which
  guard (the old catch-all mentioned "this device" on the desktop). A main
  file outside the folder (or a link out) conceals its own text too.
  `journals::files_outside` generalises `outside_files` to any folder.
- `Inputs::outside_files` (by spelling from the root); the redactor renames
  those files' absolute paths to that spelling. `check` prints
  `note: reads … from outside the folder: …` (not a problem); `query` prints
  it to stderr.
- `ReportRoot::may_write` (+ `WriteRefused`) for Phase 2's snapshot writer:
  refuses outside paths and any path a link leads out of, even one a read
  has followed.
- Fixtures: `hostile/reports/outside.md` (now allowed) became `hidden.md`
  (a hidden target, still refused; count unchanged at 11);
  `hostile/escape.journal` climbs 40 levels so it reaches `/etc` from any
  checkout depth; new `outside/` root (`books/` reading `shared/`). Symlink
  cases live in temp-dir tests (`reporter-core` root tests, core
  `tests/include_refusals.rs`).

### 2026-12-07 — phase 2a: the SVG renderer, CLI `render`

- `reporter_core::render` (see ARCHITECTURE "As built (phase 2a)"): every v1
  display type; Template is a stub that warns and shows the table.
- `ledgeline-reporter render FILE.md [--block ID] [-o OUT.svg | --dir DIR]
  [--width N] [--today D] [--live]`: one SVG per block with a chart (a
  block's displays stacked), snapshot colours unless `--live`; tables are
  skipped with a note.
- Fixtures: `books/tracking.journal` (included from `all.journal`): daily
  `routine:*` checks with a weekday `~` goal, a weekly `health:weight`
  level, six `expenses:household:*` categories (March–August, on a card),
  and a few December entries for the pace tick. New namespaces and dates, so
  the phase 1 CLI expectations are unchanged.
- Decisions taken while building (for review):
  - Snapshots carry their own surface rect: a light viewer on a dark OS
    would otherwise show dark-mode ink on a light page.
  - Status colours never carry meaning alone: ValueChange adds an arrow and
    "better"/"worse", ActualVsGoal the verdict words, Streak a legend.
  - Default-dark's palette fails the dataviz skill's dark lightness band
    (it passes CVD, normal-vision and contrast); kept, to match Ledgeline.
  - ActualVsGoal reads each bar in its own goal's commodity (bars share no
    axis), so a budget mixing `$` and `mi` needs no `commodity=`.
  - Streak: periods after the table's last column up to today count as
    missed (hledger ends a report at the last posting); today's period is
    "not yet" unless done.
  - Shown percentages round half away from zero (0.25 % → 0.3 %).
- Patrick's answers (2026-12-07): ActualVsGoal gains `span=current|all`
  (current stays the default); keep Ledgeline's dark palette;
  `format=percent` adds `%` without scaling; days after the last column
  count as missed; the CLI reads `better:`/`target:` from the journal's
  account tags.

### 2026-12-07 — phase 2b: snapshots, template blocks, CLI `embed`

- `reporter_core::snapshot` and `reporter_core::template` (see ARCHITECTURE
  "As built (phase 2b)"); CLI `embed FILE.md… [--check] [--prune] [--images
  inline|files] [--today D]`; `check` lists orphan `.snapshots/` folders as
  notes.
- Dependencies: tera 2 (`preserve_order`), ammonia 4 and base64 0.22 in
  `reporter-core`. All three were already in Cargo.lock and in Invoicer's iOS
  build (tera and ammonia through mbr-core, base64 through axum), so the lock
  gains edges only. Tera's other deps (ahash, indexmap, itoa,
  pulldown-cmark-escape) are tiny; ammonia brings html5ever, cssparser, url.
- Core: `Vault::remove_dir` (empty folders; default refuses).
- Fixed on the way: with CRLF line ends, pulldown-cmark gives the `\n` of a
  marker line's `\r\n` its own HTML event, and the scanner read the marker
  twice (a begin looked unterminated). Each line is now read once.
- Decisions taken while building (for review):
  - A region goes directly under the closing fence, no blank line, so
    stripping is exact and a second run is byte-identical.
  - A blank line before `<!-- /ledgeline-report:data -->`: GFM continues a
    table into the next non-blank line.
  - Malformed markers stop the whole report's update (a problem, exit 1)
    rather than embedding around them.
  - A failed block becomes a caution and the run still exits 0; `--check`
    exits 1 only for stale files.
  - A `style` attribute with any forbidden token is dropped whole, not per
    declaration. No `id` on template output.
  - Template `group_by` returns `[{key, items}]` in first-seen order (Tera's
    own returns a map); `percent` rounds half away from zero.
  - `--images` on the CLI beats frontmatter and `ledgeline.toml`.
  - Non-report markdown (`type:` not `report`) is refused by `embed`.

### 2026-12-07 — lead review of phase 2b: template runaway guard

A Tera loop that prints nothing can't be interrupted (only writes check the
deadline), so the render thread is abandoned, not stopped. With `for` loops
three deep over a 5 000-row table that is ~10^11 iterations of CPU per
render, repeated on every live update. Now: loops nest at most **two** deep
(worst case ~2.5 × 10^7 iterations, seconds), and only one template renders
at a time; a later render waits up to the time limit for the slot, then
fails with "another template is still rendering".

### 2026-12-07 — phase 7: Reporter's own report commands

`reporter_core::native::NativeEngine` (see ARCHITECTURE "As built (phase
7)"); every §3.1 command, natively, iOS-safe. The desktop engine and the
CLI run them without hledger.

- Core: `accrual::receivables` gained `Matching` (`Links` default, so
  Invoicer and Ledgeline are unchanged; `Tagged`; `Fifo`),
  `ReceivablesOptions::as_of`, `match_number`, `fifo_party`, `BILL_TAG`.
  `wire::account_tag_map`/`inherited_account_tags` are now `pub` (pivot reads
  account tags as hledger does). `ReceivablesOptions` lost `Copy` (it holds
  the as-of date); every caller used `&…::default()`.
- reporter-core: `DataTable::fields`/`Row::fields`, kinds `Summary`,
  `OpenItems`, `Ledger`; `Inputs::parsed()` and `Inputs::aging_match()`;
  `EngineError::{Command, NeedsHledger}` replace `NotYet`;
  `HledgerEngine::with_today`.
- Fixtures: `ledgeline-reporter/tests/fixtures/business/` (invoices with and
  without due tags, tagged and untagged part payments, a credit memo, a
  deposit, bills and vendor payments, a stock bought and partly sold,
  monthly subscriptions, billable timedot hours) and five gallery reports
  (Who owes you, What you owe, For my accountant, Business overview,
  Unbilled time). Hand figures in `tests/native_commands.rs`.
- Decisions taken while building (for review):
  - **Matching** (`invoice-tag`, the default): a valid `match:` link first,
    then the payment's own number, then first in, first out per account,
    commodity and party. An overpayment against a named invoice stays the
    customer's credit (not spread FIFO). A payment dated before its invoice
    (a deposit) settles it on the invoice's date. `fifo` ignores links and
    numbers.
  - **Party**: `customer:`/`vendor:` on the posting, the transaction, any
    posting of it, else the payee. FIFO queues use either tag, so `--by`
    only regroups.
  - **Unapplied credits** sit in Current (never "past due"), negative.
  - **Payables** show positive amounts owed (QuickBooks), so the A/P aging
    total is minus hledger's payable balance.
  - **Reconciliation row**: postings the open-item engine skips
    (multi-commodity, costed, virtual) become one "(not itemised)" item,
    so aging always equals the account balance.
  - **Trial balance at cost** (`-B`), so books that buy securities still
    balance; with `-b`, earlier revenue/expense is one "Retained earnings
    (before D)" row (QuickBooks' fiscal-year reading); without, it is
    hledger's `bal -B -e`.
  - **Query terms filter items, not matching**: a payment is applied to its
    invoice whatever the filter.
  - **No cache** for native results: each command is a pass or two over the
    already parsed journal.
  - **Statement depth 2** and **insights/saas default window 24 months**,
    as Ledgeline's own screens.

### 2026-12-07 — renderer follow-ups: `span=`, account hints in the CLI

- ActualVsGoal takes `span=current|all` (default `current`, output
  unchanged). `span=all` sums each row's actuals over every column and its
  goals over the columns that have one; a row with no goal anywhere is left
  out, as one with no goal this period is today. The pace tick runs over
  the whole range (its first day to the day after its last) and disappears
  once the range is past. The mark's `data-x` is `total` and the period
  note reads `Sep 2026 – Dec 2026`. New golden `goal-all`, gallery case 29.
- `render::account_hints` (pure) reads `better: up|down` and `target: N`
  from `account` directives; `Inputs::account_hints` feeds it the
  pre-flight's parse, so the journal is not read twice. The CLI's `render`
  and `embed` put the hints in the `RenderContext` (`query` and `check`
  don't render). An explicit `better=`/`goal=` option still wins.
- Decisions taken while building (for review):
  - **Inheritance is per tag.** `RenderContext::hint` takes the nearest
    account that has any hint, so each hint already carries the tags its
    ancestors give and it lacks: `fitness ; better: up` plus
    `fitness:run ; target: 40` gives `fitness:run:trail` both.
  - **`target:` reads the number it starts with** (`170 lb`, `40mi`) as
    `goal=` does (`.` decimals); a leading symbol (`$500`) is not a number.
  - **Unreadable values warn and are ignored** (`better: sideways` gets a
    warning naming the account), once per report on stderr. An account declared twice takes each tag's last value.
  - **`span=all` sums actuals from columns with no goal too**, like the
    whole-range actual hledger's `-T` total shows.


### 2026-12-07 — R2: the assistant as shared code

See ARCHITECTURE "As built (R2)". Ledgeline's assistant now lives in
`crates/ledgeline-assistant` and `packages/ui/src/assistant`. Ledgeline is
its first host; nothing it does changed.

- **Rust.** `ledgeline-server/src/ai/` moved to the new crate (git renames).
  The crate takes everything from the app through `AssistantHost`, held as
  `Host(Arc<dyn AssistantHost>)`. `routes::<S>()` works on any state with
  `Host: FromRef<S>`. The book tools and `propose_changes` moved with it, so
  Reporter can offer them.
- **Stayed in Ledgeline** (`src/ai/`): `LedgelineHost`, the prompt text
  (`PromptText`, version 7), the embedded docs, and the test that runs the
  reports catalog on the fixtures.
- **Errors.** The crate has its own `AiError`, a mirror of Ledgeline's
  `AppError` that renders the same. Moving `AppError` into the shell would
  have broken five `From<core error>` impls in the server (orphan rule).
- **Shared budget.** The assistant's blocking jobs still take Ledgeline's
  report-scheduler permits (`blocking_slots()`).
- **Features.** Ledgeline's `ai` is `dep:ledgeline-assistant`; its
  `external-tools` and `test-fakes` turn on the crate's. iOS keeps `ai`
  without `external-tools`, as before. `just ios-check ledgeline` passes.
- **Publishing.** `ledgeline` depends on the crate, so it is published too:
  release.sh, publish-crates.sh, the justfile and releasing.md list six
  crates.
- **Web.** Ledgeline supplies the live client, the store singletons (with
  its journal reload), the full-view link, the chart (layerchart) and the
  xlsx export. Error classes, decode primitives, `Dec` and `ExportButton`
  moved to packages/ui, re-exported from their old modules. No package.json
  or bun.lock change.
- **Tests.** `ai_endpoints` (48) and `ai_eval` (13, 1 ignored) pass
  unmodified. The crate has 160 unit tests, on a bare test host for the
  agent loop.
- `just test-integration` can't use port 5061: it is on fetch's blocked
  list (SIP over TLS), so Node refuses every request. 5063 passes.

### 2026-12-07 — phase 6b: the Track core, CLI `log` and `trackers`

See ARCHITECTURE "As built (Track core)". `reporter_core::track` reads
trackers from account tags (or infers them), writes each kind's entry in
the right file, indexes tags, reads and writes goals as `~` budgets, and
parses quick-log lines. The CLI's `log` and `trackers` use it. No UI yet.

- **Core.** `JournalEditor::add_transaction_to(txn, file)`: date-ordered
  within a file the caller picks. `PeriodicDoc::verify` fixed: a second
  period's goal for an account that already had one in the file failed
  its round-trip check (Ledgeline's budget editor had the same bug; worth
  a changelog line). `time::accounts::check_tag_value` made `pub`.
- **hledger 2.0, checked** (`tests/track_hledger.rs`): every kind reads
  back in `bal` with the value logged; tags and notes match `tag:` and
  `desc:` queries; `~ every weekday` budgets 5 a week; a timeclock session
  appended after later ones still counts; `check` passes.
- Decisions taken while building (for review):
  - **Inference only for virtual-only accounts.** An untagged account with
    any real posting is money and never inferred, so a bank account with
    balance assertions doesn't turn into a level. Timedot postings infer
    check when each is 1 or a dot (0.25), else duration.
  - **Subaccounts of a tracker are trackers too**, listed with
    `inherited from …`, each tag inherited separately.
  - **Tags go on the tracked posting**, the note is the description.
  - **Time files are written in core's style.** Timedot amounts are `45m`
    and `1h` (core's writing rule), not the plan table's `0.75`; a timedot
    check is `1h` (reads as 1). A new day comes after a blank line with
    its amount at column 40, as Ledgeline's time tracker writes it.
  - **Target file.** `file:` is relative to the file that declares it,
    like `include`, and must already be one of the journal's files. A
    file that can't hold the entry is skipped (a level never goes into a
    timedot file; a plain duration never into a timeclock file, which
    needs a start and end), but a `file:` that can't is an error.
  - **A duration in a journal file uses the tracker's unit**: `1.5 h` for
    one inferred from timeclock, a bare number for timedot. hledger shows
    bare and `h` hours on separate lines, so a tracker fed from both kinds
    of time file shows two lines.
  - **Amounts keep the places typed** (`3 mi`, `3.10 mi`) in the declared
    style, else the style already used, else a symbol on the left (`$4.50`)
    and a word on the right (`4 pts`). Zero is refused for sum, duration
    and money (it records nothing); negatives are allowed (corrections).
  - **Money's `from:` leg is elided** and must be set; the currency is
    `unit:` or the account's last commodity.
  - **Goals.** A new goal goes to the file with the tracker's other goals,
    else the first with any `~` rule, else main. hledger adds every rule
    for an account: a weekly 25 mi and a monthly 90 mi give December a
    190 mi budget. The UI should offer one period per tracker, or say so.
  - **Save as tracker** writes `track:sum` (core's `upsert_tag` spelling,
    no space), changes a tag on the line it is on, appends a directive to
    the main journal for an undeclared account, and adds no `commodity`
    directive (the guided New tracker flow will).
  - **Quick log.** A weekday means the latest one on or before today
    (`monday` on a Monday is today). A word after a number that isn't the
    tracker's unit becomes part of the note (`bike 12 mi` for a km tracker
    logs 12 km with the note "mi"); attached (`12mi`) it is an error.
  - **CLI.** `log` is the user's own entry, so it writes through links out
    of the folder. It doesn't read Ledgeline's global settings; `--sort`
    stands in for `autoSortJournal`. Several configured journals need
    `--journal`.
- Fixtures: `reporter-core/tests/fixtures/track/` (invented: run, weight,
  mood, coffee, writing, stretch, code, a goals file), shared by the unit,
  hledger and CLI tests. No existing fixture changed.



### 2026-12-07 — phase 4: the app

See ARCHITECTURE "As built (phase 4)". Shared work first:

- **R3.** `ledgeline-shell`'s `events` feature (`GET /api/events`, `ready`
  then `changed {paths}`) and `packages/ui/src/events/live.ts`. The invoicer
  uses both; its behaviour is unchanged.
- **R4.** `companion::REPORTER`. Ledgeline gets File → Open in Ledgeline
  Reporter (the open journal; Reporter opens its folder). Reporter's
  Open in Ledgeline uses `companion::LEDGELINE`.
- **R6.** `packages/ui/src/export/xlsx.ts`: the generic core,
  `buildDatasetWorkbook` (ResultsPane now exports by default) and
  `buildTablesWorkbook` for Reporter. Ledgeline's report builders stay in
  `web/` and re-export the moved names. Rounding helpers moved to
  `packages/ui/src/money/format.ts`.

Decisions taken while building (for review):

- **The render API takes the page cookie.** Report pages never see the
  token, and the PDF webview has only the cookie the export link sets. So
  `/api/blocks/render` and `render-all` accept the token or MBR's session
  cookie (`SameSite=Strict`, JSON bodies only). Every other route needs the
  token.
- **The page CSP is set per response by Reporter**, not through MBR's
  config: its script sources name the origin, which comes from the request's
  checked `Host` (plus `--allow-origin` for the vite dev server). Files served
  as they are get a no-script sandbox.
- **PDF waits by rendering synchronously.** MBR 0.9.0 has no host hook to
  delay its export, and `window.ipc` is frozen. In export mode the widget
  makes one synchronous `render-all` request before DOMContentLoaded, so the
  charts are in the page before MBR's export script looks. A host hook in MBR
  (an "await this promise" on `__MBR_EXPORT__`) would replace this.
- **Views in memory go through the vault.** The view switcher sets an
  override per report; the `StripVault` rewrites the frontmatter MBR reads
  (`grid-template`, `style: slides`). The file never changes. A dashboard
  with no `grid-template` gets two columns. PDF export prints the document
  view and restores the user's pick.
- **Theme on pages is a host stylesheet**, not `theme_vars`: `widget.css`
  carries packages/ui's themes at zero specificity (`data-lr-theme` on
  `<html>`, leaving Pico's `data-theme` alone). The server names the theme
  in a `<meta>` and rebuilds MBR (MD7) when it changes. `.mbr/user.css`
  needs `!important` to override the mapped Pico variables (as MD5 says).
- **Caching.** hledger results are cached by argv and every source's
  fingerprint (phase 1). Pre-flights are cached per journal list and dropped
  on every watcher burst. Native commands are not cached (phase 7). Each
  result has a `generation` hash, so the widget swaps only what changed.
- **Outside files are watched from the open.** Opening a folder pre-flights
  every report's journals once; the watcher follows the folders of files
  read from outside. An include outside added later is watched after the
  next open.
- **ui-prefs.** Reporter's schema: theme, scale, `reporter.snapshots`,
  `reporter.snapshot-images`, `reporter.sidebarOpen`. Saves go to the
  global `ui-prefs.toml` only; the folder's `ledgeline.toml` is read, never
  written.
- **Recents.** Opening a journal records it in the shared recents; opening a
  folder doesn't (Ledgeline's list holds journals). With no argument, the
  window opens the most recent journal's folder.
- **Window icon** is Ledgeline's until phase 9.
- **Menus dispatch SPA actions** (`ledgeline-reporter:action`: settings,
  export-pdf, export-xlsx, open-in-ledgeline), so a menu item runs the same
  registered action as its key and palette entry. File → New only reloads
  the window (no second window yet).
- **Keymap.** One registration per action (`reporter/web/src/lib/keys/
  actions.ts`) feeds `?`, the palette, tooltips and the contract test.
  Phase 5/6b/8 keys are reserved in `PLANNED_ACTIONS`; no buttons for them.
  `mod+Enter` in the chooser opens like Enter for now.

e2e (written, not run by the agents): `just reporter-e2e`, servers on 5181
(books copy) and 5182 (live copy), the embedded SPA at
`http://127.0.0.1:5181/app/`.


### 2026-12-07 — Track core follow-ups (owner's answers to decisions 6–8)

- **Goals that stack warn.** hledger's summing stays: a tracker may have
  goals of several periods. `Goals::warning` and `GoalWritten::warning`
  say so, naming each goal: "fitness:run has goals weekly 25 mi + monthly
  90 mi; hledger adds them, so a budget report counts every goal that
  falls in its period". Adding the second goal succeeds and returns it.
  The CLI's `trackers` prints it on stderr.
- **Quick log refuses stray words.** A word right after the number must
  be the tracker's unit or a plain alias of its commodity (`commodity 1.0
  km ; alias: kms`), else the line is refused naming the unit: `bike 12
  mi` on a km tracker, like `12mi`. Any other leftover word is refused
  too. A note goes after `;` (`3.1 run ; hill loop`); the CLI keeps
  `--note`. hledger would take `12 mi` on that account as a second
  commodity without a word (its `bal` shows two lines; only `check
  commodities` or `-s` flags an undeclared one), so the check is ours.
- **Undeclared units are reported, and declared on request.**
  - `track::missing_commodity(&parsed, unit)` and
    `declared_commodities(&parsed)`. Core's `Journal` doesn't keep a
    symbol-only `commodity mi`, so the journal files' `commodity` lines
    are read too (core's `commodity_directive_symbol`); `D` and commodity
    aliases count as declared.
  - `Logged::undeclared_commodity` and `Declared::missing_commodity` say
    when the unit has none; the entry is written all the same.
  - `track::declare_commodity(vault, main, unit, near_account, Outside)`
    writes `commodity 1.0 mi`: in the style the commodity already has,
    with the places the books already use (hledger 2 rounds display to
    the declared places), at least one (hledger 2 refuses a directive
    with no decimal mark), two for a currency symbol (`commodity $1.00`).
    It goes after the last `commodity` directive of the first journal
    file with one, else just above the tracker's `account` directive,
    else at the end of the main journal. Re-parsed before writing,
    written over the revision read, same `Outside` rule.
  - CLI: `log` prints a hint on stderr; `log --declare-commodity` adds
    the directive. There is no CLI for save-as-tracker, so no flag there.
  - Checked on hledger 2.0: after declaring, `hledger commodities
    --undeclared` lists none of the trackers' units and the values hold.
- Decided while building (for review):
  - **Bare numbers are never prompted for.** hledger's `check
    commodities` also flags the empty commodity (check counts, timedot
    hours); declaring it would change how every bare number displays, so
    Reporter leaves it alone.
  - **Only plain commodity aliases count as the unit** in quick log; a
    scaling alias (`alias: 60 min`) would change the number.



### 2026-12-07 — 6b: shared accounts editor (R5)

Layout B as Patrick chose it, built in `packages/ui/src/accounts` and switched
on in Ledgeline's Settings → Accounts.

- **Shared code.** `model.ts` (moved from `web/src/lib/accounts`, reshaped: an
  account's form is one ordered tag list and every field is a view over it),
  `suggestions.ts` (S0–S9, T1–T4), `decode.ts`, `types.ts`, and `api.ts`, the
  host seam: `AccountsApi` (save one file, save several, rename, create the
  accounts file) and `AccountsEditorConfig` (`app`, `keyGroup`, `today`,
  dismissed suggestions and `onDismiss`, `bankLink`, `openFile`, `goalLink`,
  `onDirtyChange`, `reload`, `copy`). `ui/AccountsEditor.svelte` is the table;
  `AccountSheet.svelte` the inline sheet with its four tabs.
- **Reporter supplies** `app: "reporter"` (Tracking always shown, T rules on,
  Save as a tracker), its own `keyGroup` ("Accounts"), Track as `goalLink`,
  no `bankLink`, and an `AccountsApi` over its own client.
- **Engine.** `GET /api/accounts?today=` adds `accounts` (effective type and
  source, use, figure, sparkline, tracker evidence, `closed`, recent tags,
  goal; `ledgeline_core::accounts::overview`). `PUT /api/accounts` saves
  several files all or nothing. `POST /api/accounts/rename` previews or
  applies against a `base` token; the rename moved from the assistant into
  `ledgeline_core::accounts::rename`, which both now use. It rewrites existing
  lines through to files outside the folder (a user edit); a declaration it
  adds lands in the main journal. `~` and `=` lines are left and counted.
- **`closed:`.** `ledgeline_core::accounts::closed` (own or nearest declared
  ancestor's date). `/api/journal` carries `closedAccounts`; Ledgeline's entry
  pickers read `journal.openAccountNames`; Problems has `posted-after-closed`;
  a non-date `closed:` is an `account-tag` warning.
- **S4.** Aging, receivables, settlement matching, recognition and Insights all
  resolve `kpi:` through the nearest declaring ancestor, so S4 writes on the
  parent as designed (pinned by an accrual test).
- **Dismissals** are the per-ledger `dismissedSuggestions` pref in
  `ui-prefs.toml` (`Names { max: 500 }`, 256-byte entries).
- **Keys** register in `packages/ui/src/keys` through the host's group:
  Ledgeline lists them under a new "Accounts" section. `keys/chord.ts` now
  spells the space bar as one step (a `" "` binding never matched before,
  Review's included).
- **Not done.** `h`/`l` (the table has no tree), `o` in Ledgeline (no
  file-at-line journal view yet), editing goals (Track only, per Patrick), the
  Reporter host itself, and renames inside timedot/timeclock files.

### 2026-12-08 — phase 5: the block editor and new reports

See ARCHITECTURE "As built (phase 5)". What a user can do now, all by
keyboard: `e` edits the focused block in a drawer with a live preview
(Source: a builder synced with the raw source; Display: a gallery of every
type drawn from the block's data, and option forms); `mod+s` saves only that
block. `n` adds a block (blank, or one click from a tracker), `alt+↑/↓`
moves it, `mod+Backspace` deletes it after a confirm, `E` edits the whole
report in CodeMirror, `R` refreshes snapshots, Duplicate is in the palette
and the header. `mod+n` makes a report from a preset, a starter or the
gallery; a gallery copy opens in the editor. A folder with no reports offers
starters.

Decided while building (for review):

1. **A block's id is a hash of its text, so an edit changes it.** The old
   snapshot region and its image definition go with the old id. When the
   block had a snapshot, or the report keeps them (`snapshots:` on-save or
   auto, else the `reporter.snapshots` pref), the save re-runs that block
   and embeds its new region, Revision-checked like `embed`. The other
   choice was to pin `id=` on first edit; that writes an option the author
   didn't ask for.
2. **Args files.** The editor never creates one. The builder reads a
   source's `@file.args` (expanded), and building from the form writes the
   arguments into the block. When a save leaves an args file unused by
   that report, it is deleted only if: it is a regular file inside the
   folder (no link on the way), the folder scan was complete, and no other
   file in the folder contains its file name (reports, journals, notes,
   scripts; a text file over 2 MB counts as "can't tell"). Otherwise it is
   kept and the notice says why ("justfile names it").
3. **The builder writes what people type**: the short alias, `-M`,
   `-b "6 months ago"`, `--pivot=x`, `-H`; flags it has no field for are
   kept canonical (`--row-total`). The server builds and validates, so the
   SPA shows exactly `check`'s errors.
4. **Moves.** `alt+↑/↓` swaps a block with its neighbour in the same
   section; at a section's edge it crosses into the next section (block
   order unchanged); a block alone in its section moves the whole section,
   its `--- {attrs}` rule with it. A report with an empty section before an
   attributed rule is refused (the rule would start leading). Drag is not
   built: it would need new widget messages.
5. **New blocks** get their own `---` section in a dashboard or slides
   report, or after a block that has a section to itself; else they go
   inline after the block and its snapshot.
6. **Deleting** the last block of a section removes the section and its
   rule; deleting the first section's only block makes the next section's
   attributes a leading rule.
7. **`<mbr-markdown-field>` is not used yet.** MBR 0.9.0 serves it at
   `/.mbr/components/mbr-markdown-field.min.js` (Milkdown, 1.4 MB; attributes
   `value`, `readonly`, `placeholder`, `catalog-url`, `link-base`; a `change`
   event with `{value}`), and the SPA could load it (`script-src 'self'`,
   the session cookie). But it re-serialises what it edits, so a whole report
   would come back with its fences, snapshot markers and attributed rules
   rewritten. Prose is edited in the source view (CodeMirror) for now. Doing
   it right needs a core writer for "the prose between two blocks".
   Decision wanted.
8. **Gallery copies** set `journal:` to the books' first journal inside the
   folder (the report being viewed, else the journal the folder was opened
   by, else the settings or only-standalone fallback), relative to the copy;
   no such journal removes the key, so the fallbacks apply. A journal outside
   the folder is not written into a copy.
9. **Duplicate** writes `<stem>-copy.md` beside the report, titled
   "… (copy)", with its snapshots stripped (they are named after the
   original's file).
10. **User edits write through a link out** (`Outside::WriteThrough`), as
    Track's entries do; new files are never created outside the folder or
    through a link, and snapshot writes still refuse links.
11. **`modified:`** is updated only by snapshot embeds, not by editor writes.
12. **Revisions.** The drawer and the source view save over the revision
    they opened (a change on disk since answers 409 "reload"). Add, move and
    delete act by block id on the revision read just before the write.
13. **The bundled gallery** (`reporter-core/gallery/`, ten reports) is
    seeded from the phase 2 and 7 fixture reports with relative periods;
    phase 9 replaces it with the sample folders.
14. **CodeMirror 6** for the source view, at invoicer/web's exact versions:
    `bun.lock` gains workspace entries only, and `spaNodeModules` builds
    against its existing aarch64-darwin pin (no re-pin; x86_64-linux not
    checked here, the tree is the same).
15. **e2e** runs a third server on 5183 over a new `editor` fixture, so the
    `books` copy and its counts are untouched.

For the assistant host (R2/phase 8): `reporter_core::edit::rewrite_block(text,
id, body) -> Result<String, EditError>` is the text edit;
`edit::store::open` and `edit::store::save_block(root, path, &opened, id,
body, Outside)` are the Revision-checked file wrapper with the cleanup.



### 2026-12-08 — 6b: the Track area and Reporter's Accounts area

See ARCHITECTURE "As built (Track UI)". Track (`g t`): Today cards, quick
log (`l`), tracker detail with Save as report, New tracker with the
commodity question. Accounts (`g a`): the shared editor with
`app: "reporter"`. e2e in `reporter/web/e2e/track.e2e.ts` (5183, written,
not run).

Decided while building (for review):

- **Accounts routes moved into core**, not copied:
  `ledgeline_core::accounts::service`. Ledgeline's handlers now wrap it;
  its messages and statuses are unchanged (its endpoint tests pass).
- **Accounts key is `g a`** in Reporter, as §7.1 says (Ledgeline keeps
  Settings → Accounts; its `g a` is the assistant).
- **The card's period is the first goal's**, else daily for a check and
  weekly for the rest. A card with stacked goals shows "goals stack" and
  rings against the first period's goal.
- **Undo is in memory**, this run's last 20 entries, and refuses once the
  file changed since. A sort (`autoSortJournal`) is undone with the entry.
- **New tracker offers sum, level, check, duration, score** with a unit
  and a goal; money needs `from:`, set in Accounts. A level gets no goal
  (its `target:` is set in Accounts).
- **Save as report** names the file after the account (`fitness-run.md`),
  goes into a folder you pick (default `reports/` when there is one), and
  adds `-2`, `-3`… rather than overwrite. Its `journal:` is `/main.journal`
  (root-based), left out for a journal outside the folder.
- **Dismissed suggestions** in Reporter's editor last the session: Reporter's
  prefs keep no per-folder keys yet.
- **One key, two scopes.** `y` copies the command over a report and logs for
  yesterday in Track; the contract test checks keys per set of scopes live
  together.
- **A third e2e server** (5183) over a new `tests/fixtures/track`, so the
  `books` counts don't move.



### 2026-12-08 — phase 8: Reporter's assistant

See ARCHITECTURE "As built (phase 8)". `mod+j` opens the shared assistant
panel in Reporter, over the folder's main journal and its reports.

- **Host.** `src/ai/`: `ReporterHost` over `AppState` (one new field,
  `assistant`), its prompt (version 1: blocks, commands, trackers, money and
  non-money), its docs (built from the display-type registry), the tool list,
  the keychain and a staging vault. `/api/ai/*` is behind the same token.
- **Tools.** The shared book tools, less `hledger` (run_source is the only
  way to hledger, §3) and `ledgeline_report` (Ledgeline's routes). New:
  `list_trackers`, `list_reports`, `run_source`, `suggest_account_setup`,
  `propose_block`, `propose_report`, `propose_entries`. `propose_changes`
  gains `set_account_tag` for Reporter only.
- **Shared crate.** Host words (`{app}`, `{docs}`) replace "Ledgeline" in the
  shared tools' texts; Ledgeline's specs are byte-identical (compared before
  and after). New: `files` (whole-file host proposals: same card, approval
  Revision-checked, all or none, undo removes created files), `tools::table`
  (a host tool's table as a dataset), `AssistantHost::extra_facts`, and the
  `set_account_tag` edit (kept out of Ledgeline's shapes and reference).
- **Core.** `ledgeline_core::accounts::tags::directive_tag_edits` (moved
  from Track's save-as-tracker, now shared with `set_account_tag`);
  `reporter_core::report::edit` (a minimal block writer, MERGE SEAM with the
  block editor).
- **SPA.** `src/lib/assistant/` (live client, stores, panel mount, a results
  dialog, an SVG chart fallback); the proposal card names block, report and
  entries proposals and offers "Open report"; Settings has the shared
  profiles panel. `just reporter-e2e` builds with `test-fakes` and runs a
  third server (5183) with a scripted model.
- **Tests.** `src/ai/tests.rs` (scripted model through the router: read tools,
  the allowlist, each proposal kind approved, a subset of entries, restage
  on a changed file, undo), unit tests for the overlay, docs, prompt, setup
  rules, block writer and directive tags. Ledgeline's `ai_endpoints` and
  `ai_eval` pass unmodified.
- Decided while building (for review):
  - **Approved entries write through links out of the folder**, as the
    user's own Track entry would (`Outside::WriteThrough`).
  - **`hledger_usage` stays** (it runs `hledger CMD --help` only), and so do
    the crate's own hledger uses (`totals`, proposal checks): none takes an
    argv from the model.
  - **No single main journal, no proposals.** Book tools then say no books
    are open, and nothing can be approved, reports included.
  - **run_source results can't be saved as assistant reports** (recipes
    replay only Ledgeline's source tools); a block is the way to keep one.
  - **API keys share Ledgeline's keychain items**, so a key saved in one app
    works in the other. The keyring code is a copy of Ledgeline's
    `KeyringStore`; it should move to `ledgeline-shell`.
  - **Account setup rules exist twice**: S0–S2 and T1–T3 in Rust
    (`src/ai/tools/setup.rs`), all of them in TS
    (`packages/ui/src/accounts/suggestions.ts`).


### 2026-12-08 — plan 58 A: the shell and chrome (MERGE SEAM (A))

See ARCHITECTURE "As built: plan 58 A". Plan 58 U1–U8, U12, U14 and bugs
D5, D7 and D8's drawer half.

- **Top bar** (`TopBar.svelte`) replaces the sidebar: the mark and
  "Reporter", the Metrics and Reports tabs (one route, `?tab=`; `g m`, `g r`;
  Metrics first when the folder has no reports), then the assistant (only
  while on), Problems with its count (`g p`), Settings (`mod+,`) and the
  folder (Open folder… on the desktop). Open in Ledgeline is gone from the SPA
  and the desktop menu (U12); its route stays.
- **Options bars.** `ReportsBar.svelte`: the breadcrumb we draw from the
  report's path (a folder opens Browse on it; a deep path folds its middle
  into `…`), Browse, New report, Add block, Edit source, Rename/move (only
  once section B registers one of `rename-report`, `move-report`,
  `report.rename`), View and Export. `MetricsBar.svelte` has an empty slot
  for section C. The report's own header bar is gone.
- **Browse** (`b`, `BrowseDrawer.svelte`): reports only, filter as you type,
  arrows and Enter, a folder chip that Backspace removes, deep folders as
  their last two segments with the path in the tooltip, nothing wider than
  the drawer (D7).
- **Problems** (`ProblemsDrawer.svelte` over `problems.svelte.ts`): sources
  `reports` (the open report's problems and warnings, `reportProblems.ts`),
  `journals` (the folder's), `trackers` (Track's warnings and load error, set
  in `track/store.svelte.ts`). A report with no journal shows one line, "This
  report has no journal — Choose…", and its long reason is the drawer
  entry's detail (D8). Choose runs section B's choose-journals action once
  one of `choose-journals`, `report-journals`, `edit-journals` is
  registered, Edit source until then. Track's error wall is gone.
- **Settings is a page** (`/settings?section=general|accounts|assistant`),
  so the accounts editor's own keys work (a modal's layer would have blocked
  them). Done or Escape goes back to the tab it came from. Accounts has a
  journal chooser that starts on the folder's journal in the server's order
  (`[reporter] journal`, the only standalone one, else the first), never the
  last report's (D5). The `/accounts` and `/track` routes are gone
  (`lib/track/MetricsTab.svelte`, `lib/components/AccountsSettings.svelte`,
  moved with `git mv`).
- **MBR chrome** (`app/page_templates.rs`, `page_templates/index.html`): our
  own `index.html`, embedded with `include_str!` and written per content hash
  into the app's cache folder (else the temp folder), handed to MBR as
  `template_folder`. Content, MBR's head and components, the widget, a hidden
  `<mbr-slides>` and live reload; no header, breadcrumbs, footer, prev/next,
  search, info, keys or fuzzy navigation. Dashboards (any page with an
  `.mbr-grid-container`) take the whole width (`widget.css`). Slides start at
  once: the frame's URL gets `#/0`, which MBR plays. Escape (`leave-slides`,
  claimed in the frame, no longer left to Reveal) goes back to the report's
  own view, or the document.
- **Tests.** Rust: `report_pages_have_no_mbr_chrome` (every view, through the
  router), `page_templates` unit tests. Vitest: `shell.test.ts` (tabs,
  breadcrumb, browse filter), `reportProblems.test.ts`, the widget's Escape
  forwarding. e2e: new `shell.e2e.ts` on a new server (5188, the invented
  `tests/fixtures/shell`); `helpers.openApp` waits for the top bar;
  `report`, `keyboard`, `assistant` and `track` specs follow the drawer, the
  Settings page and the `?tab=metrics` URL. Not run here (no Playwright in
  the worktree agents).
- Decided while building (for review):
  - **Settings is a page, not a dialog**, as in Ledgeline.
  - **Keys:** `b` Browse, `g p` Problems, `g m` Metrics (was `g t`), `g a`
    Settings → Accounts, Escape leaves slides. `g r` on the Reports tab
    opens Browse (it used to focus the sidebar).
  - **A folder's own `.mbr/*.html` templates are no longer read** (MBR reads
    one template folder); its `.mbr/` assets (`user.css`) still are.
  - **MBR's slide exit button is hidden**: it left a stopped deck with no
    Play button. `q` (MBR's exit key) still stops the deck; `p` or the View
    buttons play it again.
  - **The folder name hides below `sm`** so the bar fits a narrow window.


### 2026-12-08 — plan 58 B: reports authoring (MERGE SEAM (B))

See ARCHITECTURE "As built: plan 58 B". New report asks for a title (the
file name follows it, editable), a folder (the current report's, else
`reports/`) and the journals (a filterable checklist, the main one ticked),
then a layout. `choose-journals` and `report.rename` are actions section A's
Reports bar runs by id. Add block filters its trackers. Expand fills the
window and Show entries (`s`) lists the `print` behind a block. The Source
tab is the guided builder (What, Measure, When, Group by, Commodity; Display
is the second tab). e2e: `reporter/web/e2e/authoring.e2e.ts` (5183, written,
not run).

Bugs:

- **D1** (a block added, or a source edit, toasts but never shows). Root
  cause: the editor's writes reached the page only through the watcher
  (watch → MBR refresh → MBR live reload, plus SSE `changed`), and the
  watcher acted on a burst only after 250 ms of quiet. In a repo root it
  never got quiet: build output (`target/`, `node_modules/`) was watched and
  kept every burst open, so MBR never refreshed and the page never
  reloaded. Meanwhile the widget's re-render only swaps the fences it
  mounted at load, so a new block had nowhere to go. Fixed three ways: the
  editor's write routes now refresh MBR and announce the change themselves
  (`OpenFolder::apply_changes`); the watcher skips build and dependency
  folders and flushes a burst after 1 s regardless; the widget reloads a
  page whose fences no longer match the report on disk (once per text, so a
  lagging MBR can't loop it).
- **D2** (only the new block has a primary border). Root cause: after a
  write the SPA focuses the written block and the widget adds `.lr-focused`,
  whose ring was unconditional; `:focus-visible` also matches programmatic
  focus on a freshly loaded page. The rings are now scoped to
  `html[data-lr-nav="keys"]`: the widget sets it from the reader's own
  keydown/pointerdown and from the SPA's `j`/`k`, and `focus-block` carries
  whether the write came from the keyboard.
- **D6**: Excel goes through the desktop's save dialog (`/api/export/xlsx`)
  starting where PDF's does: the last export folder (memory, per open
  folder), else the books folder. `--server` still downloads.
- **D8**: a report with no journal is a state: `noJournal` on the report,
  `needs: "journal"` on each block (the widget draws a quiet "Needs a
  journal"), no list of every candidate journal. The problems drawer gets one
  entry with Choose…; section A owns the one-line "Choose…" in the report.

Decided while building (for review):

1. **Journal paths.** Every Reporter writer writes `journal:` relative to the
   report: New report, the chooser, gallery copies, Track's Save as report
   (was `/main.journal`). One entry is a scalar, several a flow list. `/x`
   still reads from the folder opened; `check` warns about it and the drawer
   offers Make relative. The `/main.journal` fixtures are untouched.
2. **"Main" journals** (ticked in New report): `[reporter] journal` (each
   entry that resolves), else the shallowest standalone `all.*`/`main.*`
   (`all` first at equal depth), else the only standalone journal. None
   ticked writes no `journal:` (the folder's fallbacks apply).
3. **Rename/move.** New file created first, old removed only if still the
   revision read (else the new one is removed again). Relative `journal:`
   entries are rebased; `/x`, `~/x` and absolute ones are left alone. A move
   to another folder is refused when a block names a report-relative
   `@x.args` or `Template file=` (the message says to write it from the root
   first); a rename in place is always fine. File snapshots named after the
   old report are dropped and remade when the report keeps snapshots. The
   picked view follows the report.
4. **Show entries** runs `print` with the block's query terms and every flag
   `print` takes except intervals and depth; `is`/`bs`/`bse`/`cf` add
   `type:RX`/`type:ALE`/`type:C`. The words go through `DataSpec::from_words`
   again (§3); Reporter's own commands have no entries.
5. **The guided builder** (built by a sub-agent of this section): all five
   steps stacked under a step bar (so existing e2e controls stay visible);
   `mod+]`/`mod+[` move between steps; picking a tracker replaces the whole
   block body; one commodity is `cur:` with the symbol regex-escaped (`cur:\$`,
   checked against the validator and hledger 2.0); convert is `-X`.
6. **Export folder** is memory only (not saved in prefs), per open folder.
7. **Folder pickers** skip hidden folders and build output; long paths show
   their last segments with the full path as a tooltip.


<!-- MERGE SEAM (C) -->
### 2026-12-08 — plan 58 C: Metrics (today's Track)

See ARCHITECTURE "As built: plan 58 C". Branch `2026-12-08-ux-metrics`.

- **Filter, sort, New tracker, Undo** in one self-contained component,
  `lib/track/components/MetricsOptions.svelte` (input: `openDetail`), placed
  at the top of the Track page behind `<!-- MERGE SEAM (C) -->` for section
  A's MetricsBar slot. The filter has the focus when Metrics opens and on
  `f`; `Enter` opens the first match, `Escape`/`↓` clear it and focus the
  cards. `s` cycles the sort (name, recently logged, kind).
- **Keys (U13).** `hjkl` move to the nearest card that way, measured from
  the rendered rects (`lib/track/spatial.ts`); `1`–`9` follow reading order
  measured the same way, and the cards show those numbers (fixes D4).
  `o`/`Enter` open the detail, `i` the value field, `q` quick log (`l` is
  now "card to the right"). `t`/`y` and the Today/Yesterday chips are gone
  (D3, U11): cards log for today.
- **Detail pages log** like cards: `LogControls.svelte` is shared; `space`
  and `i` work there too.
- **Quick log (U9–U11).** The + button (bottom right, every tab), `q`,
  `mod+l`, or `⌘⌥1`–`⌘⌥0` from anywhere (fields too). Ten slots: 1–5
  pinned favourites, 6–0 the trackers logged last that aren't pinned.
  `⌘⌥P` pins or unpins the picked or shown entry. With a pick, type a
  number and `Enter`, or `space` for a check. A date chip shows the
  entry's date; a date word in the line moves it, and the chip can be
  edited (`yesterday`, `mon`, `12-03`, ISO).
- **Money (U10).** `cash $5 coffee` → `expenses:coffee  $5` / `assets:cash`.
  The parser is Rust (`reporter_core::track::money`), next to the tracker
  parser; the server tries the tracker reading first. The entry's text is
  always shown, and `Enter` writes only the entry shown (a newer line is
  read first). An ambiguous word answers `ask` with candidates;
  `↑`/`↓`/`Enter` put the chosen full name into the line.
- **Favourites** are `reporter.favourites` in the global `ui-prefs.toml`
  under `[ledgers."<folder path>"]` (core `Kind::Favourites`: an array of
  `{account, from?, commodity?}` inline tables, at most 5), per-ledger and
  server-side in Reporter's schema. Never `ledgeline.toml`.
- **Live.** Every Track write (entries, undo, goals, directives) announces
  its file on the `changed` stream before answering.
- **`⌘P`** (the palette, `mod+shift+p`) lists reports and trackers that
  match the query before the commands, marked Report/Tracker; a tracker
  opens its detail.
- **Problems.** Track's load error and the list's warnings are published
  together under `problems.set("trackers", …)` by `TrackStore.publishProblems`.
- **Tests.** Rust: `track::money` (15 parser tests), `track::quick` (month-
  day dates, a chosen tracker, the default date), `track::tests` (money
  entry written, date-ordered with auto-sort, a bad note writes nothing),
  `ui_prefs` (favourites round trip and refusals), six route tests (money
  preview/log/undo, ask, date chip, favourites in the global file, picks,
  the immediate announcement). TS: `spatial`, `find`, `quicklog`. e2e
  (written, not run) in `track.e2e.ts`: eight new walkthroughs, six
  existing ones updated, the `y` test removed.

Decided while building (for review):

- **Money grammar.** Words in any order: one amount (`$5`, `-$5`, `5$`,
  `4.50 EUR`, `1,200.50`; a symbol is always a commodity, a word only when
  the books know it), a date, `name:value` tags, `; note` (the
  description), and account words. A bare number takes the favourite's
  commodity, else the latest posting's commodity on either account, else
  it is refused. Adjacent words naming an account exactly are one word
  (`dining out`).
- **Fuzzy tiers**, best first: full name, leaf, `:`-suffix, a segment,
  leaf start, leaf contains (2+ letters), leaf letters in order (3+). The
  best tier must hold one account, else the word asks.
- **Which leg is which.** An expense account receives; else a revenue
  account pays; else the first word typed pays (`checking $50 card`: card
  receives). A `track: money` account with `from:` needs only its own name.
- **Money accounts** are declared or really posted ones, minus trackers of
  other kinds. Money entries go to the file of the receiving account's
  latest posting, else its declaration, else the payer's latest posting,
  else main. No "declare the commodity?" question follows a money entry.
- **Recents are trackers only**, by their latest entry; money pairs are
  recent only once pinned.
- **`⌘P` vs the chooser.** The registry's palette key is `mod+P`
  (`⌘⇧P`); plain `⌘P` is unbound. Trackers were added to the palette as
  the brief said; the chooser (`/`, `mod+k`) still finds reports only.
  If "⌘P" in plan 58 meant the chooser, `findRows` drops into it too.
- **e2e pins are in memory** (the e2e server leaves prefs to the browser,
  and favourites are server-side keys, so the server keeps them for the
  run); each spec unpins what it pinned.


<!-- MERGE SEAM (E) -->
### 2026-12-08 — plan 58 E: the dashboard layout editor

See ARCHITECTURE "As built: plan 58 E". What a user can do now: Layout…
(palette, the Reports bar's `report.layout` action) opens the report's
`grid-template` as a 12 × 12 canvas (or the template's own grid). Arrows
move, shift+arrows mark out a rectangle, Enter makes it an area named after
the next section without one (slugged) and puts that section in it; Delete
removes, Tab walks the areas, Enter on an area edits its name. Mouse drag
does the same and snaps to the cells covered; an overlap is refused. Column
and row counts (1–12), each track's size (fr, auto, px, rem) and the gap
are fields. The side list puts sections in areas by select or by dragging
onto the canvas. A live preview lays out section cards with the template
(Wide, or Narrow to see the stacked form below 40rem). `mod+s` writes the
compact template and only the `area=` attributes MBR's order needs. A
template it can't draw opens as text with the reason. New dashboard presets
open in it.

Decided while building (for review):

1. **Compaction.** Empty `auto` tracks are dropped first (they size to
   nothing), then identical neighbours merge (every row/column agrees and
   the sizes are the same kind: fr, px and rem add up, auto stays auto),
   then each axis's frs are divided by their gcd when they add up to ≥ 1
   and the result stays whole numbers ≤ 100. Row sizes of `auto` are left
   out. A template without `/ columns` gets `auto` columns written out.
   Merging changes how many gaps a span crosses; "equivalent" means the
   same areas in the same proportions.
2. **Unplaced sections.** A section with no area while template names are
   still unclaimed would take one, so the editor writes `{area=auto}` (CSS
   `grid-area: auto`, which MBR accepts as a name). The editor therefore
   refuses `auto`, `span`, `none` and the CSS-wide keywords as area names.
3. **Fewest attributes.** Sections left without `area=` must want an
   increasing run of names that comes before every name nobody wants; the
   longest such run (traded against auto-placed sections after it) stays
   implicit. A proptest checks it against brute force.
4. **Minimal frontmatter.** An equivalent template the author wrote stays
   as written (compared by compact form); an equal gap too; `grid-gap` goes
   when the layout has none. Other rule attributes (`.wide`, `style=…`)
   stay; spare `area=` tokens go; an attributed rule gets blank lines
   around it when it lacks them.
5. **Titles** come from a section's first heading, else a block's
   `title=`, else its command line, else its first paragraph.
6. **The preview is section cards, not the rendered report**: the report
   is MBR's page in a frame, and re-rendering it per keystroke would mean a
   new frame message or a render route. The cards use the same template,
   the same 40rem stacking rule, and the area colours.
7. **No key for Layout…** (palette and button only) so as not to take a
   key A, B or C may want; easy to add in `actions.ts`.
8. **MBR parity.** The core mirrors MD1's grammar (`check_md1`) and
   `is_area_name` so it stays iOS-safe; the server tests hold every
   template the editor can write, and a list of hostile ones, to
   mbr-core 0.9's own check and section order.

Tests: `reporter-core/src/layout/tests.rs` (parse, refusals with reasons,
compaction, assignment vs brute force, round-trip proptests, writes on
CRLF/no frontmatter/odd rules, writing any layout puts every section where
asked and is idempotent); `app/layout_tests.rs` (routes, Revision 409,
raw fallback, MBR parity); `src/lib/layout/model.test.ts` and
`LayoutEditor.svelte.test.ts` (drawing by keyboard, overlap, Tab, Enter to
rename, the raw form). e2e `e2e/layout.e2e.ts` (written, not yet run) on
the editor fixture's new `reports/layout.md`.

### 2026-12-08 — plan 59: full entry and entry templates

See ARCHITECTURE "As built: plan 59". Branch `2026-12-08-full-entry`.

- **F1 full entry.** `Tab` from an empty quick line (or one that names no
  tracker to complete), the logger's Full entry / Quick line toggle, or `Q`
  from anywhere turns the quick logger into `FullEntry.svelte`: the date
  chip, description, tags (`name:value, …` with the first row's chips), a
  note, and rows. The quick line's reading carries over (a tracker's row,
  or a money pair's two real rows with the paying one empty).
- **F2 rows.** Account (a datalist of declared and used accounts), amount,
  commodity (starts as the account's `unit:`, own or inherited, else its
  last commodity), Level (a balance assignment), Real, and a posting
  comment (`3x5`, the modelling notes' set detail). `mod+Enter`,
  `mod+Backspace` and `alt+↑/↓` are bindings on the logger's own modal key
  layer (`fields: true`, enabled only while the form shows), so they are in
  `?` help. Real rows must balance, or exactly one is left empty; the
  server's reason shows before anything is written.
- **F3 one transaction** through the quick entry's writer
  (`write_transaction`: date-ordered, `autoSortJournal`, revision-checked),
  undoable. The file: the template's (`Why::Template`), else the first
  row's tracker by the tracker file rules (journal files only), else its
  latest posting's, declaration's, main.
- **F4 templates** are read on every request (`Templates::read`): ties go
  to the latest by date (then file order) with a warning in
  `GET /api/track`'s `warnings`, so the Problems drawer shows them.
- **F5** "Save as template named …" in the form; **Use as template…** on
  the detail's recent entries (a row button, or `T` with `↑/↓` to choose),
  through core's `set_txn_tag` (one header edit, revision-checked; a
  stale listing is a 409).
- **F6** a template prefills description, tags (not `template:`), rows'
  accounts, commodities, level and real; amounts are empty with the
  template's as placeholders; `Tab` walks them.
- **F7** templates matching the quick line list under it (`Tab` or `Enter`
  opens the first); `⌘⌥P` in an open template pins it (`{template =
  "Lift"}` in `reporter.favourites`); recents include templates.
- **F8** nothing derived. **F9** keys above; new actions `full-entry` (`Q`,
  global) and `track-use-template` (`T`, track). **F10** names and texts
  from journals are trimmed, bounded (name 64, texts 200, 40 rows, 200
  templates, 5000 accounts), control characters refused, and the SPA
  renders them as text only.

Decided while building (for review):

1. **A level row is always virtual.** A real balance assignment has an
   amount hledger computes from the running balance, so the real rows'
   balance couldn't be checked before writing; it is refused with that
   reason.
2. **A note can't hold `:`** (hledger would read a tag); it goes in the
   header comment ahead of the tags. A virtual row needs an amount; an
   amount of 0 is refused, as for quick entries.
3. **A taken template name is refused** both when saving from full entry
   and in Use as template…, rather than making a tie on purpose; ties come
   only from hand edits. Marking an entry already tagged with that name is
   a no-op; with another name it is renamed.
4. **"Last used" is read from the books, not stored:** the latest other
   transaction with the template's description and set of accounts. No
   marker tag goes into entries made from a template.
5. **Templates with `[balanced virtual]` postings, several amounts or a
   cost** are left out with a warning: full entry doesn't write them.
6. **The favourite stays one struct**: `Favourite` gains `template:
   Option<String>`, with an empty `account`; older values parse as before,
   and an empty member counts as absent (`{template, account: ""}`).
7. **Tab on the quick line**: a tracker-name completion first, then the
   first matching template, then an empty (or carried-over) full entry.
8. **Use as template… on an entry in a time file** is not offered (the
   server refuses it too); an entry in a file outside the folder is listed
   by file name only and so answers 409.

Tests: `track::full_tests` (10: rows as written, level and comment,
file-tag and template targets, balance reasons, read-back refusals, save
as template and taken names, entry accounts' units, templates' shape, ties
and left-out ones, last use, Use as template's one-line edit and its
refusals); `track_hledger::full_entries_and_templates_read_back_in_hledger`
(`check`, balances, `tag:template`); `ui_prefs` template favourites; four
route tests (preview/write/undo, unbalanced refusal and bad numbers,
templates listed/pinned/recent and their file, Use as template with a
stale listing). TS: `fullentry.test.ts`, `quicklog.test.ts` (template
favourites). e2e (written, not run), last in `track.e2e.ts`: a two-row
book on its card; a lift with a level row and the row keys; save as
template, prefill, pin to ⌘⌥1; Use as template…; an unbalanced real entry
refused.

<!-- MERGE SEAM (docs) -->
### 2026-12-08 — phase 9: the manual (docs)

Branch `2026-12-08-p9-docs`. The user manual is `docs/reporter/` (16 pages:
index, blocks, display types, report commands, writing, views and layout,
export, snapshots, trackers and entries, goals, template blocks, command
line, security, settings, sample reports, keyboard), linked from the
manual's map in `docs/index.md`; the developer page is
`docs/development/reporter.md`, linked from `docs/development/index.md`.
`just docs-build` passes.

- **Images.** `docs/reporter/images/lr-*.svg` (ten chart types) are
  `ledgeline-reporter render` output over `reporter/docs-gallery/`: an
  invented `books.journal` written by `generate.py` (fixed formulas),
  `gallery.md` with one block per type (ids pinned), and `render.sh`
  (`--today 2026-12-08`, snapshot colours, so they read in light and dark).
  The Table and Template examples on the page are `query`/`embed` output
  pasted by hand.
- **Written from the code, where it differs from the plans:**
  - `colors=` takes palette slots 1–14 and `other`/`in`/`out` only
    (`render/options.rs`), although `blocks::option_help` says "or CSS
    colours". The docs follow the code; one of the two should change.
  - `group=` on Table is documented as not supported yet (it warns).
  - `snapshots: auto` is documented as working like `on-save`: nothing
    writes on a timer yet.
  - `[reporter] journals` (narrowing Track) isn't read; not documented.
  - `render` doesn't load template files (it shows the table with a
    warning); `embed` does. Documented as such in the CLI page.
- **Left for the other phase 9 work** (marked `MERGE SEAM (docs)` in the
  pages): download names and install steps in `docs/reporter/index.md`
  ("Getting it"), and the list of sample folders in
  `docs/reporter/gallery.md`, which refers to "Open sample…" in general.


### 2026-12-08 — phase 9: sample folders and the gallery (MERGE SEAM (samples))

`reporter/samples/` holds six folders, each journals plus `type: report`
reports (18 in all): **money** (Business snapshot, Business overview, Who
owes you, What you owe, Sales and expenses, For my accountant, Spending, Net
worth, Time, Weekly standup slides), **health** (Fitness, Lifting, Body),
**habits**, **github** (Repository activity, Code and contributors),
**nutrition** and **reading**. Dashboards use `grid-template` with sections
in area order (no `area=`).

- **Generation** (`reporter_core::samples`, Rust like the sample books'
  generator): journals are written back from a given day, deterministic per
  day and with stable history (each day's draws are seeded by its day
  number). `SampleFolder::files(today)` is what Open sample… writes;
  `just reporter-samples` rewrites the checked-in journals as of
  `REFERENCE_DATE` (2026-12-08) and a test fails on drift. Reports are
  hand-written, use relative periods, and are `include_str!`ed.
- **Money** starts from a frozen copy of the sample books' journal
  (`src/samples/money-base.journal`, never the shared file), moved by whole
  months as the sample books are, plus a generated `studio.journal`
  (invoices with `invoice:`, one long overdue and one part paid; bills with
  `bill:`/`vendor:`/`due:`, two contractors `1099: yes`; product sales with
  sales tax and its remittance), `time.journal` + `time.timedot` (hours
  billed before the last three weeks carry `invoice:`), and the studio's own
  repo for the standup. A hand-made `ledgeline.toml` names `money.journal`
  (three standalone journals).
- **Health** follows plan 59: `fitness:lift:EXERCISE:{reps,volume,weight}`,
  `muscle:` on the exercise account (pivot), `= N lb` levels; the latest A
  and B sessions are tagged `template:Lift A` / `template:Lift B`.
  **Reading**: `1 book` plus pages or minutes, `author:`/`format:`;
  `template:Book` and `template:Audiobook`. **Nutrition**: grams priced in
  kcal (`P … g_protein 4 kcal`), reports use `-X kcal`. **GitHub**: the
  repo-journal shape for an invented `quillstone/marigold`.
- **Gallery.** `reporter-core/gallery/` is gone; `GALLERY` is every sample
  report (ids are unique file stems, so `new-gallery-spending` still exists).
  The copy code is unchanged.
- **Open sample…** (palette, File menu, the no-folder screen):
  `GET /api/samples`, `POST /api/samples/open {id}` write the sample as of
  today into `<cache>/reporter-samples/<id>` (marker
  `.ledgeline-reporter-sample`; only an empty or marked folder is written,
  only the sample's files are overwritten, links refused) and open it on its
  first report.
- **Tests.** `tests/samples.rs` runs `check --run` and `render` over every
  sample, as checked in and as written today (hledger-gated). Unit tests for
  drift, gallery = folders, determinism, nothing dated after today,
  templates, the writer's refusals; an endpoint test.
- **e2e** (written, not run): `e2e/samples.e2e.ts` on a new server, 5189,
  whose `HOME` is `target/e2e-reporter-samples-home` so the cache write stays
  out of the real one.

Decided while building (for review):

1. **Savings rate** is shown as monthly income against spending plus the
   `insights` table: no command gives a ratio yet.
2. **Net worth** leaves out the sample books' unpriced gold, NVIDIA and
   Tesla (Ledgeline's deliberate problem records), which `-X $` can't value.
3. **Packaging.** reporter-core `include_str!`s `reporter/samples/`, outside
   the crate: fine while it is `publish = false`, but publishing it needs the
   samples moved into the crate or staged like `docs-embed`.



<!-- MERGE SEAM (packaging) -->
### 2026-12-08 — phase 9: packaging

Plan 57 §13: every Invoicer touchpoint copied for Reporter, bundle id
`com.zmre.ledgeline.reporter`. A release now ships three DMGs, six MSIs and
two portable zips (11 downloads) and eight crates.

- **flake.nix.** `reporterSpaBuild` (SPA and widget, from the shared
  `spaNodeModules`; reporter/web was already a workspace manifest, and the
  aarch64-darwin pin rebuilt clean, so no re-pin). `cargoArtifactsReporter`
  is chained on the INVOICER's layer, not Ledgeline's: Reporter renders with
  the same MBR crates. `reporterWithSpa`; `reporterMacApp`
  (`assets/reporter/Info.plist.in`, macOS 14 like Ledgeline because of the
  bundled hledger; icons from the logo work's `assets/reporter/`).
  `macDist` and `linuxDist` install it beside the other two.
- **The source filter was missing Reporter's non-Rust inputs**
  (`page_templates/index.html`, `reporter-core/gallery/*.md`): `.#tests`,
  `.#clippy` and every Reporter build failed to compile under Nix. Reporter
  had never been through the Nix CI path (it is not on main). Also kept:
  `reporter/samples/`, in case the app embeds them.
- **hledger.** Bundled as Ledgeline's: in the `.app` beside the binary
  (signed by the same nested-code step), and `hledger.exe` in Reporter's MSI
  (its own folder, so its own copy). Reporter reads no baked path (its
  lookup is `$LEDGELINE_HLEDGER`, the sibling, `$PATH`), so `linuxDist`'s
  wrapper sets a default `$LEDGELINE_HLEDGER`; `hledgerEnv` would do
  nothing. `cargo install ledgeline-reporter` needs hledger on PATH.
- **Windows.** `assets/windows/ledgeline-reporter.wxs` (per-user, no file
  associations, new fixed GUIDs), `ledgeline-reporter.exe` in the portable
  zip. `main.rs` gained `windows_subsystem = "windows"`, which Ledgeline and
  the invoicer have: without it every launch opened a console window.
- **crates.io.** `ledgeline-reporter-core` and `ledgeline-reporter` lose
  `publish = false` and gain `include` allowlists (the gallery; the staged
  `spa/`); reporter-core is a versioned `[workspace.dependencies]` entry.
  `publish-crates.sh` stages `.#reporterSpaBuild` and publishes all eight;
  `release.sh` keeps reporter/web, its bun.lock entry and both crates in
  step and adds Reporter to the notes footer.
- **CI.** The Reporter deps layer is rooted and pushed with the others,
  `reporterMacApp`/`reporterWithSpa` pushed to Cachix, and the `spa` job
  builds, unit-tests, checks and lints reporter/web. Reporter's Playwright
  suite is NOT in CI: its assistant spec needs a `--features test-fakes`
  binary that no flake output builds.
- **Not done.** `ios-check app=reporter` (no reporter-ffi crate; iOS is
  after v1). No Reporter `MimeType`/document types: journals stay
  Ledgeline's, reports stay the editor's.

Verified locally: `nix eval` of `reporterMacApp`, `macDist`,
`cargoArtifactsReporter`, `tests` (aarch64-darwin; x86_64-linux outputs need
a Linux builder for hledger's IFD, as before); `spaNodeModules --rebuild`;
`release.sh check` and `notes`; `cargo package` (verify-build) of
reporter-core and ledgeline-reporter with their local dependencies;
`actionlint`, `shellcheck`, `plutil -lint`, `alejandra --check`. With the
logo branch merged in temporarily (uncommitted): `nix build` of
`reporterSpaBuild`, `.#clippy` and `reporterMacApp` from cold (26 min; the
bundle holds hledger 2.0 and its five dylibs, `Assets.car`, the icns,
bundle id and macOS 14 in Info.plist, and both binaries run), and an
aarch64-darwin evaluation of `linuxDist` (wrapper sets
`LEDGELINE_HLEDGER`; the desktop entry passes `desktop-file-validate`).

### 2026-12-08 — lead: phase 9 merges

Docs, samples and packaging merged. The sample folders moved from
`reporter/samples/` into `reporter/crates/reporter-core/samples/` (in the
crate's `include`), so `ledgeline-reporter-core` can be published with the
files it `include_str!`s; the flake keeps that path and drops the stale
`reporter-core/gallery` clause. The logo branch waits on Patrick's review,
and the flake and `gui.rs` need it before CI or a release.



<!-- MERGE SEAM (logo) -->
### 2026-12-08 — phase 9: the logo

Plan 57 §13, built the way Invoicer's icon was (`scripts/gen-icons.sh`,
`just icons`; macOS with Xcode 26 for `actool`/`ictool`).

- **Colour.** Ledgeline's indigo `#524ED2` is OKLCH L 0.508, C 0.197,
  H 278°. At hue 25° with L and C kept it is `#BC1423`, inside sRGB, so
  nothing was clamped (Invoicer's green at 150° had to lose chroma).
- **The "r".** `graphics-sources/reporter-script-r.py`, the Invoicer
  script's pen model with new strokes. Patrick turned down the first,
  calligraphic "r" (it read as a lambda or an "x" at 16–32px), so the logo
  uses `sans-light`: an upright round-pen "r", an open arm sprung from the
  stem, no foot, in the "i"'s corner. Its pen (0.28 x-height, 22% lighter
  than the first `sans`) is about as wide as the "i"'s thick stroke; stem
  and arm still part at 32px. The review's other candidates stay in the
  script: `sans` (heavier), `italic` (spur, drop terminal), `bold` (heavy
  brush nib) and `brush` (the first draft); switching is
  `reporter-script-r.py <name>`, paste, `just icons`.
- **Sources.** `graphics-sources/ledgeline-reporter-logo-no-word{,-no-bg}.svg`
  and `assets/LedgelineReporter.icon/` (Ledgeline's layers plus
  `Assets/r.svg`; fill and the dark mountain fill swapped to the red).
- **Generated.** `assets/reporter/Assets.car` (CFBundleIconName
  `LedgelineReporter`), `assets/reporter/ledgeline-reporter{,-small}.png`
  (1024² flattened; "-small" is a copy, as Invoicer's), the window icons
  `reporter/crates/ledgeline-reporter/src/app/window-icon{,-small}.png`,
  `reporter/web/static/ledgeline-reporter-icon{,-small}.svg`, and
  `assets/windows/ledgeline-reporter.ico`. The script now writes all three
  `.ico`s (the two existing ones come out byte-identical).
- **In the app.** The window icon is Reporter's own (no longer reaching
  into `assets/`); the top bar shows the logo where the placeholder bar
  chart was, as Ledgeline's header does; the SPA has its favicon. Report
  pages are framed, so MBR's favicon never shows.
- **Left to packaging:** a `reporterIcon` pair in `flake.nix` (icns and
  hicolor from `assets/reporter/`), `Assets.car` into the bundle, and the
  `.ico` in the WiX file and portable zip.

### 2026-12-08 — renderer and CLI fixes (MERGE SEAM (render fixes))

- **Bar/Line colours.** `chart_series` folds to the `limit=` (default 8)
  largest rows by `|total|` in table order, but each kept series kept its
  frame colour, which is by index in the whole table: with 20 rows a big
  row 15–20 drew grey. Kept series now take slots 1..k in the order shown;
  only "(other)" is grey; `colors=` still overrides. Decided: shown
  (table) order, not size order, so the legend reads c1, c2… down the
  table and nothing that didn't fold changes (no golden moved). Pie already
  colours by size because it draws by size. Streak shows at most `limit=`
  (6) rows with the frame's colours, unchanged; Top uses one colour;
  Calendar and tiles use totals.
- **One-period Line.** A Line with one point shows "Needs two or more
  periods (add -M, -W or -D)" (a register: "Needs two or more dated
  rows") plus a warning, as Calendar does for -D. Bar with one period is a
  bar per row and stays; ActualVsGoal reads one column by design; Streak
  and the tiles read a single period meaningfully.
- **`Table group=`** (§2) implemented: `DataTable::grouped` (table/group.rs)
  regroups a detail table (register, aregister, print, open items) into
  sections by `account` (or the row header), `payee`, `description`,
  `date`, `month`, `year`, `code` or a text column, first-seen order, each
  with a heading and a "Total" subtotal; running columns (`Total`,
  `Average`, `Balance`) are dropped; the sections draw through the existing
  detail-grid path, so HTML and markdown agree. Balance tables and ledgers
  warn and stay as they are; tags need `--pivot TAG` + `group=account`.
  `render::grouped_table` lets a snapshot's markdown follow the display
  (one seam line in snapshot/mod.rs).
- **CLI `render` reads templates.** `ReportRoot::block_templates` is the
  one loader; `embed` and `render` use it (the app's two copies in
  app/blocks.rs and app/editor.rs are left for the app-side branch to
  switch over). `render` notes a template block as HTML, no SVG.


### 2026-12-08 — app fixes: auto snapshots, image pref, Track journals, moves, slides (MERGE SEAM (app fixes))

Owner's decisions (Patrick, 2026-12-08), built on `2026-12-08-fixes-app`.
The renderer/CLI fixes (chart colours, one-point charts, Table `group=`,
CLI render templates) are a parallel branch and untouched here.

- **`snapshots: auto` (plan 57 §5).** `app/auto_snapshots.rs`: after each
  settled watcher burst, every report in auto mode (frontmatter, else the
  `reporter.snapshots` pref) whose journals, their includes, an args file
  or a template changed is written as Refresh snapshots writes it
  (`embed_blocks`: Revision-checked, changed regions only, nothing when
  the results are the same, `may_write` so never outside the folder or
  through a link out). Throttle: `AUTO_INTERVAL` = 10 minutes per report;
  a change inside the window queues one write for its end (not dropped);
  a write that changes nothing doesn't start the window. A report's own
  markdown never triggers it (no loop on our own writes). State is the
  open folder's, memory only. The watcher gets an `AutoContext` (engines,
  and the prefs through a `Weak` to the state).
- **`reporter.snapshot-images` pref.** Precedence is frontmatter >
  hand-made `ledgeline.toml [reporter] snapshot-images` > the global UI
  pref > `inline`. `resolve_images` takes the pref as its fallback; the
  CLI passes none (documented: a folder embedded from the CLI or CI should
  say it in `ledgeline.toml`). Not exposed in Settings → General: no
  snapshot setting lives there yet.
- **`[reporter] journals`.** `ReportRoot::track_journals_setting` (read
  only) narrows Track, Metrics and Settings → Accounts to the listed
  journals, inside the folder only. Missing, non-journal, outside or
  linked-out entries are warnings in the Track list (Problems → Trackers);
  none usable falls back to the usual journals, with a warning. Reports
  don't read it.
- **Moves rewrite relative paths.** `edit::relocate` replaces the old
  refusal (`StoreError::Unmovable` is gone): `journal:` (the existing
  `rebase`), `@args` words in a block's source (quoting kept), Template
  `file=` values (key spelling kept), prose inline links and images, and
  reference definitions; `#x`/`?q` suffixes kept; root-based paths, URLs,
  `#` links, code and snapshot regions untouched. Minimal byte edits;
  moving back restores the file. A block whose text changed loses its
  stale snapshot region (unless `id=` pins it) and the app re-embeds when
  the report had snapshots or keeps them. Paths it can't rewrite with
  certainty (escaped link destinations, args that leave the folder) stay
  and are listed in the answer's `note`; the answer also lists
  `rewritten`, which the SPA counts in its notice.
- **Slides advance (plan 58 U8).** The widget, not MBR, plays the deck
  (`widget/slideshow.ts`): `slide-advance: N` (seconds, 1–3600; `off`)
  sets the interval and starts it playing; without it the deck opens
  paused and plays every 10 s. `Reveal.next()` per step, back to slide 0
  after the last, any `slidechanged`/fragment event the player didn't
  cause pauses it. A play/pause button (bottom left, shows the interval)
  is hidden in print and `print-pdf`, and export mode never builds it.
  Key **`a`** (`slides-play`, report scope, enabled in the slides view):
  Reveal binds `a` only to its own autoslide, which MBR's decks don't
  use, and the widget's claim stops Reveal seeing it; the SPA posts
  `{type: "slides"}` back to the frame. A page opened outside the app
  handles `a` itself. Core's frontmatter reads `slide-advance` too
  (warning on a bad value).
- **Docs.** snapshots.md, settings.md, views.md (Playing the slides on
  their own), blocks.md (frontmatter table), keyboard.md, writing.md.
- **e2e for the lead** (`reporter/web/e2e/appfixes.e2e.ts`, not run
  here): slides play/loop/pause/`a`/button/help/print on the editor copy
  (5183, writes `reports/deck-*.md`); a move to the root rewriting args,
  link and journal (`reports/move-me.md`); `snapshots: auto` on the live
  copy (5182, writes `reports/auto-snapshots.md`, appends to
  `money.journal`). No new fixture files.

### 2026-12-08 — security review fixes (MERGE SEAM (security fixes))

<!-- MERGE SEAM (security fixes) -->

From the 2026-12-08 security review (and code review items 24 and 30).
docs/reporter/security.md describes each protection.

- **1 (critical): CSV/rules includes.** hledger converts an included
  `.csv`/`.ssv`/`.tsv`/`.rules` file (or a `csv:`/`ssv:`/`tsv:`/`rules:`
  prefix, any case) and a rules file's `source | CMD` runs a shell command.
  `ReportRoot::preflight` now refuses any journal with a `CsvInclude`
  finding or a source a glob matched with a data extension
  (`ledgeline_core::parse::is_data_include`, a pure addition), naming file
  and line only. Every hledger path goes through it: engine runs (app,
  snapshots, `query`/`render`/`embed`/`check --run`), and the assistant host's
  `resolve_hledger` pre-flights the books (proposal checks run `hledger
  check` on a scratch copy that still follows absolute includes). Ledgeline
  itself is unchanged (it still runs hledger on such books; owner call).
- **4 (high): assistant `totals`** is left out (LEFT_OUT); the prompt points
  totals at `run_source`.
- **2 (critical, easy part): repo `.mbr/*.js`.** `mbr::fallback` answers every
  script-capable `/.mbr/` asset (js mjs cjs jsx ts map wasm html htm xhtml
  xht xml xsl xslt; percent-decoded) from Reporter's template folder or MBR's
  built-ins (`mbr_core::assets::default_file`, KaTeX), else 404 — never the
  folder's `.mbr/`. `user.css`, images, fonts still come from the folder.
  The SPA's `hooks.client.ts` calls `adoptInjectedToken()` (new in
  packages/ui, used only by Reporter) to move `__LEDGELINE_TOKEN__` into
  module scope and delete the global. **Open (owner):** the iframe
  sandbox / separate origin redesign.
- **3a (high): `snapshots: auto`** skips (and logs) a report whose inputs
  have `outside_files()`; Refresh snapshots unchanged.
- **24: auto-snapshot claim** is a drop guard; a panicking write releases
  the report and the join error is logged.
- **6 (low): template classes** — only `lr-` class names survive the
  sanitiser; the SPA's block-HTML containers get `lr-contained`
  (`contain: paint`, relative, clipped; components layer).
- **7, 8 (low): `.mbr/config.toml`** can't set `template_folder` (Reporter's
  or None) or `static_folder` (always empty); `oembed_timeout_ms = 0`.
- **9 (low) + 30: hledger resolution.** The PATH fallback is searched by
  `Hledger::resolve` over absolute entries only, so `Hledger::path()` is
  always absolute and never depends on the child's working directory.
  `sibling_hledger` falls back to the sibling beside the canonical program
  when none is beside `current_exe()` as answered (Nix symlinks); a sibling
  beside the answered path wins as before, so Ledgeline/Invoicer behave the
  same (their test suites pass unchanged).
- **11 (low): temp fallback** (`app/private_cache.rs`): with no cache dir,
  templates and samples go under `<temp>/ledgeline-reporter-cache`, made
  0700 and refused unless a real folder, no group/other bits, owned by this
  user (checked against a probe file).
- **13 (low): CLI `find_root`** outside `$HOME` stops at a file-system
  boundary, never takes `/`, never enters a world-writable folder; unchanged
  under `$HOME`.
- **14 (low): CLI CSV** prefixes `'` to cells starting `= + - @ \t \r`
  unless a plain number (sign, digits, `.`/`,`/space grouping).


### 2026-12-08 — code review: writers and server (MERGE SEAM (core review fixes))

Fixes from the 2026-12-08 review, built on `2026-12-08-review-core`. The
security and SPA findings are parallel branches and untouched here.

- **Frontmatter scalars (review 1).** `edit::frontmatter::yaml_scalar`
  writes plain only when a 1.1/1.2 screen passes (`Spending:`, `a:<tab>b`,
  `0x1F`, `1_000`, `1:20`, `y`/`n`/`on`, null-likes are never plain) and
  `key: <value>` loads back with yaml-rust2 as the same string; else
  single-quoted; else double-quoted with escapes (a line break stays on
  the line). The assistant's propose tool uses it too. The New report API
  folds a title onto one line; `report_file_name` writes `.MD`/`.Md` as
  `.md` (review 26).
- **Account rename (review 4, shared with Ledgeline).** Every declaration
  of the renamed account is renamed in place, a later duplicate (a
  `closed:` one) too; only a merge into a declared name removes one.
- **Assistant tags (review 8).** `set_account_tag` edits of one declared
  directive are gathered and written as one line edit (the later value
  wins per tag).
- **Track writers.** Commodity directives inside `comment … end comment`
  neither count nor take the new line (review 11). A simple or money
  entry whose note would read as a status or code (`! call mum`,
  `(5k) race`) is refused, as full entries were (review 13). Use as
  template checks the description too (`EntryAt::description`, the API's
  optional `note`; the SPA should send the entry's note) (review 14).
  `Logged::write` carries the bytes the write read and wrote and the
  revision it wrote; undo uses those, never a read of its own (review 15).
- **Announcements (review 17).** Duplicate and Track's Save as report call
  `folder.wrote` like New report.
- **CRLF (review 18).** `append_directives` writes the main journal's
  dominant line ending.
- **Rename/move (review 20–22).** A report that is a symlink is refused
  (rename the file it points to). A case-only rename that hits the same
  file on a case-insensitive disk goes through a temporary name. Raw HTML
  `src=`/`href=` values in quotes are rewritten; unquoted or entity-encoded
  ones are listed in `skipped`; HTML comments are left. A changed block's
  `[id]: data:…` image definition is dropped (`drop_dead_snapshots`).
- **PDF view (review 25).** An export holds a print pin
  (`Views::printing`) that only MBR's read sees (`Views::shown`); the
  user's pick is never set or restored. Not carried in the export link:
  MBR reads the page through the vault by path alone, so a link can't
  reach it; a live page reloaded during a print shows the document view.
- **Watch set (review 7).** `OpenFolder::outside_sources` is every
  pre-flight source (journals and includes) whose real path is outside
  the folder (a `../` include, a link's target), and `auto_snapshots::
  affected` compares real paths (`watch::real_path`).


<!-- MERGE SEAM (web review fixes) -->
### 2026-12-08 — code review: SPA and widget fixes (MERGE SEAM (web review fixes))

Built on `2026-12-08-review-web`; the server/writer and security findings
are parallel branches.

- **CRLF reports stay CRLF (5).** The source editor runs CodeMirror with
  `EditorState.lineSeparator` "\r\n" (in a compartment, so a new value
  brings its own ending) and hands back `sliceDoc()`; a CRLF text is
  normalised to all-CRLF first, since that separator splits on CRLF only.
  The textarea fallback re-applies CRLF on input
  (`components/editor/lineEnding.ts`).
- **Builder ⇄ source replies (6).** `BlockDraft` numbers `buildSource` and
  `inspect` calls (`#buildSeq`, `#inspectSeq`); a builder edit cancels a
  pending read and invalidates in-flight ones, a typed source invalidates
  in-flight builds, and only the latest reply lands.
- **Metrics cards (9).** Typed value, chosen chips and busy state are keyed
  by `cardKey` (journal|account), not the account.
- **IME (10).** `keys/ime.ts` `imeComposing()` (`isComposing`, or Safari's
  keyCode 229) ends every Enter-committing handler early while an IME
  composes: quick log (and its date), full entry, card value, Metrics
  filter, chooser, palette, browse drawer, sample/add-block/new-report/
  rename dialogs, journal checklist, builder filter, layout area name.
  Native `<form>` submits are left to the browser.
- **Expand sheet (12).** Renders are numbered; a reply lands only while the
  sheet still shows that block of that report; switching blocks clears the
  old result; `y` uses the expanded block only while the sheet is open
  (nothing while it renders), else the focused block.
- **Edit as text (16).** Asks the server to compact the canvas there and
  then; a failure on a changed canvas stays on the canvas with the error;
  on an unchanged one it falls back to the file's template. The button is
  disabled while it waits.
- **Stale-page reload without sessionStorage (27).** Falls back to a
  module-level memory: at most one reload per mismatch per page. It
  doesn't outlive the reload itself, so a permanent mismatch with storage
  blocked can still reload once per load (open question: `history.state`
  or `window.name` would survive the reload).
- **Leftover requests (28).** `editAfterLoad` is the created report's path
  (only that load opens the editor). A pending block focus belongs to its
  report, is dropped when another report is selected, and expires after
  10 s.
- **Expand marks (29).** A mark the protocol can't use is dropped and the
  expand kept; series, x and value may each be 1000 characters.


<!-- MERGE SEAM (decisions) -->
### 2026-12-09 — owner decisions from the review (MERGE SEAM (decisions))

Built on `2026-12-09-decisions`.

- **1. Args files are never auto-deleted.** `store::save` (and so block
  delete) reports args files it stopped using that nothing in the folder
  names (`Saved::args_unused`, the answer's `unused`); it deletes nothing.
  The SPA keeps a notice per file, "x.args is no longer used", with
  **Delete** (`POST /api/editor/args/delete`, `store::remove_unused_args`:
  an `.args` path inside the folder, then `unused_args_file`'s checks again
  — regular file, no link, complete scan, named by nothing — else `409` with
  the reason) and × (keep). Not modal, not timed out; its buttons are in the
  Tab order (`UnusedArgs.svelte`). The `argsRemoved`/`argsKept` fields are
  gone.
- **2. Saves after changes on disk.** Server: `edit::rebase` —
  `differs_only_in_snapshots` (snapshot regions, the images region and
  frontmatter `modified:`, which the snapshot writer sets too) and
  `rebase_text` (a whole-text draft keeps the user's text and takes the
  current regions/images/`modified:` wherever the draft left the old ones
  exactly; a region the current file added goes after its block's fence).
  The client sends only the revision token, so the server remembers the
  texts it handed the editors (`app/served.rs`: report GET, layout GET,
  each write; 32 texts / 32 MB, memory only). `editor::opened` lets a stale
  token through when the remembered text and the current one differ only
  in snapshots; block saves, adds, deletes, moves, journal/rename routes and
  the layout save then edit the current text (block by id); the source view
  uses `rebase_text`. SPA: a real `409` is a `ConflictError` (`lib/api.ts`);
  `editor/rebase.ts` `saveRebasing` re-reads and saves once more when the
  block (by id, same body; a new block: its anchor), the whole text (source
  view) or the template/gap/sections (layout) is as the draft found it, else
  `SaveConflict.svelte`: "Reload (lose my edits)" and "Copy my text"
  (focused on mount). Reload of a block whose body (so id) changed finds it
  by its ordinal.
- **3.** `markTemplate` sends `note: entry.note` (UseTemplateDialog).
- **4.** CLI `log` (and `--declare-commodity`) prints
  `note: wrote to <real file>, outside <folder>` on stderr when the file
  written is outside the folder (`../` include or a link out); the write is
  unchanged.
- **5. Rename merges (shared with Ledgeline).** `redeclare` takes
  `Followers` (the indented comment lines under each directive, read from
  the files: the parse keeps neither them nor their tags, though hledger 2
  reads tags there) and, for a merge into a declared name, adds
  `DeclarationChange::Enrich` on the target's (first) directive line: the
  tags it lacks (incl. aliases; `type:` compared by type, so `X` and
  `Expense` agree), then the old comment's free text. A tag with a
  different value is a conflict (`RenameError::Invalid`, the assistant's
  bulk rename errs the same); a declaration with `alias` subdirective lines
  is refused (the editor can't delete those lines); text that would push
  the line past 480 characters is `dropped`. The wire adds `carriedTags`
  and `droppedComments`; the shared RenameDialog lists them.
- **6.** The widget's reload marker falls back to `window.name`
  (`windowNameMemory`: JSON behind `lr-stale:` on its own line after any
  existing name; removed when empty) when sessionStorage is missing or
  throws (probed), so a permanent mismatch reloads once. MBR 0.9's
  templates and Reporter's frame don't use `window.name`.

**e2e specs written, not run:** `editor.e2e.ts` "a block that stops using
an args file keeps it and offers Delete…" (updated), "a block save still
works after an auto snapshot and an outside edit…", "a block changed on
disk while it was edited: Copy my text, then Reload…", "E: a source save
after an auto snapshot keeps the user's text…" (each writes its own report
and journal under the editor copy).

**Found, not changed:** ledgeline-core's parse keeps an `account`
directive's comment and tags from its own line only; hledger 2 also reads
tags on the indented comment lines under it (verified: `hledger tags`).
