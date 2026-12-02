---
title: Fixed assets, depreciation and amortization
description: "Capitalize or expense a purchase, straight-line depreciation, accumulated depreciation, book value, selling or disposing of an asset, and amortizing intangibles, with hledger examples."
order: 40
tags: [accounting]
---

# Fixed assets, depreciation and amortization

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

## Fixed assets (equipment, vehicles, property)

A **fixed asset** is something you buy to use over several years rather than to sell or use up quickly: a computer, a vehicle, machinery, furniture, a building. It goes on the balance sheet as an asset, and its cost reaches the income statement gradually through depreciation.

Land is the usual exception. It doesn't wear out, so it isn't depreciated.

## Capitalize or expense a purchase?

To **capitalize** a purchase is to record it as an asset and spread its cost over its useful life. To **expense** it is to record the whole cost as an expense now.

Capitalize when the item:

- lasts more than a year, and
- costs more than a threshold you pick and apply consistently.

Many small businesses expense anything under a set amount (a few hundred or a few thousand in their currency) because spreading a $40 keyboard over three years isn't worth the effort. Repairs that keep something working are expenses. Improvements that make it last longer or do more are usually capitalized.

Tax rules often have their own thresholds and allow some assets to be written off immediately. Those rules vary by country and year, so the tax treatment can differ from what your books show. Ask an accountant.

## Recording the purchase of a fixed asset

Buying the asset exchanges one asset (cash) for another (equipment). Nothing reaches the income statement yet.

```journal
2026-01-02 Workstation for the studio
    assets:fixed:computers           $1,800.00
    assets:bank:checking            $-1,800.00
```

## Straight-line depreciation (spreading an asset's cost)

**Depreciation** spreads a fixed asset's cost over the years you use it, so each year's profit carries its share (the [matching principle](cash-and-accrual.md)).

**Straight-line** depreciation is the simplest method. It takes the same amount every period.

> Depreciation per period = (Cost − Salvage value) ÷ Number of periods

**Salvage value** (or residual value) is what you expect the asset to be worth when you are done with it. For the workstation above, with a three-year life and no salvage value, that is $1,800 ÷ 36 = $50 a month, or $600 a year.

Other methods, such as declining balance, take more in the early years. Tax rules often prescribe their own methods and lives, which is one reason tax depreciation and book depreciation can differ.

## Accumulated depreciation and book value

You don't usually take depreciation straight off the asset account. It builds up in a separate **contra-asset** account, `accumulated depreciation`, which carries a negative (credit) balance under the asset. That way the balance sheet shows both what you paid and how much has been used up.

```journal
2026-01-02 Workstation for the studio
    assets:fixed:computers                              $1,800.00
    assets:bank:checking                               $-1,800.00

2026-12-31 Depreciation for 2026, workstation
    expenses:depreciation                                 $600.00
    assets:fixed:accumulated depreciation:computers      $-600.00
```

At the end of 2026, `hledger balance assets:fixed` shows the computer at `$1,800`, accumulated depreciation at `$-600`, and a total of `$1,200`. That total is the **book value** (or net book value): cost minus accumulated depreciation.

You can post depreciation monthly, quarterly or yearly. Yearly is fine for most small businesses. Monthly gives smoother monthly reports.

## Selling or disposing of a fixed asset (gain or loss on disposal)

When you sell or scrap an asset, remove both its cost and its accumulated depreciation, and record what you got for it. The difference is a gain or loss.

```journal
2026-01-02 Workstation for the studio
    assets:fixed:computers                              $1,800.00
    assets:bank:checking                               $-1,800.00

2026-12-31 Depreciation for 2026, workstation
    expenses:depreciation                                 $600.00
    assets:fixed:accumulated depreciation:computers      $-600.00

2027-03-15 Sell the workstation
    assets:bank:checking                                $1,000.00
    assets:fixed:accumulated depreciation:computers       $600.00
    assets:fixed:computers                             $-1,800.00
    expenses:loss on disposal                             $200.00
```

The book value was $1,200 and the sale brought $1,000, so there is a $200 loss. If you had sold it for $1,500, the last line would be `revenue:gain on disposal  $-300.00` instead. (This example skips depreciation for January to March 2027 to stay short. In practice you would post it up to the sale date first.)

## Amortization of intangible assets

**Amortization** is depreciation for things you can't touch: a purchased patent, software license, trademark, or a customer list bought with a business. The arithmetic is the same, usually straight-line over the asset's legal or useful life.

```journal
2026-01-01 Buy a five-year software license
    assets:intangible:software license      $5,000.00
    assets:bank:checking                   $-5,000.00

2026-12-31 Amortization for 2026
    expenses:amortization                   $1,000.00
    assets:intangible:software license     $-1,000.00
```

Taking amortization straight off the asset account, as here, is common for intangibles. A separate accumulated amortization account works too.

The word amortization also describes paying down a loan in regular installments. See [Loans: principal and interest](equity-and-loans.md).

## Where depreciation shows up in Ledgeline

Depreciation is an expense, so it reduces profit on the [income statement](../reports/income-statement.md). It doesn't move cash, so the [cash flow report](../reports/cash-flow.md) adds it back to net income under operating activities. The cash went out when you bought the asset. Tag the accumulated depreciation account `valuation: depreciation` so the report knows (see [Which section an account lands in](../reports/cash-flow.md#which-section-an-account-lands-in)). On the [balance sheet](../reports/balance-sheet.md), tag fixed-asset accounts `bsterm: noncurrent` to show them under non-current assets (see [Current vs non-current](../reports/balance-sheet.md)).
