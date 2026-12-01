---
title: Owner's equity, draws, contributions and loans
description: "Owner's equity for sole proprietors and small companies: owner contributions, owner draws versus salary, and recording loan payments split into principal and interest, with hledger examples."
order: 70
tags: [accounting]
---

# Owner's equity, draws, contributions and loans

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

## Owner's equity (the owner's stake in the business)

**Owner's equity** is what the business would leave its owners if it sold every asset and paid every debt: assets minus liabilities. It grows when the owner puts money in and when the business makes a profit. It shrinks when the owner takes money out and when the business makes a loss.

Typical equity accounts for a small business:

- `equity:opening balances`: the starting position when the books began (see [Opening balances](reconciliation-and-closing.md)).
- `equity:owner contributions` (or capital): money and property the owner has put in.
- `equity:owner draws`: money the owner has taken out.
- `equity:retained earnings`: profits kept in the business (see [Retained earnings](reconciliation-and-closing.md)).

Corporations use slightly different names, such as share capital and dividends, but the idea is the same. For personal books, equity is your net worth.

## Owner contributions (putting money into the business)

When you move your own money into the business, that is a **contribution**. It isn't revenue, because the business didn't earn it, so it goes to equity.

```journal
2026-01-03 Owner funds the new business account
    assets:bank:business checking      $10,000.00
    equity:owner contributions        $-10,000.00

2026-01-04 Owner's own laptop brought into the business
    assets:fixed:computers              $1,200.00
    equity:owner contributions         $-1,200.00
```

The second entry shows that a contribution can be property as well as cash, recorded at a fair value.

## Owner draws vs salary (taking money out)

A **draw** is money a sole proprietor or partner takes out of the business for personal use. It isn't an expense of the business, and it doesn't reduce profit. It reduces equity.

```journal
2026-03-31 Owner draw for March
    equity:owner draws                  $3,000.00
    assets:bank:business checking      $-3,000.00
```

Whether you take a draw or a salary depends on the business's legal form. A sole proprietor usually can't pay themselves a salary and takes draws instead. The owner of a corporation is often an employee paid through payroll, and the salary is an expense. The tax consequences differ a lot between the two and between countries, so get advice before you choose.

Paying a personal bill straight from the business account is also a draw. Record it as one, not as a business expense.

## Business and personal money in separate books

If you keep personal and business finances in one journal, use separate account trees (`assets:business:...` and `assets:personal:...`) and record money between them as contributions and draws. Better still, keep separate journal files. Mixed books make it hard to show a clean business profit to a tax authority or a lender.

## Loans: principal and interest

A loan payment has two parts:

- **Principal** repays the amount you borrowed. It reduces the loan liability. It isn't an expense.
- **Interest** is the cost of borrowing. It is an expense.

Taking out the loan adds a liability and brings in cash. Each payment splits between the two parts according to the lender's statement or amortization schedule.

```journal
2026-02-01 Equipment loan from Woodgrove Bank
    assets:bank:checking               $20,000.00
    liabilities:loans:woodgrove       $-20,000.00

2026-03-01 Loan payment 1 of 36
    liabilities:loans:woodgrove           $509.40
    expenses:interest                     $100.00
    assets:bank:checking                 $-609.40
```

Only the $100 of interest reduces profit. The $509.40 of principal lowers what you owe, so the loan balance is now $19,490.60.

The split changes with every payment. Early payments are mostly interest and later ones mostly principal, and an **amortization schedule** lists the split for each payment. Use the figures from your lender rather than working them out yourself, and add a [balance assertion](reconciliation-and-closing.md) on the loan account when the lender's statement shows the remaining balance.

## Personal loans and mortgages

A mortgage or car loan works the same way in personal books: principal reduces `liabilities:mortgage`, and interest goes to `expenses:interest:mortgage`. Escrowed property tax and insurance in a mortgage payment are a third and fourth part. Record them as their own expenses, or as payments into an escrow asset if you want to track the escrow balance.

[Projections](../projections/index.md) can model future loan payments, and the [cash flow report](../reports/cash-flow.md) shows loan proceeds and principal repayments under financing activities when the loan account is tagged `bsterm: noncurrent` or `cfsection: financing`.
