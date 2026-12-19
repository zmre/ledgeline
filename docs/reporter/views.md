---
title: Views and layout
description: "Showing a Ledgeline Reporter report as a document, a dashboard or slides: grid-template and grid-gap, assigning sections to areas, fill=yes, hiding the bars, and the visual layout editor."
order: 50
tags: [reporter]
---

# Views and layout

The same report can show three ways. The view buttons in the Reports bar switch between them, and <kbd>v</kbd> cycles through them.

| View | Shows | Default when |
| --- | --- | --- |
| Dashboard | Each `---` section as a cell of a CSS grid, across the whole window | the frontmatter has `grid-template:` |
| Document | Sections one after another, like a page | anything else |
| Slides | Each section as a slide | the frontmatter has `style: slides` |

Switching views changes nothing in the file. The pick lasts until you switch again, and [PDF export](export.md) always prints the document view.

In a narrow window, under about 40rem, every view stacks its sections in the order they're written, unless a dashboard gives a [narrow layout](#narrow-windows).

## Dashboards

A dashboard is a report whose frontmatter has a `grid-template`, in CSS's own syntax: quoted rows of area names, then `/` and the column sizes.

````markdown
---
type: report
title: Health
journal: ../all.journal
grid-template: '"kpi kpi kpi" "runs runs weight" / 1fr 1fr 1fr'
grid-gap: 1rem
---

```ledgeline-report
bal fitness:run -M -b "this month"

Value
  goal=60
```

---

```ledgeline-report
bal fitness:run -W -b "12 weeks ago"

Bar
```

---

```ledgeline-report
reg body:weight -b "6 months ago"

Line
```
````

Each section goes into the next area name in order of first appearance: here the first section is `kpi`, the second `runs` and the third `weight`. To put a section somewhere else, name its area on the separator above it:

```markdown
--- {area=weight}
```

A dashboard without a `grid-template` lays its sections out in two columns. The template may not contain `;`, `url(` or braces.

A template of more than one row is easier to read with a row on each line. The layout editor saves it that way:

```yaml
grid-template: |
  "kpi kpi kpi"
  "runs runs weight"
  / 1fr 1fr 1fr
```

### Narrow windows

`grid-template-narrow` is a second template for windows under about 62.5rem (1000 pixels), such as a phone or a window beside another. It uses the same area names, usually in fewer columns:

```yaml
grid-template: '"kpi kpi kpi" "runs runs weight" / 1fr 1fr 1fr'
grid-template-narrow: '"kpi kpi" "runs runs" "weight weight" / 1fr 1fr'
```

With it, the narrow layout holds at every narrower width. Without it, the dashboard keeps its `grid-template` down to 40rem and stacks below that. Use the same area names as `grid-template`: a section whose area the narrow template leaves out has no place in it.

### Filling a cell

A chart keeps the height it was drawn at, and never scales up past it. In a tall cell, add `fill=yes` to the display block and the chart grows into the height the cell has to spare. It suits a big pie or line chart beside a column of smaller blocks. Use `height=` instead for a fixed size.

```text
bal expenses -b "this month"

Pie
  donut fill=yes
```

## Slides

In the slides view, each section is a slide and the deck opens at the first one. **Present** (<kbd>p</kbd>) starts it from any view. The arrow keys move between slides, and <kbd>Escape</kbd> goes back to the report's own view. Blocks shrink to fit their slide, and their Edit and Expand buttons are hidden.

### Playing the slides on their own

The slides can move on by themselves, for a screen on a wall or a talk you'd rather not click through. **Play or pause the slides** (<kbd>a</kbd>, or the ▶ button in the bottom-left corner) starts and stops it. The button shows the interval.

- `slide-advance: 10` in the frontmatter sets the interval in seconds (1 to 3600), and the slides start playing as soon as they open.
- Without it, or with `slide-advance: off`, the slides open paused and play every 10 seconds when you start them.
- After the last slide, they go back to the first.
- Moving through the slides yourself (the arrow keys, space, Reveal's arrows) pauses them.
- The button is left out of print and PDF export.

```yaml
---
type: report
title: Weekly numbers
style: slides
slide-advance: 15
---
```

## Hiding the bars

**Hide or show the bars** (<kbd>⌘.</kbd>, or the chevron in the top bar) hides the options bar and the quick log button. With a dashboard open, that leaves the top bar and the report. The same key brings the bars back.

## The layout editor

**Layout** (in the Reports bar's Blocks menu, or the command palette) edits the dashboard's `grid-template` on a canvas. New dashboard reports open in it.

- The canvas starts as a 12 × 12 grid, or the grid the template already has. You can set the number of columns and rows (1 to 12 each), each track's size (`fr`, `auto`, `px` or `rem`) and the gap.
- Draw an area by dragging over cells, or with the keyboard: the arrow keys move, <kbd>Shift</kbd> with an arrow marks out a rectangle, and <kbd>Enter</kbd> makes it an area. Areas must be rectangles and can't overlap. Cells left empty stay empty.
- <kbd>Tab</kbd> walks the areas. <kbd>Enter</kbd> on an area renames it, <kbd>Delete</kbd> removes it, <kbd>⌥</kbd> with an arrow moves it a cell, and <kbd>⌥⇧</kbd> with an arrow resizes it. You can also drag an area or its edges.
- A new area is named after the next section that has none, and that section goes in it. The side list shows every section and its area. Pick a different area for a section there, or drag the section onto the canvas.
- The preview lays out a card per section with the template as you draw. Switch it to Narrow to see how the report stacks in a small window.

<kbd>⌘S</kbd> writes the template. Reporter writes the shortest equivalent form: a 12-column drawing of 3, 6 and 3 columns becomes `1fr 2fr 1fr`. It adds `{area=…}` to a separator only where the order of first appearance would put a section in the wrong place. If you wrote the template by hand and the layout didn't change, it stays as you wrote it.

The editor can't draw templates that use `repeat()`, `minmax()` or named lines. It says so, and offers the template as text instead.
