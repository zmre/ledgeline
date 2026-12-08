---
type: report
title: Dashboard
journal: ../all.journal
grid-template: '"a b" / 1fr 1fr'
---

```ledgeline-report
bal expenses -b 2026-10 -e 2026-12

Value
  title=Spent
```

---

```ledgeline-report
bal fitness:run -M -b 2026-10 -e 2026-12

Bar
```
