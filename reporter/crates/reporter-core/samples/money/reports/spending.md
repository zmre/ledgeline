---
type: report
title: Spending
journal: ../money.journal
---

# Spending

Where the household's money went (the studio's costs left out). Amounts in
euros from the trips are shown in dollars (`-X $`).

```ledgeline-report
bal expenses not:expenses:contractors not:expenses:studio -b "this year" --depth=2 -X $

Pie
  donut
  others-after=7
```

```ledgeline-report
bal expenses not:expenses:contractors not:expenses:studio -M -b "6 months ago" --depth=2 -X $

Bar
  stacked
```

## Top payees this year

```ledgeline-report
bal expenses not:expenses:contractors not:expenses:studio --pivot payee -b "this year" -X $

Top
  count=8
  others=yes
```

## Subscriptions

```ledgeline-report
subscriptions -e tomorrow
```
