---
type: report
title: Layout
journal: ../all.journal
grid-template: '"a" "b" / 1fr'
---

## Spending

```ledgeline-report
bal expenses -b 2026-10 -e 2026-12

Value
  title=Spent
```

---

## Running

```ledgeline-report
bal fitness:run -M -b 2026-10 -e 2026-12

Bar
```
