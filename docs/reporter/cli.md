---
title: Reporter command line
description: "Reference for the ledgeline-reporter command: the app and --server, query, check, render, embed, export, log and trackers, how it finds the folder and journal, and exit codes."
order: 110
tags: [reporter]
---

# Command line

`ledgeline-reporter` is the app and a command line in one program. With no command it opens the app; with one it runs that command and exits. [Command line](../cli/index.md) covers all of Ledgeline's programs, with recipes for CI and scheduled jobs.

```sh
ledgeline-reporter ~/books                    # open the app on a folder
ledgeline-reporter query reports/money.md     # print a report's tables
ledgeline-reporter --help                     # every command
ledgeline-reporter embed --help               # one command's options
```

## The app

```sh
ledgeline-reporter [PATH] [REPORT] [--server] [--host ADDR] [--port N]
```

`PATH` is a folder of reports, or a journal, which opens its folder. Without one, the window opens the folder of the journal you opened most recently. `REPORT` is a report file in that folder for the window to show first.

`--server` (or `-s`) runs without a window and serves the app to your browser at `http://127.0.0.1:5180`. Open the address it prints. `--host` and `--port` change where it listens.

## Finding the folder and journal

Commands that take a report file work out the folder it belongs to: the nearest folder above the report that holds `ledgeline.toml`, `.mbr/` or `.git`, else the report's own folder. The search stops at your home folder. Outside your home folder it also stops at the edge of the disk or volume the report is on, never picks the top of the disk, and never looks in a folder anyone can write to, such as `/tmp`. `--root DIR` sets it.

Reports find their journals as the app does: `journal:` in the frontmatter, else `[reporter] journal` in `ledgeline.toml`, else the folder's only standalone journal. `log` and `trackers` take `--journal` too.

The commands that run hledger find it as the app does: `$LEDGELINE_HLEDGER`, an `hledger` beside the program, then `PATH`. Blocks that use [Reporter's own commands](commands.md#commands-reporter-computes) need no hledger.

`aging` and `balances` blocks match payments to invoices by `aging-match` in the folder's `ledgeline.toml`, else by your own Match payments by setting, as in the app. A CI server doesn't have your settings, so set [`aging-match`](settings.md#ledgelinetoml) for reports that run there. Otherwise `embed --check` can call a snapshot stale that is up to date on your computer.

## query

```sh
ledgeline-reporter query FILE.md [--block ID] [-O md|csv|json] [--root DIR]
```

Prints each block's table, or one block's with `--block lr-…`. `-O md` (the default) prints markdown tables, `-O csv` one block as CSV, and `-O json` exact amounts as JSON. In CSV, a cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return gets a `'` in front, so a spreadsheet shows it as text instead of running it as a formula. A plain number such as `-12.50` is left as it is. Files read from outside the folder are listed on stderr.

## check

```sh
ledgeline-reporter check [ROOT] [--run]
```

Checks every report under the folder without writing anything: frontmatter, block grammar, the [allowlist](security.md), journal resolution and the pre-flight read of each journal. It also lists orphan `.snapshots` folders and `/`-rooted journal paths. `--run` also runs every block, which needs hledger when any block is an hledger report.

## render

```sh
ledgeline-reporter render FILE.md [--block ID] [-o OUT.svg | --dir DIR] [--width N] [--today DATE] [--live] [--root DIR]
```

Writes each block's chart as SVG: one file with `-o`, or `ID.svg` for every chart into `--dir`. Tables have no chart and are skipped with a note. `--width` is the layout width in pixels (default 640). `--today` sets the day the report counts as today: relative periods such as `thismonth`, how old open items are, streaks, pace and calendars all use it. A block's own `--today` still wins for that block's numbers. By default the SVGs carry their own light and dark colours, like snapshots; `--live` writes the theme's CSS variables instead, for inlining in a page that defines them.

`render` reads [template blocks](templates.md) as `embed` and the app do. A template is HTML, not a chart, so it writes no SVG and says so with a note; a template that can't be read or rendered warns why and falls back to the table.

## embed

```sh
ledgeline-reporter embed FILE.md… [--check] [--prune] [--images inline|files] [--today DATE] [--root DIR] [--inside-only] [--json]
```

Runs every block and writes [snapshots](snapshots.md) into the reports. A failed block becomes a caution callout in the file and an error on stderr. Files read from outside the folder are listed on stderr.

- `--check` writes nothing and exits 1 if any report would change.
- `--prune` also removes orphan `NAME.snapshots/` folders beside the reports, deleting only `lr-*.svg` files.
- `--today` works as it does for [`render`](#render), so you can make a day's snapshots again later.
- `--images` beats the frontmatter's `snapshot-images:` and `ledgeline.toml`.
- `--inside-only` refuses a report whose journals, or anything they include, are outside the folder or behind a link that leads out of it. Those files aren't opened, and the report isn't written. [The folder](#finding-the-folder-and-journal) depends on where the report is; add `--root` to set it yourself.
- `--json` prints the outcome as JSON on stdout, for a program that runs `embed`. Messages still go to stderr.

### JSON output

```json
{
  "error": null,
  "reports": [
    {
      "path": "reports/garden.md",
      "status": "updated",
      "written": true,
      "images": { "written": [], "removed": [] },
      "error": null,
      "blocks": [
        { "id": "lr-3f2a91c0", "line": 9, "error": null, "warnings": [] }
      ],
      "outside": ["../shared/garden.journal"],
      "warnings": []
    }
  ],
  "pruned": []
}
```

- `reports` has one entry for each report, in the order you named them. Every path is relative to the folder.
- `status` is one of:
  - `updated`: the report, its images or its images folder changed. Blocks may still have failed; see `blocks`.
  - `unchanged`: the results are the same, so nothing was written.
  - `stale`: with `--check`, the report would change.
  - `changed-on-disk`: something else changed the report while its blocks ran, so its text wasn't written. Its image files may have been; see `images`. Run it again.
  - `failed`: an error stopped it, and `error` says what. The report is usually left as it was, but `written` is true when the error came after it was written, while removing old images.
- `written` is true when the report's own text was replaced. `images` lists the SVG files written and removed; with `--check`, the ones that would be. Both are right whatever the `status`.
- `blocks` lists the report's blocks, with the line each one's fence starts on. It is empty when the report failed before they ran. `error` is the block's error, or `null`.
- `outside` lists the files read from outside the folder. It is empty when the report failed before its blocks ran.
- `warnings`, on a report and on each block, holds what stderr calls warnings.
- `pruned` lists each folder `--prune` cleaned, as `folder`, `removed` and `error`.
- The top-level `error` is set when a usage or I/O error (exit code 2) stopped the run. `reports` then holds what was finished before it. An unknown option prints no JSON.

Later versions may add keys, so ignore the ones you don't know.

## export

```sh
ledgeline-reporter export FILE.md --pdf OUT.pdf [--root DIR]
ledgeline-reporter export FILE.md --xlsx OUT.xlsx [--block ID] [--today DATE] [--root DIR]
```

- `--pdf` prints the report in the document view, as the app does. It needs the desktop build.
- `--xlsx` writes the workbook the app exports: a sheet per block, with its table and its chart. It works in every build. `--block` exports one block, and `--today` sets the day the report counts from.

A block that fails is named on stderr and on the workbook's cover, and the exit code is 1. See [Export](export.md).

## log

```sh
ledgeline-reporter log TRACKER VALUE [--date DATE] [--tag NAME:VALUE]… [--note TEXT] [--sort] [--declare-commodity] [--today DATE] [--journal FILE] [--root DIR]
```

Writes one tracker entry, the way the Metrics tab writes it, for scripts and importers.

- `TRACKER` is the account, a commodity alias, or the end of its name when only one tracker ends that way (`run` for `fitness:run`).
- `VALUE` is a number (`3.1`, `"3.1 mi"`), a duration (`45m`, `1h30m`, `9:00-10:30`), or `done` for a check. Books that write decimals with a comma take `3,1` too, by the rule in [Quick log](trackers.md#quick-log).
- `--date` takes an ISO date, `today`, `yesterday` or a weekday. The default is today. `--today` sets what today is, for tests.
- `--sort` puts the file back in date order afterwards. `log` doesn't read Ledgeline's settings, so this stands in for **Keep in date order**.
- When the unit has no `commodity` directive, `log` says so on stderr; `--declare-commodity` adds one.

```sh
ledgeline-reporter log run "3.1 mi" --tag type:trail --note "hill loop"
ledgeline-reporter log meditate done --date yesterday
```

A running app sees the new entry within about a second and updates the open report.

## trackers

```sh
ledgeline-reporter trackers [ROOT] [--journal FILE]
```

Lists the trackers, declared or inferred:

```text
TRACKER          KIND   UNIT  SOURCE    ENTRIES  LAST
body:weight      level  lb    declared  28       2026-12-07
fitness:run      sum    mi    declared  82       2026-12-08
habits:meditate  check  -     declared  160      2026-12-08
```

Goals that [stack](goals.md#goals-of-several-periods-add-up) get a warning on stderr.

## Exit codes

| Code | Means |
| --- | --- |
| 0 | All went well. |
| 1 | Problems were found: a block that doesn't validate or run, a journal that can't be resolved or fails pre-flight, a refused entry, or a stale report under `embed --check`. |
| 2 | A usage or I/O error: a bad argument, an unreadable file, no hledger where one is needed. |
| 3 | `embed` only: every report was embedded, but a block failed. The report holds its error as a caution. |
| 4 | `embed` only: a report changed on disk while its blocks ran, so it wasn't written. Run it again. |

When several apply to one `embed`, 2 comes first, then 1, 4 and 3. `embed --check` never exits 3 or 4: a failed block there is 1.
