---
title: hledger 2
description: "What changed in Ledgeline 0.5.0 for hledger 2.0: every book is read as hledger 2.0 reads it, the bundled hledger is 2.0, lot tracking, the new problems Ledgeline reports, and what still works with hledger 1.x."
order: 8
tags: [journal, holdings]
---

# hledger 2

hledger 2.0 came out in December 2026. Ledgeline 0.5.0 follows it in two ways:

- **Every journal is read the way hledger 2.0 reads it.** There is no setting for this and no per-book mode. Ledgeline computes its reports itself, so this decides the numbers on every tab.
- **The hledger Ledgeline bundles is 2.0**, on macOS and Windows. Ledgeline runs hledger only for imports, rules previews, bank sync and the assistant's hledger tool.

## Most books don't change

A journal with no lots gives the same numbers in hledger 1.52 and 2.0, so it shows the same numbers in Ledgeline 0.4 and 0.5. "No lots" means no `{…}` lot annotation on any amount and no `lots:` tag on any `commodity` or `account` directive. Ledgeline's test suite checks this against both versions. The few other differences are listed under [Other changes](#other-changes).

Before 0.5.0, a journal that used any of hledger 2's new syntax didn't open in Ledgeline at all. It opens now. That syntax is:

- lots with a date or a label, such as `10 AAPL {2026-01-15, "L1", $50}`, and Ledger's `{$50} [2026-01-15] (L1)` form;
- amount expressions, such as `($92.00 + $15.00) / 3`;
- digit groups written with `_` or `'`, such as `1_000.00 EUR` or `1'000.00 CHF`;
- `assert` rules (see [Assert directive](journal/problems.md#assert-directive));
- `apply year` and `apply account` blocks;
- account aliases written as an `alias:` tag or an indented `alias` line under an `account` directive, and commodity aliases written as an `alias:` tag on a `commodity` directive.

When Ledgeline edits an entry that uses this syntax, the lines you didn't change stay exactly as you wrote them. An amount expression stays an expression until you change that posting.

## Installing

- **macOS.** The app bundles hledger 2, built for macOS 14 or later like the app itself. hledger's own macOS download needs macOS 26, so Ledgeline builds its copy from hledger's source instead.
- **Windows.** The MSIs and the portable zip bundle hledger 2.
- **Nix.** The Nix package is built with hledger 2 and uses it.
- **Cargo.** Ledgeline runs the `hledger` on your `PATH`, as before. It needs 1.40 or newer, and only for [the few imports Ledgeline doesn't read itself](imports/index.md#what-you-need-first) and the other commands it runs. Use 2.0 if your books use lots.

If you set an hledger path yourself, Ledgeline keeps using it. See [hledger 1.x and lots](#hledger-1x-and-lots) for when that matters.

## Books with lots

hledger 2 tracks **lots**: each purchase of a commodity is kept as its own lot, with its date and cost. A sale takes units from particular lots, chosen by a method such as FIFO, and hledger works out the realised gain. hledger 1.x had none of this.

A commodity is tracked by lot when either of these is true:

- its `commodity` directive has a `lots:` tag, such as `commodity AAPL  ; lots: FIFO`. [Track lots](holdings/lots.md#turning-lot-tracking-on) on the Holdings tab writes this tag for you;
- an amount in it carries a lot annotation in braces, such as `10 AAPL {$50}` or `-5 AAPL {} @ $70`.

Take this book, with `lots: FIFO` on AAPL:

```journal
account revenues:gain   ; type: G

commodity AAPL  ; lots: FIFO

2026-01-10 Buy Apple
    assets:broker     10 AAPL @ $150.00
    assets:cash

2026-02-10 Buy more Apple
    assets:broker     5 AAPL @ $160.00
    assets:cash

2026-03-15 Sell some Apple
    assets:broker     -12 AAPL @ $170.00
    assets:cash
```

hledger 2 reads each buy as a lot, dated on the day of the purchase. The sale takes all 10 shares of the January lot and 2 of the February lot, which cost $1,820 together. They sold for $2,040, so hledger adds a gain posting of $-220 to `revenues:gain`. That posting isn't in the file. hledger infers it every time it reads the journal, and so does Ledgeline. `hledger print` shows it:

```journal
2026-03-15 Sell some Apple
    assets:broker                                -12 AAPL {} @ $170.00
    assets:cash
    revenues:gain                              $-220
```

hledger 1.52 reads the same file without the gain posting, so its income statement is $220 short.

In Ledgeline's journal, an inferred gain posting is drawn like an inferred amount: in italic, with an **inferred** badge. Hover it to read that it isn't in the file. A sale that took several lots names each in its note, such as `2 lots: {2026-01-10, $150.00} -10 AAPL, {2026-02-10, $160.00} -2 AAPL`. The editor lists inferred postings read-only and never writes them to the file.

![The journal showing a sale's posting lines: the broker posting names the two lots it took, and the inferred gain posting is in italic with an inferred badge](journal/images/lot-postings.png)

Gains go to the first account declared `type: G` (Gain), and to `revenues:gain` if no account is. Declare one to choose the account:

```journal
account income:capital gains   ; type: G
```

`hledger bal --lots` lists each lot as a subaccount of the account holding it, such as `assets:broker:{2026-02-10, $160.00}`. You can also write a lot that way in the journal. Ledgeline reads it and rolls it up into `assets:broker` in its reports.

[Lots](holdings/lots.md) explains the methods, the per-lot view on the Holdings tab, and how to add and edit lots in the editor.

### The one-time notice

The first time you open a book that uses lots, a notice in the corner says so:

> This book uses lots. Ledgeline reads them as hledger 2 does. hledger 1.x reads them differently, so its reports on this book won't match.

![The lots notice: This book uses lots, with a Got it button](images/lots-notice.png)

**Got it** dismisses it for good, for every book. Ledgeline saves that as `lotsNoticeSeen` in [`ui-prefs.toml`](settings/settings-files.md).

### hledger 1.x and lots

hledger 1.x doesn't track lots. On a book that uses them:

- it infers no gain postings, so its income statement and balance sheet differ from hledger 2's and Ledgeline's;
- it ignores `{$50}`, `{}` and the `lots:` tags. A purchase written `10 AAPL {$50}` with a blank cash posting then has no cost at all, and the cash posting takes `-10 AAPL`;
- it refuses a lot with a date or a label, such as `{2026-01-15, $50}`, along with amount expressions and `_` digit groups;
- it doesn't check `assert` rules.

If the book uses lots and the hledger Ledgeline runs is 1.x, the [Problems](journal/problems.md#hledger-1x-and-lots) drawer has a **hledger 1.x and lots** group with one warning. Ledgeline's own numbers don't depend on it, and imports still work. Your hledger in a terminal, and anything Ledgeline runs through hledger, reads the book the 1.x way, though.

To use hledger 2:

- **The macOS, Windows and Nix builds** use their own hledger 2 unless an hledger path is set. Remove `hledgerPath` from `prefs.toml` (see [Settings files](settings/settings-files.md)), or set it to an hledger 2 binary. The `LEDGELINE_HLEDGER` environment variable also overrides it.
- **A Cargo install** uses the `hledger` on your `PATH`. Install hledger 2, or set `hledgerPath` to one.

## Imports never write inferred postings

Asked to import a statement, hledger 2 writes out what its lot tracking inferred: the inferred gain posting, the lots a sale took, and lot subaccounts. Written into your journal, those would be read again on top of what hledger infers. So Ledgeline runs imports, previews and bank sync with `--ignore-lots` when the hledger is 2.0 or later. New entries land as the rules wrote them, such as `-12 AAPL @ $170.00`, and hledger and Ledgeline work out the lots when they read the journal.

hledger 1.x has no `--ignore-lots` and tracks no lots, so it writes the same plain entries without it.

Ledgeline also asks hledger 2 to lay out imported entries the way hledger 1 did (`--layout=hledger1`), so upgrading hledger doesn't change how new entries look in your files.

## New problems

hledger 2 checks things hledger 1.x didn't. Ledgeline reports them in the [Problems](journal/problems.md) drawer instead of refusing the journal, so the book always opens:

| Problems group | What it means |
| --- | --- |
| [Assert directive](journal/problems.md#assert-directive) | An `assert` rule failed, or uses something Ledgeline can't check |
| [Syntax hledger 2 refuses](journal/problems.md#syntax-hledger-2-refuses) | A line hledger 1.x read but hledger 2.0 won't open |
| [Included CSV not read](journal/problems.md#included-csv-not-read) | The journal `include`s CSV data that can't be converted, or that Ledgeline won't read |
| [Wildcard include not read in full](journal/problems.md#wildcard-include-not-read-in-full) | A wildcard `include` matches something hledger reads and Ledgeline won't |
| [Lot tracking](journal/problems.md#lot-tracking) | An entry or `lots:` tag hledger 2's lot tracking refuses |
| [hledger 1.x and lots](journal/problems.md#hledger-1x-and-lots) | The book uses lots, and the hledger Ledgeline runs is 1.x |

## Other changes

These are hledger 2.0 changes that reach books without lots. Ledgeline 0.5.0 follows each.

- **Account aliases apply everywhere.** Ledgeline now applies the `alias` lines in your journal when it reads it, as hledger does, so the journal and the reports show the aliased name. Aliases apply before an `apply account` parent, as in hledger 2 (hledger 1 applied the parent first). See [Account aliases](settings/account-aliases.md).
- **Commodity aliases.** With `commodity USD ; alias: $`, `$100` and `100 USD` are one commodity and balance each other.
- **Repeated `commodity` directives merge.** The last one's display style wins, and their tags add up. hledger 1 replaced the earlier one.
- **A comment block directly above a transaction belongs to it.** Deleting the transaction deletes the block too, and sorting the journal by date moves it with the transaction. Two kinds of block stay where they are: an org heading (`* Section`) and anything above it, and a block on the file's first line.
- **An inferred amount drops a zero commodity.** When the amount hledger fills in for a blank posting holds two commodities and one of them is zero, the zero one is left out.
- **CSV export puts `debit` before `credit`.** See [Posting-row CSV](exports/csv.md).
- **Time tracking.** Timedot's `mo` and `y` units are 30 and 365 days (1.52 read them seven times too large), and timedot and timeclock durations are exact instead of rounded to 0.01 hour. See [Formats](time/formats.md).
- **`include` of a CSV file.** hledger 2 converts an included CSV with its rules file, and so does Ledgeline. See [Included CSV data](#included-csv-data).

## Included CSV data

A journal can `include` a CSV file directly, without importing it:

```journal
include health.csv
```

hledger 2 converts the rows with the rules file beside it (`health.csv.rules`) every time it reads the journal. Ledgeline and Ledgeline Reporter do the same, on every device and without hledger. When another program rewrites the CSV or its rules, the entries refresh like any other change to the books. hledger 1.x refuses a journal that includes CSV data, so other programs that read the books need hledger 2 as well. Reporter's [Apple Health](reporter/apple-health.md) data uses this.

These all work as they do in hledger:

- `.csv`, `.ssv` and `.tsv` files, in any mix of upper and lower case, a `csv:`, `ssv:` or `tsv:` prefix, and wildcards (`include bank/*.csv`).
- A rules file by itself, when it has a `source` line: `include health.rules` reads the newest file its `source` matches.
- The journal's account aliases apply to the entries. `apply account`, `Y`, `D` and `decimal-mark` don't reach into a CSV file.

**The entries are read-only.** They are made again on every read, so there is nothing in a journal file to change. In the journal, such a transaction has a `csv` badge. Click it, or press <kbd>Enter</kbd> on the row, to see which row of which file it came from and the rules that made it. In Reporter, a tracker's **Recent entries** carry the same badge: point at it. Editing, deleting, changing the status, reviewing and matching are refused with the same explanation, and so are the assistant's changes. To change an entry, change the data or its rules file. <kbd>Shift</kbd>+<kbd>E</kbd> opens the CSV file at the entry's row in [your own editor](settings/external-editor.md), when one is set. To edit transactions in Ledgeline, [import](imports/index.md) the CSV into a journal instead.

Ledgeline is stricter than hledger in a few cases, and reports each one under [Included CSV not read](journal/problems.md#included-csv-not-read):

- It never runs a command. Rules with `source … |` are refused, even where hledger would ignore the line. While your books include such rules, Ledgeline doesn't run hledger on them either.
- CSV data and rules follow the same limits as [other files outside the folder](index.md#files-outside-the-journals-folder).
- On iPhone and iPad, a `source` with no folder in it names a file in `~/Downloads`, as in hledger, and the apps can't read that. Write `source ./health.csv` to read it from beside the rules file.

Reading a CSV never writes anything: no `.latest` file is made or used, so every row is read each time.

## Related pages

- [Lots](holdings/lots.md)
- [Problems](journal/problems.md)
- [Imports](imports/index.md)
- The [hledger manual](https://hledger.org/hledger.html), for lots, `assert` and the rest of hledger 2's syntax
