---
title: Reporter keyboard shortcuts
description: "Every Ledgeline Reporter keyboard shortcut: global keys, reports and blocks, export, the Metrics tab, quick log and full entry, and the keys inside dialogs."
order: 150
tags: [reporter]
---

# Keyboard shortcuts

Every action in Reporter has a key or an entry in the command palette. <kbd>?</kbd> shows the keys that work where you are, and <kbd>⌘⇧P</kbd> opens the palette, which lists every action with its key. Button tooltips show keys too.

On Windows and Linux, <kbd>⌘</kbd> is <kbd>Ctrl</kbd> and <kbd>⌥</kbd> is <kbd>Alt</kbd>. A key written <kbd>g</kbd> <kbd>r</kbd> is two keys in a row.

## Global

| Key | Does |
| --- | --- |
| <kbd>?</kbd> | Show keyboard shortcuts |
| <kbd>⌘⇧P</kbd> | Command palette; it also finds reports and trackers |
| <kbd>/</kbd>, <kbd>⌘K</kbd> | Find a report |
| <kbd>b</kbd> | Browse reports |
| <kbd>⌘O</kbd> | Open folder… |
| <kbd>⌘N</kbd> | New report… |
| <kbd>⌘,</kbd> | Settings |
| <kbd>g</kbd> <kbd>p</kbd> | Show problems |
| <kbd>⌘.</kbd> | Hide or show the bars |
| <kbd>⌘J</kbd> | Open the assistant |
| <kbd>⌘⇧S</kbd> | Sync now, when the books have [sync set up](index.md#keeping-dashboards-up-to-date) |
| <kbd>q</kbd>, <kbd>⌘L</kbd> | Quick log |
| <kbd>Q</kbd> | Full entry |
| <kbd>⌘⌥1</kbd> to <kbd>⌘⌥0</kbd> | Quick log favourite 1 to 10, even while typing in a field |

## Go to

| Key | Does |
| --- | --- |
| <kbd>g</kbd> <kbd>r</kbd> | Reports (opens Browse when you're already there) |
| <kbd>g</kbd> <kbd>m</kbd> | Metrics |
| <kbd>g</kbd> <kbd>a</kbd> | Settings → Accounts |
| <kbd>H</kbd>, <kbd>L</kbd> | Previous and next report in the folder |

## Report

| Key | Does |
| --- | --- |
| <kbd>j</kbd>, <kbd>k</kbd> | Next and previous block |
| <kbd>Ctrl+D</kbd>, <kbd>Ctrl+U</kbd> | Scroll half a page down, up |
| <kbd>Ctrl+F</kbd>, <kbd>Ctrl+B</kbd> | Scroll a page down, up |
| <kbd>g</kbd> <kbd>g</kbd>, <kbd>G</kbd> | Top, bottom |
| <kbd>v</kbd> | Next view (dashboard, document, slides) |
| <kbd>p</kbd> | Present as slides |
| <kbd>Escape</kbd> | Leave the slides |
| <kbd>a</kbd> | Play or pause the slides |
| <kbd>E</kbd> | Edit the report's markdown, in [your own editor](../settings/external-editor.md) when one is set |
| <kbd>R</kbd> | Refresh snapshots |

Showing the report as a document, dashboard or slides, Duplicate, Rename or move, Choose journals and Layout are in the palette.

In a chart, the arrow keys move between marks and read out each value.

## Block

| Key | Does |
| --- | --- |
| <kbd>f</kbd> | Expand the block |
| <kbd>y</kbd> | Copy the hledger command |
| <kbd>e</kbd> | Edit the block |
| <kbd>n</kbd> | Add a block at the end |
| <kbd>⌥↑</kbd>, <kbd>⌥↓</kbd> | Move the block up, down |
| <kbd>⌘⌫</kbd> | Delete the block |

In an expanded block, <kbd>s</kbd> shows the entries behind it and <kbd>Escape</kbd> closes it.

In the block editor, <kbd>⌘1</kbd> and <kbd>⌘2</kbd> switch between the Data and Display tabs, <kbd>⌘]</kbd> and <kbd>⌘[</kbd> move between the builder's steps, <kbd>⌘S</kbd> saves and <kbd>Escape</kbd> cancels.

## Export

| Key | Does |
| --- | --- |
| <kbd>⌘E</kbd> | Export… (PDF or Excel) |

## Metrics

| Key | Does |
| --- | --- |
| <kbd>1</kbd> to <kbd>9</kbd> | Focus a tracker card |
| <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd> | Card to the left, below, above, right |
| <kbd>f</kbd> | Filter trackers |
| <kbd>s</kbd> | Change the sort order |
| <kbd>Space</kbd> | Check off |
| <kbd>i</kbd> | Type a value to log |
| <kbd>o</kbd>, <kbd>Enter</kbd> | Open tracker detail |
| <kbd>⌘Z</kbd> | Undo the last entry |
| <kbd>N</kbd> | New tracker |

In a tracker's detail:

| Key | Does |
| --- | --- |
| <kbd>D</kbd> <kbd>W</kbd> <kbd>M</kbd> <kbd>Y</kbd> | Show by day, week, month, year |
| <kbd>G</kbd> | Set a goal |
| <kbd>S</kbd> | Save as report |
| <kbd>T</kbd> | Use an entry as a template… |
| <kbd>Escape</kbd> | Back to Metrics |

## Quick log and full entry

| Key | Does |
| --- | --- |
| <kbd>Enter</kbd> | Write the entry shown |
| <kbd>Space</kbd> | Check off the picked check tracker |
| <kbd>⌘⌥P</kbd> | Pin or unpin what is picked or shown |
| <kbd>Tab</kbd> | Complete a tracker name, open the first matching template, or switch to full entry |
| <kbd>↑</kbd>, <kbd>↓</kbd> | Choose among accounts when a word matches several |
| <kbd>Backspace</kbd> | On an empty line, drop the pick |
| <kbd>⌘Enter</kbd> | Full entry: add a row |
| <kbd>⌘⌫</kbd> | Full entry: remove the row |
| <kbd>⌥↑</kbd>, <kbd>⌥↓</kbd> | Full entry: move the row |

## Find a report

| Key | Does |
| --- | --- |
| <kbd>↑</kbd>, <kbd>↓</kbd>, <kbd>Ctrl+N</kbd>, <kbd>Ctrl+P</kbd> | Move |
| <kbd>Enter</kbd> | Open |
| <kbd>Tab</kbd> | This folder only, or everywhere |
| <kbd>Backspace</kbd> | In an empty query, remove the `type:report` chip to search every note |
| <kbd>Escape</kbd> | Close |

## Layout editor

| Key | Does |
| --- | --- |
| Arrow keys | Move the cursor |
| <kbd>Shift</kbd> + arrow | Mark out a rectangle |
| <kbd>Enter</kbd> | Make the rectangle an area, or rename the focused area |
| <kbd>Tab</kbd> | Next area |
| <kbd>⌥</kbd> + arrow | Move the area a cell |
| <kbd>⌥⇧</kbd> + arrow | Resize the area |
| <kbd>Delete</kbd> | Remove the area |
| <kbd>⌘S</kbd> | Save |
