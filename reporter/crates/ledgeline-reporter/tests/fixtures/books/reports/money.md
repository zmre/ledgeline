---
type: report
title: Money, autumn 2026
journal: ../all.journal
---

# Money

Invented books. Where the money went this autumn.

```ledgeline-report
bal expenses -b 2026-09 -e 2026-12

Pie
  donut
```

```ledgeline-report
bal @../shared/spending.args -T

Bar
  stacked
```

```ledgeline-report
bal expenses --pivot color -b 2026-09 -e 2026-12
```

---

## Budget

```ledgeline-report
bal expenses -M --budget -b 2026-09 -e 2026-12

ActualVsGoal
```

```ledgeline-report
is -M -b 2026-09 -e 2026-12
```

```ledgeline-report
areg assets:checking -b 2026-11
```
