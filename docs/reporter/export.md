---
title: Export
description: "Exporting a Ledgeline Reporter report as a PDF (the document view, charts included) or an Excel workbook (a cover sheet and one sheet per block), from the app or the command line."
order: 60
tags: [reporter, export]
---

# Export

**Export…** (<kbd>⌘E</kbd>, or Export in the Reports bar) offers PDF and Excel. On the desktop each asks where to save, starting in the folder you last exported to, else the books folder. The desktop's File menu has both too.

## PDF

The PDF is the report's document view, whatever view you have on screen: prose, tables and charts, with each `---` section as a hint for a page break. Reporter waits until every chart is drawn before it prints.

From the command line:

```sh
ledgeline-reporter export reports/monthly.md --pdf monthly.pdf
```

PDF export needs the desktop build, because it prints through a web view. `--server` on a desktop build can export too; a build without a window can't.

## Excel

The workbook has a cover sheet with the report's title, its journals and when you exported it, then one sheet per block that has a table. A sheet is named after the block's `title=`, the heading above it, or its command. Amounts go in as numbers in their commodity's format, so they add up in Excel; everything else goes in as text.

A block that failed has no table and gets no sheet. With `ledgeline-reporter --server`, the workbook downloads through the browser instead of a save dialog.

The command line has no Excel export. `ledgeline-reporter query FILE.md -O csv --block ID` prints one block's table as CSV, which most spreadsheets open. See [Command line](cli.md).
