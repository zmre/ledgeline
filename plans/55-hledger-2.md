# 55 — hledger 2: read both dialects, then move to 2.0

Plan, 2026-12-02. Branch `2026-12-02-hledger2`, based on `main` at `aac46e0a`.
Status: **proposal for review**. Nothing is built yet. Decisions D1–D8 (§6)
need Patrick's call.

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

The plan therefore introduces a per-book **hledger dialect** (1 or 2,
auto-detected from the book, overridable). Lot semantics and the stricter
2.0 parsing rules follow the dialect. Writers never emit 2.0-only syntax into
a dialect-1 book. The parser accepts everything 2.0 accepts, so no book
refuses to open. Work is sequenced so the cheap, urgent part ships first:
users with hledger 2 on `$PATH` or in prefs hit the subprocess bugs **today**.
Lot tracking is the large phase, and it lands last.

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
| decimal-mark mismatches, `1.2.34`, empty account parts, `(A) 10` are now errors     | Latent     | Books we write never contain these; user books might (2.0 rejects them, so in dialect 2 we should too)           |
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
  move carry them along (in dialect 2; D7).
- `include FILE.csv` / `.rules`: convert natively through the existing rules
  engine if it is complete enough. Otherwise show a clear "this book includes
  CSV; open it in hledger 2 or import it" diagnostic instead of a parse
  failure.

### 4.3 Writers

- `render_amount` and friends emit lot annotations exactly as parsed.
- The round-trip guard compares lots.
- Surgical edits already keep bytes, so only re-renders need work.
- **Never emit 2.0-only syntax into a dialect-1 book.** That covers dated or
  labelled lots, expressions, `_` groups and `assert`. Ledger-style
  `{$50} [DATE]` is the one lot form both versions read, though 1.52 ignores
  it.
- Imports: decide the appended layout (D5).

### 4.4 Engines (native semantics)

| Engine                     | Dialect 1 (1.52)                                    | Dialect 2 (2.0)                                                                                         |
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

## 5. Design: one parser, two dialects

**Dialect** is a property of a book, not of the installed hledger. iOS has
no hledger, and a book's meaning shouldn't change because someone ran
`brew upgrade`.

```toml
# ledgeline.toml (hand-written override; only written if the key already exists)
[hledger]
dialect = "auto"   # "auto" | "1" | "2"
```

`auto` resolves to **2** if the book (with its includes) contains anything
only hledger 2 reads or interprets, and otherwise to **1**. That covers:
- a `lots:` tag
- a dated or labelled lot
- a lot subaccount
- `assert`, `apply year`
- an amount expression, `_`/`'` groups
- commodity or account `alias:` tags
- `include` of CSV
- an account of type `G`/`M`

A dialect-1 book with Ledger-style `{$50}` stays dialect 1. It reads exactly
as 1.52 reads it, and a banner explains that hledger 2 would read the lots
differently, with a one-click "treat as hledger 2" that pins
`dialect = "2"` (D1).

What the dialect controls:
1. Lot semantics (§4.4).
2. Whether 2.0's new *errors* apply. Lenient in 1, strict in 2. 1.52 error
   cases that 2.0 now accepts are accepted in both.
3. What writers may emit.
4. Timedot units and rounding.
5. The CSV export column order, and the import layout.

The parser itself is dialect-free: it accepts the union of both grammars and
records what it saw. Semantics run after parsing, so a dialect switch
re-evaluates without re-parsing.

The installed hledger's version (`Version`, already parsed) decides only the
subprocess flags: `--layout=hledger1`, `-E`, help and command lists, and the
`sourceLine` offset. That goes in one `Capabilities` struct in `hledger.rs`
next to `MIN_HLEDGER`, so version checks don't scatter.

Where Ledgeline and an installed hledger disagree (a dialect-1 book with
lots, imported with hledger 2), the import's own `check` decides. The
failure is shown verbatim, as today.

## 6. Decisions for review

| #  | Question                                                                                      | Recommendation                                                                                                                       |
| -- | --------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| D1 | When a book uses `{…}` but nothing else from 2.0, which semantics do we show?                 | Dialect 1 (1.52) by default, as "full backwards compatibility" asks, with a banner and a one-click pin to 2. Revisit once 2.x is common. |
| D2 | The 2.0 mac binary needs **macOS 26**; Ledgeline runs on 14+.                                 | Keep bundling 1.52.4 until either (a) nixpkgs ships 2.0, so we build it ourselves at the 14 deployment target and vendor the 5 dylibs, or (b) we choose to raise Ledgeline's minimum to macOS 26 (iOS already requires 26). Imports work with either version, so nothing waits on this. |
| D3 | When does the **bundled** hledger become 2.0?                                                 | After WP1 ships and dual-version CI is green. Windows can move first (no OS floor issue) if you want early exposure; otherwise flip both together. |
| D4 | Implement 2.0 lot tracking natively (holdings per lot, inferred gains), or show 2.0 lot books read-only with a "numbers may differ" warning? | Native, as WP5, because iOS can't shell out. It's the largest piece; WP2–WP4 make lot books *open and stay intact* first. |
| D5 | Import text for hledger ≥2: keep 1.52's compact layout or adopt the col-53 alignment?        | `--layout=hledger1` for dialect-1 books (no churn in users' files); 2.0 layout for dialect-2 books.                                   |
| D6 | Our `/version` and wire shape (`ptype`, `acostbasis: null`).                                 | Keep `/version` "1.52" and `ptype`; add `preal` alongside; fill `acostbasis` from the model. Nothing outside the SPA consumes it, but cheap compat is free. |
| D7 | Preceding comments: in dialect 2, does deleting or moving a transaction take the comment block above it? | Yes in dialect 2 (that is what hledger 2 says the entry *is*), no in dialect 1.                                                   |
| D8 | Rules editor: a `;` line right after `if` is a regex in 1.52 and a comment in 2.0.            | Keep refusing to edit it (`OpaqueReason::CommentLikeMatcher`). Never *write* that shape, and reword the reason so it explains both readings. Fix the fixture so it's valid in both. |

## 7. Work packages

Ordered so each one ships on its own. WP1 is urgent: it fixes bugs that
users with hledger 2 installed can hit now.

| WP  | What                                                                                                                                                                                                                                                                                                                         | Size | Depends |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- | ------- |
| WP0 | **Dual-hledger test harness.** Flake: add `hledger2` (fixed-output fetch of the 2.0 release binary per platform: mac-arm64, linux-x64) to the dev shell as `hledger2`, plus a `LEDGELINE_HLEDGER2` test env. Generators take `HLEDGER=` and write version-keyed goldens (`fixtures/golden/hledger1/`, `…/hledger2/`; corpus `*.print.json` / `*.print2.json`). `just hledger-checks` runs twice. Strip absolute paths from all `sourceName`s. Re-sort the corpus: `amount-underscore-groups` moves to a "2.0 accepts" set. | M    | —       |
| WP1 | **Subprocess compatibility.** `Capabilities` from `Version`. Fix `align_records` for the new `sourceLine`. `-E` on `register` calls whose zero rows matter. `--layout=hledger1` per D5. AI: per-version command lists (`holdings`, `tx`; drop `demo`/`test`), 2.0 manual loader. Lint: ban `-I` in argv (use `--ignore-assertions`), including `gen-golden.sh`. Parse `verify_balance`'s CSV properly. Fix the `mixed.csv.rules` fixture and the CommentLikeMatcher wording (D8). Fix the `projection_files` `-E` test. | S–M  | WP0     |
| WP2 | **Parser accepts the 2.0 grammar.** `Lot` in the model; full lot grammar (hledger and Ledger forms, `{{}}`, `{=}`); amount expressions; `_`/`'` groups; `assert` (parsed, stored); `apply year`/`end apply year`, `apply account`/`end apply account`, alias ordering; account alias subdirectives and tags; commodity alias tags; `include` of CSV/rules (D-dependent fallback); preceding comments in the model; `G`/`M`/`U` account types. Dialect detection. Corpus parity: every construct in §3.2 gets a fixture with a 2.0 `print -O json` golden. | L    | WP0     |
| WP3 | **Lossless writers.** `render_amount` emits lots; `costs_equivalent` compares them; edits never downgrade `{}` to `@@`. Dialect-gated emission (no 2.0-only syntax in dialect-1 books). Preceding-comment handling on delete/move (D7). Fixes today's latent lot-loss bug even before any 2.0 support. | M    | WP2     |
| WP4 | **Dialect-2 semantics that aren't lots.** Commodity alias canonicalisation and alias-as-exchange-rate fallback in valuation; commodity declaration merging and last-file style; inferred-amount precision rule; 2.0 strictness errors; timedot fixes; CSV export order; assert rules evaluated as diagnostics (reusing `query.rs`). Parity goldens from 2.0 for each. | M–L  | WP2     |
| WP5 | **Lot tracking.** Posting classification (acquire/dispose/transfer/gain), reduction methods per commodity/account, inferred gain postings (marked generated, like auto postings), transfers preserving lots, AVERAGE pools, short positions, `lots` check errors, `--value=cost` semantics. Holdings engine gains per-lot basis and realised/unrealised gain; the crypto Gain-% work (plan 48) reuses it. Parity against `print -a -O json`, `bal --lots -O json`, `holdings -O json` on hledger's own `examples/lots/` plus our fixtures. | XL   | WP2–WP4 |
| WP6 | **UI.** Journal shows lot annotations and generated gain legs (italic, like inferred amounts); holdings get a per-lot view (`L` toggles, as hledger-ui does); dialect banner and pin (D1); diagnostics list assert-rule and lot failures; Settings → Journal shows the resolved dialect. | M    | WP3, WP5 |
| WP7 | **Move ourselves to 2.0.** Bundle 2.0 (D2/D3): flake URL → `hledgerorg`, hash, Windows pins in `release.yml`/`ci.yml`; the dev shell's default `hledger` becomes 2.0 (1.52 stays as `hledger1` for dual tests until we drop it); regenerate goldens as primary-2; update `wire.rs` per D6; `MIN_HLEDGER` unchanged. | S    | WP1, D2 |
| WP8 | **Docs.** "hledger 1 and 2" page (what the dialect does, the banner); update the "verified against 1.52" notes in `docs/`; releasing.md bump procedure (two pins + minos check); investments docs for lots; holdings docs for per-lot gains. Regenerate screenshots after WP6. | S–M  | per WP  |

### Suggested release slicing

- **0.4.x patch:** WP0 + WP1. This is safe with any hledger, and it fixes
  what users with hledger 2 installed see today.
- **0.5:** WP2 + WP3 + WP4. Every 2.0 book opens and stays intact; plain
  books are unchanged; dialect-2 non-lot semantics are correct.
- **0.6:** WP5 + WP6 + WP7. Lots are first-class, and we ship 2.0 (subject
  to D2).

## 8. Testing

- **Two oracles.** Each parity test runs against the 1.52 goldens for
  dialect 1 and the 2.0 goldens for dialect 2. A fixture with no `{…}` must
  produce identical goldens in both. That's an assertion in its own right,
  and it pins "full backwards compatibility" as a test rather than a claim.
- **Corpus growth.** One fixture per row of §3.2, plus hledger's own
  `examples/lots/*.journal` and `examples/hbcexample.journal`, copied under
  their license, with 2.0 goldens.
- **Writer round trips.** Parse → re-render → `hledger2 check` and
  `print -O json` equality for every lot form, and for dialect 1,
  `hledger1 check` must still pass on everything we write.
- **Subprocess matrix.** `just hledger-checks` under both binaries in CI
  (Linux runner: linux-x64 release binaries; mac: arm64). Pre-existing
  failures in §3.3 get triaged separately first, so the matrix starts green.
- **e2e.** One Playwright journey on a dialect-2 lot book (open, holdings per
  lot, edit a buy, check the file still says `{…}`). Agents don't run
  Playwright.

## 9. Risks

| Risk                                                                                     | Mitigation                                                                                    |
| ---------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| Lot semantics are intricate (transfers, fees, AVERAGE re-averaging, shorts)               | Parity against hledger's own examples; ship dialect-2 lots read-only first if WP5 slips (D4)  |
| A dialect-1 book silently changes meaning when its owner upgrades hledger                 | The banner says so explicitly; `hledger check` during import surfaces it                      |
| Import of a lot-enabled commodity appends hledger's *inferred* gain legs into the file    | Verify in WP1; strip `generated-posting` legs or let hledger re-infer them                    |
| macOS 26 floor on the bundled binary                                                     | D2; nothing user-facing depends on bundling 2.0                                               |
| nixpkgs lags (Haskell package sets often take weeks)                                     | WP0 uses the release binary, so we are not blocked                                            |
| 2.0.x point releases change details again                                                | Goldens are version-keyed; rerunning generators gives a reviewable diff                       |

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

**Follow-up: the 10-place cap.** `MAX_PARSE_PLACES` (10) claims hledger reads at most ten fractional digits. That holds for market prices only: 1.52 and 2.0 keep all 18 decimals of a posting amount such as `1.123456789012345678 ETH`. Ledgeline rounds those amounts, so `crypto.journal` is listed as a `KNOWN_DIVERGENCES` entry in `tests/export_csv.rs`. Closing the gap means widening `Dec`'s scale, which carries `i128` overflow risk in `Dec::mul`. It needs its own work package, not a patch.
