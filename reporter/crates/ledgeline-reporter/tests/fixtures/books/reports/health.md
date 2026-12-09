---
type: report
title: Health
grid-template: '"runs weight" "habits habits" / 1fr 1fr'
---

No `journal:` here: the folder's only standalone journal (all.journal) is
used.

```ledgeline-report
bal fitness:run -M -b 2026-09 -e 2026-12

Value
  goal=40
```

---

```ledgeline-report
reg body:weight

Line
```

```ledgeline-report
bal body:weight -M -H -b 2026-09 -e 2026-12

ValueChange
  better=down
```

---

```ledgeline-report
bal habits -D --count -b 2026-11-27 -e 2026-12-01

Streak
  show=both
```

```ledgeline-report
print fitness:run tag:type=trail
```
