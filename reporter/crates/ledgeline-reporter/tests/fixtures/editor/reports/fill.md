---
type: report
title: Fill
journal: ../all.journal
grid-template: '"tall short" / 1fr 1fr'
---

```ledgeline-report
bal expenses -M -b 2026-10 -e 2026-12

Value
```

```ledgeline-report
bal expenses -M -b 2026-10 -e 2026-12

Bar
```

---

## Short

```ledgeline-report
bal expenses -b 2026-10 -e 2026-12

Pie
  fill=yes
```
