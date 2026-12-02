---
title: Cash and accrual basis
description: "Cash basis versus accrual basis bookkeeping: when income and expenses are counted, revenue recognition and the matching principle in plain words, and which basis fits individuals and small businesses."
order: 20
tags: [accounting, accrual]
---

# Cash and accrual basis

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

## Cash basis vs accrual basis (when income and expenses count)

The two bases differ in which period a sale or an expense counts in.

- **Cash basis** counts income when the money arrives and expenses when the money leaves. Your books follow your bank account.
- **Accrual basis** counts income when you earn it and expenses when you incur them, whether or not cash has moved yet. Your books follow the work.

Take a design job finished in December and paid in January. On a cash basis it is January income. On an accrual basis it is December income, with a receivable (money owed to you) sitting on the balance sheet until the customer pays.

## Cash basis example

On a cash basis you record nothing when you send the invoice. You record the sale when the payment arrives.

```journal
2027-01-12 Fourth Coffee pays invoice 1042
    assets:bank:checking        $3,000.00
    revenue:design             $-3,000.00
```

This is simple, and it matches what most people already do with a bank export. The drawback is that income can swing from month to month. A month of hard work can show no income, and a month of collections can show a lot.

## Accrual basis example

On an accrual basis you record the sale when you finish the work, and the payment later only moves money from the receivable to the bank.

```journal
2026-12-20 Invoice 1042 to Fourth Coffee
    assets:receivable:fourth coffee     $3,000.00
    revenue:design                     $-3,000.00

2027-01-12 Fourth Coffee pays invoice 1042
    assets:bank:checking                $3,000.00
    assets:receivable:fourth coffee    $-3,000.00
```

December's income statement shows the $3,000 of revenue. January's shows none, because you earned no revenue in January. Only the cash arrived. [Invoice matching](../journal/invoice-matching.md) pairs payments with the invoices they settle, and [Ledgeline Invoicer](../invoicer/index.md) can write the invoice entries for you.

## Revenue recognition (when a sale counts as earned)

**Revenue recognition** is the accrual rule for when income counts: when you have done what you promised, not when you are paid. Delivering a product, finishing a project, or providing a month of a subscription service all earn revenue.

Money received before you have earned it isn't revenue yet. It is a liability called **deferred revenue** (or unearned revenue), because you owe the customer the work. See [Deferred revenue](accruals-and-deferrals.md).

The formal standards (ASC 606 under US GAAP, IFRS 15 internationally) break this into detailed steps for contracts with several parts. For a small business the simple version usually works, which is to count revenue when you deliver.

## The matching principle (expenses in the same period as the revenue they produce)

The **matching principle** says an expense belongs in the period it helps earn revenue, not the period you pay for it. It is the expense side of accrual accounting.

Examples:

- A year of insurance paid in January covers twelve months, so each month carries one twelfth. See [Prepaid expenses](accruals-and-deferrals.md).
- A $1,800 computer used for three years is spread over those years as depreciation. See [Depreciation](fixed-assets.md).
- Goods you bought for resale become an expense (cost of goods sold) when you sell them, not when you buy them. See [Inventory](inventory.md).

Matching makes monthly profit comparable from month to month. Without it, the month you renew your insurance shows a large expense and the other eleven months show more profit than they earned.

## Which basis should I use?

Some rough guidance, not a rule:

- **Personal finances:** cash basis is almost always the right choice. You care about what is in the bank and what you spent.
- **Freelancers and very small businesses:** cash basis is common and often allowed for tax. Many keep cash-basis books and add a receivables account only for unpaid invoices.
- **Businesses with inventory, staff, loans, investors or annual contracts:** accrual basis gives a truer picture, and lenders and investors usually expect it. Larger businesses may be required to use it for tax or reporting.

Tax rules on which basis you may use, and the thresholds, depend on your country and change over time. Ask an accountant before you switch. You can keep accrual books and still produce cash-basis figures. The [cash flow report](../reports/cash-flow.md) shows where cash actually came from and went.

## Accrual helpers in Ledgeline

Ledgeline supports accrual books without requiring them:

- [Revenue and expense recognition](../journal/accrual-recognition.md) spreads a prepayment, received or paid, over the months it covers, writing the schedule as plain hledger rules.
- [Invoice matching](../journal/invoice-matching.md) links payments to the receivables they clear.
- [Startup metrics](../reports/startup-metrics.md) read recognized subscription revenue, which needs accrual entries.
