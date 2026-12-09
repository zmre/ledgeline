---
type: report
title: Code and contributors
journal: ../git.journal
---

# Code and contributors

## Lines of code by extension

The repository journal's `loc:total:EXT` accounts, renamed by an alias.

```ledgeline-report
bal ^lines: -e tomorrow --alias "/^github:[^:]+:[^:]+:loc:total:(.*)/=lines:\1"

Pie
  donut
```

## Lines added and removed per month

```ledgeline-report
bal ^added$ ^removed$ -M -b "6 months ago" --alias "/^github:[^:]+:[^:]+:loc:(added|removed):.*/=\1"

Bar
```

## Commits by person, 12 weeks

```ledgeline-report
bal commits --pivot user -b "12 weeks ago"

Top
  count=5
```

## AI co-authored commits

Commits with a `Co-authored-by: Claude` trailer, against all commits.

```ledgeline-report
bal commits tag:coauthor=Claude -M -b "6 months ago"

Bar
  title="Co-authored by Claude"
```

```ledgeline-report
bal commits -M -b "6 months ago"

Bar
  title="All commits"
```
