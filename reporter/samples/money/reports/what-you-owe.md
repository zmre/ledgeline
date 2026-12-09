---
type: report
title: What you owe
journal: ../money.journal
---

# What you owe

Unpaid bills as of today, matched to payments by their `bill:` tag.

## A/P aging summary

```ledgeline-report
aging payable -e tomorrow

Bar
  stacked
```

## Unpaid bills

```ledgeline-report
aging payable --detail -e tomorrow
```

## Vendor balance summary

```ledgeline-report
balances payable -e tomorrow
```

## 1099 contractors this year

Bills tagged `1099: yes`, by vendor.

```ledgeline-report
bal expenses tag:1099 --pivot vendor -b "this year"

Top
```
