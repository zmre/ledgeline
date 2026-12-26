---
title: Report blocks
description: "The Ledgeline Reporter report file: its frontmatter keys, and the grammar of a ledgeline-report block (source lines, args files, display blocks, options and block ids)."
order: 10
tags: [reporter]
---

# Report blocks

A report is a markdown file with `type: report` in its frontmatter. The prose is ordinary markdown. Each chart or table comes from a fenced block whose language is `ledgeline-report`.

````markdown
---
type: report
title: Running
journal: ../all.journal
---

Miles so far this month, against the goal.

```ledgeline-report
bal fitness:run -M -b "this month"

Value
  goal=60 title="Miles this month"
```

## By week

```ledgeline-report
bal fitness:run -W -b "12 weeks ago" --budget

ActualVsGoal

Streak
  of=goal show=both
```
````

The file is still a normal note. [mbr](https://github.com/zmre/mbr-markdown-browser) shows a report's blocks folded behind a "Show query" button, and any other markdown viewer shows them as code. Add [snapshots](snapshots.md) if you want the results to show outside Reporter too.

## Frontmatter

| Key | Value |
| --- | --- |
| `type` | `report`. Without it the file is an ordinary note and Reporter ignores it. |
| `title` | The report's title, shown in the breadcrumb, Browse and exports. |
| `journal` | One journal path, or a list. Paths are relative to the report. A path starting with `/` is relative to the folder you opened; `~/` is your home folder. See [Opening a folder](index.md#opening-a-folder) for what happens without it. |
| `grid-template` | A CSS grid template. It makes the dashboard the report's default view. See [Views and layout](views.md). |
| `grid-template-narrow` | A second grid template, for windows under about 62.5rem. See [Narrow windows](views.md#narrow-windows). |
| `grid-gap` | The gap between dashboard cells, such as `1rem`. |
| `style` | `slides` makes slides the default view. |
| `slide-advance` | Seconds between slides (1 to 3600). The slides then play on their own; `off` or no key, they start paused. See [Slides](views.md#slides). |
| `snapshots` | `off`, `on-save` or `auto`: whether the app writes [snapshots](snapshots.md) into this report. |
| `snapshot-images` | `inline` or `files`: where snapshot images go. |
| `modified` | Updated by Reporter when it writes snapshots. |

Reporter writes `journal:` paths relative to the report. A `/`-rooted path works only when the folder you open is the one the author meant, so `check` and the Problems drawer warn about it and offer **Make relative**.

## The block

A block body has a source, then zero or more display blocks, separated by a blank line.

```text
bal expenses -M -b "6 months ago"      ← source: the lines up to the first blank line
# a comment line                        ← dropped

Bar                                     ← a display block: a type name…
  stacked title="Spending by month"     ← …and indented options

Top count=5                             ← options may also follow the type name
```

### Source

- The source is every line up to the first blank line. Lines starting with `#` are comments.
- The lines are joined and split into words the way a shell does, so quote a value with spaces: `-b "6 months ago"`. A `#` that starts a word comments out the rest of the line, as in a shell.
- The first word is the command. It is either one of the [hledger commands](commands.md#hledger-commands) Reporter allows, or one [Reporter computes itself](commands.md#commands-reporter-computes).
- The rest are flags and query terms, as you would type them after `hledger CMD`. Reporter checks every word against its [allowlist](security.md) before anything runs.

### Args files

A word `@name.args` is replaced by the lines of an args file, one argument per line, the way hledger reads `@file` arguments. Reporter expands it itself, and hledger never sees the `@`.

```text
# shared/spending.args
expenses
not:expenses:rent
-M
-b
6 months ago
```

```text
bal @../shared/spending.args -T
```

- `@x.args` is relative to the report; `@/x.args` is relative to the folder you opened.
- The file must be inside the folder (a link that leads out of it is refused), end in `.args`, and be at most 64 KiB.
- Blank lines and lines starting with `#` are skipped, and each line is trimmed. An args file can't name another args file.

### Display blocks

After the blank line come the display blocks. Each is a type name on a line of its own, then options as indented `key=value` pairs. Several pairs can share a line, values with spaces are quoted, and a bare `key` means `key=yes`.

- No display block means a [table](display-types.md#table).
- Several display blocks stack inside the one block, all over the same data.
- Type names and option names are case-insensitive.
- An unknown type, option or value gives a warning on the block, never an error. A report written for a newer Reporter still shows in an older one.

[Display types](display-types.md) lists every type and option.

### Block ids

Every block has an id, `lr-` and eight hex digits taken from a hash of its text. Snapshots, the CLI's `--block`, and the editor use it. Two identical blocks get `-2`, `-3` and so on.

Editing a block changes its id. To keep one fixed, for example so a snapshot file keeps its name, give any display block an `id=` option. It takes lower-case letters, digits and single hyphens, up to 48 characters, and Reporter adds the `lr-` prefix:

```text
bal fitness:run -M

Bar
  id=monthly-miles
```

## Sections

A line of `---` starts a new section. In the document view sections stack. In a dashboard each section is one cell of the grid, and in slides each is a slide. Leave a blank line above a `---`: directly under a line of text, markdown reads it as a heading underline.

A section's separator can carry attributes in braces, such as the dashboard area it goes in: `--- {area=kpi}`. See [Views and layout](views.md).
