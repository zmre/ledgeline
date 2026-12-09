---
type: report
title: Nutrition
journal: ../food.journal
grid-template: '"calories range protein" "days days days" "meals macros macros" / 1fr 1fr 1fr'
---

```ledgeline-report
bal food -D -X kcal -b "7 days ago" -e today

Value
  title="Calories a day, last week"
  of=average
  goal=2200
```

---

```ledgeline-report
bal food -D -X kcal -b "4 weeks ago" -e today --depth=1

Average
  title="Calories a day, four weeks"
```

---

```ledgeline-report
bal food:protein -D -b "7 days ago" -e today

Value
  title="Protein a day"
  of=average
  goal=140
```

---

```ledgeline-report
bal food -D -X kcal -b "14 days ago" -e today

Bar
  stacked
  title="Calories by macro, two weeks"
  goal-line=2200
```

---

```ledgeline-report
bal food -X kcal --pivot meal -b "4 weeks ago" -e today

Pie
  donut
  title="Calories by meal"
```

---

```ledgeline-report
bal food -X kcal -b "4 weeks ago" -e today

Pie
  title="Where the calories come from"
```
