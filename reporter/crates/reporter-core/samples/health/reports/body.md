---
type: report
title: Body
journal: ../health.journal
grid-template: '"now change average" "trend trend trend" / 1fr 1fr 1fr'
---

```ledgeline-report
bal body:weight -W -H -b "4 weeks ago"

Value
  title="Weight"
  goal=172
  better=down
```

---

```ledgeline-report
bal body:weight -W -H -b "12 weeks ago"

ValueChange
  title="This week"
  better=down
```

---

```ledgeline-report
bal body:weight -W -H -b "12 weeks ago"

Average
  title="Weekly weight, 12 weeks"
```

---

```ledgeline-report
reg body:weight -H -b "26 weeks ago"

Line
  title="Weigh-ins, half a year"
  goal-line=172
```
