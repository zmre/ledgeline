---
type: report
title: Spending
journal: ../all.journal
---

# Spending

Where the money went.

```ledgeline-report
bal expenses -b "this year" --depth=2

Pie
  donut
```

```ledgeline-report
bal expenses -M -b "6 months ago" --depth=2

Bar
  stacked
```

## Top payees this year

```ledgeline-report
bal expenses --pivot=payee -b "this year"

Top
  count=8
  others=yes
```

## Subscriptions

```ledgeline-report
subscriptions -e tomorrow
```
