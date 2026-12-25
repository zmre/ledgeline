---
title: Writing reports
description: "Creating and editing Ledgeline Reporter reports in the app: New report, the gallery and starters, the block editor's guided builder and display gallery, adding, moving and deleting blocks, the markdown source, choosing journals, renaming and expanding a block."
order: 40
tags: [reporter]
---

# Writing reports

You can write a report in any text editor, since it's a markdown file. The app also builds one for you, block by block, and every change it makes is a small edit to that file. It saves over the version it opened: if the file changed on disk in the meantime, the save stops and asks you to reload.

## A new report

**New report** (<kbd>⌘N</kbd>) asks for:

1. **A title.** The file name follows it, and you can change it.
2. **A folder.** The current report's folder, else `reports/`.
3. **Journals.** A checklist of the folder's standalone journals, with the main one ticked. The main journal is the `[reporter] journal` setting, else an `all` or `main` journal, else the only one. Reporter writes the paths relative to the report. Untick them all and the report uses the folder's fallbacks.
4. **A layout.** A preset (document, one column, two columns, KPI row and charts, hero and two, slides), a starter built from your books, or a report from the gallery.

The presets and starters fill in blocks from what the books hold: your expense and revenue accounts by their declared type, your trackers, and repository statistics when there are any. A gallery report is copied into your folder with its `journal:` pointed at your books, and opens for editing. A dashboard preset opens the [layout editor](views.md#the-layout-editor) first.

A folder with no reports offers starters on the empty Reports page. **Duplicate the report** (command palette) writes `NAME-copy.md` beside the report, without its snapshots.

## Choosing blocks

<kbd>j</kbd> and <kbd>k</kbd> move between the blocks of the open report and scroll each into view. Clicking a block selects it too. The selected block is the one <kbd>e</kbd>, <kbd>f</kbd>, <kbd>y</kbd> and the move keys act on.

## The block editor

**Edit the block** (<kbd>e</kbd>, or the block's Edit button) opens a drawer with a live preview and two tabs. <kbd>⌘1</kbd> and <kbd>⌘2</kbd> switch tabs, <kbd>⌘S</kbd> saves, and <kbd>Escape</kbd> cancels, asking first if you changed anything.

**Data** builds the source in steps. Each step updates the preview, and <kbd>⌘]</kbd> and <kbd>⌘[</kbd> move between them.

1. **What:** accounts from a searchable tree, or a tracker.
2. **Measure:** change, balance, count or budget.
3. **When:** a period preset and an interval.
4. **Group by:** a tag, the payee, or account depth. The tag list comes from your books.
5. **Commodity:** one of the journal's commodities (a `cur:` query term), or "convert to" one (`-X`).

The raw source sits below the steps, and the two stay in step as you edit either. Errors show inline, worded as `check` words them, because the server validates the source the same way.

**Display** shows every display type drawn from the block's own data, so you can see which suits it. Pick one, then set its options in a form. Each option has a short explanation, and the form offers only the options that type takes.

Saving rewrites only that block. Its id changes with its text, so if the block had a snapshot, or the report keeps them, Reporter re-runs the block and writes its new snapshot in the same save.

The builder never creates an args file, and a save never deletes one. When a save (or deleting a block) leaves an `@x.args` file unused and nothing else in the folder names it, Reporter says "x.args is no longer used" with a **Delete** button. Delete checks again that the file is an args file inside the folder that nothing names, then deletes it; × keeps it.

## Adding, moving and deleting

| Key | Does |
| --- | --- |
| <kbd>n</kbd> | Add a block at the end: blank, or one click from a tracker (the list has a filter). |
| <kbd>⌥↑</kbd>, <kbd>⌥↓</kbd> | Move the block past its neighbour. At a section's edge it crosses into the next section. A block alone in its section moves the whole section. |
| <kbd>⌘⌫</kbd> | Delete the block, after a confirm. Its snapshot goes with it, and its section too if it was the only block. The prose stays. |

In a dashboard or slides, a new block gets its own `---` section.

The Blocks menu on the Reports bar has the same actions, plus **Layout** for dashboards and an Edit entry for each block.

## The markdown source

**Edit markdown** (<kbd>E</kbd>) opens the whole report in a code editor. Use it for prose, headings and anything the block editor doesn't cover. <kbd>⌘S</kbd> saves.

If you've set up [your own editor](../settings/external-editor.md), **Edit markdown** and <kbd>E</kbd> open the report there instead, at the focused block's opening fence. Reporter picks up your save.

## Journals, renaming and moving

- **Choose the report's journals…** (Reports bar, or the Problems drawer) shows the same checklist as New report and writes `journal:`.
- **Rename or move the report…** renames the file, or moves it to another folder. A move rewrites every path written relative to the report so it still points at the same file: `journal:` entries, `@x.args` in a block, a template's `file=`, and links and images in the prose (`[notes](notes/a.md)`, `![logo](img/logo.png)`, `[ref]: ../terms.md`). Only those paths change. Paths from the folder's root (`/…`, `@/…`), web links and `#` links stay as they are. A block whose path changed gets a new id, so its snapshot is written again if the report keeps snapshots. A path Reporter can't rewrite safely, such as a link written with escapes, is left as it was, and the message after the move lists it. A rename in the same folder changes only the name.

## Expanding a block

**Expand** (<kbd>f</kbd>) fills the window with the block: the chart takes the space and the table sits below it, sized to its content. Between them, a line says what the chart leaves out when it leaves out [amounts with no cost or price](display-types.md#options-every-type-takes).

- **Show entries** (<kbd>s</kbd>) lists the transactions behind the numbers: the block's query and period run as `print`, through the same [allowlist](security.md). Reporter's own commands have no entries to show. A balance sheet, or any report with `-H`, shows balances that include everything before its start date, so its entries are listed from the beginning of the journal instead, and a note says so. With `-p` the period stays, and the note says that earlier entries aren't listed.
- **Copy the hledger command** (<kbd>y</kbd>) copies a command line you can paste into a terminal, with `-f` for each journal. Reporter's own commands say "computed by Reporter" instead.
- <kbd>Escape</kbd> closes it.

## Problems while you write

A block that doesn't validate shows its error in place, and the report's warnings go to the Problems drawer (<kbd>g</kbd> <kbd>p</kbd>). A report with no journal shows one line, "This report has no journal — Choose…", and its blocks wait with a quiet "needs a journal" until you pick one.

`ledgeline-reporter check` reports the same problems from the command line. See [Command line](cli.md).
