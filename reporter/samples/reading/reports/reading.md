---
type: report
title: Reading
journal: ../reading.journal
grid-template: '"year goal" "months months" "formats authors" "pages minutes" / 1fr 1fr'
---

```ledgeline-report
bal reading:books -b "this year"

Value
  title="Books this year"
  goal=24
```

---

```ledgeline-report
bal reading:books --budget -Y -b "this year"

ActualVsGoal
  title="Toward 24 this year"
  pace=yes
```

---

```ledgeline-report
bal reading:books -M -b "12 months ago"

Bar
  title="Books a month"
```

---

```ledgeline-report
bal reading:books --pivot format -b "12 months ago"

Pie
  donut
  title="By format, 12 months"
```

---

```ledgeline-report
bal reading:books --pivot author -b "12 months ago"

Top
  count=5
  title="Most-read authors"
```

---

```ledgeline-report
bal reading:pages -M -b "12 months ago"

Bar
  title="Pages a month"
```

---

```ledgeline-report
bal reading:minutes -M -b "12 months ago"

Bar
  title="Listening, minutes a month"
```
