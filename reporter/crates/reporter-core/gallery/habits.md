---
type: report
title: Habits
journal: ../all.journal
---

# Habits

## Streaks

```ledgeline-report
bal habits -D --count -b "12 weeks ago"

Streak
  show=both
```

## The last half year

```ledgeline-report
bal habits -D --count -b "26 weeks ago"

Calendar
  weeks=26
```

## Days a week

```ledgeline-report
bal habits -W --count -b "12 weeks ago"

Average
```
