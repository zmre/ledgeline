---
title: Holdings
description: "The Holdings tab: stocks and other assets, which tab an account lands on, the columns, and the period control."
order: 40
tags: [holdings]
---

# Holdings

The Holdings tab has two sub-tabs:

- **Stocks** shows securities, one row per commodity, with cost basis,
  unrealized gain and realized gain. The basis is the average cost, or the cost
  of the lots still held for a commodity tracked [by lot](lots.md), whose lots
  <kbd>Shift</kbd>+<kbd>L</kbd> lists. Unrealized plus realized is hledger's
  `bal --gain`; [Cost basis and gains, compared with hledger](basis.md) explains
  where the basis differs from `bal -B`.
- **Other** shows everything else you own that is neither a security nor cash: a
  house, a car, a partnership interest, a receivable. It has one row per holding,
  with its value, its cost, and how much it has changed. A holding may be one
  account or a small subtree of them.

![Holdings → Stocks: the filter bar, the Update prices button, the Insights summary and the value chart](images/stocks.png)

This section has eight pages:

- this one: which tab an account lands on, what the columns mean, holdings in more than one currency, the period control and the value-over-time chart;
- [The holdings and valuation tags](tags.md): moving an account between tabs, rolling several accounts into one holding, and separating cost from value;
- [Lots](lots.md): tracking each purchase as a lot, the reduction methods, the per-lot view with realised and unrealised gains, and editing lots;
- [Cost basis and gains, compared with hledger](basis.md): average cost against `bal -B`, costs in another currency, prices from your own trades, and `lots: NONE` accounts;
- [Prices](prices.md): where valuations come from and the Update prices button;
- [Allocation by category](allocation.md): the Divide by menu on the Stocks pie;
- [Comparing against a benchmark](benchmarks.md): the index-fund lines on the Performance chart;
- [Crypto](crypto.md): bitcoin, ether, stablecoins and other coins.

## Why two tabs and not one list

They are keyed differently, and no single table can be keyed both ways. A
security is a *commodity*: you hold 19.5 AAPL across three accounts, and the
row you care about is AAPL. A house is an *account*: `assets:property:home` is
the row, whatever commodity it holds. Averaging cost across lots
makes sense for the first and is meaningless for the second.

![Holdings → Other: the value-over-time chart above rows for a home and a car](images/other.png)

## Which tab an account lands on

Without any tag, Ledgeline applies this rule:

| The account…                                              | Tab            |
|-----------------------------------------------------------|----------------|
| holds a non-currency commodity (`AAPL`, `VTI`, `BTC`)      | **Stocks**     |
| is `type:A`, not cash, and holds only currency             | **Other**      |
| is `type:C` (cash)                                         | neither        |
| is a liability, equity, revenue or expense account         | neither        |

"Not cash" is precise. hledger folds `type:C` into Asset for most purposes, but
the Other tab tests for `type:A` *specifically*. Otherwise every bank account
would appear on it.

"Currency" means a symbol like `$`, `€` or `£`, or a three-letter ISO code
that your journal uses as money: one that is posted to a cash, liability,
income or expense account, that a cost is written in (`@ 5 CHF`), or that a
`P` price is written in (`P 2026-06-30 SAP 180.00 EUR`). Some codes
are also tickers. `BND` is both the Brunei dollar and Vanguard's bond fund.
Bought and held in a brokerage account, never spent or banked, `BND` is the
fund, so it lands on Stocks.

A counter is not a holding. If a unit only ever appears in unbalanced virtual
postings, such as `(fitness:runs)  5 km` or `(github:stars)  1 star`, nothing
was bought or moved, so it shows on neither tab and is never priced. Post the
unit in a normal posting even once and it is treated as a security again.

To override this rule, use the [`holdings:` tag](tags.md#the-holdings-tag).

## What the columns mean

| Column     | Meaning                                                              |
|------------|----------------------------------------------------------------------|
| Value      | The account's balance at the as-of date, priced in its currency (see [below](#holdings-in-more-than-one-currency)). |
| Cost       | The same balance at cost (hledger's `-B`), money in another currency at the rate on the day it was paid. |
| Change     | Value − reference (see below).                                        |
| Change %   | Change ÷ reference.                                                   |

The **reference** is chosen by the same window control the Stocks tab uses, and
means the same thing on both:

- **All time** → the reference is *cost*, so change is the gain over what you
  paid.
- **Any bounded window** (1 week, 1 month, 3 months, year to date, 12 months,
  5 years) → the reference is the account's *value at the
  start of the window*. An asset you bought inside the window references zero, so
  the whole purchase reads as that window's change.

Totals sum only the rows that carry the input they need. An asset whose commodity
has no price at all contributes to no total and raises a warning naming it,
rather than being silently counted as zero.

![An excerpt of the Stocks holdings table: basis, price, market value and gain for each commodity](images/stocks-table.png)

## Holdings in more than one currency

Books written in one currency see nothing here: no control, and the tabs read
as they always have.

### As recorded

By default each holding is shown in the currency it is quoted in. That is the
currency of its latest `P` price, or the currency you bought it in if it has
no price yet. A price in another security counts through to that security's
currency. A US stock reads in `$` and a German listing in `€`, with no
conversion. On the Other tab a row is in the currency of its balance: a flat
booked in `€` is in `€`, and `1 HOUSE` is in the currency its price is
written in.

The table then has one totals row per currency, such as **Total in $** and
**Total in €**. The stat tiles, the pie and the chart are in one currency: the
one most of your holdings are quoted in. A line above the tiles names what
else is held, such as *Also held: €360.00*, and the Insights header adds it
after the market value (*$3,350.00 + €360.00*), so it shows with the panel
folded too.

![The Stocks table as recorded: three dollar holdings and a euro one, with one totals row in $ and one in €](images/currencies-recorded.png)

When two prices on the same date put a holding in two currencies, the one you
bought it in wins.

### Show in one currency

The **Commodities** button in the scope bar (<kbd>c</kbd>) is offered once
the open tab holds two currencies, or once your books use a currency its
holdings convert into: books kept in euros whose stocks are quoted in dollars
can show them in euros. Its **Show in** list converts everything to one
currency, and lists only currencies something held converts into. Conversions
use your `P` prices and the rates your own purchases imply (`€1,000.00 @@
$1,090.00`), read in either direction and chained when needed: a holding
priced in `€` is shown in `₹` through `€ → $ → ₹`. A rate read off a
purchase, for want of a `P` price, is named in a notice above the table.

Show in values each holding through the currency it is quoted in: its latest
price there, converted at the rate on the as-of date. A newer quote therefore
wins over an older price implied by a purchase, such as buying a dollar stock
with euros. hledger's `-X` uses a direct price when there is one, so for a
holding like that its figure can differ. A holding with a `P` price of its own
in the chosen currency is valued at that price, as hledger's `-X` values it.

A holding that nothing converts stays in its own currency, in its own totals
row, and a banner names it: *No price converts AUD to $, so holdings in AUD
stay in AUD, outside the $ totals.* It is never dropped.

![Holdings in ₹ with the Commodities panel open: Show in set to ₹, and Include boxes for $ and €](images/currencies-show-in.png)

The **Include** boxes keep holdings by currency. Untick `€` to hide the
holdings quoted in euros, or pick **only** on `€` to see just those (and, on
the Other tab, assets whose balance is in euros). A `$` tagged
[`currency: CAD`](prices.md#the-currency-tag) and a bare `CAD` count as the
same currency.

The choice is remembered for each ledger, applies to both tabs, and is part of
the URL (`?in=€`, `?only=$,€`, `?except=AUD`). There is no *at cost* view on
Holdings: the basis column already shows cost.

### Price gain and currency gain

Under Show in, a holding bought in another currency has its cost converted at
the rate on each **purchase date**, so the cost stays what you paid. Its gain
then has two parts, shown under the gain on its row and on the gain tile:
what the price did, and what the exchange rate did.

Take 2 SAP bought at €170.00 when a euro was $1.09, now quoted at €180.00
with the euro at $1.10. Shown in `$`, the holding is worth $396.00 and cost
$370.60, a gain of $25.40:

- **price** +$22.00: the €20.00 rise, at today's rate;
- **FX** +$3.40: the €340.00 you paid, times the euro's 1-cent rise.

hledger's `bal --gain -X '$'` reports $22.00 for this holding, the price part
alone, because it converts the cost at today's rate ([Costs in another
currency](basis.md#costs-in-another-currency) has more). A holding quoted in
the currency it is shown in has no split. Nor has one valued at a `P` price of
its own in the chosen currency: the exchange rate takes no part in that value,
so the gain tile shows no split either.

## Scope, dates and the account chooser

Both tabs share one scope bar: the account filter, the as-of date, and the
period all apply to whichever tab is open. <kbd>a</kbd> opens the account filter.

The field above them is the [filter](../reports/filtering.md) Holdings shares with
Reports and Budget. Type part of a stock's name or symbol, or of an account's
name, and the line beside the field says which stocks it found. A filter keeps each stock in each account whole
or leaves it out, so a stock's figures are the same as without it
([how that works](../reports/filtering.md#stocks-on-holdings)). A filter on
payees or transaction tags picks single transactions, and a holding needs all of
them, so the page then shows no figures and says why.

The filter narrows everything on the page. The **Holdings** dropdown beside the
accounts narrows only the chart and the totals, and chooses from the rows the
filter leaves. If the filter leaves none of what you had chosen there, the choice
is dropped.

### The period

The **Period** control sets two things at once, on both tabs: the window the
gain (Stocks) or change (Other) figures are measured over, and the span of the
*Value over time* chart. One control keeps the two on the same window, so a
twelve-month chart never sits beside a one-week gain.
Holdings opens on **12 months**; a link without `?gain=` means that too.

Every window ends at the as-of date. Gain and change columns carry a suffix
naming the window, such as `Unrealized (1wk)` or `Change (5yr)`, so a windowed
number is never read as an all-time one. Over a window the Stocks tab splits the
gain as `hledger holdings -b` does: the change in unrealized gain, and the gain
that sales realized, including on holdings sold out during the period (see
[Gains over a period](basis.md#gains-over-a-period)).

| Period        | Gain measured from                     | Chart                                   |
|---------------|----------------------------------------|-----------------------------------------|
| 1 week        | seven days before as-of                | daily, 8 points                          |
| 1 month       | one calendar month before (31st → 28th/29th) | daily                              |
| 3 months      | three calendar months before           | weekly                                   |
| Year to date  | December 31 of the previous year       | daily → weekly → monthly as the year goes on |
| 12 months     | one year before                        | monthly: 13 points                       |
| 5 years       | five years before                      | monthly: 61 points                       |
| All time      | cost (the gain over what you paid)     | from the scope's first holding activity  |

For every bounded window the chart's **first point is the gain's reference**:
it is taken on the date the gain is measured from, not at the end of that
date's month or week, and shows exactly the value the gain subtracts. The
points after it fall at the end of each day, week or month, and the last one
is the as-of date. So the twelve-month chart for an as-of of 28 September 2026
starts on 28 September 2025, then runs through the twelve month-ends to 28
September 2026. The benchmark comparison is seeded at that same first point.

A windowed gain is measured against the value at the *end* of its start date,
and counts only money moved in or out after it. This is why year to date starts
from December 31: its closing value is what the year opened with, and anything
you bought or sold on January 1 belongs to this year.

For **year to date** and **all time** the engine picks the interval so the line
has enough points to read without crowding: months once there are at least six
of them, weeks (or days) before that, and quarters or years past ten years of
history. "All time" starts at the first transaction that moved a holding in the
current scope *on that tab*, so the Other tab's chart starts at the house, not
at the first share you bought.

Daily and weekly points are labelled by date on the chart ("Sep 28"); a weekly
point is the value at the end of its week. The period is part of the page URL
(`?gain=1wk`, `?gain=5yr`, …), so a shared link opens on the same window.

### The value-over-time chart

**Value or Performance.** On the Stocks tab a switch in the chart's heading
picks what is drawn. Press <kbd>v</kbd> to flip it.

- **Value** (the default) is the market value of what you hold at each point.
  Buying and selling move it: selling $60k of a fund drops the line by $60k
  whether the fund went up or down.
- **Performance** is your return since the chart's first point, in percent. It
  starts at 0 % and buying and selling do not move it. Each step is measured
  as gain over the money that was invested during that step, with money moved
  in or out counted as arriving halfway through (the Modified Dietz method),
  and the steps are multiplied together (a time-weighted return). Use it to
  ask "how did my investments do", and Value to ask "how much do I have".

The choice is part of the URL (`?view=perf`). The Other tab has only Value.

![The Performance chart over the last 12 months, with the Value and Performance switch boxed](images/performance.png)

**Why Gain % and the end of the Performance line can differ.** They answer
two different questions, and agree only when no money moved in or out during
the period.

- **Gain %** (the box above the chart, marked *vs. start value + cost
  added*) is the period's change in unrealized gain divided by the value at
  the start plus the net cost you added during the period (purchases, less
  the cost of the shares you sold).
  Money that arrived last week counts as if it had been invested all period.
  What sales made is in **Realized gain** beside it.
- **Performance** is *time-weighted*: each step's return is measured against
  the money invested in that step, and the steps are multiplied together. When
  you added or withdrew money doesn't change it. It answers "how did my
  investments do", and is the measure fund returns and the benchmark lines
  use.

So a large purchase just before a rise lifts Gain % more than Performance, and
a sale just before a fall does the opposite. Gain % also covers only what you
still hold on the as-of date, while Performance includes a holding you sold
during the period for the time you held it. Performance counts realized and
unrealized gains alike.

**The y-axis does not start at zero.** A seven-figure portfolio drawn from $0
is a flat line along the top. Fitting the axis to the shown window alone has
the opposite problem: a 0.4 % week fills the chart and looks like a crash. So the axis is fitted
to a longer horizon than the one you are looking at:

| Period                                     | Axis fitted to   |
|--------------------------------------------|------------------|
| 1 week, 1 month, 3 months, YTD, 12 months  | the last year    |
| 5 years                                    | the last 5 years |
| All time                                   | all of history   |

The lowest and highest values over that horizon get 20 % of their range added
below and 10 % above, never below zero. Leading zeroes are ignored. A history that begins with an opening
balance jumps from $0 to the full amount on day one, and that $0 would otherwise
drag the axis down to the floor.

Performance uses the same horizons and the same padding, measured from the
chart's first point, but it can go below zero, so it has no floor. A thin line
marks 0 %.

**Colour shows whether the period made money.** On Value the line and the
shading under it follow the period's gain above the chart, unrealized plus
realized: green when it is positive, red when it is negative, the plain text
colour when it is zero. A sale that leaves less value at the end does not turn
a gaining period red, and neither does a profitable sale, which moves gain
from unrealized to realized. When the gain is unknown (a holding with no cost basis,
for example), the colour falls back to comparing the last point with the
first. The Other tab always compares last with first, because its Change
column is value-based. On Performance the colour is the sign of the last
point. Benchmark lines stay dashed and unshaded.

**Markers for buying and selling.** On Value, a point where you put in or took
out a noticeable amount gets a small ▲ (net bought) or ▼ (net sold), and its
tooltip says how much: "Net bought $12,000.00". Noticeable means at least 5 %
of the y-axis span, so reinvested dividends and a regular contribution to a
large portfolio are not marked. The Other tab shows the same markers when money
moves into or out of those accounts. Performance has no markers, because
buying and selling do not move it.

**Income your holdings earn counts as return.** A purchase paid for by a dividend or
a staking reward is not money you put in, so it raises Performance and gets no
marker. This applies to income accounts (`type: R`) whose name contains one of
the words set in **Settings → Prices → Income that counts as investment
return**: `dividend` and `staking` unless you change them. Income on any other
account, such as an RSU vest booked to `income:rsu` or salary paid in shares,
is money arriving from outside, so it counts as money in, like a deposit. The
settings page lists your income accounts under the two headings, and the list
can be kept for one ledger only. When income pays for only part of a purchase,
the rest counts as money in.

A fee paid in shares or coins to an expense account (`type: X`) is not money
you took out, so it lowers Performance.

In `ledgeline.toml` the setting is a list:

```toml
[ui]
returnIncomeAccounts = ["dividend", "distribution", "staking"]
```

**Cash dividends are not in Performance yet.** A dividend paid out as cash
leaves your holdings without being counted, so Performance reads slightly low
for a holding that pays one, while the benchmark lines include theirs. Over a
year the gap is roughly the holding's dividend yield. Reinvest the dividend in
the same transaction, as above, to have it count.

**Narrowing the chart to some holdings.** The **Holdings** menu beside the
account chooser picks which holdings the chart and the summary figures above it
cover. Press <kbd>F</kbd> to open it and type to search. You can also click:

- a row in the table (or press <kbd>f</kbd> on the highlighted row);
- a slice of the pie, or a name under Gainers and Losers;
- a category slice when the pie is divided by sector, industry or category,
  which picks every holding with any share in that category. A broad fund comes
  in at its full value, so the menu lists exactly what was picked.

Clicking the same thing again clears it. The table, pie and gainers and losers keep
every row, with the picked ones highlighted, so you can keep clicking. Compare
still works: Performance is then the picked holdings' own return. On the Other
tab the menu lists that tab's rows. The pick is part of the URL
(`?hold=VTI,AAPL`).

![Stocks narrowed to AAPL and VTI: both named under the scope bar, the figures counting only them, and their slices of the pie highlighted](images/narrowed.png)

**Today's prices on short periods.** On **1 week** and **1 month**, with the
as-of date set to today, an **Intraday values** box appears beside the period.
It is off until you tick it, because it sends the ticker of every stock you hold
to Yahoo Finance. Ledgeline remembers your choice, and you can also change it in
Settings → Prices. With it ticked, the page fetches one delayed quote per holding and uses it everywhere: table,
totals, gains and the chart's last point. The chart heading says when the quote
was taken ("live 2:35 PM (delayed)"). These quotes are held in memory and never written to your
prices file. A holding priced in the last 15 minutes, by this or by
[Update prices](prices.md), is not asked for again, and if Yahoo Finance says
"too many requests" Ledgeline stops asking for 15 minutes and shows saved
prices. The quote shows what a big day in the market did to your money.
Ledgeline is not a market monitor and does not track prices continuously.

The account chooser's options are **not** filtered by the current scope or
date. This is deliberate. If an option disappeared when you deselected it, you
could not reselect it. If options disappeared when you moved the as-of date back
a month, some scopes would be impossible to build. So the chooser offers every
account that could ever be a row, whether or not it holds anything today.
