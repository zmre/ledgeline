---
title: Snapshots
description: "How Ledgeline Reporter saves a block's chart and table into the report's markdown, so mbr, Obsidian, GitHub and other viewers show the results: the snapshot format, inline and file images, when snapshots are written, and cleaning up."
order: 70
tags: [reporter]
---

# Snapshots

A report's blocks are queries, so a markdown viewer without Reporter shows only the query. A snapshot saves the result into the file, under the block: the chart as an SVG image and the table as a markdown table. Then any viewer shows what the report showed when it was written.

Reporter never needs the snapshots itself. It strips them when it reads a report and always shows live results.

## What a snapshot looks like

````markdown
```ledgeline-report
bal expenses -b "last month"

Pie
  legend=no
```
<!-- ledgeline-report:begin lr-3f2a91c0 -->
![Expenses by account][lr-3f2a91c0]

<!-- ledgeline-report:data -->
| Account | Amount |
| --- | ---: |
| expenses:rent | $1,650.00 |

<!-- /ledgeline-report:data -->
<!-- ledgeline-report:end lr-3f2a91c0 -->

…

<!-- ledgeline-report:images -->
[lr-3f2a91c0]: data:image/svg+xml;base64,PHN2Zy…
<!-- /ledgeline-report:images -->
````

- The region sits directly under the block's closing fence, between `begin` and `end` comments that name the [block id](blocks.md#block-ids).
- A block with a chart puts the image first. Its table is wrapped in `ledgeline-report:data` comments, which mbr shows closed behind a "Show data" button and leaves out of print. Other viewers ignore the comments and show both.
- A table-only block writes its table with no wrapper.
- A [template block](templates.md) writes its HTML in place of the image.
- A block that failed writes a caution callout with the error.
- An SVG over 200 KB is left out, and only the table is written, with a warning.

The images' definitions sit together in one region at the end of the file. Budget cells read as hledger writes them: `$451.90 [113% of $400.00]`.

Snapshot images carry their own background and switch to dark colours when the viewer's system is in dark mode.

Don't edit inside a region: Reporter replaces it whole. If it finds broken markers, it stops and changes nothing in that report.

## Inline images or files

`snapshot-images` chooses where the SVGs go.

| Value | Images | Shows in |
| --- | --- | --- |
| `inline` (default) | `data:` URIs inside the report | mbr, Obsidian, Typora |
| `files` | `NAME.snapshots/lr-XXXXXXXX.svg` beside the report, linked relatively | those, plus github.com and markdown-it viewers such as VS Code's preview |

Set it in the report's frontmatter, for the folder in `ledgeline.toml`, or for every folder in `ui-prefs.toml` (see [Settings](settings.md)). The report's frontmatter wins, then the folder's `ledgeline.toml`, then `ui-prefs.toml`, else `inline`:

```toml
[reporter]
snapshot-images = "files"
```

The command line reads only the first two, so a folder you also `embed` from the command line (or check in CI) should say it in `ledgeline.toml`. Otherwise `embed --check` may find the app's snapshots out of date.

With `files`, Reporter writes an image only when its bytes change. After each update it deletes the `lr-*.svg` files in that report's own `.snapshots` folder that the report no longer links, and removes the folder once it's empty. It never touches other files there.

A renamed or deleted report leaves its folder behind, because the report may only have moved. `check` lists these orphan folders, and `embed --prune` removes them.

## When snapshots are written

- **From the command line**, `ledgeline-reporter embed` runs every block of the reports you name and writes their snapshots. `embed --check` writes nothing and exits 1 if any report is out of date, which suits a pre-commit hook or CI.
- **In the app**, **Refresh snapshots** (<kbd>R</kbd>) writes them for the open report.
- **When you save a block in the editor**, Reporter refreshes that block's snapshot if it already had one, or if the report keeps snapshots: `snapshots: on-save` or `snapshots: auto` in the frontmatter, else the `snapshots` setting in `ui-prefs.toml` (see [Settings](settings.md)). The default is `off`.
- **When the data changes**, with `snapshots: auto`, the app writes the report's snapshots on its own. A change to one of its journals, a file they include, an args file or a template starts it. It writes each report at most once every 10 minutes: a change inside those 10 minutes is written when they're up, with the data as it is then. If the results are the same, nothing is written. The app only does this while it has the folder open, and never writes a report outside the folder or through a link out of it. It also skips a report whose journals read a file from outside the folder, so data kept elsewhere is never copied into the folder without you asking; the app's log says so. **Refresh snapshots** still writes that report's snapshots.

Each write updates only the regions that changed, and writes nothing when the results are the same. It also updates `modified:` in the frontmatter. Writes check that the file hasn't changed since Reporter read it.

```sh
ledgeline-reporter embed reports/*.md
ledgeline-reporter embed --check reports/*.md   # exit 1 when stale
ledgeline-reporter embed --images files --prune reports/health.md
```

## Viewing with mbr

[mbr](https://github.com/zmre/mbr-markdown-browser) knows report notes. In a note with `type: report`, it folds each `ledgeline-report` block behind "Show query", shows the snapshot, keeps the data tables closed behind "Show data", and lays out a `grid-template` as a grid. Run `mbr` on a folder after `embed` and it reads like the app, without live data.
