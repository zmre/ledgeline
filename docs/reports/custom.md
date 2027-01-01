---
title: Custom
description: "Show one chart or table from a Ledgeline Reporter report on the Reports page: choosing it, what works without hledger, and what the messages mean."
order: 60
tags: [reports]
---

# Custom

The Custom tab shows one chart, table or text block from a report you made in [Ledgeline Reporter](../reporter/index.md), beside Ledgeline's own reports. Use it for the figure you keep opening Reporter to look at. It is the last tab, and <kbd>8</kbd> opens it.

You make and edit reports in Reporter. This tab only shows them.

## Choosing what to show

1. Press **Choose a report…**. The list holds the reports in your books' folder and the folders inside it. In the desktop app, **Browse…** picks one kept anywhere else.
2. Pick a report. Its charts and tables are listed by title, with a preview beside them. <kbd>↓</kbd> and <kbd>↑</kbd> move through them.
3. Press **Show this**, or <kbd>Enter</kbd>.

**Change…** goes back to the same list, opened on the report you have now. **Other reports** there leads to the rest.

The choice is remembered for each ledger, in [`ui-prefs.toml`](../settings/settings-files.md#the-keys) on the computer Ledgeline runs on. If Ledgeline can't write that file, because another tool manages it say, the choice lasts until Ledgeline closes and the tab says so.

## Reading it

The block looks as it does in Reporter: the same chart, drawn as wide as the page, in your theme's colours. Point at a bar, a slice or a point to read its value, or click the chart and use the arrow keys.

The line above it names the report it comes from. **Open in Reporter** opens Reporter at that report. It needs the desktop app and Reporter on the same computer. Elsewhere, the line has a link to [get Reporter](../reporter/index.md#getting-it) instead.

A report says which journal it reads. When that isn't the journal you have open, the line names it: "From *Allotment club*, which reads club/club.journal". The figures are then about those books, not the ones on the other tabs.

The block is drawn again when your journal changes. After you edit the report in Reporter, press **Refresh**.

The [filter](filtering.md) above the tabs doesn't apply here, and a line says so while one is on. A report picks its own accounts and dates, and its own money: the tab has no **Commodities** button, and a block isn't converted to your books' main currency unless its source says so, with `-X $` for example.

### Exporting it

**Export .xlsx** saves the table behind the block, with a cover sheet that names the report. Amounts are numbers and dates are dates.

Tick **Include the chart**, beside the button, to have the chart on the sheet as well. It is a chart Excel draws from the figures in the workbook, so you can edit it. The box is off until you tick it, and is there only for a block Excel has a chart for: bars, lines, pies and rankings. Ledgeline remembers it for each ledger, along with the block you chose. Reporter's own [Excel export](../reporter/export.md#excel) always has the charts.

## What it can't show

Ledgeline never runs a program for a report. It works out the figures itself, as Reporter does for [most commands](../reporter/commands.md#computed-without-hledger). A few queries still need hledger, such as one with `inacct:`. For those, the tab says "Only hledger can work this one out". Open the report in Reporter to see them.

Reporter's limits apply here too: which commands a report may use, how large its files may be, and which folders it may read. See [Security](../reporter/security.md).

| Message | What to do |
| --- | --- |
| "… isn't there any more." | The report was moved, renamed or deleted. Press **Choose again…** and pick it where it is now. |
| "That chart has changed. Choose it again." | The report was edited and Ledgeline can't tell which block is the one you chose. It follows a block by its `id=`, then by the `title=` written in it, then by its place when no other block changed. It never shows another of the report's blocks instead. |
| "This report has no journal yet." | Open the report in Reporter and choose its journal. |
| "Only hledger can work this one out …" | Open the report in Reporter. |
| Anything else | The report's command, options or journal has a mistake. The message is the one Reporter shows. |
