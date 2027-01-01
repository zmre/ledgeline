---
title: Imports internals
description: "How the import pipeline works under the hood: subprocess rules, the two journals, skip alignment, re-download matching, the rules-file model, aliases and security."
order: 40
tags: [development, imports]
---

# Imports internals

This page is for maintainers. It explains how the import pipeline works and why it is built the way it is. For how to use it, see the user pages:

- [New transactions](../imports/new-transactions.md): drop a statement file, convert it to CSV, match it against your rules files, run the import, and check the result before anything is written.
- [Editing rules files](../imports/rules-editor.md): find, read and edit hledger CSV import rules files (`*.rules`).
- [Account aliases](../settings/account-aliases.md): the `alias` directives in your journal, which an import hands to `hledger --alias`. The editor lives in Settings. See [Account aliases](#account-aliases) below, and [the two homes an alias can live in](#the-two-homes-an-alias-can-live-in-and-what-each-affects) for why the same mapping in an `hledger.conf` is a different thing.
- [Importing from QuickBooks](../imports/quickbooks.md): a separate pipeline for the QuickBooks Online Journal report.

The rules-file scope is to discover, present, edit and save rules files, and to draft a new one from a dropped CSV. Writing a chosen category back as a new `if` rule is still out of scope. The model below is shaped so that it can be added later without changing what exists.

The GUI does not offer raw text editing, because a terminal does that better. The GUI covers preferences, the row mapping, the two default accounts, and an ordered list of `if` rules.

Statement conversion handles CSV/TSV/SSV, OFX/QFX/QBO, and xls/xlsx/xlsm/xlsb/ods. PDF is refused by name. See [PDF statement extraction](pdf-extraction.md) for the survey and the route back in. A QuickBooks Online Journal `.xlsx` is detected and handed to its own pipeline, described in [Importing a QuickBooks Online Journal export](#importing-a-quickbooks-online-journal-export) below.

## Where the code is

| Path | What it holds |
| --- | --- |
| `crates/ledgeline-core/src/rules.rs` | The format-preserving document model: parse, classify, render, `EditPlan`/`apply`/`verify` |
| `crates/ledgeline-core/src/rules/discovery.rs` | The directory scan, `RulesPath`, `Discovery::resolve`, the CSV preview |
| `crates/ledgeline-core/src/rules/matching.rs` | Scoring a rules file against dropped data with the two-stage matcher |
| `crates/ledgeline-core/src/rules/generate.rs` | Drafting a NEW rules file from a CSV: column guessing, `date-format`, `decimal-mark` |
| `crates/ledgeline-core/src/rules/exec/` | The native rules engine: runs a rules file over CSV data the way hledger's CSV reader does |
| `crates/ledgeline-core/src/convert/` | Statement preprocessors: `ofx`, `spreadsheet`, `delimited`, shared `encoding` |
| `crates/ledgeline-core/src/reimport.rs` | Matching a re-downloaded statement against the journal by row id, and the four-way split that follows |
| `crates/ledgeline-core/src/journal_text.rs` | Making a payee, memo, code or category name safe to write |
| `crates/ledgeline-core/src/sort.rs` | Format-preserving date sort of a journal file |
| `crates/ledgeline-core/src/reconcile/` | Reconciled periods: the tags, reading and writing the `Statement balance` entry, and working both out from an export's marks |
| `crates/ledgeline-server/src/import_marks.rs` | Lining an export's marks up with the journal, and saying the result in words |
| `crates/ledgeline-core/src/source_names.rs` | What an imported file calls each account: looking a name up, and the `original:` tags that remember it |
| `crates/ledgeline-server/src/original_names_api.rs` | `/api/import/original-names`: moving names out of `alias` lines onto accounts |
| `crates/ledgeline-core/src/import/sources.rs` | An imported file's names as a mapping screen lists them: what each is, how much it is used, and a few entries that show what it is for |
| `crates/ledgeline-server/src/import_sources_api.rs` | The routes that screen asks: names with the answers so far, examples, entries, problems, and reading a corrected file |
| `crates/ledgeline-core/src/journals.rs` | Ranking candidate target journals, by content only |
| `crates/ledgeline-core/src/aliases.rs` | `alias` directives: forwarding them to `--alias`, and the one-line-wide span editor |
| `crates/ledgeline-core/src/hledger_conf.rs` | `hledger.conf`: reading its `--alias` options, and the escaping rule for writing one |
| `crates/ledgeline-server/src/rules_api.rs` | `/api/rules`, `/api/rules/{*id}`, `/api/rules-preview/{*id}`, `/api/rules-create` |
| `crates/ledgeline-server/src/alias_api.rs` | `/api/aliases`, `/api/aliases/{*journalId}` |
| `crates/ledgeline-server/src/{hledger,prefs}.rs` | Subprocess invocation, the preferences store |
| `web/src/lib/imports/` | Pure form model, reorder, date-format catalogue, store, UI |
| `fixtures/rules/`, `fixtures/import/` | The corpora. Each `README.md` explains what every fixture is *for* |

## Subprocesses: one module, no shell

`crates/ledgeline-core/src/hledger/process.rs` (`ledgeline_core::hledger`) is the **only** place
in production code where `Command::new` may run hledger. It is shared with Reporter
and runs anything only with `ledgeline-core`'s `process` feature, which the server's
`external-tools` feature turns on. `crates/ledgeline-server/src/hledger.rs` keeps Ledgeline's
resolution order. This rule is deliberate and can be enforced.
Reporter spawns hledger only for a report block that core's `commands` module doesn't compute
(`print`, `balance`, `register`, `aregister`, `balancesheet`, `balancesheetequity`,
`incomestatement` and `cashflow` are computed natively); without the `process` feature, as on
iOS, such a block says what it needs instead.
The assistant's `hledger` tool works the same way for the reports it reads as JSON (the same
commands, minus `print`), and also runs hledger when core refuses the journal or an option, so the
model reads hledger's own message.
The codebase already refuses to execute a rules file's `source ... | CMD` directive (see
[Security](#security)), so it would make no sense to then spread process spawning across the
server.

That module follows these rules:

- **Every hledger invocation passes `--no-conf`.** This is a security property, not a matter of
  tidiness. See [No hledger we run reads a config file](#no-hledger-we-run-reads-a-config-file).
- **Arguments are a `Vec<OsString>`, never a shell string.** Nothing uses `sh -c`. `--` terminates
  every pathspec list, so a statement named `-f` is treated as a file.
- **Every invocation has a wall-clock timeout.** A hung `hledger` must
  not hang the desktop window. On timeout the pipe-draining threads are *dropped, not joined*.
  `kill` reaches the child but not a grandchild still holding the same pipes, so joining would
  block for as long as the grandchild runs, which defeats the timeout.
- **stdout and stderr are captured separately.** The preview depends on this.
  `hledger import --dry-run` writes the proposed transactions to stdout and its
  `would import N new transactions` status line to stderr, and the preview is built from that
  split.
- **The environment is cleared.** The child gets only `ENV_ALLOWLIST` (`PATH`, `HOME`,
  `TMPDIR`, `TZ`, the locale variables and glibc's `LOCALE_ARCHIVE`/`LOCPATH`; plus
  `SystemRoot`, `TEMP`, `USERPROFILE` and the like on Windows). `LEDGER_FILE`, `HLEDGER_*`,
  `COLUMNS`, `XDG_CONFIG_HOME` and everything else stay with us. The Linux `LC_ALL=C.UTF-8`
  fallback for a missing locale still applies.
- **Output can be capped.** `Invocation::max_output` kills a child that writes past a byte
  limit (`OutputTooLarge`). Ledgeline sets no cap; Reporter does.

## No hledger we run reads a config file

> **Every invocation starts with `--no-conf`**, added in `Invocation::argv`. Every argument
> vector passes through that one function on its way to `Command::args`.

hledger 1.40 introduced automatic config files, and the search is not opt-in. hledger looks for
`hledger.conf` in the working directory **or any directory above it**, then `$HOME/.hledger.conf`,
then the XDG config dir. `Invocation` deliberately sets no working directory, so without the flag
we would inherit whatever config sat above the directory Ledgeline was launched from. Ledgeline
never chose that file and cannot see it.

**A config file can replace the command, or add to it.** This was verified against hledger 1.52
and 2.0, with a `hledger.conf` whose entire content is the bare word `balance`. hledger 1.52:

```console
$ hledger import --dry-run -f rt.journal --rules ms.csv.rules ms.csv
hledger: Error: Unknown flag: --dry-run
* while parsing the following args, final command line:
*  balance import --dry-run -f rt.journal --rules ms.csv.rules ms.csv
```

Our command became an argument to a different command. hledger 1's manual states the rule: a first
word in the general section that does not begin with a dash is taken as the command, overriding the
command line. hledger 2.0 no longer reads that word as the command. It passes it to our command as
an extra argument, so the same import takes `balance` for a file to import:

```console
$ hledger import --dry-run -f rt.journal --rules ms.csv.rules ms.csv
hledger: Error: data file "balance" was not found.
Please create it first, eg with "hledger add" or a text editor.
Or, specify an existing data file with -f or $LEDGER_FILE.
```

Both examples error, but other configs would not. A config could inject `--auto`,
`--forecast`, `-b`/`-e`, `--depth` or `--alias` into invocations whose output we *parse* and whose
results we *append to the user's journal*. Explicit flags do beat config ones (verified: `-O json`
on our command line beats `-O csv` in a config). So the danger is not only breakage. A config file
would decide what our subprocesses do, instead of Ledgeline.

This has two consequences:

- **The flag goes first, ahead of the subcommand**, because hledger 1's injected command word is
  prepended to the argument list.
- **The version probe is the one exception, and only on retry.** `--no-conf` did not exist before
  1.40, so a 1.39 binary rejects it as an unrecognised flag and the probe would learn nothing. The
  user would then lose the actionable "hledger 1.39 is older than 1.40" banner. So an unparseable
  answer is retried once without the flag. That is safe in this one case. The retry only happens on
  a binary that has just rejected the flag, which is too old to read a config at all, and the
  result is only compared against the minimum version.

The test is an **argument-level lint** (`import_api::tests::every_import_invocation_disables_config_files`)
plus a companion that counts `.invoke(` call sites, so a new invocation cannot be added without the
flag. A behavioural test would need a hostile `hledger.conf` planted above the test runner's
working directory, which is this repository, and it would break every other test in the run. The flag is also
observed arriving at a real process in `tests/prefs.rs`.

## Two journals for writing and for reckoning

> **The file an import is written TO is not the file its balances are computed FROM.**

An import appends to one file, for example `2026/2026.journal`. A balance is a property of the
whole tree, so it is computed from the **root**, the journal Ledgeline was opened with. In a
single-file journal the two are the same file and nothing here matters. In every split layout
they are different files, and treating them as one caused both of the bugs below.

`import_api::Plan` therefore has no field called `journal`. It has `target` (the write
destination) and `root_journal` (what everything is reckoned against). A single field named for
neither job is how the two got confused.

### Why the import disables balance assertions

> **`hledger import` runs with `--ignore-assertions`. Removing it does not restore safety.**

`import` is the only invocation that reads the target file *alone*, with one `-f` naming a fragment.
A balance assertion inside an included fragment **cannot be correct in that context**, because the
balance it asserts accumulates through files hledger was never asked to read. Turning it off loses
nothing. This was verified against hledger 2.0 and 1.52 on the layout in
`fixtures/import/layouts/split-year-assert/` (2.0's output shown):

```console
$ hledger -f main.journal check                 # the tree is fine
$ hledger -f 2026/2026.journal import --rules bank.csv.rules bank.csv
hledger: Error: …/2026/2026.journal:13:38:
  13 |     assets:bank:checking                          $0 = $900.00
Balance assertion failed in assets:bank:checking
```

A start-of-year assertion carrying the prior year's closing balance is what `hledger close
--assert` writes, and it is a very common way to keep books. Without the flag, the import failed
for every journal kept this way. The assertion is meaningful at the root, where hledger still
evaluates it.

Ledgeline passes the long form. On hledger 2.0 the short `-I` also means `--ignore-lots`.

The flag does not lose either of these, both checked against the 1.52 and 2.0 binaries:

- **Assertions a rules file generates are deferred, not lost.** A `balance` field still emits
  `assets:bank:checking  $-20.00 = $880.00` into the proposed entries. `--ignore-assertions` leaves
  that text alone, and hledger checks it at the root from then on.
- **Nothing that was ever checked stops being checked, on 1.52.** hledger 1.52 does not evaluate
  CSV-derived assertions during an import at all. Importing a `balance`-field CSV asserting
  `$880.00` into a journal holding `$100.00` exits zero, so the only assertions the flag suppresses
  are the target fragment's own. hledger 2.0 does check them during an import: without the flag
  that import exits 1 and writes nothing (`--dry-run` exits 1 too). With the flag, 2.0 behaves as
  1.52 does, and the generated assertions are checked at the root once written, as above.

The flag goes on **that one invocation and no other**, the same rule `--alias` follows. A unit
test asserts the import carries it ahead of the subcommand.

### How the statement balance is checked

`import/statement.rs` asks the Reconcile page's question of the books *as the import will leave
them*: the whole tree read from the root, with the proposed entries on the end of the target
(`JournalEditor::open_with`). hledger isn't run for it, whichever engine imports. It opens a
`reconcile::Session` for the account on the statement's day and tries these sets of entries:

1. everything the rule for a statement says is on it, which leaves out what is tagged
   `outstanding:`;
2. if that doesn't match, the entries that are cleared or came from the bank, the new ones among
   them, when that is the only such set that matches (`reconcile::explain`'s `exact`) and nothing
   looks entered twice.

When neither matches, the difference is that of the first set, and the first of `explain`'s ideas
is the note under it. When one does, `reconcile::finish` is run on the copy, so the preview knows
whether the statement can be recorded. The commit does the same before it writes anything, and
refuses a balance that doesn't match. After the append it runs once more on the real editor and
saves. A balance that matches but can't be recorded (a later statement exists, or no place in the
file holds the right balance) doesn't stop the import. The preview says why.

The day is the request's `balanceDate`, else the one the file gives (OFX `DTASOF`), else that of
its newest row.

### New rows in a reconciled period

`statement.rs` runs `reconcile::settle_added` over the same copy for every import, whether or not
there is a statement balance to check. A new row dated in a reconciled period is tagged
`outstanding:` with the first statement that covers it, whether or not that statement matches. The
exception is a statement that doesn't match and does with the new rows: they stay untagged, so
they are on it.

The balance check of that day, and each later one the rows change, is corrected when it passed
before. One that failed before is left alone, even when the same import corrects another, until a
change makes its statement match that didn't. It is then set to what the books hold. An import
does that with the rows the statement was missing. A person does it by setting an entry
aside (`set_aside`), or by changing or deleting one (`settle`). `corrected` says that a statement
matches only when its balance check passes too. Only the
figure changes (`EditOp::SetAssertedQuantity`), in the number style it had. When that can't be read
back, the amount is written as a new one would be.

`corrected` on the dry run and the commit lists each such statement, with its account, its date and
a sentence to show, worked out from the tags that were written. `ledgeline import` prints the
sentence.

Three things refuse the import, because hledger wouldn't read the journal afterwards. The dry run
gives the reason in `refused`, and `ledgeline import --dry-run` fails with it:

- a balance somebody wrote would fail;
- an entry whose amount hledger works out from a balance would stop adding up;
- the bank's running balance, which a `balance` field puts on the new rows, doesn't match
  (`KeepError::BankBalance`). Entries the bank hasn't seen can explain that, so the message says
  so and names the field.

An unattended sync has nobody to tell, so these don't stop it: the rows go in, tagged, and the
balance that is wrong is logged. It does stop, before it writes, when a statement's own check
can't be corrected: the check is in a file Ledgeline doesn't change, automatic posting rules add to
the account, or an entry on the statement takes its amount from a balance (`KeepError::Assigned`).
Once the rows are in, an error is only logged, because the import state has to be saved or the next
sync would add them again.

Any error after the journal is locked reads the files from disk again before it returns.

### Why it reads the root

Reading the target instead caused two failures, and the second is worse:

| | what the user saw |
| --- | --- |
| target holds an assertion | no computed balance and a **refused commit**, quoting hledger's complaint about a start-of-year line the user never typed |
| target holds none | a plausible balance that is silently wrong by whatever the other files hold: `$2043.55` where the truth is `$2038.55`, `matches: false`, and no error anywhere |

`import_endpoints.rs` tests both against the committed
`fixtures/import/layouts/split-year-assert/` tree, and asserts the right number *and* the wrong
number. Equality with the wrong one is the bug, so a test that only checked the right one would
pass whenever the two coincided.

The post-import ordering check stays on the target. Date order is a per-file property, and
`sort::plan` is our own pure pass over the file's text.

## Keeping a rules file's `skip` count correct

> **`skip N` is counted against the file the BANK produced. Our conversion strips the preamble,
> so Ledgeline pads every copy hledger reads until `skip N` lands on the first data row again.**

hledger has no header concept. `skip N` discards N *records* and every record after them is
data, so a rules file written for a two-line preamble plus a header says `skip 3`. Ledgeline
converts that download to a canonical CSV with the header on line 1, and then hands the converted
statement to the same rules file. Verified against hledger 2.0 and 1.52:

| the file hledger reads | `skip` | transactions |
| --- | --- | --- |
| the raw download (2 preamble lines, header, 3 rows) | 3 | 3 |
| our converted CSV (header, 3 rows) | 3 | **1** |
| our converted CSV (header, 2 rows) | 3 | **0** |

The exit code is **0** every time, with nothing on stderr. The user's own correct rules file and
their own statement produce a silently truncated import that reports success. On a short
statement every transaction is lost. On a long one it is worse, because some transactions do
arrive and the loss is harder to notice.

`convert::align_to_skip` fixes the count by prepending **`skip - 1`** empty records. One
accounts for the header, which hledger still skips, and the rest stand in for the preamble that
is gone. `skip 0` and `skip 1` are already correct against a header-on-line-1 file
and are returned byte for byte, so nothing about an import that works today changes.

Three details were measured, not chosen:

- **The padding cannot be blank lines.** hledger discards a truly empty line *before* `skip`
  counts, so blank padding is invisible to it and the transactions are still skipped. It has to be
  a record that is empty but present: `,,`, the same shape a spreadsheet's own CSV export writes
  for a trailer row. A one-column table pads with `""`, because there RFC 4180 gives an empty
  record and an empty line the same bytes.
- **The padding is as wide as the table.** A person who opens the file still sees a rectangle,
  and our own re-read counts those lines as blank *rows* rather than as ragged lines.
- **It is applied per rules file, not once.** Candidate scoring runs each candidate's rules file
  against the same statement and they do not agree on a `skip`, so `Stage::aligned` writes one
  copy per distinct value. Before this, a genuine `skip 3` candidate was scored against a file it
  could not read. It scored **1.0** on the one transaction it reached, a perfect mark for
  importing a third of the statement.

These are the places that read an aligned copy:

| What reads it | How it is aligned |
| --- | --- |
| candidate scoring's `print` | `Stage::aligned(candidate's skip)` |
| the dry-run, the dedup measurement, the alias diffs, the balance preflight | `Stage::materialize(…, plan.skip)` |
| the commit's `import` and `--catchup` | the CSV written to the user's destination |

Note the last row: **the CSV a commit saves carries the padding.** It has to. Those two
invocations must read the destination file, or hledger would key `.latest.NAME` to a name in a
temp directory that is about to be deleted. An unpadded file there would make the commit import
the wrong rows and report that count as the full count. It is also the file the user keeps and
re-imports later, from this screen or from a terminal, with that same rules file. The padding
makes both imports read the same rows. `save-csv` writes the
canonical CSV unpadded, because that route has no rules file and so no `skip` to align to.

The **canonical** staged CSV (`Stage::data()`) is never padded. The preview is rendered from
it and `save-csv` keeps it. `matching::prefilter` and `sample_dates` work on the in-memory
`Tabular` rather than on any file. They already compensate for the stripped preamble there, so
padding that copy would compensate twice.

`fixtures/import/delimited/preamble.csv` and `preamble.csv.rules` are the test pair, and both
checks that use them assert the **wrong** number as well as the right one:
`converted_and_aligned_imports_what_the_raw_download_does` (core, `LEDGELINE_HLEDGER_CONVERT_CHECK`)
and `a_rules_files_own_skip_still_counts_after_the_preamble_is_stripped` (server,
`LEDGELINE_HLEDGER_IMPORT_CHECK`, covering the candidate card, the dry-run and the commit).

## Which engine runs an import

Imports run on [the native rules engine](#the-native-rules-engine), which needs no hledger.
`import/engine.rs` holds its side of each step, and `PlanEngine` in `import/pipeline.rs` picks the
engine once per plan:

- **Native**, the default. The rules file is loaded and run over the staged CSV when the plan is
  resolved, so every later step (dry run, alias effect, review rows, balance, assertion, commit)
  reads the same `Conversion`.
- **hledger, as a fallback.** When the engine refuses a construct it doesn't run (an
  `ExecError` marked `unsupported`: an encoding it can't decode, a regular expression whose
  meaning differs from Rust's, `timezone`), the plan runs on hledger instead, if one resolves.
  Any other engine error is the answer, shown as it is. The iOS build has no hledger, so it never
  falls back.
- **hledger, by preference.** The hidden global preference `engine = "hledger"` (global
  `ui-prefs.toml` only, never `ledgeline.toml`) sends every import to hledger, for comparing the two
  by hand. With no usable hledger it reads natively.

The same choice (`engine::choose_print`) is made by every other reader of rules files: candidate
scoring (`matching::signals_from_journal`, the native twin of `signals_from_hledger_json`), the
three rule previews on the import screen and in the Journal view, bank sync's link preview and
share identity check, and the assistant's check of a rules file it proposes. A preview whose
rules file reads natively reads its edited copies natively too, so the comparison is between
rules, never between engines.

`/api/import/capabilities` says which engine imports run on (`engine: "native" | "hledger"`), so
the screen only asks for hledger when the engine needs it.

Two parts of a native import differ from the hledger path:

- **The converted CSV.** Ledgeline stages every statement as a comma-separated UTF-8 CSV, so a
  rules file's `separator` and `encoding` (which describe the bank's file) are set aside when the
  engine reads the staged copy. hledger applies them to the converted file, which is how a
  `separator ;` rules file misread its rows before.
- **The writer.** The proposal is written by core's journal writer
  (`engine::render_entries`, through `edit::format_transaction_grouped`), one entry followed by
  a blank line, in each commodity's decimal mark and digit groups as `hledger import` writes them
  (`engine::WriteStyle`): a `commodity` directive's, else those of the first amount in the
  journal written with digit groups, else no groups and the journal's `decimal-mark` (or `.`).
  Each amount keeps the statement's places, and a grouped whole number ends in its decimal mark
  (`$1,234.`), as hledger writes it, so the text reads back as the same number with or without
  the directives. An amount the rules left out stays out. The equivalence test
  `the_appended_entries_are_hledgers_own_import` imports the same statement with
  `hledger import` and compares the two journals by value with the oracle's comparator.
- **Conversion costs.** An entry balanced by two commodities (`$-1000.00`, `925.50 EUR`) is
  written with the cost hledger infers made explicit (`$-1,000.00 @@ 925,50 EUR`, or `@` when the
  first commodity has several postings), by `implied_costs::make_costs_explicit`, after a blank
  leg is blanked: an entry with a blank leg infers no cost. hledger main's `import` infers the
  same cost but writes the two amounts alone, as `importExplicitCosts = false` does, so
  `tests/import_written_style.rs` compares that form with hledger's text.
  `tests/import_written_costs.rs` reads both forms back, in core and (live) in hledger, against
  hledger's own read of the statement.

## The engine proposes; Ledgeline appends

> **The engine never writes a user's journal. It previews, and it remembers.**

The commit runs three steps where the obvious design would run one:

1. The dry run → the deduped proposal (`hledger import --dry-run` on hledger);
2. Ledgeline appends that text, unaltered, with `edit::atomic_write`;
3. The catch-up → `.latest.NAME` / `.seen.NAME` written beside the data file (natively, through
   `exec::dedup::after`, and only when they change; `hledger import --catchup` on hledger).

### Why

It makes **the preview the bytes.** The text the dry-run route returned is the text the commit
appends. It is the same string, not a second rendering of the proposal that could differ from the
one the user approved on screen. The rest of this section depends on that. The byte-compatibility
test can compare whole files, and the entry count is taken from the text that was written.

Splitting the write also means Ledgeline performs the one atomic write it needs, and the state
files are written only after it. They stay in hledger's format, byte for byte, so a book can be
imported into by Ledgeline and by `hledger import` in turn.

### Commodity style: why imported amounts keep hledger's own spelling

> **Read this before proposing to re-print imported entries in the journal's declared style. It
> was built, it worked, and it was removed on purpose.**

A journal declaring `commodity $1,000.00` receives `$165.2` and `$-405` where its author writes
`$165.20` and `$-405.00`. That is a real but minor annoyance, and it is **accepted**.

The facts, all verified against hledger 2.0 and 1.52. The output below is 1.52's. 2.0 gives the same amounts, aligned further right unless it is given `--layout=hledger1`:

- `hledger import` applies a declared commodity's **digit-group separator** and *not* its **decimal
  places**, and no flag on `import` changes that. `-c/--commodity-style` makes no difference to its
  output, and `--round` is rejected outright:

  ```console
  $ hledger -f main.journal import --dry-run --rules bank.csv.rules bank.csv
      assets:bank:checking           $-405        # CSV said `-405`
      assets:bank:checking          $165.2        # CSV said `165.2`
      assets:bank:checking       $12,345.6        # separator applied, places not
  $ hledger -f main.journal import --round=soft …
  hledger: Error: Unknown flag: --round
  ```

- **Re-styling does work.** `hledger -I -f - print --round=soft`, fed the tree's own `commodity`
  directives followed by the proposal, produces exactly the wanted `$165.20` and `$-405.00`. It was
  implemented, tested and working (`restyle.rs`, commit `b53323b`) before being taken back out.
  It used `soft` rather than `hard`, because `hard` rounds. hledger's own `--help` says it "can
  unbalance transactions", and it would write a `12345.678` statement row into the books as
  `$12,345.68`.

**It was removed because prepending those directives changes how the entries *parse*, not merely
how they print.**

```console
$ hledger -f 2026/2026.journal import --dry-run …    # the fragment declares nothing
    assets:bank:checking        EUR165.2
$ printf 'commodity 1.000,00 EUR\n\n…' | hledger -I -f- print --round=soft
    assets:bank:checking     1.652,00 EUR             # exit 0
```

That is ten times the money, with no error. It happens here because the import reads a
**fragment**, the file that does not carry the declaration, so hledger writes the CSV's own `.`
while the tree declares `,`.

A value-comparison guard *did* catch it. The guard parsed both texts bare, compared dates, status,
code, tags, accounts, amounts and assertions, and discarded the restyle on any disagreement. The
guard worked, and the feature was still removed. On a multi-commodity book the failure is not a
tenfold error on a bank balance but a **wrong share quantity**. A cosmetic gain does not justify that risk,
even behind a guard that currently works. (The motivating user's own rules file has a commented-out
`#currency $ # messes up stock quantities`, so they had already hit a version of this problem.)

So imported amounts keep hledger's own spelling. The native writer keeps the same rule: the
declared digit groups, the statement's places.
`imported_amounts_keep_hledgers_own_spelling_not_the_declared_style` asserts it, so the behaviour
cannot change back by accident.

If a future implementer wants the declared style, the safe approach is to make the **CSV carry
correctly scaled amounts**. That belongs in the rules file or a preprocessor, where the number is
still only a number. Do not re-print finished entries under directives they were not parsed with.

### The catch-up, and what happens when it fails

`--catchup` records `.latest.NAME` without appending anything. This was verified: the journal is
byte-identical afterwards, the state file is byte-identical to the one a writing import leaves
(including the repeated same-date lines that encode how many records share the newest date), and a
following dry-run reports no new transactions.

If it fails after the append, the journal would hold the entries while the marker still pointed at
the previous import, and the **next** import of that statement would propose them again. So a
failed catch-up **rolls the journal back** to the bytes read moments earlier under the write mutex
and reports the whole commit as failed. That is the same all-or-nothing property
`statement::require_match` gives a mistyped balance. If the roll-back itself fails, the error says so
explicitly and names the duplication risk, because the user has to know about that state.

### Byte compatibility with hledger's own append

Ledgeline copies hledger's append exactly, because when we take over hledger's write we should not
change its output. A dry-run writes its proposal followed by a **blank line**. A real import
appends a leading newline and the same text with that blank line removed:

```text
stdout   "2026-02-01 A\n    …$-405\n\n2026-02-03 B\n    …$165.2\n\n"
appended "\n2026-02-01 A\n    …$-405\n\n2026-02-03 B\n    …$165.2\n"
```

hledger does *not* check whether the file already ends in a newline, so a journal saved without
one gets the first imported transaction on the line straight after the last posting. Ledgeline
reproduces this exactly. An empty proposal appends nothing at all.

On hledger, the appended bytes are hledger's own. On the native engine the entries are core's
writer's, so `the_appended_entries_are_hledgers_own_import` compares the result with a real
`hledger import` of the same statement into a copy of the same journal by value, under the
oracle's equivalence rule. The framing (the leading newline, no trailing blank line) is the same
on both.

## Matching a re-download by row id

> **hledger de-duplicates by DATE, and dates cannot tell a re-downloaded row from a new one.**

`.latest.NAME` holds the newest imported date, and every row at or before it is dropped. That is
right for an append-only download and wrong for the YTD-redownload workflow, where the same row
arrives twice: once as an authorization hold, and again once it settles. The second copy sits
*behind* the marker, is never proposed, and the journal keeps the pending version forever.
Worse, the dry-run's "N rows skipped" count **cannot distinguish "already imported identically"
from "already imported differently"**.

### The id is the bank's, and it needs no new grammar

OFX/QFX/QBO give every transaction a `FITID`, which `convert::ofx` already emits as the `fitid`
column. A rules file names it as the dedup id with one ordinary line:

```
comment id:%fitid
```

`comment` is a top-level assignable field, so this needs nothing added to `rules.rs`. Verified end
to end against hledger 2.0 and 1.52 (2.0's output shown; 1.52 aligns the amounts further left):

```console
$ hledger print -f bank.csv --rules bank.csv.rules
2026-01-05 ! COFFEE SHOP  ; id:FIT0001
    assets:bank:checking                          -4.50
    expenses:unknown                               4.50
$ hledger print -f bank.csv --rules bank.csv.rules -O json | jq '.[0].ttags'
[["id","FIT0001"]]
```

`NAME` and `MEMO` reach their columns as the bank wrote them, with one exception: `id:` where it would start a tag is written `id :`. A drafted file puts the memo in the comment after `id:%fitid`, and the id index reads every `id:` a transaction has, so a memo holding another row's id would make that row look already imported.

A `FITID` reaches the `fitid` column **with its commas removed**. An hledger tag value ends at the first comma (verified against 2.0 and 1.52), and our own `parse::parse_tags` splits the same way. One credit union's Web Connect file writes `20260227 212165 561,516 1,041,790`, which hledger reads back as `20260227 212165 561`. Every row sharing that prefix then shares an id, so the second row is classified against the first and silently left out. `convert::ofx::tag_safe` strips the commas and collapses whitespace runs, and `a_fitid_with_commas_survives_as_a_whole_hledger_tag` pins it. A draft from `rules/generate.rs` writes `comment id:%fitid` whenever the data has a `fitid` column, so a rules file made by Ledgeline is on this path from its first import.

The tag must also come through **our own** parser, and that is the part that matters. `parse.rs`'s
tag extraction puts `("id", "FIT0001")` in `Transaction.tags`, which is what `reimport.rs` reads.
hledger's JSON is never consulted at runtime. The tag key is plain `id` rather than a Ledgeline-private spelling,
because the rules file has to stay readable to somebody running hledger from a terminal.

### An id can remove rows from an import, never add them

The feature depends on this safety property, and it is asymmetric on purpose.

Journals hold transactions imported **before** the rules file grew its `comment id:` line, and
those carry no id at all. If a missing id were ever read as "this row is new", the first
re-download after adding that line would duplicate every untagged transaction in the file. So:

- Rows are **classified** against the dedup-free proposal, from the run with no `.latest` beside the
  CSV. `skipped_by_dedup` already performed that run and now shares it. The rows that need
  classifying are the ones the marker hides.
- Rows are **filtered out of** the ordinary proposal, which is the text a commit appends. Nothing
  is ever filtered *in*.

Each row gets one of four outcomes, and only two of them change anything:

| | what happens |
| --- | --- |
| `new` | no transaction carries this id. Imported as usual, still subject to `.latest` |
| `unchanged` | the journal already holds it, identically. Not imported, not edited, counted |
| `statusChanged` | **only** the clearing status differs, as with a hold that settled. Synced |
| `conflicting` | something a status flip cannot express differs. Reported with the diff, **never** imported and **never** edited |

**"Status-only" means only status.** A hold that settled for a different amount (the tip added at
the till) is `conflicting`, not a sync. A rules file that assigns no `status` field at all produces no status-only rows. Every proposed
row is then unmarked, so a `*` the user typed by hand would read as a status-only difference, and
syncing it would erase their mark. Ledgeline tells whether the file assigns a status from hledger's
own output rather than by reading the rules file, because `import` never marks a transaction by
itself.

The comment is deliberately **not** compared. People annotate transactions they have already
imported there (`; id:FIT0001, reimbursed by work`), and treating a note as a conflict would report
one for every annotated transaction.

### When our parser cannot read the proposal

hledger can propose text our parser refuses. `reconcile_ids` then answers `IdOutcome::Unavailable`
with the parse error whenever the text visibly carries a non-empty `id:` tag (`mentions_id_tag`, a
deliberately loose scan), and `Off` otherwise. A dry run reports it as `idMatchingUnavailable` and
the SPA disables **Write changes**; a commit refuses with a `400`. Treating the failure as "no ids",
which it once did, quietly re-imported every row the journal already held by id. The review queue
has the same failure mode, reported as `reviewUnavailable` instead of an empty `txns`.

### The skipped count beside id matching

`skipped_by_dedup` measures `.latest`'s skips against the proposal **before** the id filter, and
then subtracts the hidden rows the journal already holds by id
(`IdReconciliation::held_behind_latest`). Measured after the filter, every `unchanged` row was also
reported as skipped; counted with the held rows, a re-download of a fully imported statement warned
that its rows were missing from the journal they were already in.

Rows a rules file's own `if … skip` or `end` drops are a different count: `records.skippedByRules`,
data records minus printed transactions. `import_review::align_records` still lines records up in
that case under hledger 2, whose `tsourcepos` is the record's physical CSV line (verified: `skip 3`
puts the header on line 3 of the padded copy and the first record on line 4). hledger 1.52 numbers
transactions `1..N`, which cannot say which record was dropped, so there it stays `aligned: false`.

### The status flip is the ordinary transaction editor

This uses no new write path. `JournalEditor::set_status` already rewrites exactly one
header line's `*`/`!` marker and re-parses to check it, and `edit_api::set_statuses` drives it
through the same `lock_editor` → `bound` → `save_and_publish` sequence, with the same re-sync on a
partial failure, that `PATCH /api/transactions/{index}` has always used.

The flip has three rules about *when* and *where* it writes:

- **It is the last write of a commit**, after the append and the catch-up. The rows it touches are
  rows this import did not import, so nothing above depends on it. A failure leaves a completed
  import rather than a half-written journal. The next run of the same import repairs that state by
  itself, and the error says so.
- **It resolves rows by id under the editor lock, never by a `Tindex` taken earlier.** The append
  moved every transaction after the target file's own end, so `set_statuses` takes a callback and
  receives the journal the editor holds at the moment of the write. The code cannot express a stale
  index at all.
- **It is confined to the import's own target file.** The id index spans the whole tree, because a
  row already imported into an `include`d file must not be imported again. The *write* is confined
  to `journalId`, the one file this request writes. A match outside it is reported with
  `applied: false` rather than written somewhere the request never named. A status sync therefore
  adds **no file** to the set a commit can modify.

Nothing is ever written on a dry-run, so `applied` is `false` throughout a preview.

### Opt-in, byte for byte

A rules file that names no id gets `"idMatches": null`, not an empty object, because "there is no
id to match on" and "there is, and nothing matched" are different answers. The proposal is passed
on as the same `String` hledger produced, without going through the filter. Even when the filter
*does* run and finds nothing to drop, it hands back the borrowed input, so the untouched path
cannot differ by a byte. `fixtures/import/reimport/pending-then-cleared/` has `no-id.csv.rules`
beside `bank.csv.rules`. It is the same file minus that one line, so the two can be run against
the same statement and compared.

## One upload, several accounts

A "download all accounts" OFX holds one `STMTRS`/`CCSTMTRS` per account. QuickBooks Web Connect files from credit unions are the common case. They are never merged: a rules file names one `account1`, and `.latest.NAME` is keyed to the CSV's name. If two accounts shared a CSV, the account whose statement ends earlier would lose rows to the other's marker. So one stage reads **one** statement:

- `convert::ofx::parse_statement(bytes, index)` reads the `index`th statement in document order, and `Tabular::statements` describes them all (last four, `ACCTTYPE`, currency, balance, row count) when there is more than one.
- `POST /api/import/stage` takes the index as `X-Ledgeline-Statement`, which is on the CORS allow-list beside `X-Ledgeline-Filename`. The response carries `statements` and `statementIndex`, and the SPA's account picker re-stages the same file with another index.
- `Stage::statement` remembers the index, so the dry run's `ledgeline import` line carries `--statement N` (1-based), and `cli_argv` stays the one place that spells it.
- The CSV default gets the account's last four (`el.qbo` gives `el-7592.csv`) whenever no rules file names it.

## Ranking ties, and the names that break them

Every QBO converts to the same seven columns, so a rules file written for one bank's Web Connect file scores the same against every bank's. `matching::rank` therefore treats candidates whose scores **show as the same percentage** as tied. Among them, `Ranking::affinity` comes first, ahead of the raw score and the mtime. `NameHints` takes the words of the upload's name, dropping extensions, generic words such as `export` and `activity`, and every number, because a year shared with the wrong file is no hint. It also takes the account's last four. Affinity counts the words that appear in the rules file's id or `account1`, and adds 2 when a run of digits there ends in the account's last four. A word matches only a whole word, so `el` does not match `elevations`. A name never outranks a better shown score, and the rules-file family order (`rules/families.rs`) applies inside the same tie.

## The one invariant everything rests on

> **Item spans partition the file exactly.** `items[0].span.start == 0`, each item ends where the
> next begins, and the last ends at `text.len()`. There are no gaps and no overlaps.

Three properties follow directly from that:

- rendering an unedited document is a concatenation of a partition, so it is byte-identical;
- reordering is a permutation of a partition, so it cannot lose or duplicate a byte;
- editing item 3 splices only inside item 3's body, so items 1, 2 and 4 are the same `&str` slices.

CRLF, a BOM, tabs, column alignment, trailing whitespace and a missing final newline all survive
with **zero special cases**, because nothing is re-rendered that was not edited.

This is why the model is spans over a `String` and not an AST with a pretty-printer. When an AST
meets a construct it does not model, it *silently loses data on save*. The file still parses, but
it no longer says what it said. When a span model meets one, it reports that the item cannot be
edited, which is visible and safe.

## Editable vs opaque

The editor has two separate obligations. Mixing them up is how a span editor corrupts files.

> **(A) Extent must agree with hledger exactly.** If our idea of where an item stops differs from
> hledger's, editing or moving it damages its neighbour. When extent is uncertain, *widen* it and
> put the ambiguous text into one opaque item.
>
> **(B) Classification may be as narrow as we like.** Anything unclassified is opaque: its bytes
> are preserved, it is listed in order, and it can still be reordered. When in doubt, make it opaque.

An `each row` block is one opaque item: its header, then every indented line below it, reading
through empty and comment lines as an `if` block's assignment run does. A column-1 line ends it,
even inside an `ifs` table in the block (verified on hledger main). Its
`account`, `amount` and other lines are never read as top-level assignments.

An `if` block is editable only if every matcher is plain, a **plain line-prefix `&`
AND-continuation**, or one piece of a **same-line `&&` join** (no `!`, no leading `&`/`&&` on the
*first* matcher line), has no match group, and does not begin with `;`/`#`/`*`; every body line is a
known field assignment or a **bare** `skip`/`end`. Everything else, including `if` tables, negated matchers,
match groups and `skip N`, renders as a dimmed read-only card that says *why* it is locked. It can
still be moved.

A block's matchers are therefore an **OR of AND-groups**: a plain line opens a new OR branch, and
each `&` line below it, plus each `&&`-joined piece on any of those lines, is AND-ed onto that
branch. `if\nA\n& B\nC\n& D` selects `(A and B) or (C and D)`, and so does `if\nA && B\nC && D`. The
two spellings compose: `if\nFIRST\n& SECOND && THIRD\nFOURTH` is `(FIRST and SECOND and THIRD) or
FOURTH`. Neither combinator is stored as text. The model represents the AND as *nesting*
(`groups[].matchers[]` on the wire), so no matcher pattern can contain one, and the renderer
only ever *writes* the line-prefix form.

A block may also carry hledger's control flow, as `control: "skip" | "end"` beside the assignments
rather than as an assignment: `skip` drops the matching row and `end` stops reading at it. A block
whose whole body is one of those is legal and needs no assignment at all. Reordering such a block
among other blocks does not change a single imported row (verified), so the rules list moves it like
any other.

Order matters. Every matching block applies, and the **last** assignment to a field wins. The UI
says "later matches win" for that reason.

### Grammar facts that are easy to get wrong

These were verified against hledger 1.52's `RulesReader.hs` **and the binary**, not only the manual,
and rechecked against the hledger 2.0 binary. Where 2.0 differs, the fact says so:

- A **matcher line must start at column 1** with a non-space character. A body line must be indented.
  An indented *blank* line is consumed by the block. In hledger 1 a truly empty line ends it, and
  an indented line after one is an error. hledger 2.0 skips the empty line, so an indented line
  after it still belongs to the block above.
- A `#` or `;` line **between matchers is a regex to hledger 1, but a comment to hledger 2.** We refuse
  to edit such a block rather than lock in one of the two readings. (hledger 2 also rejects an `if`
  whose only matcher lines are such comments.)
- Field-assignment values run **verbatim to end of line**, with no comment stripping. `account2 x ; note`
  assigns the literal `x ; note`.
- The `&` AND-prefix takes **optional** whitespace: `&B`, `& B` and `&\tB   ` are one matcher, and
  the pattern is trimmed at both ends. It works under an inline `if X` header as well as under a
  bare `if`. An **indented** `& B` is not a matcher line at all and hledger rejects the file for it.
- `&` is a prefix only at the head of a matcher line. In `%description &COFFEE` the `&` is a literal
  ampersand in the regex, so that matcher hits nothing containing plain `COFFEE`.
- A **leading `&` on the first matcher line** (`if\n& X`) is accepted by hledger and is a no-op. It
  imports exactly what `if\nX` does. We keep it opaque rather than promise to preserve it.
- A **same-line `&&` is unconditionally** hledger's AND operator, and we read it as one. The split
  needs no surrounding whitespace (`foo&&bar` splits), and there is **no escape**: `[&][&]` and
  `\&\&` read as one regex only because neither holds two *adjacent* ampersands. A single `&` is
  ordinary content, so `A&B && C` is `AND(A&B, C)`.
- **Three or more consecutive ampersands** stay opaque. hledger splits at the *first* `&&` and reads
  the remainder verbatim, so `A&&&B` is `AND(A, &B)` and `A&&&&B` is `AND(A, &&B)`. Splitting on
  every `&&` would silently mean something else. An **empty piece** stays opaque too: hledger rejects
  `if A &&` outright, and `if && A` is an AND with an everything-matching empty regex.
- A **line-leading `&&`** really is an AND-continuation to hledger, same as `&` (`if A\n&& B` and
  `if A\n& B` import identically). We keep it opaque anyway. One `&` already spells continuation, and
  supporting a second spelling would only add another thing to get wrong.
- **Block-level `skip`/`end` take no argument**, and `skip N` is a *different* construct. We verified
  that `skip 2` drops the matching record **and the one after it**, so only the bare form is modelled.
  hledger accepts a control word alongside ordinary assignments (the assignment is never used), and
  accepts both words in one block (`end` wins). We keep the second case opaque, because one
  `control` field cannot say there are two.

An `if` **table**'s extent is terminated by a blank line, so when something is placed after a table
that ran to EOF, the renderer supplies that blank line. Without it the new rule would be read back as
another table row.

## Account aliases

A statement's account column often holds the bank's own words. A real Morgan Stanley export
says `PW Roth IRA - 3077` where the journal says `assets:morganstanley:pw-roth-ira`, and a rules
file that interpolates the column (`account1 %acct`) writes the bank's words straight into the
ledger. The usual workaround is a `source ./x.csv | ./clean.py` line adding a mapped column, which this
codebase **will never run** (see [Security](#security)). So Ledgeline does the mapping itself.

### What reaches an import's CSV

Verified against hledger 2.0 and 1.52, in both directions:

- An `alias` directive sitting in the target journal **does not reach the CSV** during
  `hledger import`. The account comes through unmapped.
- `--alias` **does**, in both `OLD=NEW` and `/REGEX/=REPL` forms. Several compose, and
  `import --dry-run` applies them too, so the preview shows the final names with no extra work.

So Ledgeline reads the journal's own `alias` directives and hands them to hledger as `--alias`.
The user already wrote the mapping. Ledgeline only passes it along.

### The two homes an alias can live in and what each affects

The command-line parity feature depends on this distinction. The two look like the same thing but
are not:

| | applies when hledger READS the journal | applies to an `import`'s CSV |
| --- | --- | --- |
| `alias` directive in the journal | yes | **no** |
| `--alias` in `hledger.conf` | yes | **yes** |

The result is a silent difference between the GUI and the terminal. The same statement, rules
file and journal give two different sets of account names depending on which tool the user ran.
Verified: a plain `hledger import` writes `PW Roth IRA - 3077:cash` where Ledgeline writes
`assets:morganstanley:pw-roth-ira:cash`.

So Ledgeline **reads `hledger.conf` itself** and merges its `--alias` values into the ones it
forwards. Ledgeline reads the file but never passes `--conf`. [No hledger we run reads a config
file](#no-hledger-we-run-reads-a-config-file) exists so that no external file controls our
subprocess, and a config may hold `--depth` or `-b`/`-e`, which would change output we parse.
Taking only the `--alias` values we understand gets the parity without that risk.

Ledgeline looks for the config in these places:

- **Upward from the journal's own directory**, nearest first. That is where a user runs
  hledger for these books, whereas a server process's working directory depends on how it
  happened to be launched.
- **Then `$HOME/.hledger.conf`, then `$XDG_CONFIG_HOME/hledger/hledger.conf`**, as hledger does,
  on the desktop only. `hledger_conf::locate_conf_for` is the only locator.
  Settings › hledger config reads the same file, so the two features cannot disagree about it.
  The divergence notice names the file it found (`~/.hledger.conf`, never an absolute path), or
  says there was none.

**The config's aliases go first.** `--alias` options compose left to right and the first to
match an account wins. Putting the config first means that wherever the two disagree, the config's
answer wins, and the config's answer is what the terminal produces. Putting the journal first
would make Ledgeline disagree with the command line in the opposite direction.

### Whitespace in config aliases, and the escaping rule

> **hledger's config parser splits on whitespace and IGNORES QUOTES.** There is no escape for a
> space.

As far as we could find, this is undocumented upstream, and it is easy to lose time on. All three
of these fail with a parse error:

```
--alias="/^PW Roth IRA - 3077/=assets:morganstanley:pw-roth-ira"
--alias='/^PW Roth IRA - 3077/=assets:morganstanley:pw-roth-ira'
--alias=/^PW Roth IRA - 3077/=assets:morganstanley:pw-roth-ira
```

The workaround is that the pattern is a **regex**, and `.` matches a literal space:

```
--alias=/^PW.Roth.IRA.-.3077($|:)/=assets:morganstanley:pw-roth-ira\1
```

`hledger_conf::conf_argument` applies these rules, in order:

1. **If there is no whitespace anywhere, write it verbatim**, in whichever form the user declared.
   It is identical to what we forward, because it is the same string.
2. **If the replacement has whitespace, refuse.** An account name is matched literally, so there is
   no wildcard to stand in for its space. A mapping that looks installed but never matches is
   worse than a visibly missing one.
3. **If a regex pattern has whitespace, substitute** one `.` per whitespace character (never one per
   run, because `.` matches exactly one character). Refuse when the pattern also holds `[`, where a
   `.` is an ordinary dot, or `\`, where substituting beside somebody else's escape is a guess.
4. **If a plain pattern has whitespace, convert it to a regex.** A plain alias matches the whole
   account name or a prefix ending at a `:` (verified: it rewrites `a` and `a:sub` and leaves `abc`
   alone). That is exactly `/^PATTERN($|:)/` with `\1` carrying the boundary into the replacement.
   **Regex metacharacters are escaped first, then whitespace becomes `.`**. The order matters,
   because otherwise a literal `.` in the bank's name would silently become a wildcard.

**The conversion widens the match in two ways, both deliberately.** A `.` matches any character,
not only a space, and hledger's regex aliases are case-insensitive where plain ones are not (both
verified). A converted alias therefore matches everything the original did and can match a little
more. That is the cost of being able to write it at all, so the resulting line is **shown on
screen before it is written** rather than after.

### Writing a config file

Writing `hledger.conf` is a new write target, and it gets the same safeguards as every other one here:

- **The location is fixed** at `hledger.conf` in the journal's own directory. No component of the path
  comes from the client, so there is no handle to validate.
- **`$HOME` and the XDG config dir are never written**, though hledger reads both. They are outside
  the tree the user pointed us at, they affect every set of books on the machine rather than these
  ones, and a GUI should not quietly edit a home-directory dotfile. A config in force
  *above* the journal's directory is reported and left alone; the fix creates one beside the journal
  instead, and says on screen that hledger uses the nearest file only, so the outer one will stop
  applying.
- **`parse::confine`** (the containment `include` and the rules scan share) runs first, then
  `symlink_metadata`, which must find nothing or a regular file. A symlink is refused, not followed.
- **Content provenance.** The request body carries a revision and *nothing else*. What to write is
  recomputed server-side from the journal's own `alias` directives, so the route cannot be used to
  put arbitrary text into a file hledger reads options out of.
- **The revision is re-checked** immediately before the write, and a mismatch returns 409, with the empty string as the revision
  of "there was no file". `edit::atomic_write` does the write.
- **A new option goes in the general section, not at EOF.** Everything after the first `[heading]`
  belongs to that command's section, so a line appended to a file ending in `[balance]` would be a
  balance-only option. It would look correct and never apply to an import.

Column interpolation composes with it, which is what keeps the rules file small: with
`account1 %acct:cash`, a **prefix** alias rewrites the base and leaves `:cash` intact, so one
alias covers every subaccount rather than needing one per account × type.

### Where the flags go, and where they do not

> **`--alias` goes on every invocation that reads the CSV, and on no other.**

That means `import` and the candidate-scoring `print`. The `import` calls are the dry-run, the
dedup measurement and the real commit. They all use one argv builder, `import_invocation`, with
`--dry-run` as a parameter, so the preview and the write **cannot** get different aliases. Adding
the flag to `print` means a rules card's sample accounts are the accounts the dry-run will propose.

It is deliberately **not** on the balance verifications. Those read a journal, and a journal's
accounts already have the names it was written with. hledger applies the journal's own `alias`
directives when reading, as it always has. Adding `--alias` there would apply the mapping twice,
and a regex alias broad enough to match its own output would rewrite an account that was correct.

### Scope

hledger's aliases are positional and file-scoped. An alias is in force from its line to the end of
its file, applies to anything `include`d after it but never back out to the including file, and
stops early at `end aliases`. All three were checked against the binary.

`--alias` is global and has no way to express any of that, so Ledgeline forwards **every alias
not closed by an `end aliases` in its own file**. That is the set in force where an import appends. An
alias the user explicitly bounded is listed, is editable, and is never forwarded, with the reason
on screen. Which file an alias is in does not change whether it is forwarded. That is a
simplification, and to make up for it the whole set is shown rather than applied invisibly.

### Ledgeline reads aliases but does not apply them

`Journal.aliases` is populated and `Journal` account names are left exactly as written. This is a
deliberate narrowing of `parse.rs`'s "reject rather than misparse" rule, and that module's docs
explain it at length. In short, an `alias` line used to fail the **whole** journal, so a user who
had one could not open their books here at all, and an import cannot write into a journal that
will not parse. Applying the `/REGEX/` form would mean reproducing hledger's regex
dialect (Haskell `regex-tdfa`, POSIX ERE, case-insensitive, `\1` in the replacement) over every
account name in someone's books, and Rust's `regex` crate is a different dialect. A near-miss
would be a silent wrong answer, while declining is visible. The Account Aliases tab in Settings
says this explicitly, and a test checks the sentence.

**The one narrow, deliberate exception** is the QuickBooks Online Journal import. That pipeline cannot go through `hledger import` at all
(there is no rules-file construct for "keep reading rows until a total line closes the group"), so
it has to compute an account's hledger name itself before it can write a transaction. It does the
narrowest possible version of what this section otherwise refuses: **plain** (non-regex) alias
matching only. That means exact string equality, plus hledger's own rule that a plain alias also
matches a prefix ending at `:` (the same rule `hledger_conf::conf_argument`'s module docs verify: "it
rewrites `a` and `a:sub` and leaves `abc` alone"; see `ledgeline_core::qb_import`'s module docs for
the full argument). A `/REGEX/` alias is never used there either, and the account it might have
matched is reported as unmapped.

### What the editor refuses to model

The alias editor follows the same approach as the rules editor, applied to single lines. `AliasDoc`
splices **only** the pattern and replacement extents of the line being changed, so the `alias` keyword, the `=`, and every space
between them are re-emitted verbatim and a column-aligned block stays aligned with no alignment
code. `verify` then re-renders, re-parses, and requires every unedited alias line to come back
byte-identical. The server adds a whole-journal re-parse with the edited text in memory, and only
then writes.

A line it cannot promise to rewrite is presented **read-only** with the reason, exactly as an
unclassified rules construct is:

| Lock | Why |
| --- | --- |
| `commentLike` | A `;` or `#` on the line. `alias a = b ; note` declares the account **literally named** `b ; note`, because hledger does not treat it as a comment (verified). Rewriting would lock in a reading its author almost certainly did not intend. |
| `empty` | An empty pattern or replacement. There is no separator to re-emit, and no mapping. |
| `delimiter` | `=` inside a plain pattern (hledger splits at the first one, so the line does not say what it appears to) or `\/` inside a regex one. Re-escaping is a guess. |
| `control` / `tooLong` | A byte this module will not write, or too many of them. |

Reordering is not offered at all. Aliases are positional, so a reorder changes meaning even though
it looks cosmetic. An inserted alias goes immediately after the file's last alias line. That is
the furthest-forward position that is still in force where an import appends and cannot change
what anything already in the file means. If there is no alias line, or an `end aliases` would
otherwise close it, the alias goes at EOF.

### What the user sees before committing

An account rewrite must never happen silently right before an irreversible write, so the dry run
reports the renames. They are **measured**, not inferred. The engine repeats the
same import with no `--alias` at all and diffs the two proposals, so the before/after pairs are
hledger's own answer rather than our reimplementation of its regexes. It is the technique
`skipped_by_dedup` already uses, and it costs one extra subprocess only when the journal declares
an alias. An empty rename list means the aliases matched nothing in this statement, and the
section stays hidden.

The same panel shows the **command-line divergence notice**, measured the same way. The engine
repeats the import with exactly the aliases a config file supplies, which is what a terminal
would apply, and diffs that proposal against the one on screen. With no config file the two
baselines are the same command line, so the second measurement is free. With one, it costs a
third `--dry-run`.

Measuring matters more than comparing alias *strings*. A user who hand-wrote an equivalent
mapping into their config in their own spelling sees no notice, which is correct for a config that
already works. When they do diverge, the notice names the accounts that would differ,
shows the exact `--alias` lines the fix would write, lists any alias that cannot be expressed in a
config file with the reason, and offers the one-click fix. `web/src/lib/imports/aliasModel.ts` holds
every sentence and every decision (`parityNotice`, `parityWarning`, `parityFixLabel`,
`canInstallParityFix`); `ui/DryRunPanel.svelte` only renders them.

## Importing a QuickBooks Online Journal export

This is a second, separate import pipeline. QuickBooks Online's "Journal" report uses several rows per transaction and is already
double-entry. hledger's CSV rules engine has no construct for "keep reading rows until a total
line closes the group," so this format cannot go through `hledger import` at all. Ledgeline parses
it itself (`ledgeline_core::qb_journal`) and writes transactions directly
(`ledgeline_core::edit::JournalEditor::add_transaction`), matching each QuickBooks account against
the journal's own plain aliases (see [the one narrow, deliberate exception](#ledgeline-reads-aliases-but-does-not-apply-them) above) rather than
guessing. Ledgeline detects a `.xlsx` export dropped onto New Transactions and switches to a dedicated
panel. The same file also works from the command line
(`ledgeline import -i Journal.xlsx -j main.journal`, with no `-o`/`-r`; see `ledgeline import --help`).

How to export the report and map accounts is on the user page, [Importing from QuickBooks](../imports/quickbooks.md).

Re-imports are deduplicated by QuickBooks' own Trans #, which every imported transaction carries as an `id:` tag. The commit uses the same id index as the CSV/OFX path's [re-download matching](#matching-a-re-download-by-row-id): a transaction whose id is already in the journal is left alone, and one whose id is present but whose content differs is reported as a conflict and never overwritten. That is why re-running "All dates" every time is safe, and it is the recommended practice.

## What a source calls each account

Quicken, QuickBooks and the rest name accounts their own way. `ledgeline_core::source_names` finds the journal account a name stands for, and says how to remember an answer. It looks in this order:

1. The answer the user just gave, then an `original:` tag for that name.
2. For the nearest name above it (`Auto` for `Auto:Fuel`) that has an answer, a tag or a plain alias: that account, and the rest of the name. A tag wins over an alias for the same name.
3. An account declared under that very name.

Names two accounts both claim have no answer. Only an account's own tag counts: hledger passes tags down to sub-accounts, where each would claim the name again. A category is never read as a child of an account with the same name.

The commit request's `mapping` holds the answers, by the file's name for each account:

```json
{
    "stageId": "f3a1…",
    "mapping": {
        "Checking": {"account": "assets:bank:joint"},
        "Food": {"account": "expenses:food"},
        "Old Loan": {"account": "liabilities:loan", "kind": "other-liability", "type": "L"}
    }
}
```

`kind` and `type` are only needed to overrule what the preview said a name is. Everything is written in one save: declarations, tags, then entries. `ImportWrite` carries all of it, so when any part is refused, every file stays as it was.

- An account nothing declares is declared, with a type, `clearing:` when it is where transfers pass through, and the source's description of it as the note. The note comes first, so that it reads as text: `account assets:bank:joint  ; Joint account, type: C, original: Checking`.
- A tag is written only when the journal would not already read the name that way. A name moved to another account loses its old tag.
- An account already declared keeps what is written there. It gets the source's description only when it has no note.

A tag's value ends at a comma, so commas become spaces, and names are compared after the same change. When that makes two names of one file the same and they belong to different accounts, the one with the comma is escaped: `original: Meals%2C Travel`. The response lists names that could still not be remembered in `notRemembered`, and what was written on accounts in `declared`:

```json
{
    "imported": 1204,
    "declared": {
        "declared": ["assets:bank:joint", "liabilities:loan"],
        "tagged": ["expenses:food"],
        "skipped": [],
        "files": ["accounts.journal"]
    },
    "notRemembered": []
}
```

### The mapping screen's API

All of these are under `/api/import/qb-journal/{stageId}`, for every whole-book source. None of them writes to the journal. The user's answers are not kept on the server: a request carries the ones made so far in `mapping`, in the commit's shape.

| Request | Answers |
| --- | --- |
| `GET …?mode=` | The preview with nothing answered |
| `POST …/preview` | The preview with `mapping` applied |
| `GET …/examples?name=` | A few entries that use one name |
| `POST …/entries` | The entries as review rows, a page at a time |
| `POST …/details` | What the entries imported before are missing of the file, a page at a time |
| `POST …/similar` | New entries that look like ones the journal has from somewhere else, a page at a time |
| `GET …/problems?offset=&limit=` | The records that can't be read, a page at a time |
| `PUT …` | The file read again, after the user corrected it |

The preview stays small whatever the size of the file: it has the names and the counts, and no entries. The examples below come from one file with six entries and a seventh that can't be read. `mode` is `rename` or `keep` in the two `POST` bodies as in the query.

**The preview.** `POST …/preview` with the answers so far. A name may have a `kind` and no `account` yet, which changes what is suggested for it. A commit refuses such a name.

With `"suggested": true`, a name with no answer counts as going where it is suggested to, so `idMatches`, `review` and `arrival` are those of importing now. The screen always asks this way. `"fixes": [{"id": "…", "date": "2026-01-11"}]` corrects records that can't be read, each with a `date`, an `amount` or both, by the `id` it has in `problems`. The `entries` and commit requests take `fixes` too.

```json
{"mapping": {"Food": {"account": "expenses:food"}, "Checking": {"kind": "cash"}}}
```

Both previews have these among their fields. Two of the four `sources` are shown:

```json
{
    "unmappedAccounts": ["Checking", "Gifts", "Old Savings"],
    "sources": [
        {
            "name": "Food",
            "role": "category",
            "kind": "expense",
            "group": "sure",
            "check": null,
            "description": "Groceries",
            "entries": 4,
            "firstDate": "2026-01-05",
            "lastDate": "2026-01-08",
            "total": "46.50",
            "account": "expenses:food",
            "answeredBy": "chosen",
            "statement": null
        },
        {
            "name": "Old Savings",
            "role": "transfer-target",
            "kind": "tracked",
            "group": "check",
            "check": {
                "reason": "not-in-file",
                "message": "Transfers name this account, but the file doesn't hold it. It may be closed, or left out of the export."
            },
            "description": null,
            "entries": 1,
            "firstDate": "2026-01-10",
            "lastDate": "2026-01-10",
            "total": "100.00",
            "account": "assets:Old Savings",
            "answeredBy": null,
            "statement": null
        }
    ],
    "review": null,
    "problemCount": 1,
    "problems": [
        {
            "id": "…",
            "line": 53,
            "account": "Checking",
            "text": "D1/11/26\nTnothing\nPBad\nLFood",
            "reason": "\"nothing\" isn't an amount",
            "fix": "amount",
            "amount": null,
            "reconciled": false
        }
    ],
    "arrival": null
}
```

- `sources` has every name an entry uses, a parent before what is under it. `name` is the key of an answer in `mapping`.
- `role` is `account`, `transfer-target`, `category` or `derived`, and `null` for a source that says nothing about its accounts, such as QuickBooks. `kind` is `bank`, `cash`, `credit-card`, `other-asset`, `other-liability`, `investment`, `tracked`, `income`, `expense`, `equity`, `opening-balance`, `adjustment`, `transfers` or `no-category`. It is the user's own once they chose one.
- `group` is the part of the screen: `accounts` for what the file holds, `check` for what to ask about, `sure` for the rest. `check.reason` is `not-in-file`, `type-unknown`, `no-category`, `looks-like-transfers`, `name-suggests-other`, `mixed-signs`, `few-entries` or `claimed-twice`. An answer, or a kind alone, settles the check, so the name has another group in the next preview.
- `total` is a plain decimal, or `null` when it is too large to add up.
- `answeredBy` is `chosen`, `original`, `alias`, `same-name` or `kept`. It is `null` when `account` is only a suggestion.
- `review` is `null` until every name has an account, like `idMatches`. Then it counts what a review would cover: `{"all": 6, "unknown": 1}`.
- `problems` has the first 200, and `problemCount` counts them all. `fix` is what a correction has to say, or `null` when only the file can be corrected. An `id` stays the same when the file is read again.
- `statement` is the balance the file itself gives an account, `{"date": "2026-01-31", "balance": "760.00"}`, from its last statement.
- `arrival` is [the count of the file's own lines](#counting-a-files-own-lines), or `null` while a name has no account and for a file with no lines to count.

**Examples.** `GET …/examples?name=Food` has up to five entries, newest first: the two newest, the oldest and the two largest. `memo` is the first memo that isn't the payee. A name that isn't in the file is a `400`. Two of this name's four:

```json
{
    "name": "Food",
    "examples": [
        {"date": "2026-01-08", "payee": "Green Grocer", "memo": "refund", "number": null, "amount": "-2.00", "others": ["Checking"]},
        {"date": "2026-01-06", "payee": "Green Grocer", "memo": "weekly shop", "number": "101", "amount": "41.50", "others": ["Checking"]}
    ]
}
```

**Entries.** `POST …/entries` lists what the import would write, built with `mapping`. It is a `400` while a name has no account.

```json
{
    "mapping": {
        "Checking": {"account": "assets:bank:joint"},
        "Food": {"account": "expenses:food"},
        "Gifts": {"account": "expenses:unknown"},
        "Old Savings": {"account": "assets:bank:old"}
    },
    "show": "unknown",
    "offset": 0,
    "limit": 200
}
```

```json
{
    "total": 1,
    "entries": [
        {
            "index": 5,
            "date": "2026-01-09",
            "description": "Kite Shop",
            "unknown": true,
            "id": "qif-fb202e560461c48f",
            "classification": "new",
            "fingerprint": "6e-dea7a9986adab4c8",
            "key": "kite shop",
            "suggestions": []
        }
    ]
}
```

- `show` is `all` (the default), `unknown`, for the entries whose category is unknown, or `added`, for those the import adds: not held already, nor probably the same as one that is. `ids` narrows it to those entries. `limit` is 200 unless given, and at most 1,000.
- `total` counts every page. `index` is the entry's place among all of them, counted from 1, whatever page or `show` it came from.
- Each entry is a whole review row, as `/api/review/queue` has it; the example leaves out its postings and tags. Its `id` and `fingerprint` go in the commit's `overrides`.

**Missing details.** The preview's `fill` counts what the entries imported before are missing of what their file says: `entries`, `notes`, `checkNumbers`, `classes`, `tags`, `accounts` and `marked`, the lines that would be marked reconciled. `kept` counts what isn't added because something else is there, and `notEditable` the entries in a file Ledgeline doesn't change. `reconciled` and `reconciledNotes` in it are the preview's own two fields as they would be with the details filled in. `POST …/details` lists the entries, with `"kept": true` those that keep something of their own:

```json
{
    "total": 1,
    "entries": [
        {
            "index": 2,
            "date": "2026-01-13",
            "description": "Lunch out",
            "added": [{"kind": "note", "text": "Lunch / with Ann", "account": null}],
            "kept": [],
            "editable": true
        }
    ],
    "accounts": []
}
```

A commit with `"fillDetails": true` adds them, in the same save as the import, and answers with `filled`. `import/details.rs` decides what one entry is missing. It pairs the entry's lines with the file's by account and amount, then by amount alone. `filling_in_only_ever_adds` checks that nothing written is lost and that the second time changes nothing. A bank statement's dry run has the same counts and list in `idMatches.fill`, and its commit takes `fillDetails` too.

Filling in also marks lines reconciled that an ordinary import leaves alone. `plan_flags_with(…, HeldLines::Record)` plans those as a first import would have.

**Probably the same.** The preview's `similar` counts the new entries that look like one the journal has from somewhere else, and `POST …/similar` lists them:

```json
{
    "total": 1,
    "entries": [
        {
            "id": "qif-2f03a57c7b60d46d",
            "date": "2026-02-07",
            "description": "MARKET 0042",
            "amount": "$-42.10",
            "account": "assets:bank:checking",
            "existing": {"index": 1, "date": "2026-02-07", "description": "Corner Market", "amount": "$-42.10"},
            "same": ["date", "amount"],
            "replaces": false,
            "leftOut": true,
            "ifSame": "Nothing is added, and yours gets the file's id."
        }
    ]
}
```

A commit leaves out only what it names: `"same": [{"id": "qif-2f03a57c7b60d46d", "index": 1}]`, with the `index` of the journal's entry from the list. That entry gets the id. Any other entry is added, so a screen that didn't show the list can't leave anything out. When a named pair isn't one the server finds by then, or its line isn't what it was when it was listed, the commit is a `409` and writes nothing. The answer has each pair it left out in `leftOut`, shaped as above, and their number in `same`. In `arrival`, `matched` counts them apart from `inBooks`.

`import/lookalikes.rs` finds the pairs: the amount and the account have to be equal, and each entry is in one pair at most, the most alike first. `import_similar.rs` says which of the journal's entries it may look at. One with an id that the same source could have made (`ImportSource::can_have_made`) is never one of them, nor is one that can't be edited. An entry somebody typed that was matched to one line of it is looked at again for its other lines.

A new entry is first compared by its line for the account whose register it is in. The screen leaves it out unless it is ticked (`leftOut`), if the journal has all that it moves between the person's accounts and the person's entry would get nothing but an id. Entries with a line for another register are then compared by any line. Those do more than what they look like, so they are listed and added. A new entry is compared even when it is a split that joins a transfer.

`import_typed.rs` says what becomes of the person's entry (`Fit`), and `ifSame` says that in words. Each line of the new one for an account of the person's is looked for in their entry, then in their other entries from up to five days away (`import_transfers::Known::there`). A deposit that has it gets the id of the transfer. A line that is nowhere is written to their entry only when the person says that the two are the same, and only when that has one line left that is for none of their accounts: that line gets so much less. No line is ever taken out, and every `id:` the entry had stays (`import_typed::as_typed`). An entry that lacks a transfer which the journal has by itself can't be updated from the file (`Classified::is_apart`).

A pair with `"same": ["transfer"]` is one that `import_transfers` made. Those are never `leftOut`. `replaces` says that the new entry is a split that takes the place of the journal's, so it is still one more entry imported. One new split can be in several of these pairs. A pair that can't be joined without losing something is a `400`: its entry has no id to itself, its lines aren't the transfer any more, or one has a date or a balance assertion. So is one line of the journal named for two new entries.

**A transfer from two files.** `import_transfers::join` runs on the built entries of a QIF file. A plain transfer that is a line of a split in the journal is `Join::Into` it: it counts as unchanged, and the journal's entry gets its id. A split with transfers in it that the journal has is `Join::Over` them: it counts as new, is written over the first and the rest are deleted. All the entries are replaced in one edit and deleted in another, so the journal is read twice however many there are. The ones that go are emptied in the first: with a transfer counted twice, a balance after it would look wrong and the import would be refused. The merged entry is made before the preview, so a review shows and edits what will be written. Each `Side` and `Line` holds what it was joined with as it was then. The commit looks at it again under the lock, after its own `journalEdits`, and is a `409` when it is something else. An entry with the ids of several sides is never updated from a plain one, which knows less.

Joining two entries that aren't one transfer loses one of them, and nothing shows it. So the journal's entry has to be shown to be the other side:

- Its id proves which of the source's accounts it was read from, and which two it is between. `qif_import::is_transfer_id` and `is_record_id` make the id again from the entry and compare. A resolved account proves nothing: two of the source's can be one account of the journal, and one can be under another.
- Its line is for exactly the account the new side is from, has the same amount in the same commodity, and is no other transfer's. A line of the file that `mirrored` dropped in favour of another copy uses up a line too. Each transfer of a split has a line of its own. Versions before that wrote split lines without memos as one, so several transfers that add up to such a line are joined to it together.
- The file doesn't have the entry's account as well. If it does, the file says what goes with what, and the id of the copy it dropped (`Origin::copies`) finds that.

Two sides of different days are joined after that (`join_near`), up to `TRANSIT_DAYS` apart. The id then has to be right for the entry's own date, and one of the two registers has to go on before and after the other's day: only then does it show that its account has no such transfer that day. As many as can be paired are, and of all the ways to do that it is the one with the fewest days (`qif_import::halves`). To take the nearest first isn't enough: a weekly transfer that takes four days has the next one's half nearer than its own, and then the first and the last are left, years apart. The line gets a `date:` tag, unless a balance assertion for its account is between the two days. Whichever two of several are paired, each register's sum and statement are what they were. In one file `mirrored` does the same, and the entry has both ids from the start. Two of one day always stay together, in one file as from two: they have one id. So for a weekly transfer that takes exactly a week, each goes with the one before it, and the first and the last are named by the balance check.

The first `id:` of an entry is its own, and those after it are of sides joined to it. Only the first says which record the entry is. The exact id of a record on an entry wins over anything that is worked out.

What only looks like the other side is a `Maybe`: it is written, and listed. An entry whose id says that it is of the other register is listed even when its lines don't match any more. The most alike and nearest in date are paired first.

Two tests make books at random. `a_file_per_account_comes_to_what_one_file_does` imports the registers in every order, and holds every account to what one file of all of them gives, or to a difference that is listed. `books_that_come_in_pieces_have_nothing_twice_that_was_not_listed` exports each register in parts, edits the journal between imports, and answers the lists. Nothing may be doubled, lost or changed that wasn't listed, and importing any file again must leave the journal byte for byte as it is. `LEDGELINE_JOIN_RUNS=3000` and `LEDGELINE_PIECES_RUNS=3000` run more of them than the suite does.

Two things are left as they are. When two of the source's accounts are one account of the journal, nothing says which of them a line is of, so their transfers are listed and never joined. And `commodity_for` picks one currency for a file, so in books that hold euros bought with dollars a file in euros has to be imported into a journal whose default commodity is the euro.

**Problems.** `GET …/problems?offset=200&limit=200` has the next ones after the preview's, in the same two fields, `problemCount` and `problems`. The limits are the same as for entries.

**What would be refused.** `refused` on the preview is the reason a commit would give, or null. The preview makes the commit's edit on a copy of the editor (`edit_api::try_import`) to find out, and so does `ledgeline import --dry-run`, which fails with it. The command also fails when the commit would ask first. The preview leaves that question to the commit.

**Reading the file again.** `PUT …` takes the corrected file as the upload that staged it did: its bytes, with its name in `X-Ledgeline-Filename`. The stage keeps its id and its Account List, so the answers made so far still apply.

```json
{"stageId": "a9abf057245e0b65f36cb0e8f4e01003", "format": "qif", "transactionCount": 7, "problemCount": 0}
```

A file from another source, or one that can't be read, is a `400`, and the stage keeps the file it had.

A payee's suggestions come from every entry it has in the journal. `ReviewIndex::staged_suggester` looks each payee up once for a whole page, because looking it up for each entry took time that grew with the square of the entries. `a_whole_file_gets_the_suggestions_each_entry_gets_alone` holds it to what each entry gets when asked for alone.

**The commit.** The screen makes one call, `qbJournalStore.commitStage`, from `commit()` in `QbJournalPanel.svelte`. Its `mapping` names every account on the page, suggestions included, so what is written is what was shown. The answer has `arrival` again, looked for in the saved files, `arrivalFailed` when those could not be read, and `balances`, what each of the file's accounts holds afterwards.

### Counting a file's own lines

Someone's notes once went missing in an import, and nothing said so. `import/audit.rs` counts a QIF file's transactions, notes, check numbers and classes from its raw lines, and compares each record's `D` and `T` with its entry, and `audit_rows.rs` the check numbers and memos of a CSV or OFX statement. Neither shares anything with the readers: a mistake made in both places would agree with itself. Each thing is then looked for in the entry its record became, by `id:` for QIF, and by amount and text for a statement. For QIF an id isn't enough: two records can't have the same line of an entry, so where a line is short one of them is missing, whatever ids the entry has.

It runs on what would be written, and again on the files read back from disk after the save. A statement's rows are looked for in the whole journal as it was reopened, because a file with `include` lines can't be read by itself. `arrivalFailed` says why when that isn't possible. `--strict` makes anything missing an error. The tests break the reader on purpose, once for each way a note was ever lost, and check that the count names the line.

An account can have every record and still come to something else: a transfer that was written twice has an entry for each of its records. So `import/register_sums.rs` adds up the raw `T` lines of each register, and what the journal has in its account from the first day of the file to the last (`arrival.balances`). A register with its opening balance has nothing before it, so there everything earlier counts too. Only a record with that payee is one: an export of some days can start with a correction, or with shares that come in. That second sum has the entries of the file and any other: a paycheck that got a line for money that was there already is only seen by what the account holds. A difference is then explained line by line. `why` is `twice` (each of two accounts has its own entry of a transfer), `one-sided` (its own register lacks it), `category`, `left-out`, `lost`, `again` (an entry of the journal's with the amount of one of the file's from up to five days away) or `other`. `outside` is for an entry from before or after the file's days that can be in it all the same: a transfer that another account's file brought in and that can be the other half of one in this file, or what was typed or came from the bank up to five days from one of the file's with its amount. Such a half is with the same account, and has the same amount less than four weeks away, or one within a tenth of it up to two weeks away; a half that has its other one already isn't looked at. `outside` isn't in the difference, which is for the file's own days. `unsure` is for a minus on an investment's fee or withdrawal that can be money out or money back: the record counts as it was read, so it can be there without a difference. A `twice`, a `one-sided` or an `again` is said even when several cancel out and there is no difference, because the balance is wrong in between. It isn't when what the person did makes up for it, such as a correction they typed. `isKnown` is for a difference that is all of the person's doing: those don't fail `--strict`. An entry that was there before is the person's only when its account has something else in it than the reader makes of the file. A sub-account that the source has no name for is counted as a part of its account (`Known::parts`), if it holds money: an investment's shares aren't. The preview compares what the default answers give, so the screen drops the sums when an answer under "Probably the same" is changed, and the commit makes them again.

**A minus on an investment.** Quicken writes an investment's total without a sign, even for a purchase, and its action says which way the money goes ([QIF on Wikipedia](https://en.wikipedia.org/wiki/Quicken_Interchange_Format)). GnuCash reads the total with its sign (`qif-to-gnc.scm`: `xtn-amt` for income, `(n- xtn-amt)` for `XOut`, `MiscExp` and `MargInt`), so there a minus turns the action round. KMyMoney (`mymoneyqifreader.cpp`) notes that the amount of `MargInt` "is positive, like other investment actions". Other exporters write the sign of the cash ([quicken-qdf-export](https://github.com/barberd/quicken-qdf-export/releases/tag/v1.2)). So `qif_import::given_back` looks for evidence before it reads a minus on a fee or a withdrawal as money back. The balance check has its own reading of the raw lines (`register_sums::Minus`), so that it can disagree with the importer. Versions up to 0.5.1 dropped the minus, and the amount is in an entry's id. A record of one register keeps the id it had (`Built::known_by`). A transfer has the right id, because its other half has that one too, and `QbJournal::earlier_ids` says what it was: when the journal has only the old id, the entry keeps that, and is listed as one that differs. An old id that a record without a minus still has is that record's, and the one with a minus is its reversal. But when the entry already moves what the record with a minus moves, the person has brought it up to date, and the old id is that one's. `LEDGELINE_SIGNS_RUNS=3000` runs more of the random books that hold the two to each other than the suite does.

### Moving names out of aliases

`GET /api/import/original-names` says which `alias` lines only a whole-book import uses, and `POST` moves them:

```json
{
    "moved": [{"name": "Checking", "account": "assets:bank:joint", "journalId": "main.journal", "line": 2}],
    "kept": [
        {
            "name": "Dining",
            "account": "expenses:dining",
            "journalId": "main.journal",
            "line": 5,
            "reason": "rules",
            "message": "Bank imports may need it: bank.csv.rules can use this name."
        }
    ],
    "declared": ["assets:bank:joint"],
    "tagged": []
}
```

`reason` is `pattern`, `entries`, `rules`, `outside`, `account` or `clash`. The journal is parsed without the lines and every account name compared, so an alias goes only when nothing reads differently. A rules file is taken to use a name when any account it assigns could be that name: `account2 %category`, a `fields` list with an account column, or an `include` of a file that can't be found could be any name, and keep every alias.

## Reconciled marks from an export

QIF, YNAB and GnuCash say of each line whether it is reconciled. `ledgeline_core::reconcile` turns that into plain hledger: one `Statement balance` entry per account and commodity, called a **checkpoint**, and a tag on the lines that need one. What it looks like is on the user page, [Reconciled entries](../imports/qif.md#reconciled-entries). Five tag names are used, each defined once in `reconcile/mod.rs`: `reconciled:`, `outstanding:`, `statement:`, `only-tagged:` and `from-import:`.

A posting is reconciled as of a day by the first of these that applies:

1. Its own `reconciled:DATE`: yes when `DATE` is that day or earlier.
2. Its own `outstanding:`: no.
3. It is dated after the day: no.
4. The first checkpoint of its account on or after its date, up to the day: no when that has `only-tagged:`, or when there is none. Otherwise yes.

`plan_flags` picks the shorter way to say an account's marks. It tags the outstanding lines when there are no more of them than reconciled ones, and the reconciled lines, with `only-tagged:`, otherwise. It also takes the second way when the journal has lines of its own in the period, because nothing says whether those are reconciled.

A failing balance assertion makes hledger refuse the whole journal, so a checkpoint is written only when it is shown to pass. The commit makes every edit in one `JournalEditor`: tags, replaced entries, new entries, checkpoints, then the sort into date order. It then checks each new checkpoint against the running balance in hledger's own order. If one fails, the edits are thrown away and made again without it, keeping its account's tags. There is one save at the end, so a failure leaves every file as it was.

Later imports add entries before earlier checkpoints: people export one file per account or per year. `reconcile/keep.rs` takes the `Standing` of every checkpoint before the edits and puts them right after the new entries are in, before the new checkpoints:

- One tagged `from-import:` was worked out from entries, so both its figures are worked out again.
- A balance check that failed before is left alone, unless its statement matches with the new entries and didn't before. It is then set to what the books hold.
- Without the tag, a person's `statement:` figure is the bank's and never changes. `plan_flags` tags the new lines so that they aren't on that statement (`reconciled:` the day after it, or `outstanding:`), and only the asserted balance moves. An import that changes an entry on that statement leaves it not matching, so the commit answers `422` with a question until it is sent `intoReconciled`. New entries never cause the question.
- If every balance assertion passed before and one doesn't at the end, the import is refused. That covers assertions which are not checkpoints.

A CSV or OFX file doesn't say what is reconciled, so its new rows go on a closed statement only when they are what it was missing. `statement::require_room` tries the import on a copy before anything is written, and `statement::land` makes the same change once the rows are in: `reconcile::settle_added` tags the others `outstanding:` and moves the asserted balances. A sync has nobody to refuse to, so it adds the rows and logs a hand-written balance that they make wrong.

A line added on the statement's own day goes below the checkpoint. It counts towards the statement, not the asserted balance.

`tests/reconcile.rs` writes random marks and reads the same set back. With `LEDGELINE_HLEDGER_IMPORT_CHECK=1` it also runs `hledger check` on the result, with hledger 1 too when it is installed as `hledger1`.

## Reconciling an account against a statement

The same tags and checkpoints record a statement a person matches by hand. The rules are in `ledgeline_core::reconcile`, and `/api/reconcile/*` serves them. The routes, with an example of each request and answer, are in the module docs of `crates/ledgeline-server/src/reconcile_api.rs`.

| Module | What it does |
| --- | --- |
| `overview` | The accounts that can be reconciled, most in need first |
| `session` | What could be on the statement of a date, and where its balance starts |
| `draft` | The ticks of a half-done statement, in `.ledgeline-reconcile-<device>.toml` beside the journal |
| `explain` | What a difference could be |
| `finish` | Closes a statement, opens the newest one again, and takes it back |
| `absorb` | Changes a reconciled period without making its statement false |
| `periods` | Whether each reconciled period still matches, for Problems |

`finish`, `remove`, `settle` and `set_aside` work on a clone of the `JournalEditor` and hand it over only when three things hold: every statement written or already there adds up to its own figure, no balance assertion that passed before fails, and both are still so under `--auto` and with the file sorted, when the user has those on. The route then saves once, which is also one change to undo.

A session has a `revision`, a token over what finishing depends on: the rows, their dates, amounts, marks and tags, and the opening balance. `finish` works the session out again and refuses when the token differs. A new category or a moved entry leaves it alone, so an edit made on the way doesn't cost the ticks.

An entry added or changed on a reconciled day would make its assertion fail, and hledger then refuses the whole journal. `affected` compares the reconciled periods before and after a change. If the entry simply wasn't on the statement, `settle` tags its line `outstanding:` and moves the asserted book balances by its amount. The `statement:` figure never moves. A change to something that *was* on the statement is refused: the statement has to be reopened.

`explain` gives an idea only when putting it right would close the gap to exactly zero, and words it as a question. Only a changed starting balance is stated as a fact. It drops ideas that too many entries would fit (more than three pairs that add up, for example), and it never mentions that a difference divides by nine. It stops after 50 ms and says so.

`tests/reconcile_timing.rs` holds the time budgets, on 50,000 generated entries: 10 ms to check every period on load, 50 ms to open a session, and 1 s to finish one that marks 13,000 entries. It is ignored by default because it needs a release build.

## Writing someone else's text

A payee, a memo, a check number or a category name is outside text, and hledger's journal format has no escapes. `crates/ledgeline-core/src/journal_text.rs` holds the one rule for each place such text is written, checked against hledger 2.0.99 and 1.52.4:

| Text | Problem | Written |
| --- | --- | --- |
| Payee `(K.17)HARBOR`, `(K.17 HARBOR` | Read as a code; unclosed, hledger refuses the journal | `() (K.17)HARBOR`, an empty code first |
| Payee `* HARBOR` on an unmarked entry | Read as a status mark | `() * HARBOR` |
| Memo `[12/31]` | Sets the posting's date | `[ 12/31]` |
| Memo `8841: HARBOR`, `date: Friday` | A tag; hledger refuses a bad date | `8841 : HARBOR` |
| Category `Food:`, `A::B`, `Food:{x}` | hledger 2 refuses the account name | `Food`, `A:B`, `Food:x` |
| `;`, a line break | Starts a comment, ends the line | `,`, a space |

The header rule is in the writer (`edit::format_header`) and in the native rules engine, so every write has it. The others are for importers only: what a person types into a comment may well be a tag. A memo column of hledger's own CSV is a journal comment already, so it is left alone too.

Behind them, the editor's read-back guard compares every header field, comment, posting date, account and amount with what was meant, and refuses an edit that adds something only `FindingKind::Strict` would flag. `tests/journal_text.rs` writes arbitrary text and reads it back, and with `LEDGELINE_HLEDGER_WRITER_CHECK=1` compares 1,500 such entries with hledger's reading.

hledger's own `print` and `import` leave the empty code out, so a bracketed payee imported *by hledger* (the fallback when Ledgeline's reader can't run a rules file) still becomes a code.

## Security

A `PUT` keyed by a client-supplied path could **write anywhere**, which is worse than the read
oracle the SEC-6 include guard defends against. Five independent layers guard it, and none
depends on another.

1. **Syntactic id validation**, before any filesystem call. The id may not contain `..`, a leading `/`, `\`, `:`
   or control characters, and must end in `.rules`. A hostile id never reaches the filesystem, and
   the choice between 400 and 404 is made on syntax rather than existence.
2. **Discovery-set membership.** `Discovery::resolve` is the *only* place an id becomes a path. It
   uses exact string equality against a set scanned in that request. `root.join(id)` exists nowhere in either
   crate. `RulesPath` has a private field and no public constructor, so the type system enforces "you can
   only write to a file discovery returned".
3. **Confinement, file type, symlinks.** Writes are confined to the journal's own directory (the
   same root `include` is confined to, via the shared `parse::confine`). A symlink that stays
   **inside** the tree is refused, since its target is listed under its own id and one file must not
   have two. A symlink that leads **out** of the tree is followed on the desktop only, as `include`
   follows it: listed under the link's id, never into a hidden location, never to a folder holding
   the journal's own or one already walked (`dirscan`'s module docs). The pre-write identity check
   follows the link to the file it listed, and the conditional replace writes the target in its own
   directory. Creates (`resolve_new_in`) never go through a link. Only regular files are allowed,
   because a FIFO named `x.rules` would otherwise hang the request forever on `read`.
4. **Content provenance.** Every byte written is either a byte read from that file moments earlier or
   renderer output over validated typed fields. The structure enforces this: the wire's item type has
   **no raw-text variant**.
5. **No path is ever echoed.** Errors quote only the caller's own id. Every resolution failure returns
   the same string, so the route cannot be used to test whether a file exists.

**The most important rule:** hledger's `source` directive accepts `| CMD`, which `hledger import` runs
through the user's shell. So `source`, `archive` and `include` can be kept, moved or deleted, but
never written. Without that rule this endpoint would allow remote code execution. For the same
reason the test suite **never runs hledger against a user's file**, only against fixtures we author.

### Creating a file: the one place a client string becomes a path

> **Layer 2 cannot serve a CREATE.** `Discovery::resolve` only ever returns a file the scan already
> found; a file that does not exist yet cannot be found. So `Discovery::resolve_new` performs the
> **only `root.join(id)` in either crate**, and every guard below is there to make that safe.

1. **Shape**, checked before any filesystem call. This deliberately repeats the check
   `validate_id` makes, because neither layer may assume the other ran.
2. **Discoverability.** No path component may be hidden or in the scan's `SKIP_DIRS`. This is less
   a security guard than a consistency one. A file the scan will never list is a file the user
   cannot then open, which is worse than refusing.
3. **Confinement**, via the same `parse::confine` everything else here uses.
4. **A real, non-symlink parent directory.** **No directory is ever created**, because a rules file
   goes beside a journal that already exists.
5. **Nothing already at the name.**

Guard 5 is *not* what makes it safe, because its answer is stale the moment it returns. The write
uses `create_new` (`O_EXCL`), so the **kernel** refuses an existing file, atomically at the open.
`edit::atomic_write` is deliberately not used. It renames over the existing file, which is right
for a save and wrong for a create.

Two of the four refusals return the ordinary `404`. "Resolves outside the root" and "that
directory is not there" are answers *about the filesystem*, and a route that told them apart would
report whether `/etc/ledgeline/` exists. "Already exists" is safe to report as itself, because it is
only reachable for a confined, non-hidden `*.rules` name below the root, which is the set
`GET /api/rules` already publishes.

Content provenance is unchanged, which is why the write goes through the ordinary `PUT`. A create
is a `revision: ""` request over the same typed item vocabulary, rendered by the same renderer.
`POST /api/rules-create` itself **writes nothing at all**. It drafts the file, and the user saves
it. Drafting a file and writing one stay separate operations that are tested separately.

## Sharing categorization between rules files

`rules/share.rs` splits a manual rules file's `if` blocks into `<account>.categories.rules`, which
the manual file and the bank-sync rules file both `include` as their **last** line. It works purely on
text over the item partition. Moved items keep their exact bytes, everything else stays put, and
`SharePlan::moved_spans` plus `include_offset` let a test reassemble the original byte for byte.

It relies on these facts (hledger 2.0 and 1.52, verified against the binaries):

- `if %NAME` matches only when `NAME` is in the **including** file's `fields` line, so the sync CSV
  borrows the manual file's column names (`plan_share` decides which).
- `%NAME` in a value reads the CSV column only, and an unknown name reads as empty. A block
  that interpolates a column the sync CSV lacks stays in the manual file.
- A conditional assignment beats a top-level one wherever they sit. Among conditionals the
  **last** match wins. Since the include goes last, a block that came before a kept block setting the
  same field would start winning, so it stays too (`KeepReason::OrderDependent`).
- An unconditional `date2 %transacted` over an empty cell is a hard error, so the feed template
  assigns `date2` inside `if %transacted .`.

A file with no `fields` line and no `include` is never offered as an import candidate
(`matching::reads_csv_alone`), because a categories file cannot read a CSV alone.

## The native rules engine

`rules/exec/` runs a rules file over a data file and returns the journal hledger would read from
them, as a core `Journal`. It is a reimplementation of hledger's CSV reader. The behaviour comes
from hledger's manual, its own test suite (`hledger/test/csv.test`) and probes of the binary, and
the import oracle checks it against hledger itself (see [the oracle](oracle.md)). Imports run on it
(see [Which engine runs an import](#which-engine-runs-an-import)).

It also runs `merge by`, `merge while` and `each row`, which hledger added after 2.0. Those come
from hledger's manual, its `hledger/test/csv-merge.test` and probes of the bundled hledger.

`convert_file(csv, rules)` is the entry point. `convert` takes the data as bytes and reads rules
files through a closure, so includes work from any vault. The steps follow the manual's own
description of how rules are evaluated:

| Module | What it does |
| --- | --- |
| `program.rs` | Reads the rules into a `Program`: settings (last one wins, except `skip` and `source`), top-level assignments, `if` blocks and tables, and `merge` rules in their three forms (`merge N`, `merge by REFS`, `merge while MATCHER`). Includes are inlined depth first, relative to the including file. It uses the `rules.rs` parser for the file's structure, so there is one parser for rules files, and parses the constructs the editor leaves opaque (tables, negation, `skip N`, match groups, `each row`). Anything hledger refuses at load time is refused here, with the file and line. It also works out hledger's warnings about the rules. |
| `each_row.rs` | The `each row` block: its nesting by indentation (`if`, `ifs`, `posting`), and the postings it makes for each row of a group. |
| `reader.rs` | Decodes the data (`encoding`, else UTF-8; a byte-order mark is dropped) and splits it into records: the `separator`, else the extension's, strict RFC 4180, quoted values across lines. The top-level `skip N` drops lines of text before any CSV parsing, so a header that isn't valid CSV can still be skipped. |
| `regex.rs` | hledger's regular expressions are POSIX extended ones (regex-tdfa): case-insensitive, leftmost-longest, with POSIX rules for which text a group captures. `(?i)`-style flags and other constructs whose meaning differs from Rust's are refused. Matching uses the `regex` crate, after the pattern is parsed and re-rendered. Capture positions are worked out POSIX's way. |
| `dates.rs` | `date-format` (strptime-like, with hledger's padding rules) and the default `YYYY-MM-DD`/`/`/`.` form. A yearless format gives 1970, as hledger's does. |
| `template.rs` | Field values: `%N`, `%name`, `%(name)`, `\N` match groups and `%{...}` expressions with hledger's functions (`upper`, `replace`, `substr` and the rest). |
| `eval.rs` | Applies `skip`/`end`/`merge` and matches `if` rules (OR of AND groups, `!`, comparisons, `day`/`month`), then works out each hledger field's value. A field's own earlier value is visible to a later assignment; the last assignment wins. The same evaluation runs an `each row` level for one row of a group. |
| `build.rs` | Turns the values into journal text: amounts and their sign rules, currency, unknown accounts, balance assertions, comments, status, code; then the `each row` postings, after the numbered ones. |
| `dedup.rs` | The import state files, `.latest.NAME` and `.seen.NAME`, as plain functions over text. A line hledger can't read stops the import here too. |

The generated text is read back by core's journal parser. That is where hledger reads it too: a
CSV amount goes through hledger's journal amount parser, and the entry is balanced, its
assignments resolved and its expressions rounded as a journal entry would be. Ledgeline's parser
already does all of that to hledger's rules, so the engine does not repeat it. An entry that
doesn't balance is refused, naming the record. Each transaction keeps its record number and line
(`Origin`), and its `dedup uid` key when there is one.

Transactions come out in hledger's order: data read newest first (said by `newest-first`, or seen
from the first date being after the last) is reversed, `intra-day-reversed` reverses each day's
records, and then a stable sort by date.

Errors are our own wording. They name the rules file and line, and the CSV record and its line
once the data is being read. `Conversion::warnings` holds what hledger would warn about, in its
words: a `;` or `)` it had to replace, and matchers that test a later row's field (`%id_2`) where
only one row is there to test.

### What it leaves to the caller

- **`source`.** `source_pattern` returns the pattern for file discovery. A `source | COMMAND`
  data-cleaning command is refused: Ledgeline doesn't run commands named in rules files.
- **Aliases.** Account names come back as the rules produced them. `engine::CliAliases` applies
  `--alias` values afterwards as hledger does (verified): left to right, each on the previous
  result; `OLD=NEW` matches the whole name or a prefix ending at `:`, case-sensitively;
  `/REGEX/=REPL` is case-insensitive and replaces every match.
- **State files.** `dedup.rs` reads and writes their text; where they live is up to the caller.
  `dedup record` keys each record by `#` and 16 hex digits of 64-bit FNV-1a over its field values
  joined by U+001F (merged records joined by U+001E), as hledger does, so the two share a `.seen`
  file. A `dedup uid` whose value is empty falls back to the same hash. When a rules file changes
  between `dedup date` and `dedup uid` or `record`, the first import with anything new still goes by
  the state file that is there, records every row in the new kind, and removes the old file.
- **`timezone`, `%z`, `%Z`.** Refused: hledger converts such times to the computer's time zone,
  so the answer would depend on the machine.
- **`%{...}` reading an hledger field in `merge by`.** Refused as unsupported: it needs that
  field's value for a record on its own, before merging.

### Where it and hledger differ

The oracle lists these in `KNOWN_DIFFERENCES` in `tests/oracle_import.rs`, each with its cause.

- **A yearless `date:` tag in a posting comment.** hledger drops that posting's tags (and doesn't
  set its date); Ledgeline reads the tag. No corpus case has one.

### Behaviours worth knowing

- The entries are read as hledger 2 reads them with `--ignore-lots` (`lots::ignoring_lots`), as
  every import runs it. A lot subaccount in an account rule (`assets:b:{%date, %cost EUR}`) stays
  in the account name, spelled as hledger writes lot names (`{2026-01-15, 1500 EUR}`), with the lot
  on the amount too. An amountless leg is balanced as lot tracking balances it: in units opposite
  an equity account, else at the basis, which becomes an inferred `@` that is not written.
- An assigned `date2` must be a date, even when its value is empty.
- A `fields` list needs at least two names.
- A whole-record matcher sees the record's values joined by commas, whatever the separator.
- In a function call, a regex or replacement that isn't a plain word goes in double quotes, where
  `\\` is one backslash and `\"` a quote: `%{replace(%desc, "\\*[0-9]+", "")}` removes `*1234`.
  Outside quotes, a backslash starts a match-group reference.
- An unnumbered `amount` applies to posting 2 only when posting 1 is not a `(virtual)` one; any
  numbered amount for a posting overrides the unnumbered ones.
- Of several `merge` rules for a record, a matching `if` block's beats the top-level one, and the
  last one written wins. hledger 2.0 does the same with `merge N`.
- An unconditional value's `\N` reads the match groups of every matching `if` rule, one after
  another (hledger 2.0 too); a block's own values read just its own.
- `merge by` compares each following record's values with the first record's, each record read on
  its own; a first record whose values are all empty joins nothing. `merge while` tests each
  following record on its own. Skipped records don't end a group, and `end` does.
- `%FIELD_1` is the first row's field, in every rules file (hledger 2.0 reads it as no field). A
  field declared with a name like `id_2` is just that field, on row 1.
- When `merge by` or `merge while` joins more rows than the rules read (by `%FIELD_N`, in values,
  `merge` rules and matchers) and there is no `each row` block, hledger warns once per file, at the
  first such record, counting the others. `merge N` never warns.
- In a file with an `each row` block, `amount`, `amount-in`, `amount-out` and `balance` are the
  block's: a `fields` list naming a column after one just names it, and a rule setting one
  anywhere else (top level, `if` rule or table) is an error at the first such line.
- In `each row`, a posting's values come from layers of rules: the posting block's own, over the
  block's defaults, over the top-level `currency` rule evaluated for the current row. A field takes
  the first layer that assigns it (`amount`, `amount-in` and `amount-out` counting as one field),
  and within a layer `if` rules beat unconditional values. In `%{...}`, the field's own name is its
  value before this rule (an earlier one in the layer, else the layer below's), and another field's
  name is that field's value for this posting; transaction fields such as `description` are empty
  there, and a reference back to a field being worked out is empty. A posting block's
  unconditional values read the match groups of the `if` rule around it first, then those of its
  own `if` rules. With any `posting` block in the block, a row matching none makes no posting.
- With two plain numbers, `*` and `/` keep the left one's places: `100.00 / 3` is 33.33, `1 / 3.00`
  is 0.

## Concurrency

Each response carries a `revision`, a fingerprint of the file's **raw bytes**. A save must echo it,
and it is re-checked immediately before the write, so if someone edits the file in vim in the
meantime the save gets a 409 instead of silently overwriting their change. The fingerprint uses
raw bytes, never rendered text. A hash of rendered text would miss what we preserve but do not
model (trailing whitespace, CRLF, a table's interior), which is most of a real rules file.

Rules files stay out of the journal watcher, the snapshot and the ETag. A `.rules` change invalidates
no transaction, so routing it through a reload would cost a full reparse for nothing.

## Running the checks

```sh
just rules-check           # every fixture is a rules file REAL hledger accepts
cargo test -p ledgeline-core --test rules            # round-trip + isolation + properties
cargo test -p ledgeline-core --test rules_security   # the scan's guards
cargo test -p ledgeline-core --test rules_generate   # drafting a new file from a CSV
cargo test -p ledgeline-core --lib rules::exec      # the native rules engine
cargo test -p ledgeline-core --test oracle_import    # the engine against hledger's answers
cargo test -p ledgeline --test rules_endpoints
cargo test -p ledgeline --test rules_create_endpoints  # the create boundary
just snapshot-rules-wire   # ONLY when the wire contract changed on purpose

# New Transactions
cargo test -p ledgeline-core --test convert_ofx      # OFX/QFX, incl. the entity matrix
cargo test -p ledgeline-core --test convert_tabular  # delimited + spreadsheet
cargo test -p ledgeline-core --test matching         # rules-file scoring
cargo test -p ledgeline-core --test sort             # format-preserving date sort
cargo test -p ledgeline-core --test journals         # target ranking, by content only
cargo test -p ledgeline-core --test journal_text     # outside text reads back as what was meant
cargo test -p ledgeline-core --lib reimport          # the id classifier's four-way split
cargo test -p ledgeline-core --test reimport         # …over the committed re-download corpus
cargo test -p ledgeline --test prefs          # prefs store + hledger resolution
cargo test -p ledgeline --test import_endpoints  # the /api/import/* routes
```

The opt-in checks run a real hledger binary, so they are **not** part of `cargo test`, which
stays hermetic. `just hledger-checks` runs all of them:

```sh
LEDGELINE_HLEDGER_RENDER_CHECK=1 cargo test -p ledgeline-core --test rules_hledger_render
LEDGELINE_HLEDGER_MATCH_CHECK=1  cargo test -p ledgeline-core --test matching
LEDGELINE_HLEDGER_GENERATE_CHECK=1 cargo test -p ledgeline-core --test rules_generate
LEDGELINE_HLEDGER_WRITER_CHECK=1 cargo test -p ledgeline-core --test journal_text
LEDGELINE_HLEDGER_REIMPORT_CHECK=1 cargo test -p ledgeline-core --test reimport
LEDGELINE_HLEDGER_SORT_CHECK=1   cargo test -p ledgeline-core --test sort
LEDGELINE_HLEDGER_LAYOUT_CHECK=1 cargo test -p ledgeline-core --test journals
LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test import_endpoints
LEDGELINE_HLEDGER_IMPORT_CHECK=1 cargo test -p ledgeline --test import_cli
```

`reimport`'s variant is the only test of the one hledger grammar claim this feature makes: that
`comment id:%fitid` becomes a tag hledger writes, hledger reads back, **and our own parser reads
back**. The first two could hold while the third failed, and then nothing would ever match.

`import_endpoints`' gated half tests the whole import *sequence*. It checks that the
proposed entries come from stdout and the status line from stderr, that a row `.latest` would
silently drop is reported, and that a commit writes exactly one CSV and one journal. Most
importantly, it checks that **balance assertions do not aggregate across two `-f` flags** while the
concatenation does. That failure gives a silent wrong answer rather than an error, so it is the
only bug in this feature a user would never notice.

`rules_hledger_render` is the only check that proves **our renderer emits syntax hledger
accepts**. The round-trip tests only prove we do not damage what we did not touch. `sort`'s
variant proves every sorted output still passes `hledger check --strict ordereddates`, and
`matching`'s compares our scoring against real `hledger print -O json` output.

`journals`' variant is the corpus check: every root under `fixtures/import/layouts/` passes
`hledger check --strict` as committed. Separately, `split-year-assert/`'s target file
*fails* on its own, for the assertion reason, while its root passes. Those two are asserted as a
pair on purpose. "The fragment fails" alone could mean the fixture is broken, and "the root passes"
alone could mean the fragment was harmless. Together they are the reason `--ignore-assertions` is
safe, and if hledger ever stops behaving that way, this check fails before anyone's books are
affected.

