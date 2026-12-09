---
type: report
title: Time
journal: [../time.journal, ../money.journal]
grid-template: '"week unbilled" "hours hours" "clients clients" / 1fr 1fr'
---

```ledgeline-report
bal time:clients --budget -W -b "4 weeks ago"

ActualVsGoal
  title="Billable hours against 20 a week"
  pace=yes
```

---

```ledgeline-report
unbilled time -e tomorrow

Top
  title="Unbilled hours by client"
```

---

```ledgeline-report
bal time -W -b "8 weeks ago" --depth=3

Bar
  stacked
  title="Hours by project, eight weeks"
  format=duration
```

---

```ledgeline-report
bal time:clients -b "last month" -e "this month"

Top
  title="Hours last month by client"
```
