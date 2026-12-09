---
type: report
title: Who owes you
journal: ../money.journal
---

# Who owes you

Open invoices as of today. Reporter computes these itself: payments are
matched to invoices by their `invoice:` tag, then first in, first out.

## A/R aging summary

```ledgeline-report
aging receivable -e tomorrow

Bar
  stacked
```

## Open invoices

```ledgeline-report
aging receivable --detail -e tomorrow
```

## Customer balance summary

```ledgeline-report
balances receivable -e tomorrow

Pie
```

## Collections: a month late or more

```ledgeline-report
aging receivable --buckets=30 --detail -e tomorrow
```
