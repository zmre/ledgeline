---
type: report
title: One of each
journal: ../widgets.journal
---

```ledgeline-report
bal fitness:run -W -b "12 weeks ago"

Value
  id=value
  title="Miles this week"
  goal=15
```

```ledgeline-report
bal expenses not:expenses:rent -M -b "3 months ago"

ValueChange
  id=change
  title="Spending"
  better=down
```

```ledgeline-report
bal fitness:run -W -b "12 weeks ago"

Average
  id=average
  title="Miles in a usual week"
```

```ledgeline-report
bal expenses not:expenses:rent -b "3 months ago"

Top
  id=top
  title="Where it goes"
```

```ledgeline-report
bal fitness:run -W -b "8 weeks ago"

Bar
  id=bar
  title="Miles a week"
  goal-line=15
```

```ledgeline-report
bal expenses not:expenses:rent -M -b "3 months ago"

Bar
  id=bar-stacked
  title="Spending by month"
  stacked
```

```ledgeline-report
bal body:weight -W -H -b "8 weeks ago"

Line
  id=line
  title="Weight"
```

```ledgeline-report
bal expenses:coffee expenses:groceries --budget -M -b "this month"

ActualVsGoal
  id=goal
  title="Budget"
  better=down
```

```ledgeline-report
bal habits:floss -D --count -b "8 weeks ago"

Streak
  id=streak
  title="Floss"
  show=both
```

```ledgeline-report
bal habits:floss -D --count -b "8 weeks ago"

Calendar
  id=calendar
  title="Floss, eight weeks"
  weeks=8
```

```ledgeline-report
bal expenses -b "this year"

Pie
  id=pie
  title="By category"
```

```ledgeline-report
bal expenses -M -b "3 months ago"

Table
  id=table
  title="Every month"
```
