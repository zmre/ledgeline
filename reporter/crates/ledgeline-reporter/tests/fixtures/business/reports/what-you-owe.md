---
type: report
title: What you owe
---

# What you owe

Invented books, as of the end of November 2026.

## A/P aging summary

```ledgeline-report
aging payable -e 2026-12-01

Bar
  stacked
```

## A/P aging detail (unpaid bills)

```ledgeline-report
aging payable --detail -e 2026-12-01
```

## Vendor balance summary

```ledgeline-report
balances payable -e 2026-12-01
```

## Expenses by vendor

```ledgeline-report
bal expenses --pivot vendor -e 2026-12-01
```
