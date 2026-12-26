# MBR changes for Ledgeline Reporter

Hand-off for the MBR repo. These ship in **one MBR release**, and then Reporter
bumps its pins. Every item is generic markdown or hosting behaviour, and none
makes MBR run hledger or Ledgeline. MD4 was dropped.

MBR may run Ledgeline in one case, outside this list: when the reader asks,
its app window runs `ledgeline-reporter embed` on the open report to refresh
its snapshots. See [Updating a report from MBR](#updating-a-report-from-mbr).

Baseline: MBR 0.8.1. Ledgeline pins `=0.8.0`; bump together with wry and tao.

| Item | Needed? | Change |
| ---- | ------- | ------ |
| MD1  | yes     | Grid layout from frontmatter |
| MD2  | yes     | Host-claimed fence languages; hljs skips them |
| MD3  | yes     | Collapsed fences on `type: report` |
| MD3b | yes     | Collapsed comment-delimited regions (snapshot data tables) |
| MD5  | yes     | `.mbr/user.css` can override host theme vars |
| MD7  | yes     | `LiveServer` keeps host customisations; rebuild on theme change |
| MD8  | defence in depth | Turn off per-note `template:` by note type |
| MD9  | yes     | Host switch to turn off MBR's page-level shortcuts |
| MD6  | nice    | Default page template by `type` (old M12) |
| MD4  | **dropped** | Snapshot stripping is done by a host vault wrapper |

## MD1 — grid layout

- Frontmatter `grid-template` (and optional `grid-gap`) on any note gives
  `<main class="mbr-grid" style="grid-template: …">`.
- Validate the value against grid-template grammar: strings, idents, `/`,
  lengths, `fr`, `repeat()`, `minmax()`. Reject `;`, `url(`, braces, `\` and
  `!`.
- Sections become grid items. Named areas go to sections in order of the
  area's first appearance in the template. `--- {area=x}` overrides.
- Below a container width, a single column in source order.
- Print and PDF: one column, sections as page-break hints.

## MD2 — host-claimed fence languages

- `ServerConfig.claimed_languages: Vec<String>` (and `.mbr/config.toml`).
- Claimed fences render as `<pre data-mbr-claimed="LANG"><code
  class="language-LANG">`.
- `mbr-hljs` skips claimed blocks. Today `(language|lang)-(\w+)`
  (`mbr-hljs.ts:136`) turns `language-ledgeline-report` into a jsDelivr fetch
  for `ledgeline`.

## MD3 — collapsed fences

- Config: a list of `{ language, note_types }`. Default
  `ledgeline-report` on `report`.
- A matching fence renders inside `<details class="mbr-fence-collapsed">
  <summary>Show query</summary>…</details>`.
- Content after the fence (the snapshot table and image) stays visible.
- Hosts that replace the fence (Reporter's widget) see the same `<pre>` inside
  the `<details>`.

## MD3b — collapsed data regions

- Reporter wraps a snapshot's table in `<!-- ledgeline-report:data -->` …
  `<!-- /ledgeline-report:data -->` only when the block also has a chart.
- In configured note types (default `report`), MBR renders the region inside
  `<details class="mbr-region-collapsed"><summary>Show data</summary>`,
  closed. Closed regions don't print, so PDF exports show the chart only.
- Generic config: `collapsed_regions` with `start`, `end`, `summary`,
  `note_types`. Unmatched, nested or unterminated markers render as today.

## MD5 — user CSS beats host theme vars

- Today `{{ host_head() }}` is emitted after `<link id="mbr-user-css">`
  (`_head.html:9` vs `:65`), and every variable is `!important`
  (`host_head.rs:128`). So `.mbr/user.css` can't override a host theme.
- Change: emit the host theme `<style>` **before** the user.css link. Keep
  `extra_head_html` last.
- Document that user.css needs `!important` to beat a host variable (same
  specificity and importance, the later rule wins).

## MD7 — LiveServer with host customisation

- `LiveServer::init` and `swap` build `ServerConfig::from(&config)`
  (`live.rs:116`, `:260-263`). They drop `extra_head_html`, `theme_vars` and
  `embedded`, and `Server::reinit` is `pub(crate)` (`server.rs:2525`).
- Add `LiveServer::init_with(config, gui, read_config, customize)`, where
  `customize: Arc<dyn Fn(ServerConfig) -> ServerConfig + Send + Sync>`. Apply
  it in both `init` and `swap`.
- Add `LiveServer::rebuild()`: re-run `customize`, `Server::reinit`, then
  broadcast `Reloaded` (keeps the port, live-reload channels and index). Used
  on theme change.
- Fallback if MD7 slips: set `theme_vars` once, and link a host stylesheet
  from `extra_head_html` that the widget swaps on theme change.

## MD8 — per-note templates off by note type

- A per-note `template:` can load repo JavaScript
  (`<script src="/reports/evil.js">`). Reporter's CSP already limits scripts to
  `/.mbr/` and `/.ledgeline-reporter/`.
- Add config to ignore `template:` (or allow only `.mbr/` templates) for given
  note types, so the template can't load scripts even if the CSP changes.

## MD9 — host turns off page-level shortcuts

- Reporter wants every key in a report frame. MBR binds
  single keys on the page (`/`, `e`, `f`, `r`, `t`, `c`, `-`, `=`, `d`,
  `j`/`k`, `g g`, `H`/`L`, `[`/`]`).
- Add `ServerConfig.page_shortcuts: bool` (default `true`). When `false`,
  MBR's document-level key handler does nothing. Keys inside MBR panels the
  host opens, and Reveal's own slide keys, keep working.
- Expose the reading actions (scroll by line or page, top, bottom) as small
  functions on `window.mbr`, so the host can call them for the keys it keeps.
- Fallback until this ships: the host's capture-phase `window` listener in
  `extra_head_html` runs before MBR's handlers and claims keys with
  `stopImmediatePropagation`.

## MD6 — default page template by `type`

The old M12 item: `[page_templates] report = "…"`, so `type: report` gets a
report template without a `template:` key. Not required.

## Updating a report from MBR

MBR should run `ledgeline-reporter embed --json <absolute path>`, only on
request. The JSON and the exit codes are in `docs/reporter/cli.md`; keys and
codes are only ever added.

- **Success is exit 0 or 3.** Reload when `status` is `updated` (with image
  files, the images can change while the note's text doesn't). 3 means a block
  failed: show each block's `error`.
- **Exit 4 is worth one more try**: the note changed while the blocks ran, and
  its text was left alone. With image files, `images` may list new ones.
- **Any other code is a failure.** Show the report's `error`, or the top-level
  one. Reload if `written` is true all the same: removing old images can fail
  after the note is written.
- **`outside`** lists ledger files read from outside the folder. An updated
  note may hold their data.
- **`--inside-only`** refuses those files. Anything that can be asked over the
  network (`mbr -s`) needs it, with `--root` set to the served folder:
  otherwise the folder is worked out from where the note really is, which a
  link can put elsewhere. Don't send its error text to clients, since it can
  name real paths. It checks each file before hledger opens it, so it doesn't
  protect a folder that someone else can change while it runs.
- **Reporter 0.5.0 has neither option** and exits 2 with a usage message. It
  answers 1 both for a failed run and for an update with failed blocks, which
  only its `<path>: updated (…)` line tells apart.

## Not needed

- **Source-transform hook (old MD4).** Reporter wraps MBR's vault
  (`ServerConfig.embedded`) and strips snapshot regions on read. It must then
  keep MBR's edit and tasks features off and refuse MBR writes to report files.
- **CSP hashes.** MBR emits no inline scripts.
- **A base path.** Reporter mounts its SPA under `/app`, as Invoicer does.
