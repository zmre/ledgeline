---
title: Reporter
description: "Ledgeline Reporter: reports and dashboards written as markdown over your hledger journals, with charts, PDF and Excel export, and a Metrics tab for logging anything you track."
order: 82
tags: [reporter]
---

# Ledgeline Reporter

Ledgeline Reporter is a separate, optional app beside Ledgeline and [Ledgeline Invoicer](../invoicer/index.md). It turns hledger queries into reports you can read, present and export, and it gives you a quick way to log whatever you track.

Everything it uses is a plain file in a folder you choose. A report is a markdown note. A tracker is an hledger `account` directive with a tag. A goal is an hledger budget rule. You can read, edit and version all of them without the app.

<video autoplay loop muted playsinline poster="images/demo-poster.png" width="1280" style="max-width:100%;height:auto" aria-label="A markdown report becomes a dashboard in Reporter; then the entries behind a number, a chart changed, slides, and a run logged from the keyboard">
  <source src="images/demo.webm" type="video/webm">
  <source src="images/demo.mp4" type="video/mp4">
  <img src="images/demo.webp" alt="Ledgeline Reporter demo">
</video>

## What it does

- Reports mix prose with tables and charts. Each chart comes from a `ledgeline-report` block that holds hledger arguments, so you can paste the same question into a terminal. See [Report blocks](blocks.md).
- Twelve [display types](display-types.md) draw a block's data: tables, single numbers, bars, lines, pies, budget bars, streaks, calendars and your own [template blocks](templates.md).
- A few [report commands](commands.md) cover what hledger can't compute, such as receivable and payable aging and a trial balance.
- A report shows as a document, a dashboard or slides. See [Views and layout](views.md).
- Reports export to [PDF and Excel](export.md), and can carry [snapshots](snapshots.md) of their results so other markdown viewers show the charts.
- The Metrics tab tracks anything that isn't money too: runs, weight, habits, reading, hours. See [Trackers and entries](trackers.md) and [Goals](goals.md).
- An [iPhone and iPad app](iphone.md) shows dashboards that fill the screen and logs entries in a tap or two. It can also bring in your [Apple Health](apple-health.md) data.
- A [command line](cli.md) runs the same reports, writes snapshots and logs entries from scripts.

Reports and the journals they read often come from other people, so Reporter treats both as untrusted. [Security](security.md) explains what a report can and can't do.

## Getting it

Reporter is released with Ledgeline, on the same [GitHub releases page](https://github.com/zmre/ledgeline/releases/latest). You don't need Ledgeline itself to use it. [Install](../index.md#install) has more on each system.

- **macOS (Apple silicon, macOS 14 or later).** Download `Ledgeline-<version>-arm64.dmg`, which holds all three apps, and drag **Ledgeline Reporter** to Applications. It is signed and notarized, and bundles hledger 2.
- **Windows.** Run `LedgelineReporter-<version>-windows-x64.msi`, or `-windows-arm64.msi` on an Arm PC. It bundles hledger 2. The [portable zip](../index.md#install) holds Reporter too, as `ledgeline-reporter.exe`.
- **Nix.** The Ledgeline package holds all three apps. To run Reporter without installing it:

  ```sh
  nix shell --accept-flake-config github:zmre/ledgeline/stable --command ledgeline-reporter ~/books
  ```

- **Cargo.** `cargo install ledgeline-reporter`, with the same Linux libraries as Ledgeline. Install hledger 2 as well. For a build with no window, add `--no-default-features --features server` and run it with `--server`. It has no PDF export.
- **iPhone and iPad.** Build it from a checkout for now. See [Mobile apps](../mobile/index.md#building-and-installing) for the steps, and [Reporter on iPhone and iPad](iphone.md) for what it does.

Reporter runs hledger 2 for most reports. It looks for `$LEDGELINE_HLEDGER`, then an `hledger` beside its own program, then `hledger` on your `PATH`. Reporter's own [report commands](commands.md#commands-reporter-computes), the Metrics tab and [some hledger commands](commands.md#computed-without-hledger) work without hledger.

## Opening a folder

Open a folder with **Open folder…** (<kbd>⌘O</kbd>, <kbd>Ctrl+O</kbd> on Windows and Linux), or pass a folder or a journal on the command line. A journal opens its folder. With nothing to open, the window opens the folder of the journal you opened most recently in Ledgeline.

On a Mac, the folder can be in a [file with a password](../protecting-your-books.md). Pick the file with **File → Open Folder…**.

Reporter looks through the whole folder, except hidden folders and build output such as `node_modules`, `target` and `dist`:

- Every markdown file with `type: report` in its frontmatter is a report, wherever it is.
- Every `.journal`, `.j`, `.hledger`, `.ledger`, `.timedot` and `.timeclock` file is a journal. A journal that no other journal includes is a *standalone* journal.

Each report says which journals it reads in its `journal:` frontmatter. A report without one reads, in this order:

1. the `journal` key in the folder's `ledgeline.toml` `[reporter]` table, if you wrote one (see [Settings](settings.md));
2. the folder's only standalone journal;
3. nothing, and the report asks you to choose.

When you give a report several journals, hledger reads each with its own `-f`. Directives in one file, such as aliases, account and commodity tags, and auto postings, don't apply to the others: `tag:kind` finds only the postings of the file that declares the tag. Account types are the exception. A type declared in one file counts for the others' postings to that account too, unless a later file finds another type for it in its own declarations or in the account's name. Reporter's own commands, such as `aging` and `trial-balance`, use the declarations of all the files together. If your files depend on each other, make one journal that `include`s the rest and point the report at that.

A journal may include files outside the folder, and a report may name one with `../` or `~/`. Reporter reads them the way Ledgeline does, with the same refusals for hidden files, system folders and network paths, and it lists the outside files it read. It never writes outside the folder on its own. See [Security](security.md#files-outside-the-folder).

## The window

The top bar has the logo, two tabs, and a few icons on the right.

- **Reports** shows one report at a time. Its options bar has Browse, New report, the breadcrumb, the view buttons (Dashboard, Document, Slides), a Blocks menu, Rename or move, and Export.
- **Metrics** shows a card for each tracker, with a filter field, a sort, New tracker and Undo. See [Trackers and entries](trackers.md).
- The icons are the assistant (when you have set one up), Problems with its count, Settings, a button that hides the bars, and the open folder's name.

A folder with no reports opens on Metrics. <kbd>g</kbd> <kbd>r</kbd> and <kbd>g</kbd> <kbd>m</kbd> switch tabs from anywhere.

**Browse** (<kbd>b</kbd>) opens the folder's reports in a drawer. Type to filter, use the arrow keys, and press <kbd>Enter</kbd> to open one. **Find a report** (<kbd>/</kbd> or <kbd>⌘K</kbd>) searches every report's text and title. <kbd>H</kbd> and <kbd>L</kbd> step to the previous and next report in the folder.

**Problems** (<kbd>g</kbd> <kbd>p</kbd>) lists what needs attention, grouped by reports, journals and trackers: a report with no journal, a block that doesn't validate, a tracker tag Reporter can't read, two entry templates with the same name. Where there is a fix, such as **Choose…** for a missing journal or **Make relative** for a `/`-rooted journal path, the entry has a button for it.

**Settings** (<kbd>⌘,</kbd>) has three sections. General holds the theme, the text size and the [per-folder setting](settings.md) that reopens the last report, and turns the [check for a newer version](../settings/updates.md) on or off. Accounts is the accounts editor Ledgeline uses, where you set tracker tags. Assistant holds the assistant's profiles, shared with Ledgeline.

**Hide the bars** (<kbd>⌘.</kbd>, or the chevron right of Settings) hides the options bars under the top bar and the quick log button, which leaves more room for a dashboard on a screen nobody is driving. The same key brings them back.

## Showing a chart in Ledgeline

Ledgeline can show one chart or table from a report on its own Reports page, without Reporter running. See [Custom](../reports/custom.md).

## Keeping dashboards up to date

If Ledgeline has [bank sync](../imports/bank-sync.md) or [watched files](../imports/watched-files.md) and [fetchers](../imports/fetcher.md) set up for the books a folder reads, Reporter runs that sync too, so a dashboard left open on a screen keeps up without Ledgeline running. Reporter has no sync settings of its own: connections, sources and rules are set up in Ledgeline, and Reporter uses them as they are.

- **Sync now** (<kbd>⌘⇧S</kbd>, or the sync icon in the top bar) runs everything that isn't already running elsewhere, due or not. A short message says what was imported.
- **Keep dashboards updated**, in Settings → General, turns on automatic sync. It is Ledgeline's own **Keep linked accounts up to date in the background** setting (`autoSync`), so turning it on in either app turns it on in both. It follows the same schedule as [Ledgeline's automatic sync](../imports/bank-sync.md#sync-now-and-automatic-sync).
- **When Ledgeline has the same books open** on this computer, Reporter leaves automatic sync to Ledgeline. **Sync now** still works.
- **Another computer, or Ledgeline elsewhere, running a source** makes Reporter skip it, the same way Ledgeline does. The top bar reads "Syncing on another device".

The top bar shows when the books last synced, on any computer. Anything that needs a person, such as a fetcher not yet allowed on this computer, a login that was refused, transactions to review, or a spreadsheet to import, is counted there with "open Ledgeline". Reporter doesn't ask about these itself.

New transactions reach the dashboards the way any change to the journal does: Reporter sees the file change and updates the blocks that read it.

## The assistant

If you have set up Ledgeline's [assistant](../assistant/index.md), <kbd>⌘J</kbd> opens it in Reporter too. It knows the block format, the report commands and your trackers. It can run a block's source, propose a new block or report, propose tracker entries, and suggest tags for accounts that should be trackers. Every change is a proposal you approve, and you can undo it.

## Keyboard

Every action has a key or a command palette entry. <kbd>?</kbd> lists the keys for the screen you're on, and <kbd>⌘⇧P</kbd> opens the command palette. [Keyboard shortcuts](keyboard.md) has the full list.

| Key | Does |
| --- | --- |
| <kbd>/</kbd> or <kbd>⌘K</kbd> | Find a report |
| <kbd>g</kbd> <kbd>r</kbd>, <kbd>g</kbd> <kbd>m</kbd> | Reports, Metrics |
| <kbd>j</kbd>, <kbd>k</kbd> | Next and previous block |
| <kbd>f</kbd>, <kbd>e</kbd> | Expand, edit the block |
| <kbd>v</kbd> | Next view |
| <kbd>q</kbd> | Quick log |
| <kbd>⌘⇧S</kbd> | Sync now |
| <kbd>⌘⌥1</kbd> to <kbd>⌘⌥0</kbd> | Quick log a favourite |

## In this section

- [Report blocks](blocks.md): the report file and the `ledgeline-report` block format.
- [Display types](display-types.md): every type, with pictures, and every option.
- [Report commands](commands.md): the hledger commands and flags a block may use, and Reporter's own commands.
- [Writing reports](writing.md): new reports, the block editor, moving blocks, journals.
- [Views and layout](views.md): document, dashboard and slides, `grid-template`, and the layout editor.
- [Export](export.md): PDF and Excel.
- [Snapshots](snapshots.md): results saved into the markdown.
- [Trackers and entries](trackers.md): tracker kinds, quick log, full entry and entry templates.
- [Goals](goals.md): goals as hledger budget rules.
- [Template blocks](templates.md): your own HTML displays.
- [iPhone and iPad](iphone.md): dashboards, logging, widgets and Siri.
- [Apple Health](apple-health.md): health data in your books, from an iPhone or iPad.
- [Command line](cli.md): `ledgeline-reporter` and its commands.
- [Security](security.md): what a report may run and read.
- [Settings](settings.md): `ledgeline.toml` and `ui-prefs.toml` keys.
- [Sample reports](gallery.md): the sample folders and the gallery.
- [Keyboard shortcuts](keyboard.md).

The code is described in [Reporter code layout](../development/reporter.md).
