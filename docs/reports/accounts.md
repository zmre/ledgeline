---
title: Accounts
description: "The Accounts report: every account per period, assets and liabilities as balances with a Δ, everything else as each period's movement with a Total."
order: 47
tags: [reports, accounts]
---

# Accounts

The Accounts report shows every account in your journal, one row per account
and one column per period. These are the raw figures the statements are built
from, before any grouping, sections or valuation.

Accounts are grouped by type, and each type shows different figures:

| Section | Each period's column | The last column |
| --- | --- | --- |
| Assets, Liabilities | the **balance** at the end of the period, everything before it included | **Δ**: how much the balance changed from the start of the first period to the end of the last |
| Equity, Revenue, Expenses | what **moved** in the period | **Total**: the sum of the periods |

Every figure in a Δ column is marked "Δ", so you can tell a change from a
balance. Each section has a total row, and there is no grand total,
because adding balances to movements means nothing. Accounts with no type
declared and none that can be inferred are listed under **Other accounts** and
read as movements.

Amounts are shown as written, one line per commodity, and are not valued into
one currency. Signs are hledger's: revenue and liabilities are negative.

## Controls

Accounts uses the same window as [Cash flow](cash-flow.md): **From**, **To**
and **Interval**, and the two tabs share the range, so switching between them
keeps it. Accounts offers two intervals Cash flow doesn't, **Daily** and
**Weekly** (Monday to Sunday), for journals that count things like commits or
reps. A report holds at most 1,200 columns, so a long range needs a coarser
interval. The **depth** slider rolls the
tree up to fewer levels. It never changes a section's totals. **Show empty accounts** adds every
account the journal declares or has ever posted to, as zero rows where nothing
moved.

The **Accounts** dropdown narrows the table to the accounts you tick. It's the
same picker as the journal's filter, with a search box at the top. Ticking an
account keeps it and everything under it, so ticking `expenses:food` keeps
groceries and restaurants. Sections with nothing ticked drop out, and each
total becomes **Total selected …**, summed over the ticked accounts alone. The
export holds what the table shows.

The commodity menu next to it starts on **All commodities**. Pick one, such as
`$`, `EUR`, or a unit you count like `km` or `commit`, and every cell and total
shows only that commodity. Rows with none of it drop out unless **Show empty
accounts** is ticked. With one commodity picked and more than one period, a
line chart sits above the table, with one line for each account row that has
no rows showing under it, so folding a parent draws it as one line. Each line
plots the same figures as its row. Balance sections (assets and liabilities)
get their own chart of end-of-period balances. Every other section goes on a
chart of each period's change. Tick **Running total** on that chart to add the
changes up as they go, which suits counters such as stars or lines of code. The
sum starts at zero at the first period shown. To chart a counter's true total
from the start of the journal, declare its account as an asset. A chart draws the 10 largest accounts at most
and says how many it left out. The commodity is saved in the page address with
the other controls, and the export holds only that commodity too.

Any row with accounts under it has an arrow. Click the arrow to fold those
rows away, and click it again to bring them back. **Collapse all** and
**Expand all** do every row at once. A folded row still shows its full total.
Folded rows and ticked accounts stay as they are when you change the dates or
the depth.

## The hledger commands

The asset and liability columns are `hledger balance -H -M` (each period's
closing balance). The other columns, and every row's last column, are
`hledger balance -M -T`. Both use the same `--tree --depth` and no `--value`.

The same report over a projection is the [Accounts reading on
Projections](../projections/index.md#accounts).

## API

```
GET /api/reports/accounts
      ?from=YYYY-MM-DD&to=YYYY-MM-DD   (a range; or end=YYYY-MM-DD&count=N, trailing)
      &interval=total|monthly|quarterly|yearly   (default: monthly)
      &depth=N, &empty=1
      &value, &valueIn, &atCost, &only, &except   (default: as recorded)
```

`value`, `valueIn`, `atCost`, `only` and `except` are the [commodities and
valuation parameters](balance-sheet.md#commodities-and-valuation-parameters)
the statements take. Asset and liability sections are valued at each period's
end, and their Δ is the valued closing balance less the valued opening one.
The change sections are valued at each posting's date. The older
`commodity=X` reads as `only=X`; sending it with `only` or `except` is a `400`.
The response always carries `meta` and `commodities`, and has no `value` or
`base`.
