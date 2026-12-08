---
type: report
title: For my accountant
journal: ../all.journal
---

# For my accountant

## Trial balance

```ledgeline-report
trial-balance -e tomorrow
```

## Trial balance for last year

```ledgeline-report
trial-balance -p "last year"
```

## General ledger, last month

```ledgeline-report
ledger -p "last month"
```

## Journal, last month

```ledgeline-report
print -p "last month"
```
