---
title: Reports
description: "The Reports page: its eight tabs, the shared controls, commodities and valuation, links you can share, and XLSX export."
order: 30
tags: [reports, export]
---

# Reports

Reports holds eight tabs. Ledgeline computes every figure in its Rust engine with exact decimal math, so the totals match what hledger prints for the same journal.

| Tab | Shortcut | What it answers | Page |
| --- | --- | --- | --- |
| Insights | <kbd>1</kbd> | How did this period compare with the one before it? | [Insights](insights.md) |
| Startup metrics, on Insights | <kbd>1</kbd> | How fast is recurring revenue growing, and how long will the cash last? | [Startup metrics](startup-metrics.md) |
| Balance Sheet | <kbd>2</kbd> | What do I own and owe on a given date? | [The balance sheet](balance-sheet.md) |
| P&L | <kbd>3</kbd> | What came in and went out over a date range? | [The income statement](income-statement.md) |
| Cash Flow | <kbd>4</kbd> | Where did cash come from and go: operations, investing or financing? | [Cash flow](cash-flow.md) |
| Net Worth | <kbd>5</kbd> | How have assets and liabilities moved over time? | [Net worth](net-worth.md) |
| Accounts | <kbd>6</kbd> | What did every account hold, and what moved through it, period by period? | [Accounts](accounts.md) |
| Subscriptions | <kbd>7</kbd> | Which charges recur every month or year? | [Subscriptions](subscriptions.md) |
| Custom | <kbd>8</kbd> | What does this chart from one of my own Reporter reports say? | [Custom](custom.md) |

Insights is the tab that opens first. The digit shortcuts work only while the Reports page is showing, and <kbd>?</kbd> lists them with the rest of the page's keys. See [Keyboard shortcuts](../journal/keyboard.md).

![The Reports tab strip on the P&L tab, with the controls bar below it and the Export .xlsx button circled on the right](images/tabs.png)

## The filter

The field above the tabs narrows every report to the accounts, payees or tags you type, and stays on as you move between tabs, Holdings and Budget. <kbd>/</kbd> goes to it and <kbd>\</kbd> clears it. See [Filtering reports](filtering.md).

## The controls bar

The grey bar under the tabs shows only the controls the current tab uses. Settings carry over when you switch tabs, so a setting you change on one tab is still there when you come back. The one exception is the end date, which every tab shares (see [One end date across tabs](#one-end-date-across-tabs)).

- **As of** sets the date for the Balance Sheet. The date is inclusive.
- **From** and **To** set the date range for the P&L and for Cash Flow. Both ends are inclusive. Each tab keeps its own range.
- **Interval** on the P&L and Cash Flow is **Total**, **Monthly**, **Quarterly** or **Yearly**. Total gives one column for the whole range. The others give one column per period plus a Total column. On the P&L, Total also adds a Prior column and a % change.
- **End**, **Interval** and **Periods** set the columns for Net Worth. End picks the date whose period is the last column, Interval picks monthly, quarterly or yearly periods, and Periods sets how many columns to show (up to 120). Net Worth has no Total option, because its columns are balances on a date.
- **Account depth** limits how many levels of the account tree Cash Flow, Net Worth and Accounts show.
- **Commodities** on the Balance Sheet, P&L, Accounts, Cash Flow and Net Worth picks the commodity amounts are shown in and which commodities the report includes. Each tab keeps its own. See [Commodities and valuation](#commodities-and-valuation).

The defaults come from today's date. The Balance Sheet starts at today. The P&L covers the current calendar year at Interval Total. Cash Flow runs monthly from the 1st of the month 11 months back to today, which is 12 columns. Net Worth shows the last 5 years.

Insights, Subscriptions and Custom don't use this bar. Insights has its own comparison picker, Subscriptions always scans the last 24 months, and a report on Custom sets its own dates.

The Balance Sheet has no depth control, and the P&L's starts at all depths whatever `hledger.conf` says. Both group accounts into lines, and you expand a line to see the accounts inside it. Their pages explain how the grouping works.

### One end date across tabs

The last end date you set on any tab becomes the end date of the next tab you open, so you can line reports up without picking the date on each one. Set the Balance Sheet's As of to 2026-09-30, open the P&L, and it covers 2026-01-01 to 2026-09-30. Open Cash Flow and it ends on 2026-09-30 too.

The end date is As of on the Balance Sheet, To on the P&L and Cash Flow, End on Net Worth, and End in the Insights comparison picker. Subscriptions and Custom have no date, so they neither set nor take one.

Start dates aren't shared. When a tab's end moves, its start is set like this:

1. If the start is still at its default distance from the old end, it keeps that distance from the new one. On the P&L that means January 1 of the end's year, so the range is year to date. On Cash Flow it's twelve monthly columns. On Insights it's the length of the comparison preset, which then shows as Custom.
2. If you picked the start yourself, it stays as long as it's on or before the new end.
3. If it would come after the new end, it goes back to the tab's default for the new end. A range is never left backwards.

A link that names the tab's end date opens on that date, and that date becomes the shared one. The shared date lasts while the app is open, including when you leave Reports and come back. It isn't saved, so after a restart or a reload each tab starts from its defaults again, apart from the dates in the address bar of the tab you reload.

## Commodities and valuation

Every report can be shown in one currency, or narrowed to some of the commodities it holds. The Balance Sheet, P&L, Cash Flow, Accounts and Insights open in your books' **main currency**, so a portfolio of sixty stocks is one figure in dollars and not a list of sixty share counts. The main currency is the one most of your income and expense accounts hold, or, in books that earn and spend no money, the one most of the other accounts hold, else the one your holdings are priced in. A stock or a unit you count is never it. A journal in one currency shows one figure per line. Books with no currency at all, such as a log of miles, show every amount as recorded.

**As recorded** is one pick away: every amount stays in the commodity it was written in, one line per commodity, as `hledger bs` and `hledger is` print it without `-V`.

When the report holds two or more commodities, the controls bar has a **Commodities** button. Its label is what the report is shown in, such as "In $", "As recorded", "In ₹ · 2 hidden" or "AAPL only", and it opens a panel with three parts:

- **Show in** converts every amount into one commodity, using the journal's `P` directives and the prices implied by `@` and `@@` costs, as hledger's `-X ₹ --infer-market-prices` does. Balances are converted at the report date, or at each column's end. Money that moved (the P&L, its Money in and Money out diagrams, and the Accounts change columns) is converted at each transaction's date, so a past month's figures don't change when rates do. **As recorded** turns conversion off. It lists the currencies your books use and the ones your prices are written in. When there are currencies to offer, it never offers a share or a fund, even when a cost written in shares (a share swap, say) makes one reachable.
- **At cost** shows amounts at what they cost, as hledger's `-B` does, before any conversion, so At cost with Show in ₹ reads "what it cost me, in ₹". It's offered only when the report has costs.
- **Include** has a box for every commodity in the report. Untick reward points to leave them out, or press **only** beside one to keep it alone. **All** brings the rest back, and the last ticked box can't be unticked. A commodity the choice names but the report doesn't hold (from another date range, or a link) is listed too, so you can untick it, but it never counts as the last box. A commodity left out is removed before any conversion, so the totals add up what's left.

![The Balance Sheet of a book with dollars, rupees, euros and shares, as recorded, with the Commodities panel open on Show in, At cost and Include](images/commodities-panel.png)

The same balance sheet with Show in set to ₹. The reward points have no price, so they stay on their own line and the yellow banner names them:

![The Balance Sheet in ₹: the Commodities button circled, a yellow banner naming POINTS, a blue banner naming purchase prices, and the assets in rupees](images/commodities-in-rupees.png)

Amounts written as bare numbers, such as `2,500.00`, are one commodity, listed as "bare numbers" (see [How amounts look](../journal/index.md#how-amounts-look)). Include can keep them alone or leave them out, and Show in offers them when a price converts into them, such as `P $ 1.35`.

Press <kbd>c</kbd> to open the panel. <kbd>↓</kbd> and <kbd>↑</kbd> move through its choices and <kbd>Space</kbd> picks one. On an Include box, <kbd>o</kbd> keeps that commodity only. <kbd>Esc</kbd> closes the panel. In a narrow window, <kbd>c</kbd> unfolds the controls bar first.

Each tab remembers its choice for each ledger, in `ui-prefs.toml` (see [Settings files](../settings/settings-files.md#the-keys)), so picking ₹ once keeps that ledger's Balance Sheet in ₹, and picking As recorded once keeps it as recorded. It is saved as you pick it. If the file can't be written, the choice lasts until Ledgeline closes and a line above the report says so. A link wins over the remembered choice. It carries the choice as `in`, `cost=1`, `only` or `except`, such as `?tab=bs&asof=2026-07-08&in=%24`, and As recorded as `show=recorded`. A link that says nothing about commodities opens on the remembered choice, or on the main currency when there is none. Bare numbers are written as nothing after the `=`: `in=` shows the report in bare numbers, and `only=` keeps them alone. An Accounts link saved with the older `commodity` and `as` still opens on the same figures.

If the remembered choice, or a link's, can't be shown (a Show in that nothing on the report converts into, such as € on a P&L whose € prices start later), the report doesn't load, but the Commodities button stays, in yellow. Its panel says why and keeps As recorded and the choice's own names, so you can pick another. The remembered choice stays until you pick another. The main currency never stops a report: where nothing converts into it, the report opens as recorded.

Net Worth always values, because a total of a house, a mortgage and a share count only means something in money. Its button reads **Market value** where the others read As recorded. A holding with no market price is valued at what it cost, and anything with neither a price nor a cost is left out of its figures and named. See [Valuation](net-worth.md#valuation). On Cash Flow, Show in values the flows at their dates and the cash balances at theirs, and the statement still reconciles. See [Commodities](cash-flow.md#commodities).

The journal's insights panel has a Commodities button of its own. See [The insights panel](../journal/index.md#the-insights-panel).

Subscriptions has the button too, and so do the Budget and Projections pages, which open on their own rules rather than in the main currency. See [Subscriptions](subscriptions.md#commodities), [the Budget](../budget.md#spending-in-another-currency) and [Projections](../projections/index.md#commodities) for what it does there, and [Insights](insights.md#commodities) for how the dashboard reads. [Holdings](../holdings/index.md#holdings-in-more-than-one-currency) has it in its scope bar.

### Missing prices

If Show in can't convert a commodity, because it has no price on or before the date it's needed, its amounts stay as they are on their line and a yellow banner above the report names it ("Some holdings are not valued"). To fix it, add a `P` directive for the commodity, or fetch prices from the Holdings page. See [Holdings](../holdings/index.md).

A conversion that had no market price and used a purchase price instead is listed in a blue banner, such as "Some holdings are valued from a purchase price — no market price for: AAPL in $, paid 2023-04-02". A purchase from years ago can make an old price look current, so add `P` directives or turn on price updates to replace it.

## Sharing a report

The URL records the tab and every control the tab uses, including a Commodities choice and the [filter](filtering.md) (`q`). Copy the address and anyone with the same journal sees the same report, even after the defaults based on today's date have changed.

Links saved before Cash Flow switched to From and To, and before the P&L had an Interval, still work. A P&L link with no `interval` opens at Total. A Cash Flow link with `end` and `count` but no `from` opens on the same columns it used to show, and the address bar switches to the From/To form. See [Cash flow](cash-flow.md).

An old bookmark that points at the Budget tab, which used to live here, forwards to the [Budget](../budget.md) page with its dates and depth carried over.

## Exporting to Excel

The **Export .xlsx** button sits to the right of the tabs on the Balance Sheet, P&L, Cash Flow, Net Worth and Accounts tabs. Insights has it only when the journal has recurring revenue, and then it exports the [startup metrics](startup-metrics.md#export). Custom exports [the table behind its block](custom.md#exporting-it), and its chart if you ask. Subscriptions has no export.

On the first five of those, the workbook holds the report you are looking at, with a title and a line stating the parameters:

| Tab | Parameters line | File name |
| --- | --- | --- |
| Balance Sheet | `as of 2026-07-08` | `balance-sheet-2026-07-08.xlsx` |
| P&L | `2026-01-01 to 2026-12-31, total` | `income-statement-2026-01-01-to-2026-12-31-total.xlsx` |
| Cash Flow | `2025-08-01 to 2026-07-08, monthly, depth 3` | `cash-flow-2025-08-01-to-2026-07-08-monthly.xlsx` |
| Net Worth | the period span and depth | `net-worth-<end>.xlsx` |
| Accounts | `2026-01-01 to 2026-06-30, monthly, depth 3` | `accounts-2026-01-01-to-2026-06-30-monthly.xlsx` |

When the report holds two or more commodities, what it is shown in is added to the parameters line, unless that is as recorded, such as `as of 2026-07-08, in $` or `2026-01-01 to 2026-12-31, total, in ₹, without POINTS`. With a [filter](filtering.md#exports) on, the title, that line and the file name all say so.

The button appears only once the report on screen matches the current controls. This stops a file named for one report from holding another report's figures while a refetch is still running.

The Balance Sheet and P&L exports use a conventional statement layout meant for sharing. The in-app view rolls lines up and lets you drill in. The export code is in [`web/src/lib/export/xlsx.ts`](https://github.com/zmre/ledgeline/blob/main/web/src/lib/export/xlsx.ts).

## Where the figures come from

Each tab calls an engine endpoint under `/api/reports/` (or `/api/insights`, `/api/saas` and `/api/subscriptions`). The tab pages describe how each report classifies accounts. Most of them read the declared `type:` on your `account` directives first and fall back to guessing from the account name. [Settings → Accounts](../settings/accounts.md) shows those types and lets you set them.
