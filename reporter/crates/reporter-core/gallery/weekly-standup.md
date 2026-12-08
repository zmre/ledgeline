---
type: report
title: Weekly standup
journal: ../all.journal
style: slides
---

# Weekly standup

What moved this week.

---

## Money in, money out

```ledgeline-report
is -W -b "4 weeks ago"

Bar
```

---

## Who owes us

```ledgeline-report
aging receivable -e tomorrow

Bar
  stacked
```

---

## Commits

```ledgeline-report
bal commits -W -b "4 weeks ago" --depth=4

Bar
```
