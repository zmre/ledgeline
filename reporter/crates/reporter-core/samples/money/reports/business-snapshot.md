---
type: report
title: Business snapshot
journal: ../money.journal
grid-template: '"revenue profit cash" "ar ap aging" "trend trend customers" / 1fr 1fr 1fr'
---

```ledgeline-report
bal income:consulting income:products -M -b "this month" --invert

Value
  title="Studio revenue this month"
```

---

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -M -b "6 months ago" -e "this month"

ValueChange
  title="Studio profit last month"
  compare=previous
  better=up
```

---

```ledgeline-report
bal assets:bank:checking -H -W -b "12 weeks ago"

ValueChange
  title="Checking this week"
```

---

```ledgeline-report
balances receivable -e tomorrow

Value
  title="Customers owe"
```

---

```ledgeline-report
balances payable -e tomorrow

Value
  title="You owe"
```

---

```ledgeline-report
aging payable -e tomorrow

Bar
  stacked
  title="Bills by age"
```

---

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -M -b "6 months ago" --depth=2

Bar
  title="Studio income and spending by month"
```

---

```ledgeline-report
bal income:consulting income:products --pivot customer -b "6 months ago" --invert

Pie
  donut
  title="Revenue by customer, six months"
```
