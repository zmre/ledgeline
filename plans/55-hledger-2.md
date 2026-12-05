# 55 — hledger 2: read books as hledger 2 does, ship 2.0

Plan, 2026-12-02; revised 2026-12-04. WP0+WP1 shipped in #155 (on `main`).
Status: **decisions made (§0); WP2–WP8 not started.** Integration branch
`2026-12-04-hledger2`; one release, **0.5.0**.

## 0. Revision 2026-12-04 — decisions

The two-release slicing (0.5 then 0.6) is dropped. Everything from WP2 to WP8
ships together as 0.5.0. Where this section disagrees with §§1–9 (written
2026-12-02), this section wins. §§5–7 are rewritten to match it.

| #   | Decision                                                                                                                                                                                                                                                                                          |
| --- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | **There is no per-book dialect. Every book is read the way hledger 2.0 reads it.** Plain books read identically in both versions (§3.4). Books with `{…}` show hledger 2 numbers. A one-time notice on those books says that hledger 1.x reads them differently. The engines have one path.                     |
| D2  | **Reversed 2026-12-04 after WP7a: Ledgeline stays on macOS 14.** The DMG bundles **our own from-source hledger 2.0 build** (`hledger2`, de-nixed by `bundledHledger`), which is minos 14.0 and gives byte-identical output to the release binary. hledger's own release binary (minos 26) is not used on mac. Before 0.5.0, smoke-test the DMG on a real macOS 14 machine. |
| D3  | **Bundle 2.0 on every platform in 0.5.0.** Mac uses our build. Windows uses hledger's release zip, pinned at 2.0 in ci.yml/release.yml. The dev shell's `hledger` is our 2.0 build **now**, with `hledger1` = nixpkgs 1.52.4 for the dual-version checks and `hledger2` = 2.0. The baked `LEDGELINE_HLEDGER_PATH` and the nix tests use 2.0 too. |
| D4  | **Native lot tracking ships in 0.5.0** (WP5). The release waits for it. Parity is measured against hledger's `examples/lots/` corpus and our own fixtures.                                                                                                                                         |
| D5  | Done in WP1: imports use `--layout=hledger1`. With no dialect it applies to every book. This minimises churn in users' files.                                                                                                                                                                  |
| D6  | Keep `/version` "1.52" and `ptype`. Add `preal` alongside `ptype`. Fill `acostbasis` from the model.                                                                                                                                                                                          |
| D7  | A comment block directly above a transaction belongs to it, as in hledger 2. Delete and move carry it along.                                                                                                                                                                                  |
| D8  | Done in WP1.                                                                                                                                                                                                                                                                                   |
| D9  | **Writers use the simplest syntax that holds all the information they have.** The rules are in §5.1. Users can add and edit lot details in the UI, for example adding lots to an opening balance. When they do, the entry moves to the richer syntax.                                                                                  |
| D10 | **hledger 1.x stays supported for subprocess work** (`MIN_HLEDGER` 1.40). If the configured hledger is 1.x and the book uses lots, show a diagnostic that suggests the bundled 2.0. Imports keep working.                                                                                             |
| D11 | **The timedot fixes are in.** `mo`/`y` units are fixed and durations are exact, matching 2.0. The 1.52 emulation in `time/timedot.rs` goes.                                                                                                                                                 |
| D12 | **18-decimal amounts are out of scope.** `MAX_PARSE_PLACES` stays at 10, and `crypto.journal` stays a known divergence.                                                                                                                                                                       |
| D13 | **Build on an integration branch.** WP PRs merge into `2026-12-04-hledger2`. `main` stays releasable for 0.4.x. A single merge to `main` comes before tagging 0.5.0.                                                                                                                          |

## Summary

hledger 2.0 was released on 2026-12-01 (tag `2.0`, GitHub release
2026-12-02 01:23 UTC). nixpkgs has no bump yet: `hackage-packages.nix` is
still at 1.52.4 on both `master` and `haskell-updates`, and no PR is open.
The project also moved from `simonmichael/hledger` to `hledgerorg/hledger`.
Old URLs still redirect.

Most of Ledgeline runs no hledger. Reports, holdings, prices, budgets,
forecasts, auto postings and assertions are computed natively in
`ledgeline-core`, and goldens pin them to hledger 1.52. hledger runs only for
CSV imports, rules previews, bank-sync previews and the AI assistant's tools.
That splits the work in two:

1. **The subprocess surface is small and mostly fine.** The full opt-in
   `just hledger-checks` suite was run against the real 2.0 binary
   (§3.3). The regressions it found have four causes: CSV source positions,
   `register` hiding zero rows, the `help` reorganisation, and how a CSV
   rules `if` block reads a `;` line. Each fix is small. A few more breaks
   sit where no test looks (§4.1).
2. **Our own parser and engines speak 1.52.** That is the real work. A book
   that uses hledger 2's new syntax (dated or labelled lots, amount
   expressions, `_` digit groups, `assert`, `apply year`) **does not open in
   Ledgeline at all**: the parser hard-fails the whole journal. A book that
   uses lots in 2.0's way opens, but it **shows different numbers** from
   hledger 2. 2.0 infers gain postings and selects lots; our holdings engine
   uses average cost and never infers a gain.

The good news for backwards compatibility: **a 1.52 book without `{…}` lot
annotations reads the same in both versions.** That was checked
empirically. Every balance-sheet, income-statement, cash-flow, net-worth and
budget golden regenerated under 2.0 is byte-identical, and a plain
`@`-cost investment book gives identical balances. The two dialects only
disagree on books that use `{…}`, and on syntax 1.52 rejected anyway.

The 2026-12-02 draft proposed a per-book "dialect". The 2026-12-04 revision
(§0) drops it: every book is read the way hledger 2 reads it, and writers use
the simplest syntax that holds their information. The parser accepts
everything 2.0 accepts, so no book refuses to open. WP0+WP1 shipped in a 0.4.x
patch. Everything else ships together in 0.5.0, along with the bundled 2.0.

## 1. The ask

> hledger 2 was just announced. it isn't in nixpkgs yet, but i think we need
> to plan for the changes. i want full backwards compatibility with hledger
> 1.5, but we need to support any new syntax like whatever is happening with
> stock lots. do a full analysis and write up a plan for what we need to do
> to 1) support books that use hledger 2 and ultimately move ourselves to
> using hledger 2. study breaking changes and determine if they impact us.

"hledger 1.5" is read as **the 1.5x line, i.e. 1.52**, the version every
golden is pinned to. The import floor stays `MIN_HLEDGER = 1.40`
(`crates/ledgeline-server/src/hledger.rs:150`). Nothing here raises it.

Standing constraints that shape the design:
- The engine owns logic (plan 26).
- iOS runs no hledger, so anything a book needs must be native.
- Accounting practices are settings, never hard-coded.
- Settings are TOML.
- Never read real journals: all evidence below comes from repo fixtures and
  invented snippets.

## 2. How this was analysed

| Source                                   | What it gave                                                           |
| ---------------------------------------- | ---------------------------------------------------------------------- |
| 2.0 release notes (GitHub release body)  | Full changelog since 1.52.4, including the "Breaking changes" list     |
| hledger CHANGES.md, hledger-lib, manual  | JSON type diff (`Types.hs`/`Json.hs` 1.52.4 vs 2.0), lot grammar       |
| `hledger.org/upgrading.html`             | The upstream hledger-1-compatibility advice                            |
| The **real 2.0 binary** (mac-arm64)      | Every experiment below, run side by side with the dev shell's 1.52.4   |
| Scratch copy of the repo (`git archive`) | Every golden generator and `just hledger-checks` rerun under 2.0       |
| Code inventory of this repo              | Every subprocess call, JSON reader, parser path and writer             |
| Parser probe (`examples/probe2.rs`)      | Which 2.0 constructs `ledgeline_core::parse_journal` accepts           |

The scratch copy and probe live outside the repo (`/tmp/hl2-repo2`), and none
of this branch's files were changed apart from this plan. Version strings, for
the record:

```
hledger 1.52.4, mac-aarch64
hledger 2.0-g30d558d27-20261201, mac-aarch64
```

`Version::parse` (`hledger.rs:264`) already reads the second as 2.0. Its doc
comment even anticipated `hledger 2`.

## 3. What hledger 2 changes, and what we measured

### 3.1 Breaking changes, by whether they touch us

From the release notes' "Breaking changes" section. **Hits** are confirmed by
a test or an experiment. **Latent** means the change can reach us on some
code path that no test exercises. **No** means we never use the feature.

| 2.0 breaking change                                                                 | Us?        | Where / evidence                                                                                                  |
| ----------------------------------------------------------------------------------- | ---------- | ----------------------------------------------------------------------------------------------------------------- |
| `{COST}` annotations are now interpreted: lots, inferred gains, validation          | **Hits**   | Same journal: 1.52 `bal` vs 2.0 `bal` differ completely (§3.4). Parser and holdings engine assume 1.52.          |
| Sales with `{}` and no gain posting get an inferred `revenues:gain` posting         | **Hits**   | Native totals lack the posting, so income statements disagree with hledger 2                                      |
| `-I` now also means `--ignore-lots` (and disables assert rules)                     | Latent     | We pass `--ignore-assertions` (good). `gen-golden.sh` uses `-I`. Lint must forbid `-I` everywhere.                |
| JSON: posting `ptype` → `preal`, value `RegularPosting` → `RealPosting`             | Latent     | We never read `ptype` from hledger; `wire.rs` *emits* it in our 1.52-shaped API (D6)                              |
| `print` aligns amounts at col 53; `--layout=hledger1` restores (2.0-only flag)      | **Hits**   | Import dry-run text is appended verbatim to journals (`import_api.rs:1846`): new style lands in user files       |
| Comment lines directly above a txn now belong to it (`tprecedingcomment`)           | Latent     | Our parser keeps them as separate lines. It matters for delete/move semantics, not totals                         |
| `register` hides zero-amount postings unless `-E`                                   | **Hits**   | `projection_files.rs:1228` (`$0` asset-row contribution vanishes); `reg-usd.csv` golden loses 5 rows             |
| CSV/HTML: print's debit column now before credit; aregister "change" → "amount"    | **Hits**   | `export/csv.rs` is byte-compatible with 1.52's order on purpose (doc already notes 1.99.4 swapped)               |
| Repeated `commodity` directive merges; with several `-f`, last file's style wins    | Latent     | `parse.rs` commodity handling; style choice over `include`d files                                                 |
| Inferred amounts no longer affect display/balancing precision                       | Latent     | All bs/is/cf/budget goldens identical under 2.0; may still show in edge corpus cases                              |
| `alias` applied before `apply account`; `apply year` scoped                         | Latent     | We reject `apply` entirely today (`UnsupportedDirective`)                                                         |
| CSV rules: last repeated setting wins; `*` not a comment; one `source` max          | **Hits**   | `rules.rs` follows 1.52's `RulesReader.hs`; `mixed.csv.rules` now fails (§3.3)                                     |
| CSV rules `source`/`archive` default to a `data/` dir next to the journal           | No         | We pass the CSV path explicitly; we don't use `archive`                                                           |
| decimal-mark mismatches, `1.2.34`, empty account parts, `(A) 10` are now errors     | Latent     | Books we write never contain these; user books might (shown as diagnostics, §5)                                  |
| Ledger `assert EXPR` and unmatched `end apply year` are errors                      | No         | We reject both already                                                                                            |
| `help` reorganised: bare `help` prints a quick-reference card                       | **Hits**   | AI manual loader runs `help --pager=n --color=n` and splits on `HLEDGER(1)`/`PART` (`ai/docs.rs:108`)            |
| `hledger test` → `--test`; `demo`, `commands` removed; `--tldr` → `--examples`       | **Hits**   | AI `hledger_usage` command list pinned to 1.52 built-ins (`ai/tools/help.rs:166`); new `holdings`, `tx` missing   |
| `roi` failure → "error" cell, exit 0; `--pnl` omitted selects nothing              | Latent     | AI tool allows `roi`; output is clipped text, so it only changes what the model reads                             |
| `accounts`/`payees` respect `date:`/`desc:`; `find:`/`change:`/`balance:` reserved | Latent     | AI tools pass user query terms through, so an account literally named `change:…` needs `acct:`                     |
| Config files can't select the command                                               | No         | Every call passes `--no-conf`; we parse `hledger.conf` ourselves                                                  |
| mac-arm64 release binary `minos 26.0` (was 14.0). **Not in the release notes**       | **Hits**   | The DMG bundles it; Ledgeline's own binary is `minos 14.0` (D2)                                                   |

Not breaking, but they matter for parity:
- Timedot `mo`/`y` units are fixed (they were 7× too large).
- Timedot and timeclock are no longer rounded to 0.01 h.

`time/timedot.rs` deliberately emulates both 1.52 quirks.

### 3.2 New syntax, and whether our parser accepts it

Probe results: `ledgeline_core::parse::parse_journal` on each snippet. Any ERR
is fatal: **the whole journal refuses to open**, not just the line.

| 2.0 construct                                        | Example                                         | Our parser                       |
| ---------------------------------------------------- | ----------------------------------------------- | -------------------------------- |
| Lot, 1.x form                                        | `10 AAPL {$50}`                                 | OK (becomes `@@ $500`, lossy)    |
| Lot with date                                        | `10 AAPL {2026-01-15, $50}`                     | **ERR** malformed amount         |
| Lot with date and label                              | `10 AAPL {2026-01-15, "L1", $50}`               | **ERR** malformed amount         |
| Empty lot selector on a sale                         | `-5 AAPL {} @ $70`                              | OK (but no gain inferred)        |
| Ledger lot note / fixed price                        | `{$50} [2026-01-15] (lot1)`, `{=$50}`           | **ERR** both                     |
| Lot subaccount                                       | `assets:broker:{2026-01-15, $50}`               | OK (an ordinary account name)    |
| `lots:` tag on a commodity/account                   | `commodity AAPL ; lots: FIFO`                   | OK (tag ignored)                 |
| Amount expressions                                   | `$50.20 + $16.54`, `($92.00 + $15.00) / 3`      | **ERR** both                     |
| `_` and `'` digit groups                             | `1_000.00 EUR`, `1'000.00 CHF`                  | **ERR** both                     |
| Commodity alias tag                                  | `commodity USD 1.00 ; alias: $, alias: US$`     | OK, but `$` and `USD` stay apart |
| Account alias tag / subdirective                     | `account a:b ; alias: x` / indented `alias x`   | tag OK (ignored); sub **ERR**    |
| `assert` directive                                   | `assert none daily  type:A balance:<0`          | **ERR** unsupported directive    |
| `apply year` … `end apply year`                      | `apply year 2025`                               | **ERR** unsupported directive    |
| `include` of CSV / rules files                       | `include data.csv`                              | **ERR** (tries to read journal)  |
| Preceding comment                                    | `; note` above a txn                            | OK (kept as a separate line)     |
| Gain account type                                    | `account revenues:gain ; type: G`               | OK (`G` not understood)          |
| Sale balanced at basis with explicit gain            | `-5 AAPL {$50} @ $70` + cash + `revenues:gain`  | OK (1.52 rejects it; 2.0 accepts)|

The writers are worse than the parser. `edit.rs::render_amount` (`:5484`)
only knows `@`/`@@`. Any full-transaction or posting replace turns
`10 AAPL {$50}` into `10 AAPL @@ $500.00` and drops the `[DATE]`. The
round-trip guard `costs_equivalent` (`:6059`) cannot see the difference. Under
2.0 that edit changes the entry's meaning: an acquisition becomes a plain
conversion. It is a latent data-damage bug **today**, for anyone already
writing Ledger-style lots.

### 3.3 The opt-in hledger suites under 2.0

`just hledger-checks` was run in a scratch copy with 2.0 first on `PATH` and
`LEDGELINE_HLEDGER` pointing at it, then rerun under 1.52 on the same copy.
Suites that fail under **both** versions are pre-existing failures in that
copy, not 2.0 findings. Some of them are the "2 sync tests already failing"
noted when auto-sort landed.

| Suite (env flag)                           | 1.52.4                 | 2.0                    | New with 2.0 → cause                                                 |
| ------------------------------------------ | ---------------------- | ---------------------- | -------------------------------------------------------------------- |
| RENDER `rules_hledger_render`              | pass                   | 1 fail                 | `;` line after `if` is now a comment, so "if with no matchers"       |
| CONVERT, MATCH, GENERATE, SHARE, REIMPORT  | pass                   | pass                   | —                                                                    |
| GROUPED_CSV, SORT, LAYOUT                  | pass                   | pass                   | —                                                                    |
| IMPORT `import_endpoints`                  | 1 fail (back-dated)    | 3 fail                 | 2 new: CSV `tsourcepos.sourceLine` semantics changed (below)         |
| IMPORT `import_cli`, `qif`, `review_rules` | pass                   | pass                   | —                                                                    |
| SYNC `sync_endpoints`                      | 2 fail                 | 2 fail                 | none new                                                             |
| QBJOURNAL, CONF, NEW_LEDGER, AUTO          | pass                   | pass                   | —                                                                    |
| PROJECTION `projection_files`              | 3 fail                 | 4 fail                 | 1 new: `register` hides the `$0` contribution (needs `-E`)           |
| PROJECTION lib `every_period_form…`        | pass                   | pass                   | —                                                                    |
| EXPORT `export_csv`                        | fail                   | fail                   | none new (2.0 additionally swaps debit/credit)                       |

The CSV source-position change, on `fixtures/import/match/checking.csv`
(first four records):

```
1.52  sourceLine: 1, 2, 3, 4      (record number)
2.0   sourceLine: 2, 3, 4, 5      (physical line; the header is line 1)
```

`import_review::align_records` (`import_review.rs:514-582`) maps rows back to
CSV records through that number. Under 2.0 every row misaligns, so the
review screen shows `"aligned": false` and no raw records.

The pre-existing failures in the scratch copy are worth their own look, but
they are out of scope here. They also reproduce on 1.52 there, so check them
on a real worktree before blaming anything.

### 3.4 Golden diffs under 2.0

Every generator was rerun under 2.0 and diffed:

| Generator / goldens                               | Under 2.0                                                                               |
| ------------------------------------------------- | --------------------------------------------------------------------------------------- |
| `gen-golden.sh`: bs, is, cf, net worth JSON       | **Byte-identical** (only `HLEDGER_VERSION` changes)                                     |
| `gen-budget-golden.sh`: 12 budget goldens         | **Byte-identical**                                                                      |
| `gen-golden.sh`: `reg -H -O csv` running balances | `reg-usd.csv` loses 5 zero-amount rows (needs `-E` to keep 1.52's shape)                |
| `gen-corpus.sh`: 40 `print -O json`               | Every file: `ptype` → `preal`; `tprecedingcomment` now holds the comment above          |
| `gen-corpus.sh`: error fixtures                   | **Aborts**: `errors/amount-underscore-groups.journal` is now *valid*                    |
| `gen-match-golden.sh`                             | Same `ptype`/`preal` change; `tsourcepos` lines shift by one                            |
| `snapshot-api.sh` (hledger-web)                   | `transactions` (`preal`); `/commodities` adds an unexplained `AUTO`; `/version` "2.0"   |
| `fixtures/time/capture.sh`                        | `bal` CSVs identical; `print` gains 2.0 layout and exact durations (`3.50833333h`)      |
| `check-rules-fixtures.sh`                         | `fixtures/rules/advanced/mixed.csv.rules:39` rejected                                   |
| `hledger check` on all 184 fixture journals       | 162 pass both, 21 fail both (error fixtures), 1 flips: the underscore fixture           |

The `AUTO` commodity from hledger-web is unexplained. The CLI's `commodities`
doesn't list it, so treat it as a verify-later item, not a finding.

Side note, not a 2.0 issue: the committed `fixtures/corpus/*.print.json`
and `fixtures/api/v1.52/*.json` contain absolute `/Users/…` paths in
`sourceName`. `gen-match-golden.sh` strips the prefix; the other two
generators don't. Worth fixing when the goldens are regenerated (WP0).

### 3.5 What a lot book looks like in each version

The same file, `commodity AAPL ; lots: FIFO`, two buys, one sale of 12:

```
1.52 bal                               2.0 bal
         3 AAPL  assets:broker                   3 AAPL  assets:broker
     $1,240.00                               $-260.00  assets:broker:cash
       -10 AAPL  assets:broker:cash          $-220.00  revenues:gain
```

1.52 ignores `{$150}`, so the elided cash leg absorbs `-10 AAPL`. That is
nonsense, but it is what 1.52 computes. 2.0 selects lots FIFO and infers a
$220 gain. `print` under 2.0 rewrites the entries explicitly, and its JSON
carries the classification as hidden tags:

```
2026-03-15 Sell some
    assets:broker                                -12 AAPL {} @ $170.00
    assets:broker:cash                        $2,040.00
    revenues:gain                              $-220.00
```

```
ptags: [["_ptype","dispose"],["lots","FIFO"]]                  (the sale leg)
ptags: [["_generated-posting",""],["_ptype","gain"]]           (the gain leg)
acostbasis: {cbCost: {…$150…}, cbDate: null, cbLabel: null}    (already present, null, in 1.52 JSON)
```

`bal -I` under 2.0 turns lots off: the gain posting disappears and the
report no longer balances. So **`-I` is a trap**. Its long form
`--ignore-assertions` exists in both versions and doesn't touch lots.

## 4. Impact, by area

### 4.1 Runtime hledger subprocess (desktop only)

The surface is small, and it's what users with hledger 2 installed hit today.
Bundled desktop builds resolve the sibling 1.52.4 at step 4, but **prefs
(step 1), `LEDGELINE_HLEDGER` (step 2) and `$PATH` on Linux/nix all reach a
user's own hledger 2.**

| Call (file)                                       | Breaks under 2.0?                                                             | Fix                                                                            |
| ------------------------------------------------- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| `import --dry-run`, text appended (`import_api`)  | Layout (col 53); preceding comments; lot books get `{}` + generated gains     | Pass `--layout=hledger1` when ≥2; strip `generated-posting` legs (verify)       |
| `print -O json` → `align_records`                 | **Yes**: `sourceLine` is now the physical line                                | Version-aware offset, or align on (date, description, amount) content          |
| `print -O json` → `matching`, `sample_from_json`  | No (keys unchanged)                                                           | Accept `preal` or `ptype` if ever read                                         |
| `balance --flat --no-total -O csv` (`verify_balance`) | No change seen; `rsplit_once(',')` already fragile                       | Parse the CSV properly while here                                              |
| `check` (assertion verify, AI proposals)          | Assert rules and lot checks now run too, so new failures are *real* errors    | Surface the message (already shown verbatim)                                   |
| AI `hledger` tool, `totals`, `compare_report`     | JSON shapes unchanged; `register` hides zero rows; new/removed commands       | Add `-E` to `register` where zeros matter; per-version command lists           |
| AI `hledger_usage`, manual loader (`ai/docs.rs`)  | **Yes**: `help` is now a quick-ref card                                       | Find 2.0's full-manual invocation (`help manual …`), gate on version           |
| `--version` probe                                 | No                                                                            | —                                                                              |
| Sync `print` diffing (`sync/link.rs`)             | Text layout differs, but both sides come from the same binary                 | None, as long as both calls use one binary                                     |

### 4.2 Our parser and model

- Accept every 2.0 construct in §3.2 (D1 decides what the stricter 2.0
  *errors* do).
- Give `Amount` a real lot annotation: date, label, cost, and the
  unit/total/empty form. It must be preserved as written and must not
  become a cost.
- Parse `assert` rules and keep them. Parse `apply year`/`end apply year`
  and `apply account`, plus account alias subdirectives and tags.
- Accept the new number forms and amount expressions. The expression result
  is rounded to the entry's places for `*` and `/`, and costs stay exact.
- Commodity aliases canonicalise amounts, so `$100` and `100 USD` become one
  commodity and balance each other. Display keeps what was written.
- Preceding comments attach to the transaction in the model, so delete and
  move carry them along (D7).
- `include FILE.csv` / `.rules`: convert natively through the existing rules
  engine if it is complete enough. Otherwise show a clear "this book includes
  CSV; open it in hledger 2 or import it" diagnostic instead of a parse
  failure.

### 4.3 Writers

- `render_amount` and friends emit lot annotations exactly as parsed.
- The round-trip guard compares lots.
- Surgical edits already keep bytes, so only re-renders need work.
- New lots use the minimal syntax (§5.1, D9). We never emit expressions,
  `_` groups or `assert` unless the user wrote them.
- Imports use the hledger 1 layout (D5, done).

### 4.4 Engines (native semantics)

| Engine                     | 1.52 (superseded by D1)                                    | 2.0 (what we implement)                                                                                 |
| -------------------------- | --------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| Transaction balancing      | `{}` ignored; `@` balances                          | Disposals balance at basis, plus one gain posting (inferred if absent)                                  |
| Totals / reports           | As today                                            | Include inferred gain postings, marked *generated* like auto postings; lot subaccounts rolled up        |
| Holdings                   | Average cost per symbol (today)                     | Per-lot basis; FIFO/LIFO/HIFO/AVERAGE(+ALL) from `lots:` tags; realised vs unrealised gain; `NONE`     |
| `-B` / cost valuation      | Transacted cost                                     | Cost basis of units still held (`--value=cost`); old behaviour is `--value=transacted`                  |
| Checks / diagnostics       | Balance assertions                                  | Plus `lots` check (sale from a missing lot, `{}` ≠ `@` on buy) and assert rules                         |
| Timedot                    | `mo`/`y` ×7 bug, 0.01 h rounding notes              | Fixed units, exact durations                                                                            |
| Commodity directives       | Last declaration replaces                           | Declarations merge; across `-f` files the last style wins                                               |
| CSV export                 | Credit before debit (1.52 order)                    | Debit before credit                                                                                      |

Plain `@` books give identical numbers in both columns, which is what makes
"full backwards compatibility" achievable without forking every engine.

### 4.5 Packaging

| Pin                                                     | Today                                              | Change                                                          |
| ------------------------------------------------------- | -------------------------------------------------- | --------------------------------------------------------------- |
| `flake.nix:714` `bundledHledgerVersion` + hash          | 1.52.4, `simonmichael/hledger` URL                 | 2.0, `hledgerorg/hledger` URL, new hash (D2/D3)                 |
| `release.yml:591`, `ci.yml:545` Windows `HLEDGER_VERSION` | 1.52.4 + SHA                                     | 2.0 + SHA; `scripts/release.sh:156` keeps them in lockstep      |
| `pkgs.hledger` (dev shell, baked path, nix tests)       | nixpkgs 1.52.4                                     | Add a second hledger for dual testing (WP0); flip when nixpkgs bumps |
| mac binary minimum OS                                   | 14.0                                               | **2.0 needs macOS 26** (D2)                                     |

The 2.0 assets keep their names: `hledger-mac-arm64.tar.gz`,
`hledger-windows-x64.zip`, `hledger-linux-x64.tar.gz`,
`hledger-mac-x64.tar.gz`. The layout is unchanged (flat; hledger, -ui, -web,
man pages). The mac binary still links only system libraries, so the
flake's `otool` assertion holds. The tarball's SHA-256 is
`0316f54817cef7a608bed8ef6a548930ccea0be5102339958c62e2f69d9b6bd2`
(convert to SRI for `fetchurl`).

### 4.6 Our own JSON wire

`wire.rs` serves a "hledger-1.52-compatible" API:
- `/version` returns `"1.52"`
- postings carry `ptype`
- `acostbasis` is always `null`

The SPA's `types.raw.ts` is already permissive. To show lots in the journal
and holdings, `acostbasis` must carry real data (D6).

## 5. Design: one parser, hledger 2 semantics, minimal writers

**Every book is read the way hledger 2 reads it (D1).** The parser accepts the
union of both grammars. 1.52 error cases that 2.0 accepts parse. 2.0's new
strictness errors (§3.1) are reported as diagnostics, not hard failures: a book
with such an error still opens and the problem is listed, the same way balance
assertion failures are shown today. Plain books read identically in both
versions, and the test suite asserts that (§8).

Books containing `{…}` get a one-time, dismissible notice: "This book uses
lots. Ledgeline reads them as hledger 2 does. hledger 1.x reads them
differently." If the configured hledger subprocess is 1.x, a persistent
diagnostic suggests the bundled 2.0 (D10).

The installed hledger's version still sets the subprocess flags through
`Capabilities` (WP1). That covers `--layout=hledger1`, help and command
lists, and the `sourceLine` offset.

### 5.1 Writer syntax rules (D9)

Use the simplest syntax that holds all the information the writer has. Switch
to richer syntax only when there is more to say. These were verified on 2.0
(invented snippets, 2026-12-04):

| Fact (hledger 2.0)                                                                                      | Consequence for writers                                                                                  |
| ------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Without a `lots:` tag and without `{…}`, `@` is a plain conversion: no lots, no inferred gain           | Plain books stay exactly as today                                                                        |
| With `commodity X ; lots: FIFO`, a buy `10 X @ $50` *is* a lot acquisition dated the txn date           | Ordinary buys keep `@` even in lot-tracked commodities                                                   |
| With a `lots:` tag, a sale `-4 X @ $70` selects lots by the method and infers the gain posting          | Ordinary sales keep `@`; never write the gain leg (hledger infers it)                                    |
| `{$50}` with no tag also starts lot tracking; `-4 X {} @ $70` then disposes and infers a gain           | Preserve `{}` as written; don't add it when a `lots:` tag already covers the commodity                  |
| Lot date defaults to the txn date                                                                       | Write `{DATE, $COST}` only when the lot date ≠ txn date; add `"LABEL"` only when a label exists          |
| `5 X {2025-06-01, $40}` with an **amountless** balancing leg puts `-5 X` (units) on that leg, not cost  | Lot entries with richer syntax (e.g. opening balances) always write the balancing leg's amount explicitly |
| A specific lot is sold with `-4 X {2025-06-01, $40} @ $70`                                              | Use only when the user picked a lot that differs from what the method would choose                           |

So switching a commodity to lot tracking needs one line (the `lots:` tag on
its `commodity` directive), and the importers, sync and AI writers don't
change. Lot-rich syntax comes from users editing lots in the UI (WP6): adding
dated lots to an opening balance, choosing a specific lot on a sale, or
labelling a lot. Hand-written lot syntax is preserved byte-for-byte (WP3).

Where the reduction method and gain account come from follows hledger: the
`lots:` tag on a commodity or account sets the method, and gains go to the
account declared `type: G`, else `revenues:gain`. A future "track lots for
COMMODITY" action writes the tag, and that is the setting (no new config).

## 6. Decisions

All decided; see §0.

## 7. Work packages

WP0 and WP1 are done (§11). The rest are integration-branch PRs (D13), and 0.5.0 ships when all of them are in.

| WP  | What                                                                                                                                                                                                                                                                                                                         | Size | Depends |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- | ------- |
| WP2 | **Parser accepts the 2.0 grammar.** `Lot` in the model (date, label, cost; unit/total/empty; hledger and Ledger forms, `{{}}`, `{=}`); amount expressions; `_`/`'` groups; `assert` (parsed, stored); `apply year`/`end apply year`, `apply account`/`end apply account`, alias ordering; account alias subdirectives and tags; commodity alias tags; `include` of CSV/rules (native conversion if the rules engine suffices, else a clear diagnostic); preceding comments in the model (D7); `G`/`M`/`U` account types. 2.0 strictness errors become diagnostics. Corpus: one fixture per §3.2 row with a 2.0 `print -O json` golden. | L    | —       |
| WP3 | **Lossless writers.** `render_amount` emits lots exactly as parsed; `costs_equivalent` compares them; edits never downgrade `{}` to `@@` (fixes today's latent lot-loss bug). Minimal-syntax rules of §5.1 for any lot the writer *creates*. Preceding comments travel on delete/move (D7). Round trips checked with `hledger2 check` + `print -O json`. | M    | WP2     |
| WP4 | **2.0 semantics that aren't lots.** Commodity alias canonicalisation (and alias-as-rate fallback in valuation); commodity declaration merging and last-file style; inferred-amount precision rule; timedot fixes (D11); assert rules evaluated as diagnostics (reusing `query.rs`); CSV export column order follows 2.0. Parity goldens from 2.0 for each. | M–L  | WP2     |
| WP5 | *Built 2026-12-04 (§11, WP5 build log).* **Lot tracking.** Posting classification (acquire/dispose/transfer/gain); reduction methods from `lots:` tags (FIFO/LIFO/HIFO/AVERAGE, `…ALL`, `SPECIFIC`, `NONE`); inferred gain postings (marked generated, like auto postings); transfers keeping lots; AVERAGE pools; shorts; `lots` check errors; `--value=cost` semantics. Holdings: per-lot basis, realised/unrealised gain; plan 48's Gain-% reuses it. Parity vs `print -a -O json`, `bal --lots -O json`, `holdings -O json` on `examples/lots/` + our fixtures. | XL   | WP2–WP4 |
| WP6 | *Built 2026-12-04 (§11, WP6 build log).* **UI.** Journal shows lot annotations and generated gain legs (italic, like inferred amounts); holdings per-lot view (`L` toggles, as hledger-ui); **lot editing**: add/edit/split lots on a posting (opening balances especially), pick a specific lot on a sale, label a lot, and a "track lots" action on a commodity that writes the `lots:` tag; the one-time lots notice and the 1.x-hledger diagnostic (D1/D10); diagnostics list assert-rule, lot and strictness failures. Keyboard-first throughout. | M–L  | WP3, WP5 |
| WP7a | **Investigate building hledger 2 ourselves (flake target).** The nixpkgs bump comes from automation (hackage2nix / haskell-updates), so a manual PR isn't possible, and the bump may take about a month. Try a `hledger2` flake package: `haskellPackages` override with `callHackageDirect` (or `callCabal2nix` on the `hledgerorg/hledger` 2.0 tag) for `hledger-lib`, `hledger` and any bumped deps, with `doCheck = false` where tests need the network. Baseline fact (2026-12-04): nixpkgs' 1.52.4 build is **minos 14.0** (sdk 14.4) and links five nix dylibs (`libz`, `libncursesw`, `libiconv`, `libgmp`, `libffi`), with everything else from the system. To bundle it, copy those dylibs into `Contents/Frameworks`, rewrite their paths with `install_name_tool` to `@executable_path/../Frameworks/…`, re-sign, and widen the flake's `otool` assertion to allow `@executable_path` paths. (Linking gmp/libffi statically is the alternative.) Questions to answer: does the 2.0 dependency set build against our pinned nixpkgs Haskell set? What is the build time, and does cachix cache it? Does the minos stay 14? Do `just hledger-checks` and the goldens pass with it? Windows and Linux keep the release binaries (no OS-floor problem). If it works, D2 reverses and the dev shell's `hledger` can become this build without waiting for nixpkgs. | M | — |
| WP7 | **Ship 2.0.** *Done 2026-12-04 except the last two items:* `macApp` bundles `bundledHledger` (our build + `Contents/Frameworks`); the minimum macOS stays 14; Windows pins are 2.0 on `hledgerorg`; `hledger2` is pushed to cachix with the deps layers (PRs too) and with the main pins; the dev shell's `hledger` is 2.0 (`hledger1` = 1.52); the baked path and nix tests use 2.0; releasing.md and building.md are updated. **Left:** regenerate goldens as primary-2 (after WP2), and `wire.rs` per D6 (WP2). | S | WP1 |
| WP8 | *Built 2026-12-04 (§11, WP8 build log); screenshots still to generate.* **Docs.** "hledger 2" page (what changed for lot books, the notice, 1.x subprocess caveat); "verified against 1.52" notes; releasing.md bump procedure (two pins + minos check); investments docs for lots and lot editing; holdings per-lot gains; ~~macOS 26 requirement~~ macOS 14 (D2 reversed) in install docs and release notes. Screenshots after WP6. | S–M  | per WP  |

WP2 starts first. WP7a runs in parallel from the start, because its result decides D2 and so WP7's macOS floor. WP7 can land on the branch any time (it changes nothing in the engine), but the macOS-26 part waits for WP7a's answer. WP4 and WP3 can run in parallel once WP2 is in.

## 8. Testing

- **One oracle, plus a compatibility assertion.** Native parity tests use
  2.0 goldens. Every fixture without `{…}` or `lots:` must also produce
  goldens identical to 1.52's. That assertion keeps "plain books didn't
  change" a test rather than a claim.
- **Corpus growth.** One fixture per row of §3.2 and §5.1, plus hledger's
  own `examples/lots/*.journal` and `examples/hbcexample.journal`, copied
  under their license, with 2.0 goldens.
- **Writer round trips.** Parse, re-render, then `hledger2 check` and
  `print -O json` equality for every lot form. For a plain book,
  `hledger1 check` must still pass on everything we write.
- **Subprocess matrix.** `just hledger-checks` under both binaries in CI
  (Linux runner: linux-x64 release binaries; mac: arm64).
- **e2e.** One Playwright journey on a lot book: open it, view holdings per
  lot, add lots to an opening balance, sell with the method's lot, and check
  the file uses the minimal syntax. Agents don't run Playwright.

## 9. Risks

| Risk                                                                                     | Mitigation                                                                                        |
| ---------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| Lot semantics are intricate (transfers, fees, AVERAGE re-averaging, shorts)               | Parity against hledger's own examples. 0.5.0 waits for WP5 (D4), so build it early in the sequence |
| `{…}` books show different numbers from a user's hledger 1.x                              | One-time notice and 1.x diagnostic (D1/D10); the bundled 2.0 agrees with us                       |
| Import of a lot-enabled commodity appends hledger's *inferred* gain legs into the file    | Verify during WP5. Strip `generated-posting` legs so hledger re-infers them                       |
| Our hledger build fails on a real macOS 14 (only sandbox-simulated so far)            | Smoke-test the DMG on macOS 14 before tagging 0.5.0                                               |
| Long-lived integration branch drifts from `main`                                          | Merge `main` into it after each 0.4.x release                                                     |
| 2.0.x point releases change details again                                                | Goldens are version-keyed; rerunning generators gives a reviewable diff                           |

## 10. Out of scope / deferred

- hledger 2's new reports (`holdings` as a subprocess, charts, `get`,
  `init`). We compute natively. The AI tool may *call* `holdings` once it is
  in the command list.
- Translations (`--lang`) and hledger-ui/web changes. We don't run them.
- `print --export`, `-O ledger` and beancount output. These are possible
  later export formats, not compatibility work.
- Unrealised-gain (`U`) account handling. hledger 2 declares the type but
  doesn't use it yet.

## 11. Build log: the 0.4.x patch (WP0 + WP1), 2026-12-02

Built on `2026-12-02-hledger2`. `just hledger-checks` passes 21 of 21 suites under 1.52.4 and under 2.0.

**Deviations from §7:**
- No `register_zero_postings` capability. No production code calls `register`, so the test and `gen-golden.sh` pass `-E` instead, which both versions accept.
- The assistant's command list loses `demo` and `test` instead of gaining `holdings` and `tx`.
- `gen-corpus.sh` still needs 1.52, because the underscore fixture is valid under 2.0.
- D5 (imports keep the hledger 1 layout) and D8 (both readings of a comment-like matcher) are applied as recommended. D1–D4, D6 and D7 are still open.

**The seven pre-existing hledger-checks failures** were stale tests, not hledger 2:
- **Sync:** the MCC `category:` block was missing from the tests' expectations.
- **Back-dated import:** the test read the developer's real `ui-prefs.toml`, which had `autoSortJournal` set. The import tests now open journals without the global config folder, and `hledger-checks` runs with a scratch `LEDGELINE_CONFIG_DIR`.
- **Projection IS parity:** the test predated plan 50's outline rows. It now sums each account's subtree from the leaf rows.
- **Export:** the test now skips fixtures that include time files, which are never exported by design.

**New 2.0 fact.** In `print -O csv`, hledger 2.0 puts the header in `"debit","credit"` order, and the values move with their names. Ledgeline's export keeps the 1.52 order, and the grouped-CSV importer finds both columns by name.

**Follow-up: the 10-place cap.** `MAX_PARSE_PLACES` (10) claims hledger reads at most ten fractional digits. It does not: 1.52 and 2.0 keep all 18 decimals of a posting amount such as `1.123456789012345678 ETH`, and of a market price too (`P ... $1.123456789012345678` prints in full); only hledger's JSON output rounds to ten places. Ledgeline rounds those amounts, so `crypto.journal` is listed as a `KNOWN_DIVERGENCES` entry in `tests/export_csv.rs`. Closing the gap means widening `Dec`'s scale, which carries `i128` overflow risk in `Dec::mul`. It needs its own work package, not a patch.

### WP7a findings: hledger 2.0 built from source, 2026-12-04

Built on `2026-12-04-hledger2-wp7a-build`. **It works: our own build targets macOS 14, matches the release binary's output, and bundles cleanly.** That meets D2's reversal condition. Nothing ships it yet.

**The build** (`packages.<system>.hledger2Src`). `hledger-lib` and `hledger` 2.0 are both on Hackage. Their bounds are met by the pinned set as-is (GHC 9.12.4, aeson 2.2.5.1, megaparsec 9.7), so the override is two `callHackageDirect` lines with sdist hashes. There are no jailbreaks, no bumped dependencies and no `doCheck = false`. Every other dependency comes from cache.nixos.org; only the two hledger packages compile. On an M5 Max (18 cores) the build took **3 min 47 s** wall, with hledger-lib's build phase at 2 min 6 s. That includes profiling libraries, haddock, and all three test suites (doctest 321 examples, unittest 343, hledger unittest 15, all passing). `callHackageDirect` runs cabal2nix at evaluation time (IFD). The existing outputs and the dev shell keep their exact drv hashes.

**Measurements** (aarch64-darwin):
- `hledger --version`: `hledger 2.0, mac-aarch64`. The release binary prints `2.0-g30d558d27-20261201`, because the sdist carries no git hash. `Version::parse` reads both as 2.0.
- `otool -l`: **minos 14.0, sdk 14.4**, against the release binary's 26.0. Same as nixpkgs' 1.52.4.
- `otool -L`: `libSystem`, `Security.framework`, plus five store dylibs: zlib 1.4 `libz`, ncurses 6.6 `libncursesw.6`, `libiconv.2` (Apple libiconv-115.100.1), `libgmp.10` (gmp-with-cxx 6.3.0) and `libffi.7` (Apple libffi-40). `libiconv` re-exports a sixth, `libcharset.1`.
- `just hledger-checks <built binary>`: **21 of 21 suites pass** (3 min 28 s, including a cold cargo build).
- Goldens: `gen-golden.sh`, `gen-budget-golden.sh` and `gen-match-golden.sh` were rerun into scratch copies with each binary. The 23 outputs are byte-identical apart from the three `HLEDGER_VERSION` files.
- Wider sweep: seven commands (`print -x`, `print -O json`, `bal -O json --flat`, `is -M -O json`, `bs -O json`, `reg -E -O csv`, `check`) over all 179 `fixtures/**/*.journal`. That is **1,253 outputs, 0 differences** against the release binary, once its `hledger2:` error prefix is normalised. 147 of those outputs are errors, and they match too.
- Size: 119 MiB bundled (123 MiB binary, unstripped Haskell) against the release binary's 90 MiB. Gzipped, that is about 27 MiB against 22 MiB, so roughly +5 MiB on the DMG.

**Bundling prototype** (`packages.aarch64-darwin.bundledHledger2Src`, not wired into `macApp`). The output mirrors `Contents/`: `MacOS/hledger` and `Frameworks/*.dylib`. A breadth-first walk rewrites every store load path in the binary and in each vendored dylib, including ids and links between them. Everything is ad-hoc re-signed. The `otool` assertion allows only `/usr/lib`, `/System/Library` and vendored `@executable_path/../Frameworks/…` files that exist. Two of the five dylibs needed more than a copy, and the reasons were measured:
- **libffi aborts when vendored as-is.** nixpkgs patches Apple's libffi to dlopen its trampolines from its own store path. Under a `sandbox-exec` profile that denies `/nix/store` (a Mac without Nix), the first `ffi_closure_alloc` dies with `Assertion failed: (trampoline_handle)`. The system `/usr/lib/libffi.dylib` is no fix either. Its `LC_ID_DYLIB` declares compatibility version **1.0.0**, read in memory on macOS 27, while our binary records 9.0.0. macOS 27's dyld loads it anyway, but nothing here shows macOS 14's does. The bundle therefore ships `libffiBundled`, the same source with the path changed to `@loader_path/libffi-trampolines.dylib`, and vendors the trampolines beside it. Under the no-store sandbox, a closure allocation then succeeds. An interposed `ffi_closure_alloc` counter (verified by a positive control) saw **zero** calls across version, bs, is with valuation, CSV import, check, forecast reg, budget and colour bal. So this guards a path, not a known crash.
- **libiconv is retargeted** at `/usr/lib/libiconv.2.dylib`, as `macApp` already does for `ledgeline`. It is the same Apple implementation with the same compatibility version (7.0.0 on both sides) and unprefixed `_iconv*` imports, which an `nm` check asserts. The system copy also finds its own i18n data, where a vendored one would look in the store. Under the no-store sandbox, runs in C, UTF-8, ISO8859-1, SJIS, GB2312 and KOI8-R locales all work with both vendored and system iconv.
- gmp, ncursesw and zlib are copied unchanged. ncurses keeps a store `terminfo` default path, but it falls back silently: `--color=always` works under the sandbox.

**The bundle runs outside the store.** It was copied into a temp `App.app/Contents/` and run under the no-store sandbox. `DYLD_PRINT_LIBRARIES` shows nothing loaded from `/nix/store`, and every Mach-O is minos 14.0 and passes `codesign --verify --strict`. Through a sandboxed wrapper, `just hledger-checks` passes 21 of 21, and the 179-journal sweep has 0 differences from the release binary.

**Static gmp/libffi: evaluated, not built.** It doesn't simplify anything. nixpkgs' gmp and libffi ship no `.a`, so both would need rebuilding with static outputs, and GHC's package confs put the dylib dirs on the link line. ncursesw would still be vendored, because the system has only ncurses 5.4. A static libffi still dlopens its trampolines by path, so it would need the same patch. The `Frameworks/` step stays either way.

**What's left to ship it:**
- `macApp`: copy `bundledHledger2Src/{MacOS,Frameworks}` into `Contents/` in place of `bundledHledger`. The final "no `/nix/store` in `Contents/MacOS/*`" check should also cover `Contents/Frameworks/*`. Keep `LSMinimumSystemVersion` 14. `bundledHledger` (the 1.52.4 release binary) and its assertion go.
- The dev shell: `hledger2` can become `hledger2Src` (minus the rename), or `hledger` can flip to it now with 1.52 kept as `hledger1` (D3). Windows and Linux keep the release binaries.
- `release.yml`: no structural change, since it builds `macApp`. The mac job compiles hledger-lib and hledger unless they are substituted.
- `ci.yml` (macos job): add `.#bundledHledger2Src` (and `.#hledger2Src`) to the explicit `cachix push` list beside `.#bundledHledger`. Otherwise every cold `macDist` rebuilds them. On a 3-core macos-15 runner, expect roughly 15–25 min uncached; that's an estimate, not measured. Set `enableLibraryProfiling = false` and `doHaddock = false` on the two packages to roughly halve it, since neither output is used. Cachix cost is about 120 MiB for the bundle on the shared 5 GB LRU plan (see the eviction memory). Confirm IFD is allowed on the CI Nix, which it is by default.
- Linux: `hledger2Src` evaluates on every system but was built only on aarch64-darwin.
- Before 0.5.0: smoke-test the DMG on a real macOS 14 machine. Everything above ran on macOS 27, with only the `/nix/store` absence simulated.

### WP7 build log, 2026-12-04

**Done on the integration branch:**
- `hledger2` is our from-source build. The release-binary `hledger2` and the old `bundledHledger` (hledger's 1.52.4 mac tarball) are gone.
- `bundledHledger` is the de-nixed Contents layout.
- `mkMacApp` copies `MacOS/hledger` and `Frameworks/*`. Its no-store check now covers `Contents/Frameworks` too.
- The dev shell lists `hledger2` (as `hledger`), `hledgerDevAliases` (`hledger1`, `hledger2`) and `hledgerWebOnly`. nixpkgs' `hledger-web` propagates `hledger` 1.52, which otherwise shadowed 2.0, so the shell exposes only its binary. hledger-web stays 1.52 for the e2e and wire-parity oracle.
- `hledgerPath` (baked) and the `tests` `LEDGELINE_HLEDGER` both point at 2.0.
- CI: `hledger2` was added to the deps-layer push loops in `tests`, `build` and `macos`, and to the main-push attrs.
- Windows `HLEDGER_VERSION` is 2.0. The SHA-256 is `6f75d41c…69f0b4008`, checked against GitHub's asset digest. The URL moved to `hledgerorg`.

**Notes:**
- `nix flake check --no-build` now fails at evaluation. `callHackageDirect` is import-from-derivation (IFD), and IFD can't be realised under `--no-build`. CI doesn't run it. Plain `nix flake check` (which builds) wasn't rerun here.
- After the flake change, a stale eval cache reported "cached failure unexpectedly succeeded". `--no-eval-cache` cleared it.

### WP2 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp2-parser`. The parser accepts the 2.0 grammar
and the model keeps what it read.

- **Model.** `Amount.lot: Option<Lot>` (date, label, `LotCost` with unit/total
  kind, the `{=…}` flag, the cost as written, the derived per-unit `basis`, and
  the literal style hledger reports on `cbCost`), with `LotNotation`
  Hledger/Ledger/Subaccount for WP3. A lot is never a `Cost`: with no `@`,
  `Amount::at_cost` and `effective_cost` use the basis, as hledger 2's derived
  `acost` does. Also `AccountDeclaration.aliases`, `Journal.commodity_aliases`,
  `Journal.assert_rules`, `Journal.findings`, and `preceding_comment` filled.
- **Grammar.** Lots in every hledger and Ledger form, lot subaccounts, amount
  expressions (exact, then one half-to-even rounding to the entry's places;
  costs exact, 8 places if repeating), `_`/`'` groups, `assert` with `skip`
  lines, `apply year`/`apply account` (file-scoped, nested), account `alias`
  subdirectives and other Ledger subdirectives, the Ledger directives hledger
  ignores, `end apply …` forms.
- **CSV include: a `csv-include` diagnostic (warning), not native conversion.**
  The rules model is a format-preserving editor, not a converter; every CSV
  conversion runs hledger as a subprocess, which iOS lacks and the parser must
  never start. The book opens without those transactions and says so.
- **Strictness → `strict-syntax` diagnostics (error):** decimal-mark mismatch,
  `1.2.34` under `decimal-mark .`, empty account parts, an unquoted `(A) 10`,
  unmatched `end apply year|account`, an incomplete lot subaccount. Read the
  hledger 1 way.
- **Balancing.** A sale written with a basis and a price (`-5 AAPL {$50} @ $70`)
  passes the balance check if it balances at the price (hledger infers the gain)
  or at the basis (gain written out). Inference still uses the price. WP5
  replaces this with real classification.
- **Editor guard.** `render_amount` cannot write lots yet, so full and posting
  re-renders of a lot entry are refused (`refuse_lot_rerender`), and
  `costs_equivalent` compares lots. Surgical edits still work. WP3 lifts it.
- **Wire.** `preal` beside `ptype`; `acostbasis` filled; derived `acost`;
  `tprecedingcomment` filled. `/version` stays "1.52". The 1.52 comparators
  ignore `preal` and `tprecedingcomment`.
- **Corpus.** `fixtures/corpus/hledger2/` (one fixture per §3.2 row) plus
  `hledger2/errors/` (2.0 strictness errors, 1.52 accepts). Every corpus
  journal has a `*.print-2.json` golden; `gen-corpus.sh` writes them with
  `$HLEDGER2` (default `hledger2`, paths stripped). The 1.52 goldens and old
  error set still need 1.52: it takes `$HLEDGER`, else `hledger1`, else
  `hledger`, and refuses a non-1.x binary (the integration shell's `hledger` is
  now 2.0). `amount-underscore-groups` moved out of `errors/`. The opt-in
  `export_csv` sweep skips `corpus/hledger2/` under a 1.x hledger (1.x reads
  those differently by design) and lists the 2.0 divergences.

**Surprises / plan corrections.**
- §3.4's "plain books read identically" is not quite true in JSON: hledger 2
  drops a zero commodity from a mixed inferred amount (`[$0.00, -3 AAPL]` →
  `[-3 AAPL]`). Kept as hledger 1 reads it; `inferred-zero-commodity` is a WP4
  divergence.
- hledger 2 reports a derived `acost` (UnitCost of the basis) on every lot
  posting with no `@`, and derives a unit basis from `{{TOTAL}}`.
- Lot subaccounts are not ordinary account names in 2.0: they become the
  parent account plus the annotation.
- Account `alias:` tags rewrite names in 2.0 (WP4).
- `(A) 10` as a posting *amount* is the 2.0 error (an expression); as an
  account with one space it still parses in both.
- `hledger print` sorts by date and applies the first-seen commodity side;
  fixtures were written in date order.

**Known divergences left (asserted in `tests/corpus.rs`):** WP4: account
aliases, alias-before-`apply account`, commodity aliases, zero-commodity drop;
WP5: `{}` sale (lot selection + inferred gain), `lots:` tag, explicit-gain
sale's selected-lot details; decision: `include-csv`; existing GAP: `precision`.

### WP3 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp3-writers`. Every writer path keeps lots,
expressions and comment blocks.

- **Lots are written as they were read** (`edit::render_amount`). The
  notation is kept: hledger `{DATE, "LABEL", $C}`, `{}`, `{{…}}`, `{=…}`;
  Ledger `{$C} [DATE] (LABEL)`; a lot subaccount goes back into the account
  (`assets:stocks:{2026-01-15, $50}  10 AAPL`). A lot cost keeps its literal's
  digit groups and decimal mark, because hledger reports that style on
  `acostbasis`. The lot always comes before `@`, as `hledger print` writes it;
  the model doesn't record which came first, and both orders read the same.
  Two writer losses that the round trip found are fixed too. A cost on an
  asserted amount (`= 10 AAA @ $5.00`) used to be dropped. An `@@` total
  (stored normalised, as hledger stores it) lost its written places.
- **Guard.** `costs_equivalent` compares lots by meaning: date, label, unit or
  total, fixed, and cost value. It ignores the notation. A lot that appears
  from nowhere is a mismatch too. The editor's own balance check is lot-aware:
  it values amounts through `parse::cost_value`, and a sale with a written gain
  balances at its basis through `parse::basis_value`, now `pub(crate)`. Before
  this, a `{$50}` buy with an explicit cash leg did not balance in the editor.
- **`refuse_lot_rerender` is gone.** Two narrower rules replace it. The edit
  wire has no lot (WP6), and the client sends back the lot's derived `acost`
  as an `@`. So a full or posting replace **restores** the existing lot on a
  posting at the same position in the same commodity, and drops an `@` that is
  exactly the derived cost. `restore_lots` does this in core, so every caller
  is covered: PUT, the bulk replace, the review `replace` op and the AI's
  `ReplacePostings`. `refuse_lot_loss` then refuses only the silent downgrade:
  the same account and commodity written with no lot. Removing a posting,
  moving it to another account, or changing a lot on purpose is allowed.
- **Expressions: keep the text, don't refuse.** A full replace keeps every
  posting that reads exactly as before (account, type, status, comment,
  assertion, and amounts down to their places, with cost and lot) as its
  original lines, byte for byte (`render_replacement`). An unchanged
  `($92.00 + $15.00) / 3` stays an expression. Digit groups, a Ledger lot's
  order and hand alignment stay as well. A posting the user changed is written
  as its new value, which is the edit itself. Refusing would block every edit
  to an entry with one expression in it. Writing every result would destroy
  text nobody asked to change. Keeping unchanged lines costs nothing and is
  verified by the same reparse. One test changed for this reason:
  `edit_guards::an_elided_leg_keeps_its_balance_assertion` now expects the
  leg's original spacing.
- **`apply account` scope.** A re-render inside `apply account home` writes
  `food`, not `home:food`. Before this, the second form read back as
  `home:home:food`. The prefix is read from the transaction's own lines
  (`scope_prefix`), for a replace, `ReplacePostings` and `SetPostingAccount`.
  An account outside the scope is refused. *Not done:* a date-ordered **add**
  that lands inside an `apply account` block. The round-trip guard refuses it
  (it never writes it wrongly). The fix is to take the neighbour's prefix in
  `placement_for`.
- **D7: comment blocks.** One helper, `carried_comment_start`, reads the block
  from the model's `preceding_comment`, so a `;` line under the previous
  posting is never taken. **Delete** now removes the block with the
  transaction. Before this, the block stayed behind and attached itself to the
  next transaction. A date-ordered **insert** goes above the block, as before,
  minus that bug. The **date sort** (`sort.rs`, behind autoSortJournal and the
  edit popup's re-sort) already carried column-1 blocks. Two parts of a block
  deliberately stay put in all three:
  - an org heading (`* Section`) and anything above it, because it heads more
    than one entry;
  - a block that starts on the file's first line, because that is the file's
    preamble and it titles the book.

  hledger 2 attaches both to the first transaction below them. No "move to
  file" operation exists, and the server's delete and the AI's delete go
  through `delete_transaction`.
- **Minimal syntax for created lots** (`lot_writer.rs`): `LotSpec`
  (date/label/cost builder), `LotTracking` (Off / Annotated / Tagged),
  `lot_amount` and `render_lot_amount`. Every §5.1 row has a unit test, and an
  end-to-end book is checked with `hledger check` (opt-in). The selected-lot
  date on a sale is always written, because a selector's date belongs to the
  lot and isn't a default. `with_explicit_balancing_leg` writes the
  amountless leg beside a lot at cost. `add_transaction(s)` apply it to every
  entry they create.
- **New API:** `JournalEditor::render_transaction(index)` renders a
  transaction afresh for its place in the file. The round-trip tests use it.
- **Tests:** `tests/edit_lots.rs` (15), `tests/writer_roundtrip.rs` (4: the
  corpus model round trip, the §5.1 book, and the two opt-in hledger checks),
  and 10 unit tests in `lot_writer`. `just hledger-checks` runs
  `writer_roundtrip`. Under 2.0 that compares 63 fixtures, including every
  `corpus/hledger2/` lot form, with `check` passing and `print -O json`
  unchanged. Under 1.52 it compares the 43 plain books it reads.

**Contradictions with §5.1, verified on 2.0 (invented snippets):**
- **The units go to an *equity* leg, not to a dated lot.**
  `5 X {2025-06-01, $40}` with an amountless `assets:cash` leg gives that leg
  `$-200`, the cost. With an amountless `equity:opening` leg (or any account
  of `type: E`), even `5 X {$40}` with no date gives `-5 X`: hledger reads it
  as a lot transfer from equity. Labels and dates make no difference. A plain
  `10 X @ $40` under a `lots:` tag gives the equity leg the cost. The writer
  rule still holds as "write the leg whenever a lot is annotated", which is
  what `with_explicit_balancing_leg` does.
- **A Ledgeline parser divergence follows from it (WP5).** For
  `5 X {$40}` plus an amountless equity leg, the parser infers `$-200` where
  2.0 says `-5 X`. Books written by hand that way read differently today.
- Also verified: Ledger `[2026-01-10]` (ISO), `{{=$500}}`, `@ $50 {$50}` (cost
  first) and `("quoted label")` all read in 2.0. `-1 X {DATE, "L", $C} @ $P`
  with an amountless cash leg passes `check`, with the gain inferred.

**Left for WP5/WP6:**
- WP6: the edit wire needs a `lot` field. Restoring by position covers
  re-saves, but explicit lot edits need it, and so does a way to *remove* a
  lot, which today is refused.
- WP6: the lot editor and importers should build lots with
  `lot_writer::lot_amount`. `LotTracking` comes from the commodity's or
  account's `lots:` tag (WP5 can expose that).
- WP5: the parser's inference for an amountless equity leg beside a lot (see
  above).
- Not WP-specific: the bare renderer writes plain numbers, so a *changed*
  posting loses digit groups, and hledger may then infer a different display
  style for that commodity. This was true before WP3, and the values are
  exact. The opt-in round trip ignores `pamount` styles for this reason, and
  still compares cost and lot-basis styles.


### WP4 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp4-semantics`. hledger 2.0's semantics that
aren't lots now hold in the engine, each pinned by 2.0 goldens. Every fact
below was checked with the 2.0 binary on invented journals.

**What was built:**
- **CSV export** puts `debit` before `credit` (`export/csv.rs`). The six
  `fixtures/export/csv/` goldens were recaptured from 2.0. Each is identical to
  its 1.52 capture once the two columns swap. The importer still reads either
  order by name. `docs/exports/csv.md` says so.
- **Timedot and timeclock (D11).** Durations are exact. `mo` and `y` are 30 and
  365 days. A time posting has 2.0's precision: its own places, at least two,
  or eight for a repeating duration, whose quantity is kept at ten places as
  2.0's JSON reports it (`TimeQty::hledger_hours`). The `MonthYearUnit` and
  `Rounded` findings described 1.52 and are gone. The time docs say which
  hledger misreads what.
- **Inferred amounts.** A zero commodity leaves a mixed inferred amount, and an
  all-zero one keeps them all (`parse::inferred_amounts`). `report_styles`
  counts an inferred amount's places only for a commodity nothing written
  holds.
- **Commodity declarations** (`parse/semantics.rs`, a post-parse pass). Repeated
  directives merge: the last style wins, tags merge with the later
  declaration's first, and aliases add up. The merged style styles every amount
  journal-wide, including those written before the directive. That closed a
  pre-existing gap: both versions do it.
- **Commodity aliases** canonicalise every amount: postings, costs, lot costs,
  assertions, `P`, `~` and `=` rules. An elided leg is re-inferred with the
  parser's own code. Unit aliases (`alias: 60 min`) divide the quantity and
  scale a unit cost. A repeating result becomes the exact total cost
  (`10 min @ $1` → `0.16666667 hrs @@ $10`). The two alias errors 2.0 refuses
  are `strict-syntax` findings in hledger's words, and the first declaration
  wins.
- **Account aliases** (`parse/account_aliases.rs`). They apply newest first,
  before the `apply account` parent, to postings, `~`/`=` rules, `account`
  directives and time entries. Account `alias:` tags and subdirectives are
  plain aliases to the name as written, ended by `end aliases`. A subdirective
  also reads as an `alias:` tag, as 2.0's JSON shows. Regexes use 2.0's POSIX
  reading: case-insensitive, `\d` is a literal `d`, and the longest match wins
  (`/a|ab/` on `abc` takes `ab`). Only `\N` is special in a replacement. A bad
  pattern or a missing group is a finding, and the name stays as written.
- **Assert rules** (`assert_rules.rs`). They show as `assert-rule` diagnostics:
  an error when a rule fails, in 2.0's words, and a warning when Ledgeline
  can't check it. The query is evaluated with `query.rs` plus `type:`,
  `date:`, `depth:`, `balance:` and `change:`. Checkpoints are one per period
  across the journal's span. Skip lines are honoured. Every rule is reported,
  not just the first.
- `model.rs`: doc comments only.
- The CSV export shows a non-terminating quotient (ten places, styled at eight)
  at its eight places, as 2.0 does. Every other amount keeps every digit it
  has (`NoRounding`).

**Goldens and expectations that changed:**
- `fixtures/export/csv/*.csv` (6): the columns swapped.
- `fixtures/time/expected/print.journal`: 2.0 layout and exact durations
  (`3.51h` → `3.50833333h`, `0.33` → `0.33333333`). The `bal`/`reg` CSVs are
  byte-identical. `tests/time_fixture.rs` tolerances shrink to display
  rounding.
- `fixtures/journal-view/rows.json`: one captured row
  (`inferred-zero-commodity` #1, posting `c`) loses its `$0.00`, in the row and
  in its haystack.
- `fixtures/import/match/golden/*.print.json`: `ptype` → `preal`, and
  `sourceLine` +1 (the physical line). `HLEDGER_VERSION` ×3. Every bs/is/cf,
  net-worth, register and budget golden is byte-identical. The 68 corpus 2.0
  goldens recapture unchanged.
- Tests that pinned 1.52: PARSE-9's zero commodity (`parse_fixes.rs`),
  `time_include` (`0.333333333` → `0.3333333333`, precision 8), the timedot
  probe (`20m` 0.33333333, `90s` 0.025), and the alias parse test (`a` now
  reads as `b = c`).
- `corpus.rs`: `account-alias`, `apply-account-alias`, `commodity-alias` and
  `inferred-zero-commodity` now match 2.0 and leave `DIVERGENCES_2`.
  `inferred-zero-commodity` joins the new `READS_AS_HLEDGER2` list against its
  1.52 golden (D1). The sweep's `KNOWN_DIVERGENCES` loses the three WP4
  entries.
- New 2.0-golden fixtures: `corpus/hledger2/{commodity-redeclared,
  commodity-unit-alias, commodity-alias-balancing, account-alias-directives,
  account-alias-include}` and the strictness fixtures
  `commodity-alias-{two-commodities,of-alias}`. `fixtures/assert-rules/` holds
  21 rules with `capture.sh`, and all 21 verdicts match 2.0 word for word.

**Surprises and plan corrections:**
- §4.2's "display keeps what was written" holds only for `print`'s text.
  2.0's JSON, and so the model and the wire, carry the canonical commodity.
  Canonicalisation reaches amounts written *before* the directive.
- Commodity **unit** aliases (`alias: 60 min`) aren't in the plan. hledger keeps
  their conversions at 255 places, and Ledgeline at ten. Three `10 min` sum to
  0.5000000001 hrs here and exactly 0.5 in hledger. hledger also sums alias
  amounts in a balance assertion before converting, and that isn't reproduced.
- An undeclared canonical commodity takes the style of amounts written in its
  own symbol. A `commodity $1,000.00` on the alias symbol is ignored.
- Account alias tags are positional, and they target the name before
  `apply account`. Inside `apply account p`, `account x ; alias: y` makes `y`
  read as `p:x`. After the block, `y` reads as `x`.
- 1.52 wiped a style on a symbol-only redeclaration, so that is a plain-book
  difference §3.4 didn't list.
- Assert-rule checkpoints span the whole journal, not the selected postings.
  `type:A` takes `C` accounts. "for the period P" appears only when there is
  exactly one checkpoint.
- The alias-as-exchange-rate fallback (`-X` into an alias) is real in 2.0, but
  canonicalisation leaves no alias symbol in any amount or price. It is
  reachable only by valuing *into* an alias, which no Ledgeline control offers.
  It would take the alias table in all 61 `PriceDb::build` callers, so it was
  not built.

**Left for later:**
- **WP3 (merge seams):** a re-rendered posting wrote the canonical commodity
  and the final account name. Done: see "WP3/WP4 merge seam" below.
- **WP5:** assert rules should see inferred gain postings ("rules see generated
  postings and lot subaccounts"). `check` skips `generated` postings, so WP5's
  gain legs need to be let in there. The lot fixtures (`lot-empty-selector-sale`,
  `lots-tag`, `sale-explicit-gain`) still diverge.
- **WP6:** the diagnostics drawer gets `assert-rule` with no SPA change, since
  rules aren't allow-listed. It may want a label.
- **Unbuilt:** `any:`/`all:`/`expr:`, `depth:REGEX=N`, relative dates beyond
  today, this/last/next month and this/last/next year, and the valuation
  fallback above. Each of these is reported as a warning, not guessed at.
- **Unchanged:** the `precision` GAP (`asdecimalmark` null).

**Checks:** `cargo test --workspace --no-fail-fast` shows 5,617 passed, 0
failed and 24 ignored. `just hledger-checks` passes 21 of 21 suites under 2.0,
and so does `just hledger-checks hledger1` under 1.52. `just test` shows 6,034
passed (web 4,645, ui 568, invoicer 821), and `just test-integration` 4,726.
clippy `-D warnings` and fmt are clean.

### WP3/WP4 merge seam (2026-12-04)

Built on `2026-12-04-hledger2-seam`. After the merge, `writer_roundtrip`
failed on `account-alias-directives`: `edit::scope_prefix` *inferred* the
`apply account` parent by stripping each line's account off the model's, and
since WP4 the model's account is the name after aliases, so `checking` →
`assets:bank:checking` looked like a parent `assets:bank`. The parser now
records the facts instead, and the inference is gone.

- **Model (additive; the wire is unchanged):** `Transaction.account_prefix`
  (the `apply account` parent in force), `Posting.account_as_written` (the
  name the line writes, before aliases and parent, only when it differs) and
  `Amount.commodity_as_written` (symbol and style, only for a **plain**
  commodity alias; a unit alias changes the quantity too, so it is written in
  the canonical unit, which reads the same). Every struct literal sets them
  to `None`; nothing values, sums or compares by them.
- **Writers** spell through one `edit::Spelling`: `render_transaction`, the
  full replace (WP3's verbatim lines still win for an unchanged posting),
  `ReplacePostings`, the `SetPostingAccount` op and the server's
  `set_posting_account`, which had the same flaw. An account the entry
  already holds is written as one of its lines writes it (the paired posting
  first). Every line of an entry reads under the same aliases and parent, so
  that spelling reads back as the same account. A new account is written as
  given, without the parent; one outside the parent is refused as before. An
  amount takes the alias spelling of the same part (amount, cost, lot cost,
  assertion) of its paired posting when the commodity is the same, and is
  canonical otherwise.
- **Guard unchanged:** a new name that an alias would rewrite
  (`assets:bank:old` under `alias assets:bank:old = …`) reads back as
  another account and is refused on every path.
- **Tests:** `tests/edit_spelling.rs` (12). `writer_roundtrip` now also
  compares the three spellings, so the corpus round trip proves they survive.

### WP5 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp5-lots`. hledger 2's lot tracking runs
natively: `crates/ledgeline-core/src/lots/` is a port of hledger 2.0's
`Hledger.Data.Lots` (and the lot rules of its balancer), stage for stage, with
hledger's function names in the docs.

**Where it runs (a decision).** `lots::apply_journal` is a pass over a parsed
journal, like `auto::apply_journal`, not part of the parser. The parser's
journal stays as the files write it; the editor holds that one, so every
guard, `restore_lots` and the verbatim-line rule are untouched and nothing
inferred can be written back. The server's snapshot serves the processed
journal (`lots::apply_shared`, then `--auto`); a book without lots is shared
as-is. Applying it twice is the identity. The served journal is hledger's
view without `--lots`, exactly what `print -O json` shows: inferred cost
bases and `@`s, collapsed multi-lot postings, generated gain legs.

**What was built:**
- **Model (additive).** `Posting.lot: Option<Arc<PostingLot>>` (role and
  per-lot `LotFragment`s, each with its `--lots` subaccount and full basis);
  `Posting.generated` is now `Option<Arc<Generated>>` (`Rule(RuleRef)` or
  `Lots`), so gain legs and transfer-fee splits are generated postings
  everywhere the auto-posting rule already applies; `FindingKind::Lots`;
  `LotRole`. `Amount::at_cost_basis` is hledger's `-B` (basis first);
  `at_cost` stays the balancing value. `Posting::amounts_at_cost` values a
  multi-lot posting through its fragments, as hledger converts fragments
  before collapsing them.
- **Pipeline** (per hledger's `journalFinalise`): lot-aware rebalancing of
  an entry's amountless legs (gain postings set aside, `@` inferred from an
  acquisition's basis but not a transfer's, so an amountless **equity** leg
  beside a lot absorbs the units and an asset leg the cost (the WP3 parser
  divergence, closed), conversion costs attached to the lot side and vetoed on
  a lot quantity mismatch, the transfer-fee auto-split tried first); the
  acquire basis check; gain-posting tagging (Gain type, else hledger's
  heuristic); classification; `lots:` tag value checks and `*ALL` coherence;
  lot calculation in date order (FIFO, LIFO, HIFO, AVERAGE, SPECID, the four
  `*ALL` variants with their global check, transfers with source/destination
  groups, equity transfers both ways, AVERAGE and AVERAGEALL pools with
  re-averaging on transfer in, short positions in liability accounts,
  generated `0001` labels and tombstones, `lots: NONE` opt-out); gains added,
  filled or checked and made exact; balancer-copied bases stripped; the
  collapse. Gain account: first declared `type: G`, else the first account
  hledger infers as Gain, else `revenues:gain` (lot tracking uses hledger's
  own account-type map, including Gain/Conversion/Unrealised inference).
- **Errors.** Each lot error is a `lots` finding (error) with hledger's
  message and its "Postings were read as" line; the failing entry is served
  as written, and later entries continue with the lots as they stood.
  hledger refuses the whole journal. An unbalanced lot entry is reported by
  lot tracking in hledger's words, and `check_transaction_balances` leaves
  lot-processed entries alone.
- **Parser.** An amountless gain posting beside another amountless leg is set
  aside (hledger fills it after matching) instead of refusing the entry; a
  lot subaccount written beside an annotation merges with it (agreeing parts,
  else hledger's "conflicting cost basis" finding), and a merged lot is kept in
  the subaccount notation; a malformed lot subaccount gets hledger 2's message;
  a Ledger `(NOTE)` after the cost, a quoted cost commodity followed by its
  number (`"an, odd, commodity" 1,5`) and `{{DATE, "LABEL", TOTAL}}` read.
- **Wire.** `_ptype`, `_generated-posting` and `_feesplit-posting` hidden
  tags in `ptags` (after the posting's and account's tags, before the
  commodity's; a generated gain leg inherits neither); `acost` is the cost lot
  tracking left (no longer derived from a basis); a `@@` total is signed like
  its amount (hledger 1.52 and 2.0 alike; the model keeps the magnitude);
  quantities are rounded to hledger's ten JSON places; a commodity's tags are
  added unless the posting has that exact tag (both versions; the old
  same-name rule was wrong). Rows gain an additive `lot` field (role,
  `generated`, fragments with account, date, label, amount, basis).
- **Holdings.** `lots::holdings::held_lots` (units, per-lot or AVERAGE-pooled
  cost, per-lot realised gain) and `realised_gains`, read off the fragments.
  The holdings engine takes a sale's basis from the lots it sold, so the
  basis left and plan 48's Gain % follow the lots (FIFO selling 15 of
  10@$50/10@$60/10@$70 leaves $1,000, not the average $900). New
  `GET /api/holdings/lots` (scope and `valueIn` as `/api/holdings`): lots with
  cost, realised, price, value and unrealised gain, plus realised gains per
  account. Additive; WP6 renders it.
- **Editing.** A served position past a generated lot leg maps to the written
  one (from the snapshot's served entry); an edit aimed at a generated leg is
  a 409; a replace body that echoes a leg with `lot.generated` drops it.
- **Import/sync.** Verified on 2.0: `hledger import` of a statement selling a
  lot-tracked commodity appends lot subaccounts, written-out selections and
  the inferred `revenues:gain` leg. On hledger 2 the import, preview and sync
  calls pass `--ignore-lots` (`Hledger::as_written`), which prints entries as
  the rules wrote them. 1.x rejects the flag and tracks no lots.
- **Elsewhere.** Assert rules see lot tracking's gain legs (verified: `assert
  none revenues:gain balance:<-50` fails on a $-80 inferred gain, word for
  word); `=` rules neither match them nor strip them; reports at cost
  (`-B`) value a lot posting at its basis, so a balance sheet at cost
  balances through a disposal; CSV export applies lot tracking, and shows a
  generated gain at its display precision, as `print -O csv` does.

**Parity.** `fixtures/corpus/hledger2/lots/` holds the 418 input journals of
hledger 2.0's own lot shelltests (`hledger/test/journal/lots*.test`,
`check-lots.test`, `holdings.test`), its six `examples/lots/` journals
(GPL-3.0-or-later, provenance header on each) and eight invented `ll-*`
fixtures (methods side by side, AVERAGE/AVERAGEALL pools, SPECID with
generated labels, a priced transfer fee and a short, `lots: NONE` with dated
equity openings, three lot errors). `scripts/gen-lots-corpus.sh` captures
`print -O json`, `bal --lots -N --flat -O json` and `holdings --lots -O json`
for the 336 hledger accepts, and the error text for the 96 it refuses.
`tests/lots_corpus.rs` holds the served journal to all three goldens (and to
no diagnostics), and each refusal to a matching finding: **417 of 432 match,
15 known divergences**, each asserted to still diverge:
- 9 balance assignments (`acct  = AMOUNT`, no amount): pre-existing, not
  lots. Ledgeline never resolved assignments; the leg reads as an inferred
  amount.
- 3 equity conversion postings (`_cost-posting`/`_conversion-posting`):
  pre-existing, not modelled.
- 1 plain two-commodity entry where hledger writes an inferred `@@` onto the
  amount: pre-existing.
- 2 hledger bugs, **not copied**: a lot label containing a colon (`"12:05"`,
  the manual's own example) defeats hledger's lot-subaccount test, so its
  collapsed view keeps the lot name in the account; and `holdings` reads a
  lot's cost back out of the lot name `{2026-01-01, $1,500}` without the
  commodity's style, as $1.50.
`just hledger-checks` now also compares the 321 accepted, non-divergent
fixtures with the live hledger (`LEDGELINE_HLEDGER_LOTS_CHECK`; skipped
under 1.x, which tracks no lots), and its CSV export sweep covers the lot
corpus. `tests/corpus.rs` compares the served view: `lot-empty-selector-sale`,
`lots-tag` and `sale-explicit-gain` leave `DIVERGENCES_2`, and the export
sweep's two WP5 entries go too.

**Deviations and decisions:**
- **NaturalPrecision.** hledger shows a computed amount (a dispose fragment's
  quantity) with `asprecision: null`, "every digit". The model has no such
  state; the wire gives the quantity's own places, and the comparators read
  null that way.
- **Precision.** hledger keeps a derived cost at 255 places; Ledgeline at 20
  (`QUOTIENT_PLACES`, overflow-safe division falling back toward ten), and its
  JSON rounds to ten as hledger's does. Every gain in the corpus agrees at
  ten places.
- **Copied, deliberately:** hledger compares merged AVERAGE lots' costs with
  their styles, so a multi-lot AVERAGE transfer shows `{date}` without the
  shared cost when the lots' costs differ in lineage. Matched (display only).
- **Assertions and lots.** An assertion on an explicitly written lot
  subaccount is checked by lot tracking against the postings that write that
  subaccount (as hledger does, before lots) and leaves the served posting, as
  hledger's JSON drops it. One lot tracking moves off a split posting rides
  on a zero generated carrier at the end of the served entry, inclusive, so
  Ledgeline's assertion check still sees it; the wire and rows hide it.
- **QIF export** does not apply lot tracking (no gain legs in QIF yet).
- **Auto postings** run after lot tracking here (hledger runs them before);
  rules never see the generated legs, which is what hledger's order gives.

**Left for WP6/WP8:**
- WP6: render `RowPosting.lot` (roles, fragments, generated legs in italics)
  and `/api/holdings/lots`; the edit body's `lot` field for explicit lot
  edits (the server already drops an echoed generated leg); the lots notice
  and the 1.x diagnostic; a label for the `lots` diagnostic rule. A transfer
  whose fee was split shows the split form; a replace sends the transfer
  portion's reduced quantity back unless the SPA uses the written one.
- WP6: `LotTracking` for writers can now come from the `lots:` tags
  (`lots::config` resolves them; a public accessor is a small step).
- WP8: document lot books, the holdings lots view, `--ignore-lots` on imports.
- Balance assignments and equity conversion postings remain pre-existing gaps
  (they show up in 12 lot fixtures).

**Checks:** `cargo test --workspace --no-fail-fast` shows 5,672 passed, 0
failed and 24 ignored (`tests/lots_corpus.rs`: 417 of 432 fixtures match, 15
known divergences; `tests/lots.rs`: 10). `just hledger-checks` passes every
suite under 2.0 (the live lot check compares 321 fixtures) and under 1.52.
`just test` shows 6,034 passed (web 4,645, ui 568, invoicer 821), and `just
test-integration` 4,726. clippy `-D warnings` and fmt are clean.

### WP6 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp6-ui`. The lot UI, on WP5's wire and WP3's
lot writer.

**Wire (all additive).**
- Rows: an amount may carry `lot` (`{date?, label?, cost?: {commodity, qty,
  per}}`, `per: false` a `{{TOTAL}}`), for the served lot (which lot tracking
  may have inferred: the lot a sale took) and for a written one. A written
  posting that carries a lot or that lot tracking processed also carries
  `written`: its amounts as the FILE writes them, each `cost` the written one
  (never derived from a lot). That closes WP5's fee-split trap: the SPA edits
  and sends `written`, so a transfer whose fee was split off goes back as
  `-2 BTC`, not the served `-1.9`. The model keeps them on
  `PostingLot::written`, set by `lots::collapse`.
- Edit wire: `amount.lot` (`{date?, label?, cost?: {kind, amount}}`, every part
  optional, `{}` for none) and the body's `lotsAsSent`. Without `lotsAsSent`
  the body's lots are not read and a replace restores the file's lots as
  before (old clients cannot lose one). With it, each lot is what the client
  wants and an amount without one has none. The SPA sends it only when the
  form holds a lot (or held one the user removed), so every other body is
  byte-identical to before.
- `GET /api/lots/status`: `{usesLots, tracked: [{commodity, method}],
  hledger?: {version, readsLots}, editable, methods}`. hledger is probed only
  for a book that uses lots (it spawns the binary).
- `POST /api/lots/track` `{commodity, method | null}` → `{changed, method?}`.
- `lots` joins `DIAGNOSTIC_RULES` (after `csv-include`); the `lotsNoticeSeen`
  ui pref (global, default false).

**Engine.**
- `lot_writer::settle_lots(journal, existing, txn)`: a lot equal to one the
  entry already writes (date, label, cost kind and value; notation and
  `{=…}` not compared) keeps its parsed spelling, a lot subaccount included;
  any other is written by `lot_amount` (D9) with `lots::Tracking` saying how
  the posting's account tracks the commodity (Tagged / Annotated / Off). A
  total cost (`{{$500}}`) is kept as given (a per-unit cost may not
  terminate). When any lot was written anew, `with_explicit_balancing_leg`
  writes the amountless leg out. `described_lot` builds and checks a client's
  lot (calendar date, one-line quote-free label, plain non-negative cost;
  total basis derived as the parser does).
- `EditOp::ReplaceWithLots` and `JournalEditor::replace_transaction_with_lots`:
  a replace that settles its lots against the existing entry and skips
  `restore_lots`/`refuse_lot_loss`, so a removed lot stays removed. `POST`
  settles with no existing entry before `add_transaction`.
- `lots::track` (pure planner) and `JournalEditor::set_commodity_lots`:
  rewrite a `lots:` tag where it is written (the directive's line or an
  indented comment under it), else append `, lots: M` / `  ; lots: M` to the
  first `commodity` directive for the symbol, else append `commodity SYM  ;
  lots: M` to the main file. Every transaction stays byte for byte
  (`apply_untouched`), and the result is re-read to prove the tag now says
  that method. `None` removes the tag (and an indented comment it leaves
  empty). Verified on hledger 2.0: the written syntax reads back; the opening
  balance `10 AAPL {2024-03-01, "first", $50.00}` / `equity:opening
  $-500.00` and a sale naming its lot both print.

**SPA.**
- Journal: posting lines and the detail sheet name the lot (`{2026-01-15,
  "L1", $50.00}`, or `2 lots: {…} -10 AAPL, {…} -5 AAPL` for a sale that took
  several). A leg lot tracking generated is drawn as inferred (italic account
  and amount, an `inferred` badge, its own tooltip) and is never a written
  posting: `isGeneratedPosting`/`writtenPostings` leave it out of the flow
  chips, the displayed amount, every edit position and every form.
- Editor (review card / transaction editor): a posting's lot is its own line
  under the row (`LotEditor`): date (`DateInput`), label, cost and its
  commodity. On a sale, "Pick a held lot" lists the account's lots of that
  commodity held the day before the entry (`/api/holdings/lots`) and fills
  the three parts in; blank lets the method choose. Split adds another
  posting of the same holding below for a second lot (opening balances).
  Remove takes the lot off. The `{…}` button shows on rows in a commodity
  other than the journal's own. Lot tracking's generated legs are listed
  read-only beside the rules' ones ("realised gain, inferred by lot
  tracking"). Client checks: a lot needs an amount, a real date, a label
  without quotes or line breaks, a non-negative cost.
- Holdings: `L` toggles the per-lot view (memory only, like the holdings
  filter): symbol, account, acquired date and label, units, cost each, cost,
  value, unrealised and realised per lot, then realised gains per account.
  `T` (or "Track lots…") opens the track dialog on the cursor's symbol:
  method select (FIFO for a new one, the current one otherwise), Stop
  tracking for a tracked one; the holdings row shows the method as a badge.
- The one-time notice (a toast, "Got it" sets `lotsNoticeSeen`), and the
  hledger 1.x warning: a "hledger 1.x and lots" group in Problems, counted in
  the badge, from `/api/lots/status`.
- Problems labels: `assert-rule` "Assert directive", `strict-syntax` "Syntax
  hledger 2 refuses", `csv-include` "Included CSV not read", `lots` "Lot
  tracking".

**Keys** (registered, so `?` lists them; also in
`docs/journal/keyboard.md`): `L` on the review card and in the transaction
editor (add or edit the lot on the focused posting, else the first holding
row, caret in the date); `L` on Holdings › Stocks (lots view); `T` on a
holding or a lot (track lots). In the lots view `j`/`k`/`g g`/`G`/`Esc` move
and `Enter` opens the journal on the lot's account.

**Decisions to review.**
- The lots notice is once for every book (a global pref), not per book.
- The 1.x warning lives in the Problems drawer as its own group (from
  `/api/lots/status`), not in `/api/diagnostics`: the hledger binary is the
  app's, and the diagnostics body is cached per snapshot with an ETag that a
  Settings change of the hledger path would not invalidate.
- Lot removal is offered (Remove), and a lot that says nothing a `lots:` tag
  doesn't already imply goes back to a plain `@` (D9), even if the file wrote
  `{}` braces for it, when the user edits that lot. An unchanged lot is
  never respelled.
- A sale's lot picker lists the lots held the day BEFORE the entry, so a lot
  bought and sold on the same day is not offered.
- Track lots offers all nine methods; NONE (an account-level opt-out) is not
  offered.

**e2e (written, not run here):** `web/e2e/lots.e2e.ts` on a new engine
(`playwright.config.ts`, port 5089) over a scratch copy of
`fixtures/lots-e2e/books.journal` (invented; its figures are pinned by
`crates/ledgeline-server/tests/lots_endpoints.rs`). Four tests: the notice
once and the inferred gain in the journal; `L` on Holdings; `T` tracking VTI
by HIFO; `L` in the editor dating the opening balance's lot.

**Left for WP8:** document lot editing (the lot line, Split, picking a lot,
Remove, what D9 writes), the holdings lots view and Track lots, the notice
and the 1.x warning; screenshots of the lot line, the lots view and the
track dialog (from the `lots-e2e` book).

**Also:** `tests/export_csv.rs`'s live sweep skips any lot book under hledger
1.x (it tracks no lots, so infers no gain legs), not only `corpus/hledger2/`;
the native ui-prefs golden gains `lotsNoticeSeen`.

**Checks:** `cargo test --workspace --no-fail-fast` 5,695 passed, 0 failed,
24 ignored (new: `tests/edit_lot_ui.rs` 11, `tests/lots_endpoints.rs` 7,
`lots::track` 4). `just hledger-checks` passes under 2.0 and under 1.52.
`just test` 6,057 passed (web 4,668, ui 568, invoicer 821); `just
test-integration` 4,749. clippy `-D warnings`, fmt and `just lint` are clean;
svelte-check 0 errors. Playwright not run: `web/e2e/lots.e2e.ts` needs a run.

### WP8 build log (2026-12-04)

Built on `2026-12-04-hledger2-wp8-docs`. Docs only, plus the docs-screenshot spec.

- **New pages.** `docs/hledger-2.md` (what 0.5.0 changes, lot books, the notice, hledger 1.x and lots, `--ignore-lots` on imports, the new problems, other 2.0 changes Ledgeline follows) and `docs/holdings/lots.md` (Track lots, methods, gains, the lots view, the lot line, picking a lot, what Ledgeline writes per D9).
- **Changed.** `index.md` and README (macOS 14 or later, bundled hledger 2.0, map entry), `journal/problems.md` (Assert directive, Syntax hledger 2 refuses, Included CSV not read, Lot tracking, hledger 1.x and lots), `journal/index.md` (lot notes, inferred gain legs, `{…}`/`L`), holdings index/crypto, accounting/investments, imports index/qif, `settings/account-aliases.md` (Ledgeline now applies `alias` lines, a WP4 change the page contradicted), and the 0.5.0 "Upgrading to 0.5" section in release.yml's notes. Every "verified against 1.52" statement was rechecked on 2.0 by experiment and reworded; `development/imports-internals.md` gained two 2.0 facts (a config file's first word is now an extra argument, not the command; 2.0 checks CSV-generated assertions during an import unless `--ignore-assertions`).
- **Screenshots (not run):** `web/docs-screenshots/lots.docs.ts` over a new `lots` set (fixtures/lots-e2e, port 5220): `docs/journal/images/lot-postings.png`, `docs/holdings/images/lots-view.png`, `track-lots.png`, `lot-editor.png`, `docs/images/lots-notice.png`.
- **Found in code:** the 1.x warning tells users to use "Settings › Imports", which doesn't exist (the hledger path field only shows when hledger is missing; switching means editing `prefs.toml`). `assets/Info.plist.in` says `LSMinimumSystemVersion` 10.15 while the binaries are minos 14.0.

### Basis parity, 2026-12-05

Built on `2026-12-05-basis-parity`. A user reported (on 0.4.x, no details) that
Ledgeline's cost basis differs from hledger's. This holds Ledgeline to hledger
2.0 on basis, and on the gains built on it, wherever hledger 2's own tests
pin them. No engine change was needed: every difference found is
intentional or a design question (below).

**What was built:**
- `scripts/gen-basis-corpus.sh` splits hledger 2.0's `holdings.test` and
  `journal/gain.test` into cases and captures hledger 2's `-O json` for each
  case's ACTUAL command (its `-e`/`-b`/`-p`, `--lots`, `-X`, queries,
  `-M`/`-Q`, `--change`/`--cumulative`/`-H`). A single-date `holdings` case
  also gets its command with `-E`: hledger's JSON has no totals row, and only
  `-E` shows a closed position's realised gain. Output goes to
  `fixtures/corpus/hledger2/basis/` (42 journals with a provenance header,
  GPL-3.0-or-later, and 101 case goldens).
- `crates/ledgeline-core/tests/basis_corpus.rs` compares like with like. Each
  hledger row (per account, or per lot with `--lots`) is checked against
  `held_lots` and `realised_gains` (what `/api/holdings/lots` serves): units,
  total cost, unit/avg cost and RGain, plus unit price, value, UGain, UGain%
  and weight at the page's price. Each commodity's rows, summed, are checked
  against `compute_holdings`'s `Holding`: shares, basis, avg cost, value, gain
  and Gain %, with `-b` as a `gain_since` window. Each period of an interval
  report is checked against the page's totals on that date. XIRR is never
  compared: Ledgeline computes none. Every skip and divergence names its
  reason, and each divergence is asserted to still differ. A mutation check
  (corrupted goldens) confirmed the comparator fails.
- Hand-written tests in the same file: the non-lot case (below), gain.test
  #8/#9, `query-amt.test` #7/#8 (`-B` on a lot book is the basis still held:
  $100, the page's basis too), `roi.test` #42/#43 (the page's flows take a lot
  sale at its proceeds), and the gain window's total-return semantics.
- The lot corpus gained the inputs of `journal/infer-costbasis.test` #1–4,
  `journal/infer-cost.test` #1 and #3, `errors/basis.j` and `query-amt.test`
  #6 (8 fixtures; `gen-lots-corpus.sh` rerun, no existing golden changed):
  425 of 440 match, the same 15 divergences.

**Coverage.** `holdings.test`: 96 cases, 92 captured (17 is an error case;
58, 95 and 96 pipe through other tools, and 95/96's `unpriced` field is
compared in case 93's interval rows). Four are skipped: 41 (`--pivot`; 40
shows the same numbers), 60 (tree with `--lots --depth 1`; 59 has the
numbers), and 85/86 (relative dates; 82/84 pin the same figures). The 88
compared cases include the presentation ones (tree, sort, csv/html/json,
`--drop`, `--depth`, `%` styles): their numbers are compared like any other.
`gain.test`: #1–4 compared, #5–6 skipped (`--value=DATE`, a fixed valuation
date the page cannot express), #7 skipped (#3 in balance-sheet layout), #8–9
hand-tested. `costs.test`, `valuation.test` and `valuation2.test` have no case
with lot postings or a pinned basis, so nothing was ported from them.

**Result:** 77 of 92 compared cases agree (1,539 numbers). There are 15 known
divergences, and the price fallback was counted 50 times:
- **Cost converted at the acquisition date** (gain-01…04, holdings-15). For
  a cost in another commodity, the page converts it into the base at the
  acquisition date's rate and keeps it. hledger converts it at the report
  date's rate, so hledger's cost moves with the exchange rate (gain-03
  `assets:b`: hledger −15 A, the page −12 A). In holdings-15 no $→€ rate
  exists at the acquisition date, so the page's € basis is unknown, with a
  warning. Intentional, since it is what was paid. A user-facing note is
  warranted.
- **One valuation commodity** (holdings-39/40). The page values every lot in
  its base, $, so the € lot is worth $720. hledger values each lot in its own
  cost commodity (€600). Costs, units and realised gains agree. Intentional.
- **Price fallback** (holdings-91, holdings-94 in part, plus 50 counted
  holdings). With no `P` price, the page values a holding at its latest
  transaction price, as hledger's `--infer-market-prices` does. hledger
  leaves the holding unvalued, and drops it from period gains. Intentional,
  but worth a doc note.
- **Windowed gain is total return** (holdings-94). Under `-b`, the page's
  gain is value change minus money in and out. A partly sold holding's gain
  therefore includes what the sale realised: AAA in February is $30 on the
  page, hledger's UGain $10 plus RGain $20. But a holding sold out within
  the window has no row, so its realised gain (case 79's B, $5) is in no
  page total. **Design question:** count closed-in-window positions' realised
  gain, or split the window into unrealised + realised as hledger does.
  Pinned by `windowed_gain_is_total_return_on_what_is_still_held`.
- **AVERAGEALL under a narrower scope** (holdings-53). hledger shows an
  account's units at the pool-wide average ($60). The page's basis for a
  scope of that one account is what was paid in it ($500, $50 each). The
  lots view shows $60. **Design question:** on a lot book, should the page
  take each holding's basis from its lots (Σ `held_lots` cost in scope)?
- **`lots: NONE`** (holdings-47). The page still counts an opted-out
  account's holdings. hledger's `holdings` leaves the account out.
  Intentional.
- **Currency by symbol** (holdings-32, 54, 55). `%` and `e` (used as a euro
  symbol) are neither glyphs nor ISO codes, so the page reads them as held
  securities. With no `P` price, the base falls back to `$`, and an `e` cost
  cannot be converted. Intentional heuristic, documented.
- **hledger reads a lot's cost from its name** (holdings-51, `--round=none`
  only: $66.66666666 vs the exact $66.666666666…). This is lots-19's hledger
  quirk, not copied.

**The non-lot case** (`bare_cost_gain_folds_realised_into_hledgers_gain`,
verified on hledger 2.0 and 1.52.4, which agree): buy 10 AAPL @ $50, buy 10
@ $60, sell 5 @ $70, with no `lots:` tag and AAPL at $72. `bal -B` is $750,
the buys minus the sale's proceeds: a balance at cost, not the cost of the
shares held. `bal --gain` is $330 (value $1,080 − $750), realised and
unrealised folded together. hledger 2's `holdings` shows nothing without a
`lots:` tag. The page says basis $825 (average cost), unrealised $255. The
$75 difference is the gain the sale realised at average cost, and $255 + $75
= $330. FIFO lots would split the same $330 as $230 + $100. This is most
likely what the user saw. **Design question, not built:** offer hledger's
net-cost (`-B`) figure, or a realised-gain line, beside the average-cost
basis on non-lot books.

**Checks:** `cargo test -p ledgeline-core --no-fail-fast` 3,386 passed, 0
failed (`tests/basis_corpus.rs` 7; `tests/lots_corpus.rs` 425 of 440
fixtures match, 15 known divergences). `cargo clippy --workspace
--all-targets -- -D warnings` and `cargo fmt --check` are clean. No crate
other than `ledgeline-core` was touched. `gen-basis-corpus.sh` needs the
hledger 2.0 source at `$HLEDGER2_SRC` (default `/tmp/hledger2-src`).

#### Built: the decisions on those findings (2026-12-05)

Patrick decided the open items above, and this subsection records the build.
The "Design question" notes above are now settled as follows:

1. **A lot book's basis comes from its lots.** For each holding, the page
   reads the basis from the lots held in scope on the as-of date
   (`lots::holdings::held_lots_with`, the same reading the lots view uses).
   The lots must cover every share, and each lot's cost is converted at its
   acquisition date. So AVERAGEALL pools are re-averaged across accounts even
   under a narrower scope. The replay can't do this: an AVERAGEALL average
   moves when a lot is bought in another account. A holding partly outside
   lot tracking (`lots: NONE`) keeps the replay's basis.
   `lots::config::Config::from_parts` builds the lot config from a report's
   parts (no styles). `HoldingsInputs` builds it once, for a lot book only.
2. **A window's gain is split as `hledger holdings -b` splits it.**
   - `Holding.gain` is the unrealised gain: `mv − basis`, or under a window
     `mv − (start + flows + realised)`, which is the change in unrealised gain.
   - `Holding.realised` (new) is what sales realised, all time or in the
     window.
   - `gain_pct` divides by the same reference: the start value plus the net
     cost added, which is hledger's UGain% denominator.
   - The page's total (unrealised + realised) is the old windowed figure,
     value change less money in and out, so no number was lost.
   - Positions sold out over the period are `HoldingsReport.closed` (new), and
     their realised gain is in `HoldingsTotals.realised` (new).
   - **TWR and the benchmark flows are unchanged**: they count a sale at its
     proceeds, so a return includes both kinds of gain.
   - **Insights Box 5 and Box 8** add each row's realised gain back
     (`insights::total_return`), so they keep reporting total return; their
     snapshots did not change.
   - **The Value chart's colour** follows unrealised + realised, so a
     profitable sale does not paint a period red.
   - Gainers/losers rank by the row's Gain %, now the unrealised %.
3. **Non-lot books keep average cost and gain a realised figure**: each
   sale's proceeds less the average cost of the shares sold. On a lot book the
   sold lots' own cost (`lot_basis_leaving`) is used. A sale from an unknown
   basis, an oversell, or a price with no rate to the base realises an unknown
   (`None`). A bare leg leaving scope realises nothing.
4. **Docs.** New page `docs/holdings/basis.md` ("Cost basis and gains,
   compared with hledger") covers four things: average cost against `bal -B`,
   with the $825/$750 example; foreign costs converted at the purchase date;
   prices from your own trades; and `lots: NONE` accounts still counted. It
   also covers gains over a period. `index.md` and `lots.md` were updated to
   match.

**Wire (additive).** `/api/holdings` adds `realised` on each row (also in
`topGainers`/`topLosers`), `totals.realised`, and `closed: [{symbol, name,
realised}]`. The SPA decodes all three, treating them as unknown on an older
engine. `fixtures/native/v1/holdings.json` was resnapshotted.

**SPA.**
- The holdings table's Gain column is now **Unrealized** (with the window
  suffix), next to a new sortable **Realized** column whose footer total
  includes closed positions.
- The stat tiles gain a **Realized gain** tile, with an "incl. N sold out" note
  naming the closed positions.
- The windowed tiles are labelled "Unrealized gain (…)", and the
  money-weighted tooltip explains the new denominator.
- The xlsx export adds a Realized column and total.
- e2e `holdings.e2e.ts` now expects the `Unrealized (1wk)`/`Realized (1wk)`
  headers (not run here).

**Before → after** (basis corpus):
- **holdings-53** (AVERAGEALL, scope `assets:a`): basis $500 → **$600** ($60
  a share), matching hledger. Removed from the divergences.
- **holdings-79** (window Feb 2026): A unrealised $75 (38.5%) is unchanged.
  B's $5 realised, previously lost with its row, is now
  `closed: [B $5]` and `totals.realised` $5.
- **holdings-94**: February's AAA was $30 (50%). It is now **$10 (12.5%)
  unrealised + $20 realised**, as hledger reports. Still listed for March only,
  because of the price fallback (BBB unpriced at the window's start in
  hledger).
- **The $825 example**: basis $825, unrealised $255, and now realised **$75**
  (was not reported). $255 + $75 = hledger's `bal --gain` $330.
- **sample.journal**: unrealised + realised per holding equals hledger 2.0's
  and 1.52.4's `bal --gain` per account (VTI $793.15, AAPL $923.775). NVDA,
  sold out, is a closed position with $184.20 realised. Pinned in
  `sample_journal_unrealised_plus_realised_is_hledgers_gain`.

Corpus: **78 of 92 agree** (was 77), 14 known divergences, 1,680 numbers
compared. Each case's per-commodity realised, and the totals' realised, are
now held to hledger's RGain too.

**Docs screenshots now stale** (regenerate):
- `docs/holdings/images/stocks.png`: five tiles; Unrealized/Realized columns.
- `docs/holdings/images/stocks-table.png`: Unrealized/Realized columns.
- `docs/holdings/images/crypto.png`: the same table and tiles.

**Checks:** `cargo test --workspace --no-fail-fast` 5,710 passed, 0 failed,
24 ignored (`tests/basis_corpus.rs` 8; four new engine tests on realised
gains and closed positions). `just test` passes: web 4,674, ui 568,
invoicer 821. `bun run check` reports 0 errors. `just test-integration`
passes 4,755. `just docs-build` passes (98 pages, links valid). clippy
`-D warnings` and `cargo fmt --check` are clean. `just snapshot-native`
changed only `holdings.json`. The insights snapshots are unchanged.
Playwright was not run.
