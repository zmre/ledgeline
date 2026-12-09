---
type: report
title: Net worth
journal: ../money.journal
grid-template: '"now change" "trend trend" "income income" / 1fr 1fr'
---

<!-- Gold, NVIDIA and Tesla are left out: the sample books hold them without
     a price (Ledgeline's deliberate problem records), so -X $ can't value
     them. -->

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1 -X $ not:assets:broker:taxable:(gld|nvda|tsla)

Value
  title="Net worth"
```

---

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1 -X $ not:assets:broker:taxable:(gld|nvda|tsla)

ValueChange
  title="Since last month"
  show=both
```

---

```ledgeline-report
bs -H -M -b "12 months ago" --depth=1 -X $ not:assets:broker:taxable:(gld|nvda|tsla)

Line
  title="Assets, liabilities and net worth"
```

---

## Income against spending

What came in and what went out each month; the gap is what was saved.

```ledgeline-report
is -M -b "6 months ago" --depth=1 -X $

Bar
```

```ledgeline-report
insights -b "6 months ago" -e tomorrow
```
