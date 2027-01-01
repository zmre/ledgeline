---
title: Insights
description: "The Insights dashboard: headline figures and short lists comparing one period with the one before it, the boxes that hide when they don't apply, and the startup metrics section."
order: 10
tags: [reports]
---

# Insights

Insights is the first tab on the Reports page. It compares a current period with the previous one of the same length and shows the result in up to eleven boxes: six headline figures and five short lists. Boxes that don't apply to your journal are hidden (see [When boxes hide](#when-boxes-hide)). When the journal holds the books of a subscription business, a section of [startup metrics](startup-metrics.md) appears under the headline boxes.

![The Insights dashboard with its default year-over-year comparison](images/insights.png)

## Picking the comparison

The bar at the top has a **Compare** dropdown and **Start** and **End** dates, and a **Commodities** button when the journal holds several commodities (see [Commodities](#commodities)). The dates cover the whole span, and the engine splits it at its midpoint: the first half is the previous period and the second half is the current one.

| Preset | Span | Each half |
| --- | --- | --- |
| Year over year (default) | 24 months | 12 months |
| Half over half | 12 months | 6 months |
| Quarter over quarter | 6 months | 3 months |
| Month over month | 2 months | 1 month |

Each preset ends with the last complete month, so the month you are in doesn't count. If you type your own dates, the dropdown shows **Custom**. A span with an odd number of days can't split evenly, so the extra day goes to the previous period.

The line under the bar states both periods, for example `Current 2025-07-01 → 2026-06-30 vs previous 2024-07-01 → 2025-06-30`.

If your journal starts after the previous period begins, a yellow warning says so. Six months of history measured against twelve reads as a doubling, so treat the deltas with care until you have enough history.

## The six headline boxes

Each box shows a big figure for the current period and a smaller line with the change from the previous period, in amount and percent. Green and red follow whether the change is good for you: rising revenue is green, rising expenses are red.

Each box and list has an (i) icon after its title. Hover over it, tab to it or tap it to see what the figure means and how it is worked out, or what the list ranks. Escape closes it.

### Revenue

Revenue is total income over the current period.

### Expenses

Expenses is the total of expenses over the current period.

### Net Worth

Net Worth is assets minus liabilities at the end of the current period. It is always valued at market in the dashboard's commodity, even when the rest reads as recorded, because a net worth spread over several commodities isn't one figure. See [Commodities](#commodities).

### Avg Monthly Costs

Avg Monthly Costs is expenses divided by the number of months in the period. Accounts under `expenses:tax` and `expenses:taxes` are left out, so the figure shows living costs without tax.

### Investment Performance

Investment Performance is the change in market value of your holdings over the current period, with the percent gain. The small line shows the previous period's own performance, not the difference between the two.

### Cash Balance

Cash Balance is the total of your cash accounts at the end of the current period.

Each figure is drawn in one commodity, the dashboard's commodity (see [Commodities](#commodities)). When Revenue, Expenses or Cash Balance also holds other commodities, they appear on a smaller line under the big figure. Avg Monthly Costs is one average, so it counts the dashboard's commodity only.

## The five lists

Each list shows up to five rows from the current period, except Top Payees, which shows up to ten.

### Biggest Expense Changes and Biggest Revenue Changes

These lists show the accounts whose totals moved the most compared with the previous period, ranked by the size of the move in money. Swings under 10 in the dashboard's commodity are ignored. An account that had no activity in the previous period has nothing to compare against, so it isn't listed. An account that stopped entirely shows an **ended** badge. When a parent account has postings of its own as well as subaccounts, its own postings appear as a separate row labelled `(own)`.

### Biggest Movers

This list ranks your stocks by their percent move over the current period, with the gain in money alongside. The move is measured from the market value at the start of the period. If there is no `P` price before that date, Ledgeline falls back to the purchase cost, marks the symbol with an asterisk, and explains the asterisk under the list. In that case the figure is closer to an all-time gain, and adding `P` directives fixes it.

### Top Transactions

This list shows the transactions in the current period with the biggest effect on income and expenses. Each transaction is scored by its revenue and expense postings only, in the dashboard's commodity: add up those postings' debits, add up their credits, and take the larger of the two. The amount shown is that score.

A transaction that touches no revenue or expense account scores zero and drops out. So do closing entries. That leaves out the entries that only move money you have already counted:

| Transaction | Shows as |
| --- | --- |
| A card purchase: `expenses:food` $84.20, `liabilities:card` | $84.20, the expense |
| A paycheck: `revenue:salary` −$5,660.00, withholding to `expenses:tax`, the rest to the bank | $5,660.00, the gross pay, not pay plus withholding |
| An invoice: `assets:receivable`, `revenue:subscriptions` −$1,500.00 | $1,500.00, the revenue |
| The card payment: `liabilities:card`, `assets:bank` | Nothing: no revenue or expense leg |
| A customer's payment: `assets:bank`, `assets:receivable` | Nothing |
| A transfer between your own accounts | Nothing |

Revenue debits in a transaction that credits a deferred revenue account (`kpi: deferred-revenue`) are moves to deferred revenue, not income, and don't count. A pure move to deferred revenue therefore drops out, and an entry that recognises revenue and moves some of it in one go shows only what it recognises. See [Deferred revenue books](startup-metrics.md#deferred-revenue-books).

### Top Payees

This list shows the payees you spent the most with this period. Each row shows what you spent with that payee in the current period, what you spent in the previous one, and the change in amount and percent. A payee you didn't pay in the previous period shows **new** instead of a change.

The payee is the part of a transaction's description before `|`, so `Costco | groceries` and `Costco | household` both count towards **Costco**. Case and extra spaces don't matter: `COSTCO`, `Costco` and `costco ` are one payee, shown with the spelling you used most this period.

Only expense postings count, and only in a transaction where money actually moved: one with a posting to a cash account (`type: C`) or a liability, such as a credit card. That leaves out entries that move no money, such as depreciation or a prepaid expense being used up.

| Transaction | Counts as |
| --- | --- |
| A purchase: `expenses:groceries` $84.20, `liabilities:card` | $84.20 to that payee |
| A refund: `expenses:shopping` −$40.00, `liabilities:card` | −$40.00, taken off that payee's total |
| A mortgage payment: `expenses:interest` $880.00, `liabilities:mortgage` $620.00, `assets:bank` | $880.00, the interest. The principal isn't an expense. |
| The card payment: `liabilities:card`, `assets:bank` | Nothing. The purchases it paid for are already counted under their own payees. |
| A paycheck with withholding to `expenses:` accounts | Nothing. It brings money in. |
| Depreciation: `expenses:depreciation`, `assets:car:accumulated depreciation` | Nothing. No cash or card moved. |
| A bill you owe: `expenses:repairs` $400.00, `liabilities:payable` | $400.00. It's owed to that payee, and paying it later adds nothing. |

Cash accounts are found the same way as for Cash Balance: an account's declared `type: C`, else its nearest declared parent's type, else its name (an account under `assets` with a segment such as `bank`, `checking`, `savings` or `cash`). If you declare `account assets ; type: A` but not your bank accounts, they count as plain assets and bank purchases won't show here. Declare them `type: C` to fix that.

Accounts under `expenses:tax` and `expenses:taxes` are left out, as in Avg Monthly Costs. Spending in another commodity than the dashboard's isn't counted unless **Show in** converts it, at the posting's date. Click a payee, or tab to it and press Enter, to open the journal filtered to that payee and the current period.

## When boxes hide

A box with nothing to show is hidden, and the boxes after it move up to fill the gap:

| Box | Hidden when |
| --- | --- |
| Net Worth | It is negative at the end of the current period, or the journal is a business: any `account` directive carries a `kpi:` tag. |
| Investment Performance | No holdings exist in either period. |
| Biggest Movers | It would have no rows, for example when you hold no stocks. |

A household journal with a positive net worth and stocks keeps all eleven boxes.

### Runway

When Net Worth is hidden and the current period holds at least one complete calendar month, a **Runway** box takes its slot. Net worth is a household measure. For a business that spends to grow, the more useful figure is how long the cash will last.

**Runway = cash ÷ average burn.** Cash is the total of the `type: C` accounts at the end of the current period's last complete calendar month. Net burn is the cash used in a month, leaving out financing, averaged over the last three complete months, or fewer if the journal is younger:

```text
net burn = −(change in cash − financing cash flow)
```

Financing is the financing section of the [cash flow statement](cash-flow.md), so a funding round or a new loan doesn't make the business look as if it were earning cash. Tag those accounts `cfsection: financing` if they don't land there already.

When the journal has a deferred revenue account (`kpi: deferred-revenue`) or a receivable, runway uses net burn **adjusted for prepayments** instead. A customer who pays a year up front raises cash in one month, and plain net burn would count that month as a large cash gain. The adjusted burn treats it as if every customer paid in the month they were served:

```text
adjusted burn = net burn + change in deferred revenue − change in receivables
```

An annual prepayment raises cash and deferred revenue by the same amount, so it nets to zero; each month's recognition then counts as that month's income. An unpaid invoice counts when it's issued, and its later payment nets to zero.

The big figure is the runway in months, such as **117 months**. The small line gives the month the cash would run out at that rate and the burn used. On cash burn it reads like `cash-out ~2031-12 · burn $7,000/mo (3-mo avg)`. On adjusted burn it gives both burns, like `cash-out ~2036-03 · burn $3,693.33/mo adjusted for prepayments · $6,543.33/mo cash (3-mo avg)`. When the burn the runway uses averages zero or less, the box says **Not burning** and shows cash on the small line instead.

The three-month average smooths out a one-off month, but it doesn't forecast. A planned hire or a price rise isn't in it. For that, use [Projections](../projections/index.md).

## Commodities

Insights opens in your books' [main currency](index.md#commodities-and-valuation), as the statements do, with everything that has a price converted into it. Pick **As recorded** to read every posting in the commodity it was written in.

A box or a list row shows one figure, so the dashboard draws its figures in one commodity, the **dashboard's commodity**. It is the main currency, or the one you pick under **Show in**. As recorded, it is the currency most of the span's income and expense accounts hold, or, on a tie, the one most of its amounts are in. A book kept in dollars with a trip in euros draws in dollars, and a rupee book that moves dollars between its own accounts more often than it earns or spends them draws in rupees. Shares, tokens and reward points never lead. Bare numbers with no symbol count as one commodity, shown without a sign.

As recorded, nothing the figures leave out is dropped silently:

- Revenue, Expenses and Cash Balance add up each commodity on its own and show the others on a smaller line.
- Avg Monthly Costs and the lists (the two change lists, Top Transactions and Top Payees) count the dashboard's commodity only. A line under the period names the rest, such as "Single figures and lists count $ only. Not shown: EUR."
- Net Worth is always valued at market in the dashboard's commodity, at each period's end.
- Investment Performance and Biggest Movers value your holdings in the dashboard's commodity. A position with no price in it is named on that line too.

When the journal holds two or more commodities, the bar has the same **Commodities** button as the Balance Sheet and the P&L. Press <kbd>c</kbd> to open it. **Show in** makes its commodity the dashboard's commodity and converts everything into it, using `P` directives and the prices implied by `@` and `@@` costs. Money that moved (revenue, expenses and the lists) is converted at each posting's date, and balances (cash and net worth) at each period's end. **At cost** and **Include** work as they do on the statements, and a commodity left out is left out of every box, holdings included. Insights remembers its choice for each ledger, and a link carries it. See [Commodities and valuation](index.md#commodities-and-valuation).

A commodity that can't be converted, because it has no price on or before the date it's needed, stays as it is and is named in a yellow banner. A value taken from a purchase price because no market price existed is named in a blue one. Net worth is always valued, so these banners can appear even as recorded.

A journal in one commodity has no button, and its dashboard reads as before.

## How accounts are classified

Revenue, expenses and cash are decided by each account's declared `type:` first, then by its nearest declared parent, and only then by guessing from the name. A chart of accounts that books costs outside an `expenses:` root, or uses names in another language, still lands in the right box once the types are declared. See [Settings → Accounts](../settings/accounts.md).

Startup metrics add a `kpi:` account tag for the roles no other tag covers, such as recurring revenue and deferred revenue. See [Startup metrics](startup-metrics.md#setting-up).

Net worth, the movers and investment performance all use the same set of prices: your `P` directives plus the prices implied by `@` and `@@` costs. A position can't show two different values on the same screen.

## The journal's own summary box

The Journal page has a smaller, collapsible box at its top with two views. Activity follows the journal's filter bar and summarises the filtered transactions. Balances shows cash and short-term liabilities as of today across the whole journal. It is a different tool from this dashboard. See [The journal](../journal/index.md).
