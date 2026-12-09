---
type: report
title: Business overview
journal: ../money.journal
---

# Business overview

Juniper Studio is the household's side business. These books hold both, so
the studio's reports name its accounts: `income:consulting`,
`income:products`, `expenses:contractors` and `expenses:studio`.

## Profit and loss by month

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -M -b "6 months ago"
```

## This year against last

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -Y -b "last year"
```

## Profit and loss as a percent of income

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -% -b "this year"
```

## Revenue by customer

```ledgeline-report
bal income:consulting income:products --pivot customer -b "this year" --invert

Top
```

## Balance sheet

```ledgeline-report
bs -e tomorrow -X $
```

## Balance sheet, quarter by quarter

```ledgeline-report
bs -Q -b "this year" -e tomorrow -X $ --depth=2
```

## Statement of cash flows

```ledgeline-report
statement cashflow -b "this year"
```

## Cash flows by month

```ledgeline-report
statement cashflow -M -b "6 months ago"

Bar
  commodity=$
```

## Budget against actuals

The household's monthly budget for food, utilities, fuel and subscriptions,
this month so far.

```ledgeline-report
bal expenses:food expenses:utilities expenses:transport expenses:subscriptions --budget -M -b "2 months ago" -X $

ActualVsGoal
  better=down
```
