---
type: report
title: Fitness
journal: ../health.journal
grid-template: '"miles streak" "weeks weeks" "types muscles" / 1fr 1fr'
---

```ledgeline-report
bal fitness:run -b "6 days ago"

Value
  title="Miles, last seven days"
  goal=15
```

---

```ledgeline-report
bal fitness:run -W -b "26 weeks ago"

Streak
  title="Weeks with a run"
  show=both
```

---

```ledgeline-report
bal fitness:run -W -b "12 weeks ago"

Bar
  title="Miles a week"
  goal-line=15
```

---

```ledgeline-report
bal fitness:run --pivot type -b "12 weeks ago"

Pie
  donut
  title="Miles by kind of run, 12 weeks"
```

---

```ledgeline-report
bal fitness:lift:.*:volume --pivot muscle -W -b "8 weeks ago"

Bar
  stacked
  title="Lifting volume by muscle"
```
