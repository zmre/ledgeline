---
type: report
title: Business overview
---

# Business overview

Invented books.

## Statement of cash flows

```ledgeline-report
statement cashflow -b 2026-07-01 -e 2026-12-01
```

## Cash flows by month

```ledgeline-report
statement cashflow -M -b 2026-07-01 -e 2026-12-01

Bar
```

## Profit and loss by month

```ledgeline-report
is -M -b 2026-07-01 -e 2026-12-01
```

## Business snapshot

```ledgeline-report
insights -b 2026-07-01 -e 2026-12-01
```

## Investments

```ledgeline-report
holdings -e 2026-12-01
```

```ledgeline-report
gains -e 2026-12-01
```

## Subscriptions

```ledgeline-report
subscriptions -e 2026-12-01
```
