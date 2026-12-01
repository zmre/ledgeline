---
title: Sales tax, VAT and payroll
description: "Sales tax and VAT collected versus paid, remitting the difference, and payroll concepts (gross pay, withholding, employer taxes, net pay) in plain words with hledger examples. Not tax advice."
order: 80
tags: [accounting]
---

# Sales tax, VAT and payroll

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

Tax rules are where general guidance is least reliable. Rates, registration thresholds, filing dates, what is taxable and what can be reclaimed all depend on your country, state or province, and change often. Use this page to understand how the entries are structured, and an accountant or your tax authority for the rules that apply to you.

## Sales tax and VAT (money you collect for the government)

When you charge a customer sales tax or VAT (value-added tax, called GST in some countries), that part of what they pay isn't your revenue. You are collecting it on the government's behalf, so it is a liability until you pay it over.

```journal
2026-05-12 Sale to Tailspin Toys, 10% tax
    assets:bank:checking                 $1,100.00
    revenue:sales                       $-1,000.00
    liabilities:sales tax payable         $-100.00
```

Your revenue is $1,000. The $100 stays in `liabilities:sales tax payable` until you file.

## VAT paid on purchases (input tax you can reclaim)

In VAT and GST systems, a registered business can usually reclaim the tax it pays on business purchases. That tax isn't a cost to you, so it goes to an asset (a claim against the government) instead of the expense.

```journal
2026-05-20 Office printer, 20% VAT
    expenses:office equipment               $400.00
    assets:vat receivable                    $80.00
    assets:bank:checking                   $-480.00
```

US-style sales tax usually works differently. Tax you pay on purchases is part of the cost and goes into the expense, because there is nothing to reclaim. If you aren't registered for VAT, the same applies to VAT you pay.

Some people keep collected and paid VAT in one liability account, so its balance is the net amount due.

## Filing a sales tax or VAT return (remitting the difference)

When you file, you pay over the tax you collected, less any tax you are allowed to reclaim. The payment clears the accounts.

```journal
2026-05-12 Sale to Tailspin Toys, 20% VAT
    assets:bank:checking                 $1,200.00
    revenue:sales                       $-1,000.00
    liabilities:vat payable               $-200.00

2026-05-20 Office printer, 20% VAT
    expenses:office equipment               $400.00
    assets:vat receivable                    $80.00
    assets:bank:checking                   $-480.00

2026-06-30 VAT return for Q2
    liabilities:vat payable                 $200.00
    assets:vat receivable                   $-80.00
    assets:bank:checking                   $-120.00
```

After the return, both VAT accounts are back to zero. If the reclaimable tax is bigger than what you collected, the government owes you the difference and the bank line is a refund.

## Payroll basics (gross pay, withholding and net pay)

When a business pays an employee, several amounts are involved:

- **Gross pay**: the full wage or salary before deductions. It is the business's wage expense.
- **Withholding**: income tax, social security and similar amounts deducted from the employee's pay, which the employer must pass to the government. Until it does, they are a liability.
- **Other deductions**: pension or retirement contributions, health insurance premiums, union dues.
- **Net pay**: what arrives in the employee's account.
- **Employer taxes**: payroll taxes the employer owes on top of the wage, such as the employer's share of social security. These are an extra expense, not deducted from the employee.

```journal
2026-06-30 June payroll, Jordan
    expenses:payroll:wages                  $5,000.00
    expenses:payroll:employer taxes           $380.00
    liabilities:payroll:withholding        $-1,250.00
    liabilities:payroll:employer taxes       $-380.00
    assets:bank:checking                   $-3,750.00

2026-07-15 Pay June payroll taxes
    liabilities:payroll:withholding         $1,250.00
    liabilities:payroll:employer taxes        $380.00
    assets:bank:checking                   $-1,630.00
```

The business's cost for June is $5,380, the gross wage plus employer taxes. The rates and deadlines are entirely jurisdiction-specific, and late payroll tax can carry heavy penalties, so most small businesses use a payroll service or accountant. Its reports give you the figures for entries like these.

## Payroll from the employee's side

On your personal books, a paycheck is gross salary as revenue, withholding and deductions as expenses, and net pay into the bank. See [Splitting one transaction across several accounts](double-entry.md#splitting-one-transaction-across-several-accounts) for an example.
