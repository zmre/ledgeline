---
type: report
title: Weekly standup
journal: [../money.journal, ../git.journal]
style: slides
---

# Weekly standup

Juniper Studio: what moved this week.

---

## Money in, money out

```ledgeline-report
is income:consulting income:products expenses:contractors expenses:studio -W -b "4 weeks ago"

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

## Bills to pay

```ledgeline-report
aging payable --detail -e tomorrow
```

---

## Shopfront: commits

```ledgeline-report
bal commits -W -b "6 weeks ago"

Bar
  title="Commits per week"
```

---

## Shopfront: open issues

```ledgeline-report
bal issues:open$ -D -H -b "4 weeks ago"

Line
  title="Open issues"
```
