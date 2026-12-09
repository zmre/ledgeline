---
type: report
title: For my accountant
---

# For my accountant

Invented books.

## Trial balance

```ledgeline-report
trial-balance -e 2026-12-01
```

## Trial balance for the quarter (earlier profit as retained earnings)

```ledgeline-report
trial-balance -b 2026-10-01 -e 2026-12-01
```

## General ledger: receivables

```ledgeline-report
ledger "accounts receivable" -b 2026-10-01 -e 2026-12-01
```

## Transaction detail by account: checking in November

```ledgeline-report
ledger checking -p 2026-11
```

## Journal

```ledgeline-report
print -b 2026-11-01 -e 2026-12-01
```
