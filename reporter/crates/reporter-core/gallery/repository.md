---
type: report
title: Repository activity
journal: ../git.journal
grid-template: '"commits issues" "prs prs" / 1fr 1fr'
---

```ledgeline-report
bal commits -W -b "12 weeks ago" --depth=4

Bar
  title="Commits per week"
```

---

```ledgeline-report
bal issues:open -W -H -b "12 weeks ago"

Line
  title="Open issues"
```

---

```ledgeline-report
bal prs:merged -M -b "6 months ago"

Bar
  title="Merged pull requests"
```
