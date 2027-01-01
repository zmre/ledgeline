---
title: Results and saved reports
description: "How the AI assistant gets its figures: Ledgeline's own reports, hledger reports without hledger, tables and charts from exact amounts, charting a table yourself, Excel export, and saved reports."
order: 30
tags: []
---

# Results and saved reports

From [Read access](access-and-privacy.md#what-the-assistant-may-do) up, the assistant answers questions about your books from reports, and can show its results as tables and charts. You can chart a table without it, and keep a result to run again later.

## Reading Ledgeline reports

From Read up, the assistant can read the same reports you see in Ledgeline, so its figures match your screens. It prefers them to a raw hledger report when one fits. The reports it can read are:

- **Statements.** The balance sheet (at one date or at the end of each period), the income statement, cash flow, net worth over time, and each account's change per period.
- **Insights.** The Insights dashboard, startup metrics such as MRR and churn, and subscriptions.
- **Budget.** Budget against actual, and categories with spending but no budget.
- **Holdings.** Investment holdings, and other assets valued by price, such as a house.
- **Projections.** The list of scenario files, without amounts.
- **Accruals.** Accrual status, recognition entries due, deferrals with no schedule yet, and proposed invoice-to-payment matches.
- **Journal.** Payees, tags, the Journal tab's summary and chart for a filter, one account's running balance, cash on hand, problems Ledgeline finds in the books, and the review queue.

This is a fixed list, and the assistant can't reach any other part of the app through it. No report on it writes a file, changes a setting, updates prices, reaches the network or shows your keys, so nothing the assistant reads this way can change anything. Prices, bank sync, settings, rules and imports aren't on the list.

The assistant uses these reports to answer you. They don't become [tables you can open](#tables-and-charts). For those it runs hledger reports or searches transactions.

## hledger reports without hledger

Ledgeline computes some of the `hledger` tool's reports itself, and every `totals` answer, with the answer hledger gives, so they work on iPhone and iPad and need no hledger on a computer. Ledgeline's own answer comes first on every device, so the assistant reads the same table on each. Ledgeline's answers are checked against hledger's for the same reports over hundreds of test journals.

Today that is `balance`, `register`, `aregister`, `balancesheet`, `balancesheetequity`, `incomestatement` and `cashflow`, with or without an interval, and with any of the tool's other options: queries (including `type:`, `tag:`, `amt:`, `not:`, `find:`, `change:`, `balance:` and boolean `expr:` queries), periods, depth, tree, historical balances, averages, sorting by amount, cost and market valuation, and pivoting on any field or tag.

These still need hledger:

- `inacct:` and `inacctonly:` queries, and a `date:` inside an `expr:`, `any:` or `all:` query;
- every other report: `print`, `accounts`, `payees`, `descriptions`, `tags`, `commodities`, `prices`, `stats`, `activity`, `check` and `roi`.

On a computer, Ledgeline runs hledger for those. It also runs hledger when its own reading of the books stops with an error, such as a failed balance assertion, so the assistant reads hledger's own message. On iPhone and iPad the tool offers only the reports Ledgeline computes, and refuses a request it can't compute exactly, saying what needs hledger. When the books include a file Ledgeline doesn't read, [CSV data](../journal/problems.md#included-csv-not-read) or something [a wildcard matches](../journal/problems.md#wildcard-include-not-read-in-full), neither runs, because it may hold a command that hledger would run. Ledgeline's answers don't read an `hledger.conf`, and neither do hledger's here, since Ledgeline has always run hledger for this tool without one.

## Tables and charts

The assistant doesn't type the figures in its tables and charts. When a tool returns rows (an hledger report, a search for transactions), Ledgeline keeps them as a **dataset** with exact amounts. The model can then ask for a new dataset made from one it has: filtered, narrowed to some columns, grouped and totalled, pivoted, sorted, cut to the top few with the rest as "other", bucketed by week, month, quarter or year, given a running total, or compared before and after. Ledgeline does that arithmetic with exact decimals. The model only picks the steps.

When the assistant shows you a result, it opens as a tab in the results pane. A chat line for each dataset has **Show** to open it, and in the side panel a link opens the full view where the results are. A result can be:

- a table, where clicking a column header sorts by it;
- a bar, stacked bar, line, area, pie or waterfall chart. A pie takes at most eight slices.

![The full Assistant view: the chat on the left, and a chart of its result on the right](images/chart.png)

Every result ends with where it came from, such as the hledger command and the steps after it. **Copy command** copies the hledger command so you can run it yourself.

**Export .xlsx** saves a result as an Excel workbook. The first sheet holds the table, laid out like the reports' exports, with amounts as numbers rather than text. A Notes sheet records the title, each step that made the result, the hledger command, and when you exported it. A chart can also be saved with **Download PNG** or **Download SVG**.

The assistant still writes numbers in its answers. Ledgeline compares every amount in an answer with what the tools returned in this conversation and with what you typed or attached. A number found in neither gets a dotted underline, with the note "Not from your books". This catches the worst case, a total the model made up. It can't catch everything, such as a real number quoted for the wrong thing.

### Charting a table yourself

You don't need to ask the assistant for a chart. Every table result has a **Table** and **Chart** toggle at the top. **Chart** draws one straight away, with no model involved, and shows three controls:

- **Chart** picks the kind, from the same list the assistant uses.
- **X axis** picks the column across the bottom.
- **Values** lists the columns to plot. Tick the ones you want. A pie or waterfall takes one.

The first chart puts the first date or text column across the bottom and plots every number column. It is a line over dates and bars over anything else. Ledgeline refuses what it would refuse the assistant, such as a text column as values or a pie of more than eight slices, and says why. **Table** goes back, and your choices are kept if you switch again. Export and downloads work as they do for the assistant's own charts.

### Charting a table from an answer

Sometimes the assistant writes a table into its answer instead of opening one. Each such table has an **Open in results** button under it, which opens it as a table result, so **Chart** and **Export .xlsx** work on it too. Ledgeline reads a column as numbers when every filled cell is one (`$1,234.56`, `-40 EUR`, `(12)`, `12.5%`), as dates when every cell is a date, and as text otherwise.

These figures are the ones the assistant typed, not ones Ledgeline worked out from your books, and the result says so where it shows where it came from. Numbers the books don't contain are already marked in the answer. A table from an answer can't be saved as a report, because there are no steps to run again. Ask the assistant to build it from your books if you want to keep it.

## Saved reports

A result you want again next month can be kept as a **saved report**. Click **Save as report** on a result in the full Assistant view, give it a name, and click **Save**. Ledgeline keeps how the result was made, not its numbers, so running it later uses your books as they are then.

A saved report holds three things:

- the request that made the source table, such as the hledger report and its query and period;
- each step the assistant applied to it since, such as a filter, a grouping or a sort;
- how it is showing, as a table or a chart. If you charted it yourself with **Chart**, your chart is what gets saved.

Periods stay as they were asked for. A report of "this year" covers this year whenever you run it, and a fixed date stays fixed.

Only results that started from `totals`, `transactions`, an hledger report or the account list can be saved. Answers drawn from [Ledgeline's own reports](#reading-ledgeline-reports) aren't tables, so there is nothing to save. A result Ledgeline can't remake says so when you try.

### Running a saved report

The **Saved reports** list sits above the results in the full Assistant view (<kbd>g</kbd> <kbd>a</kbd>). Reports made on the books you have open come first. One made on other books shows an **Other books** badge, and you can still run it here.

![The Saved reports list above the results, each report with Run, Rename and Delete](images/saved-reports.png)

- **Run** makes the report again from today's books and opens it as a results tab. No model is involved, so nothing is sent anywhere. The tab works like any other result: table or chart, the Table/Chart toggle, and the same exports.
- **Rename** changes the name in the list.
- **Delete** asks once more. The button turns into **Delete?**, and a second press deletes the report.

Before a run, Ledgeline checks that the open books have every account the report asks for. If some are missing, it runs nothing, and says which accounts these books lack rather than showing you an empty table.

Saving, listing, running and changing saved reports all need the assistant to be on for the books you have open, even though a run reaches no model.

Saved reports are kept in `ai-recipes.toml` in [Ledgeline's config folder](../settings/settings-files.md#saved-assistant-reports), never in your books folder. Reports saved while books in a protected file are open are kept inside that file instead, and only show while it's open.
