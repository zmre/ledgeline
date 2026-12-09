---
type: report
title: Habits
journal: ../habits.journal
grid-template: '"streaks streaks" "calendar calendar" "week read" / 1fr 1fr'
---

```ledgeline-report
bal habits not:habits:read -D --count -b "12 weeks ago"

Streak
  title="Streaks"
  show=both
```

---

```ledgeline-report
bal habits:meditate -D --count -b "26 weeks ago"

Calendar
  title="Meditation, half a year"
  weeks=26
```

---

```ledgeline-report
bal habits not:habits:read -W --count -b "8 weeks ago"

Bar
  title="Days a week"
```

---

```ledgeline-report
bal habits:read -D -b "2 weeks ago"

Bar
  title="Reading time"
  goal-line=0.5
  format=duration
```
