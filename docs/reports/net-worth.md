---
title: Net worth
description: "The Net Worth period report: End, Interval and Periods, market-valued net worth per period, the Commodities button, and how its stacked chart matches the table."
order: 45
tags: [reports]
---

# Net worth and its chart

Net Worth is a period report: one column per period, with accounts rolled up and clamped to the chosen depth. It draws a chart above its table, and every number in the chart is also in the table. It has no Total column, because its columns are balances on a date and adding them up means nothing.

For the statement of cash flows, see [Cash flow](cash-flow.md).

## Net worth controls

Net Worth has **End**, **Interval** (Monthly, Quarterly or Yearly; no Total), **Periods** (up to 120) and **Account depth**. It shows that many periods, ending with the one that holds the End date, and defaults to five yearly columns. There is no Total column.

![Net Worth by month: End, Interval, Periods, Account depth and Commodities above the stacked chart, and the table below it](images/net-worth.png)

When the books hold two or more commodities, it also has a **Commodities** button, which reads **Market value** until you pick something else. See [Valuation](#valuation).

## The chart

The chart sits in a collapsible panel that is open by default. Ledgeline remembers whether it is open (see [Settings files](../settings/settings-files.md)).

## How the chart matches the table

The chart is built from the same displayed rows as the table below it, so the two always agree:

- **The accounts are the table's accounts.** Each displayed row with no displayed child is a segment. A parent's figure in the table is the sum of the segments under it. When a parent has postings of its own, so that its figure differs from the sum of its children's, the difference is one more segment with the parent's name. Every figure in the table is therefore a segment, or a sum of segments.
- **The labels are the table's labels.** A segment is named with the text its row shows in the table: `checking` under `bank`, or `broker:taxable` for a chain the table collapses into one row. Only when two segments would read the same (a `cash` under two parents) do both use the full account name.
- **The net line is the table's Net row**, bucket for bucket.
- **Nothing is folded into "(other)".** Colours go to the biggest accounts first, ranked by the largest amount each reaches in any bucket, so the largest accounts get distinct colours. Every colour the theme defines (fourteen in the default theme) is used before any account is drawn in the muted grey, and a grey account is still its own segment with its own legend entry and tooltip line, rather than reusing a colour and making two accounts look alike. The legend stays in table order, and an account keeps its colour in every bucket.
- **One currency is charted.** It is the currency most of your accounts hold, so a rupee book with a dollar brokerage account charts rupees. Shares and other non-money never lead. Amounts in other currencies cannot share the same axis, so the note under the chart names them ("Charted in ₹ only; $, EUR not shown"), and an account that holds only those currencies has no segment. The table still shows them. Under Market value each commodity is valued in the currency of its own price, so books priced in two currencies can still come out in two. **Show in** puts everything in one.
- **An account whose sign changes** is drawn as two segments, one per sign, that share its colour and a single legend entry, so everything above zero is a positive amount.
- **Hovering shows the values under the pointer.** Directly over a segment, the tooltip shows that one account and its value for the period, then the net. Anywhere else in the period (beside a bar, above or below the stack), it lists every account in that period in the order the column is drawn, top to bottom, so the list matches the stack beside it rather than the legend.

## What Net Worth measures

Net Worth shows net worth at the end of each bucket, always valued (see [Valuation](#valuation)). Membership follows each account's *effective declared type*, and never its name: an account is in net worth when its type is Asset (Cash included) or Liability. See [balance-sheet.md](balance-sheet.md) for how types are resolved when a journal declares none.

### Valuation

Net worth adds a house, a mortgage and a share count together, which only makes sense in money, so Net Worth always values. It never opens as recorded, the way the Balance Sheet and P&L do. Each bucket is valued at its end date. The **Commodities** button (<kbd>c</kbd>) offers:

- **Market value**, the default. Each holding is valued in the commodity of its own latest `P` price on or before the date, as `hledger bal type:AL -V` values it. A holding with no `P` price is valued at its own purchase price, the latest `@` or `@@` cost on or before the date. A holding received against a cost written on the other leg, such as `5 GLD` against `$-1,000.00 @ 0.005 GLD`, is valued from that cost read the other way round, here $200 a share. A holding is never valued in another share. After a swap such as `-10 AAPL @@ 5 GOOG`, the AAPL's latest price is in GOOG, so the AAPL is valued in the currency GOOG is worth, the way Show in that currency values it. If GOOG has no price in a currency, the AAPL is valued at its own latest price in one, such as what it cost. The GOOG's cost is the 10 AAPL it was swapped for, so when GOOG has no price of its own it is valued through that AAPL, here $370 a share, as `-X $` values it. A currency is valued by its own `P` prices into another currency and otherwise stays as it is. It is never valued in shares or anything else that isn't money.
- **Show in** values everything in one commodity, as `-X ₹ --infer-market-prices` does.
- **At cost** turns each amount with an `@` or `@@` cost into that cost, as `-B` does, keeps each currency as it is, and values anything else as Market value does.
- **Include** keeps or leaves out commodities before anything is valued, as on the other tabs.

Market value differs from hledger's `-V` in three ways. hledger's `-V --infer-market-prices` uses prices from costs only when no `P` directive is in effect, so in a journal with `P` lines, a share you hold but have no `P` price for stays a share count. Ledgeline values a holding at its purchase price whenever it has no market price, and says so in a blue banner, such as "VTI in $, paid 2026-05-01". In a journal with no `P` directive in effect, hledger reads `$-1,000.00 @ 0.005 GLD` as a price of the dollars and shows them in GLD, where Ledgeline keeps them in dollars. And after the swap above, hledger's `-V` shows the AAPL in GOOG, where Ledgeline keeps it in money. In books with no costs, and wherever every holding has a `P` price in a currency, the two give the same figures. Show in $ matches `hledger bal type:AL -X $ --infer-market-prices`.

A holding with neither a price nor a cost, such as reward points, is left out of the figures and named in a yellow banner: "Left out of net worth — no price or cost for: POINTS". The banner covers every period on screen, not just the last. An account whose holdings are all left out, in every period, isn't shown, because a row of zeros would read as worthless. An account that is partly valued keeps its row.

A value taken from a purchase price is only as current as the purchase, so add `P` directives, or turn on price updates on the Holdings page, to replace it. Books with no prices at all have nothing to value against and show as recorded.

The choice is remembered for each ledger, as on the other tabs (see [Commodities and valuation](index.md#commodities-and-valuation)). Market value adds nothing to a link.

### The chart

Each bucket is one stacked column. Asset accounts stack above zero, liability accounts below it. The net worth is a dashed line across the columns, with a dot and its value at each bucket when there are six or fewer. With more buckets, only the last point is labelled, because labels on every point would overlap at phone width.

- **Which side an account goes on comes from the engine, not from the sign.** Each net-worth row has a `kind` (`asset`, `liability` or `mixed`), which the engine sets from the effective type. The legend lists the asset side and then the liability side, each in table order. Within a column, a segment is still drawn on the side its value falls. An overdrawn checking account is an asset-coloured segment *below* zero, and a card carrying a refund is a liability-coloured segment above it. The tooltip and the table show the account name either way. A `mixed` row is one where declared types nest a liability under an asset parent and the depth clamp folds them together. It is placed by the sign of its total.

## Empty charts

If the window has no data, the chart says so instead of drawing an empty plot. If the window has a single bucket, the chart asks you to widen the range, because one column is not a trend and the table already shows the number.

## Export

The **Export .xlsx** button writes the table as shown, at the current depth.

The workbook has a column per period and no Total. The title line names the periods and the depth, and the file is `net-worth-<end>.xlsx`.

## API

```
GET /api/reports/networth
      ?end=YYYY-MM-DD         (default: today)
      &interval=monthly|quarterly|yearly   (default: monthly; the app sends yearly)
      &count=N                (default: 12; the app sends 5)
      &depth=N                (default: 2)
      &value=market|cost      (default: market; none is a 400)
      &valueIn, &atCost, &only, &except
```

`valueIn`, `atCost`, `only` and `except` are the [commodities and valuation
parameters](balance-sheet.md#commodities-and-valuation-parameters) the balance
sheet takes, and `value=cost` is the older spelling of `atCost=1`. The
response always carries `meta`, covering every bucket: `meta.unpriced` lists
what any figure left out, and `meta.fromCosts` each price taken from a cost,
named the way it was read (a cost written on the other leg, `$-1,000.00 @ 0.005
GLD`, that valued GLD in dollars is `GLD` in `$` at 200). An account whose
amounts are all left out, in every bucket, has no row.
