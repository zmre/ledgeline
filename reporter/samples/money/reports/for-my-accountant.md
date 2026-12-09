---
type: report
title: For my accountant
journal: ../money.journal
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

## Transaction detail: checking, last month

```ledgeline-report
ledger assets:bank:checking -p "last month"
```

## Journal, last month

```ledgeline-report
print -p "last month"
```
