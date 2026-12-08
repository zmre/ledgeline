---
type: report
title: Business overview
journal: ../all.journal
---

# Business overview

How the business did this year, month by month.

## Profit and loss by month

```ledgeline-report
is -M -b "this year"
```

## Cash flows by month

```ledgeline-report
statement cashflow -M -b "this year"

Bar
```

## Balance sheet

```ledgeline-report
bs -e tomorrow
```

## Business snapshot

```ledgeline-report
insights -b "this year"
```
