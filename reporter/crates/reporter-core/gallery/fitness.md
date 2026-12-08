---
type: report
title: Fitness
journal: ../all.journal
grid-template: '"miles weight" "runs runs" / 1fr 1fr'
---

```ledgeline-report
bal fitness:run -M -b "this month"

Value
  title="Miles this month"
  goal=60
```

---

```ledgeline-report
bal body:weight -W -H -b "12 weeks ago"

ValueChange
  title="Weight this week"
  better=down
```

---

```ledgeline-report
bal fitness:run -W -b "12 weeks ago"

Bar
```
