---
type: report
title: Display types
journal: books.journal
---

The manual's display-type gallery. Each block pins its `id=` so the image
files keep their names. Rendered by render.sh; dates are fixed.

```ledgeline-report
bal fitness:run -M -b 2026-12-01 -e 2027-01-01

Value
  id=value title="Miles this month" goal=50
```

```ledgeline-report
bal body:weight -M -H -b 2026-06-01 -e 2027-01-01

ValueChange
  id=value-change title="Weight" better=down
```

```ledgeline-report
bal expenses:groceries -M -b 2026-06-01 -e 2026-12-01

Average
  id=average title="Groceries per month"
```

```ledgeline-report
bal expenses -b 2026-09-01 -e 2026-12-01

Top
  id=top title="Where the money went" count=4 others=yes
```

```ledgeline-report
bal expenses:groceries expenses:dining expenses:coffee -M -b 2026-07-01 -e 2026-12-01

Bar
  id=bar title="Food by month" stacked
```

```ledgeline-report
reg body:weight -b 2026-06-01

Line
  id=line title="Weigh-ins" points goal-line=175
```

```ledgeline-report
bal expenses -b 2026-11-01 -e 2026-12-01

Pie
  id=pie title="November spending" donut
```

```ledgeline-report
bal expenses:groceries expenses:dining expenses:coffee fitness:run -M --budget -b 2026-12-01 -e 2027-01-01

ActualVsGoal
  id=actual-vs-goal title="December against the goals"
```

```ledgeline-report
bal habits:meditate -D -b 2026-09-01 -e 2026-12-09

Streak
  id=streak title="Meditation" show=both score=yes
```

```ledgeline-report
bal habits:meditate -D -b 2026-06-01 -e 2026-12-09

Calendar
  id=calendar title="Meditation" weeks=26
```

```ledgeline-report
bal expenses -M -b 2026-06-01 -e 2026-12-01

Template
  id=template file=blocks/kpi-cards.html count=3
```

```ledgeline-report
bal expenses:groceries expenses:dining expenses:coffee -M -b 2026-09-01 -e 2026-12-01 -T
```
