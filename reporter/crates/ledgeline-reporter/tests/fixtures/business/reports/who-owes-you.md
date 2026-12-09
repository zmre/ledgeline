---
type: report
title: Who owes you
---

# Who owes you

Invented books, as of the end of November 2026. Reporter computes these
itself: hledger has no open items.

## A/R aging summary

```ledgeline-report
aging receivable -e 2026-12-01

Bar
  stacked
```

## A/R aging detail

```ledgeline-report
aging receivable --detail -e 2026-12-01
```

## Open invoices by customer

```ledgeline-report
balances receivable --detail -e 2026-12-01
```

## Customer balance summary

```ledgeline-report
balances receivable -e 2026-12-01

Pie
```

## Collections: a month late or more

```ledgeline-report
aging receivable --buckets=30 -e 2026-12-01
```
