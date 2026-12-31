---
title: Accounts
description: "The Accounts report: every account per period, assets and liabilities as balances with a Δ, everything else as each period's movement with a Total."
order: 47
tags: [reports, accounts]
---

# Accounts

The Accounts report shows every account in your journal, one row per account
and one column per period. These are the raw figures the statements are built
from, before any grouping or sections.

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

An account is listed when it holds or moves anything in a period. So a card
paid down to zero shows zeros with its Δ, while an account that money only
passed through within one period, or that nothing touched, is left out.

Amounts are shown in your books' main currency unless you pick something else
under **Commodities**. Signs are hledger's: revenue and liabilities are
negative.

## Controls

Accounts uses the same window as [Cash flow](cash-flow.md): **From**, **To**
and **Interval**, and the two tabs share the range, so switching between them
keeps it. Accounts offers two intervals Cash flow doesn't, **Daily** and
**Weekly** (Monday to Sunday), for journals that count things like commits or
reps. A report holds at most 1,200 columns, so a long range needs a coarser
interval. The **depth** slider rolls the
tree up to fewer levels. It starts at 3, or at the depth a `[balance] --depth`
line in `hledger.conf` sets. It never changes a section's totals. **Show empty accounts** adds every
account the journal declares or has ever posted to, as zero rows where nothing
moved.

The **Accounts** dropdown narrows the table to the accounts you tick. It's the
same picker as the journal's filter, with a search box at the top. Ticking an
account keeps it and everything under it, so ticking `expenses:food` keeps
groceries and restaurants. Sections with nothing ticked drop out, and each
total becomes **Total selected …**, summed over the ticked accounts alone. The
export holds what the table shows.

When the report holds more than one commodity, the controls bar has a
**Commodities** button, which starts on your books' main currency. It's the same control as on the Balance Sheet
and P&L (see [Commodities and valuation](index.md#commodities-and-valuation)).
**Show in** converts every cell into one commodity: balances at each period's
end, and the change columns at each transaction's date. **only** beside `$`,
`EUR`, or a unit you count like `km` or `commit` shows only that commodity in
every cell and total. Rows with nothing left drop out unless **Show empty
accounts** is ticked.

![The Accounts report for January to June 2026: each account's balance in every commodity it holds, month by month, and its change over the period](images/accounts.png)

When every figure is in one commodity and there is more than one period, a
line chart sits above the table. That's after Show in, after **only** one
commodity, or in a journal that holds one. It has one line for each account row that has
no rows showing under it, so folding a parent draws it as one line. Each line
plots the same figures as its row. Balance sections (assets and liabilities)
get their own chart of end-of-period balances. Every other section goes on a
chart of each period's change. Tick **Running total** on that chart to add the
changes up as they go, which suits counters such as stars or lines of code. The
sum starts at zero at the first period shown. To chart a counter's true total
from the start of the journal, declare its account as an asset. A chart draws the 10 largest accounts at most
and says how many it left out. The choice is remembered for the ledger and saved
in the page address with the other controls, and the export holds what the
table shows, with the choice in its parameters line. A link saved with the older
`commodity` and `as` opens on the same figures.

Any row with accounts under it has an arrow. Click the arrow to fold those
rows away, and click it again to bring them back. **Collapse all** and
**Expand all** do every row at once. A folded row still shows its full total.
Folded rows and ticked accounts stay as they are when you change the dates or
the depth.

## The hledger commands

The asset and liability columns are `hledger balance -H -M` (each period's
closing balance). The other columns, and every row's last column, are
`hledger balance -M -T`. Both use the same `--tree --depth` and, as recorded,
no `--value`. A Commodities choice adds hledger's options for it: a `cur:`
query for the commodities it keeps, `-B` for At cost, and for Show in ₹,
`-X ₹ --infer-market-prices` on the balance columns and
`--value=then,₹ --infer-market-prices` on the others.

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
