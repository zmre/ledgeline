---
type: report
title: Spending
journal: ../books.journal
---

# Spending

Invented books, for the manual and the tests.

```ledgeline-report
bal expenses -M -b 2026-01-01 -e 2027-01-01

Bar
  id=by-month title="Spending by month" stacked
```

```ledgeline-report
bal expenses --pivot payee -b 2026-01-01 -e 2027-01-01

Top
  id=top-payees title="Top payees" count=6
```

```ledgeline-report
bal expenses:groceries -M -b 2026-01-01 -e 2027-01-01

Average
  id=average title="Groceries per month"
```

```ledgeline-report
bal expenses -b 2026-10-01 -e 2027-01-01 -M

Table
  id=quarter title="Last quarter"
```

## Checking

```ledgeline-report
areg assets:checking inacct:expenses

Line
  id=register title="Checking, day by day"
```
