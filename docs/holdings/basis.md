---
title: Cost basis and gains, compared with hledger
description: "Why the Stocks tab's basis and gains can differ from hledger's: average cost against bal -B, costs in another currency, prices from your own trades, and lots: NONE accounts."
order: 25
tags: [holdings, hledger]
---

# Cost basis and gains, compared with hledger

The Stocks tab shows each holding's **Basis**, its **Unrealized** gain and
**Gain %**, and its **Realized** gain. On a book that tracks [lots](lots.md),
the Stocks tab, the lots view and `hledger holdings` agree on all of them.
Ledgeline is tested against hledger 2's own holdings tests.

Some numbers still differ from what hledger shows, on purpose. This page
explains each difference.

## Without lots: average cost, not `bal -B`

On a book without a `lots:` tag, the basis is the **average cost** of the
shares you still hold. That is not the same number as `hledger bal -B`.

```journal
2026-01-15 buy
    assets:stocks    10 AAPL @ $50
    assets:cash

2026-02-01 buy
    assets:stocks    10 AAPL @ $60
    assets:cash

2026-03-01 sell
    assets:stocks    -5 AAPL @ $70
    assets:cash

P 2026-03-31 AAPL $72
```

|                | hledger                      | Ledgeline                                 |
|----------------|------------------------------|-------------------------------------------|
| Cost           | `bal -B`: **$750**           | Basis: **$825**                           |
| Gain           | `bal --gain`: **$330**       | Unrealized **$255** + Realized **$75**    |

`bal -B` is the account's balance at cost: the $1,100 the two buys cost,
less the $350 the sale brought in. That is the money you put in net of what
you took out. It is not what the 15 shares still held cost you.

Ledgeline's basis is what those 15 shares cost. The 20 shares averaged $55
each, so 15 of them cost $825. The sale of 5 at $70 realized
5 × ($70 − $55) = $75, which is the gap between the two figures. The total
gain is the same either way: hledger's `bal --gain` reports $330 as one
number, and Ledgeline reports it as $255 unrealized plus $75 realized.

With a `lots:` tag the same book gives a FIFO basis of $850 (5 shares at $50
and 10 at $60), an unrealized gain of $230 and a realized gain of $100. The
total is $330 again, split by which lots were sold. hledger's `holdings`
command shows nothing for this book until it has a `lots:` tag.

## Costs in another currency

A cost written in another currency is converted into the page's currency at
the rate on the **purchase date**, and stays that way. It is what you paid.
hledger converts the cost at the rate on the **report date** instead
(`bal --gain`, `holdings -X`), so its cost moves with the exchange rate.

Say a share bought for 3 B, when 1 B was 5 A, now trades at 3 A, and 1 B is
now 6 A. Ledgeline's basis is 15 A, so the loss is 12 A. hledger's cost is
18 A, so its loss is 15 A. The 3 A between them is the change in the
exchange rate.

If there is no rate on the purchase date, Ledgeline can't know the basis. It
shows a dash and a warning naming the commodity. A [`P` directive](prices.md)
on or before that date fixes it.

The difference is the currency part of the gain. Under Show in, Ledgeline
splits a converted gain into what the price did and what the exchange rate did
([Price gain and currency gain](index.md#price-gain-and-currency-gain)), and
the price part is the figure hledger reports.

Each row is in one currency: as recorded, the one the holding is quoted in;
under Show in, the one you chose. hledger's `holdings` values each lot in its
own cost currency, so it can show `$720, €600` for one holding where Ledgeline
shows `$1,440`.

## Prices from your own trades

Until a commodity has a `P` price, the Stocks tab values it at the price of
your most recent trade in it, and marks the price **inferred**. hledger does
this only with `--infer-market-prices`. Without that flag hledger leaves the
holding unvalued and leaves it out of its value and gain totals.

The difference shows mostly over a period. If the period starts before the
commodity's first `P` price, Ledgeline measures a gain from your trade price,
where hledger reports none. [Update prices](prices.md), or add `P`
directives, to value holdings at the market.

## `lots: NONE` accounts are still counted

An account tagged `lots: NONE`, such as an IRA, is left out of hledger's
`holdings` report entirely. Ledgeline still counts what it holds, because the
shares are still yours: `lots: NONE` turns off lot tracking for the account,
and nothing else. The shares in it are counted at what they cost.

## Gains over a period

With any period except **All time**, the table and tiles split the period's
gain the same way `hledger holdings -b` does:

- **Unrealized** is how much the unrealized gain changed over the period. A
  sale moves part of the gain from unrealized to realized, so selling at a
  profit can lower it.
- **Gain %** is that change over the value at the start of the period plus
  the net cost you added: purchases, less the cost of the shares you sold.
- **Realized** is what sales during the period made: each sale's proceeds
  less the cost of the shares sold (their average cost, or the cost of the
  lots sold).

A holding you sold out of during the period has no row. Its realized gain is
still in the **Realized gain** total, and the tile names the sold-out holdings
it includes. Unrealized plus realized is the period's whole gain, and the
Value chart's colour follows that sum.
