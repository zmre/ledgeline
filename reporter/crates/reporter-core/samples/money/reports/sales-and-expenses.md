---
type: report
title: Sales and expenses
journal: ../money.journal
---

# Sales and expenses

## Sales by customer

```ledgeline-report
bal income:consulting income:products --pivot customer -M -b "6 months ago" --invert

Bar
  stacked
```

## Sales by product or service

```ledgeline-report
bal income:consulting income:products --pivot item -b "this year" --invert

Top
  count=5
  others=yes
```

## Expenses by vendor

```ledgeline-report
bal expenses:contractors expenses:studio --pivot payee -b "this year"

Top
  count=6
  others=yes
```

## Deposits last month

```ledgeline-report
reg assets:bank:checking amt:>0 -b "last month" -e "this month"
```

## Sales tax owed at each month end

Collected on product sales, paid to the state on the 20th.

```ledgeline-report
bal liabilities:sales-tax -M -H -b "6 months ago" --invert

Bar
```
