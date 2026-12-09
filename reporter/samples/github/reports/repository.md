---
type: report
title: Repository activity
journal: ../git.journal
grid-template: '"commits issues stars" "weekly weekly prs" "traffic traffic traffic" / 1fr 1fr 1fr'
---

```ledgeline-report
bal commits -W -b "8 weeks ago"

ValueChange
  title="Commits this week"
```

---

```ledgeline-report
bal issues:open$ -W -H -b "8 weeks ago"

ValueChange
  title="Open issues"
  better=down
```

---

```ledgeline-report
bal stars -W -H -b "8 weeks ago"

ValueChange
  title="Stars"
```

---

```ledgeline-report
bal commits -W -b "12 weeks ago"

Bar
  title="Commits per week"
```

---

```ledgeline-report
bal prs:merged -M -b "6 months ago"

Bar
  title="Merged pull requests"
```

---

```ledgeline-report
bal traffic:views -W -b "12 weeks ago"

Line
  area
  title="Page views a week"
```
