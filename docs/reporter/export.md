---
title: Export
description: "Exporting a Ledgeline Reporter report as a PDF (the document view, charts included) or an Excel workbook (a cover sheet, then a table and its chart for each block), from the app or the command line."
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

The workbook has a cover sheet with the report's title, its journals and when you exported it, then one sheet per block that has a table. A sheet is named after the block's `title=`, the heading above it, or its command.

- **Amounts** are numbers in their commodity's own format: the symbol on the side your journal puts it, with as many decimals. A cell with amounts in several commodities is text, because no one number could stand for it. Whether you see `1,234.50` or `1.234,50` is up to Excel's own language setting.
- **Dates** are dates, and so are the months and years heading the columns.
- **A budget** has two columns per period, the actual amount and its goal.
- **Everything else** is text, even a payee that starts with `=`.

### Charts

A block drawn with `Bar`, `Line`, `Pie` or `Top` has its chart on the sheet too. These are Excel's own charts, not pictures: they are in the report's colours and order, you can restyle them, and they change when you change a number they are drawn from.

Usually a chart is drawn from the table itself. When it shows something the table doesn't hold as such, like small accounts gathered into "(other)" or a running total, its figures are listed under it as "In the chart". A chart shows one commodity, the one it shows in Reporter, and the cover says what that leaves out.

Excel has no chart like a calendar, a streak, a goal or a big number, so those blocks have only their table. A `goal-line=` is drawn on columns and lines. On horizontal bars it is only in the figures.

### Where it goes

A block that failed has no table and gets no sheet, and the cover says why. With `ledgeline-reporter --server`, the workbook downloads through the browser instead of a save dialog.

From the command line, where it works in every build:

```sh
ledgeline-reporter export reports/monthly.md --xlsx monthly.xlsx
```

`--block ID` exports one block. To get one block's table as CSV instead, use `ledgeline-reporter query FILE.md -O csv --block ID`. See [Command line](cli.md).
