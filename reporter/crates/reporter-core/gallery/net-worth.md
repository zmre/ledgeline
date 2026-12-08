---
type: report
title: Net worth
journal: ../all.journal
grid-template: '"now change" "trend trend" / 1fr 1fr'
---

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1

Value
  title="Net worth"
```

---

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1

ValueChange
  title="Since last month"
```

---

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1

Line
```
