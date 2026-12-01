---
title: Accruals and deferrals
description: "Accruals and deferrals in plain words, with hledger examples: prepaid expenses, deferred (unearned) revenue, accrued expenses, accounts receivable and accounts payable."
order: 30
tags: [accounting, accrual]
---

# Accruals and deferrals

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

## Accruals and deferrals: the four timing adjustments

On an [accrual basis](cash-and-accrual.md), cash and earning often happen at different times. Four kinds of entry handle the difference:

| | Cash moves first | Cash moves later |
| --- | --- | --- |
| **Expenses** | Prepaid expense (an asset) | Accrued expense or account payable (a liability) |
| **Revenue** | Deferred revenue (a liability) | Account receivable (an asset) |

When cash moves first, the entry is a **deferral**. You hold the amount on the balance sheet and move it to the income statement as it is used up or earned. When cash moves later, the entry is an **accrual**. You record the expense or revenue now and the payment clears it later.

On a cash basis you skip all four and record only the cash.

## Prepaid expenses (paying in advance)

A **prepaid expense** is something you have paid for but not used yet, such as a year of insurance or software paid upfront. Until you use it, it is an asset, because you are owed the service.

Record the payment to a prepaid asset account, then move one period's share to the expense each month.

```journal
account assets:prepaid:insurance    ; type: A

2026-01-05 Annual liability insurance, Jan–Dec
    assets:prepaid:insurance     $1,200.00
    assets:bank:checking        $-1,200.00

2026-01-31 Insurance used in January
    expenses:insurance             $100.00
    assets:prepaid:insurance      $-100.00

2026-02-28 Insurance used in February
    expenses:insurance             $100.00
    assets:prepaid:insurance      $-100.00
```

After February the prepaid account holds `$1,000`, the ten months still to come. Ledgeline's [revenue and expense recognition](../journal/accrual-recognition.md) writes these monthly entries for you from a schedule.

If the amount is small, many businesses skip this and expense the whole payment. Spreading it matters when it is large enough to distort a month.

## Deferred revenue (unearned revenue, customer prepayments)

**Deferred revenue** is money a customer has paid you for work you haven't done yet, such as an annual subscription paid upfront or a deposit. Until you deliver, it is a liability, because you owe the customer the service or a refund.

```journal
2026-04-01 Contoso pays for a 12-month support plan
    assets:bank:checking            $6,000.00
    liabilities:deferred revenue   $-6,000.00

2026-04-30 Support earned in April
    liabilities:deferred revenue      $500.00
    revenue:support                  $-500.00
```

Each month moves one twelfth from the liability to revenue. At the end of April, the balance sheet still shows $5,500 owed in service. [Revenue and expense recognition](../journal/accrual-recognition.md) builds these schedules, handles renewals and mid-term changes, and posts the monthly entries.

## Accrued expenses (owing for something already used)

An **accrued expense** is a cost you have incurred but not been billed for or paid yet. Common examples are wages your staff earned in the last days of the month, interest building up on a loan, or electricity used before the bill arrives.

```journal
2026-06-30 Accrue June electricity, bill not yet received
    expenses:utilities                    $310.00
    liabilities:accrued expenses         $-310.00

2026-07-14 City Power bill for June
    liabilities:accrued expenses          $310.00
    assets:bank:checking                 $-310.00
```

June's expenses include the electricity used in June. When you pay the bill in July, the payment clears the liability and July's expenses don't change. If the bill comes in at a slightly different amount, post the difference to the same expense account.

## Accounts payable (bills you owe suppliers)

**Accounts payable** (A/P) is the liability for bills you have received and not paid yet. It is like an accrued expense, but backed by an actual bill from a supplier.

```journal
2026-05-03 Northwind Traders bill 7781, net 30
    expenses:materials                     $900.00
    liabilities:payable:northwind         $-900.00

2026-06-01 Pay Northwind bill 7781
    liabilities:payable:northwind          $900.00
    assets:bank:checking                  $-900.00
```

A sub-account per supplier makes it easy to see who you owe. The `liabilities:payable` total is your outstanding bills.

## Accounts receivable (money customers owe you)

**Accounts receivable** (A/R) is the asset for invoices you have sent and not been paid for yet. It is the revenue-side counterpart of accounts payable.

```journal
2026-05-10 Invoice 2051 to Tailspin Toys
    assets:receivable:tailspin          $1,500.00
    revenue:consulting                 $-1,500.00

2026-06-04 Tailspin pays invoice 2051
    assets:bank:checking                $1,500.00
    assets:receivable:tailspin         $-1,500.00
```

An invoice that stays unpaid for a long time may never be paid. Writing it off moves it from receivable to an expense such as `expenses:bad debts`. [Invoice matching](../journal/invoice-matching.md) shows which invoices are still open, and the [Invoicer dashboard](../invoicer/dashboard.md) shows what you are owed.

## Adjusting entries at month end

Businesses often post accruals and deferrals together as **adjusting entries** at the end of each month or year, before reading the reports. A short checklist:

1. Move this period's share of each prepaid expense to its expense.
2. Move this period's earned share of deferred revenue to revenue.
3. Accrue costs you have incurred but not been billed for, such as wages, interest, and utilities.
4. Record invoices sent and bills received, if you haven't already.
5. Post depreciation (see [Fixed assets](fixed-assets.md)).
6. [Reconcile](reconciliation-and-closing.md#reconciling-bank-and-credit-card-accounts) bank and card accounts.

Once a period is final, Ledgeline can mark it closed for recognition entries. See [Closed periods](../journal/accrual-recognition.md#closed-periods).
