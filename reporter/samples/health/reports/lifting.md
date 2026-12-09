---
type: report
title: Lifting
journal: ../health.journal
grid-template: '"squat bench" "deadlift press" "volume volume" "reps reps" / 1fr 1fr'
---

```ledgeline-report
bal fitness:lift:squat:weight -W -H -b "26 weeks ago"

Line
  title="Squat working weight"
```

---

```ledgeline-report
bal fitness:lift:bench:weight -W -H -b "26 weeks ago"

Line
  title="Bench press working weight"
```

---

```ledgeline-report
bal fitness:lift:deadlift:weight -W -H -b "26 weeks ago"

Line
  title="Deadlift working weight"
```

---

```ledgeline-report
bal fitness:lift:press:weight -W -H -b "26 weeks ago"

Line
  title="Overhead press working weight"
```

---

```ledgeline-report
bal fitness:lift:.*:volume -W -b "12 weeks ago" --depth=3

Bar
  stacked
  title="Volume per week by exercise"
```

---

```ledgeline-report
bal fitness:lift:.*:reps -M -b "6 months ago" --depth=3
```
