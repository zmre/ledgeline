---
title: Template blocks
description: "Writing your own Ledgeline Reporter display as a Tera HTML template: what the template sees, the helper filters, the sandbox and the HTML a template may output."
order: 100
tags: [reporter]
---

# Template blocks

When no built-in [display type](display-types.md) fits, write your own as an HTML template. A template turns a block's table into markup: KPI cards, a styled league table, a sentence such as "You ran 12% more than last month". It runs no code. The same template draws the same output in the app, in [snapshots](snapshots.md), in PDFs and from the command line.

Templates use [Tera](https://keats.github.io/tera/docs/), a template language like Jinja.

## Using one

Put the template in the folder, for example `blocks/kpi-cards.html`, and name it in a `Template` display:

```text
bal expenses -M -b "6 months ago"

Template
  file=blocks/kpi-cards.html count=3
```

`file=` is relative to the report, or to the folder you opened with a leading `/`. It must end in `.html`, stay inside the folder (a link that leads out of it is refused), and be at most 64 KiB. Every other option, such as `count=3` here, goes to the template as `options.count`, as text.

## An example

```html
<div style="display: flex; gap: 12px; flex-wrap: wrap">
{% for row in rows | top(n=options.count | default(value="3") | int, attribute="total.value") %}
  <div style="border: 1px solid {{ theme.track }}; border-radius: 8px; padding: 8px 12px">
    <div style="color: {{ theme.muted }}; font-size: 12px">{{ row.label }}</div>
    <div style="font-size: 22px; font-weight: 600">{{ row.total.text }}</div>
    <div style="color: {{ theme.chart[0] }}">{{ row.series | sparkline_svg(width=120, height=24) }}</div>
  </div>
{% endfor %}
</div>
```

This draws a card for each of the largest rows: the account, its total in the journal's style, and a sparkline of its periods.

## What a template sees

```text
table      { kind, title, row_header, commodity, columns, rows, sections, totals, show }
rows       = table.rows      columns = table.columns      totals = table.totals
row        { name, label, depth, section, date, description, code,
             cells: [cell], series: [number], total: cell, average: cell }
cell       { value: number, text, amounts: [{commodity, quantity}], goal, goal_text }
options    { key: "value", … }   (as written, file included)
theme      { chart: [14 colours], ink, muted, surface, track, good, warn, bad, info }
block      { id }
```

- `value` is the amount in the table's commodity (the block's `commodity=`, else the one a chart would show) as a number, for display. `text` is the same amount formatted as the journal writes it. `amounts` holds every commodity as exact strings.
- A row's `total` is hledger's row total, else the sum of its cells. In a register it is the running total or balance. `series` is its cells' values in order.
- `goal` and `goal_text` are set in `--budget` tables.
- The `theme` colours are the theme's CSS variables in the app, so a theme change recolours the block, and fixed colours in a snapshot.

## Helpers

All helpers are filters.

| Filter | Example | Gives |
| --- | --- | --- |
| `format_amount` | `{{ row.total.value \| format_amount }}`, or `(commodity="mi")` | The number in the journal's style for the table's commodity, or the one named. |
| `sum` | `{{ rows \| sum(attribute="total.value") }}` | The sum of a list of numbers, or of an attribute of each item. |
| `avg` | `{{ row.series \| avg }}` | Their mean, 0 for none. |
| `sort_by` | `{{ rows \| sort_by(attribute="total.value", reverse=true) }}` | The list sorted by an attribute, numbers as numbers. |
| `group_by` | `{% for g in rows \| group_by(attribute="section") %}` | `[{key, items}]` in order of first appearance. |
| `top` | `{{ rows \| top(n=3, attribute="total.value") }}` | The `n` largest, default 5. |
| `percent` | `{{ part \| percent(of=whole, precision=0) }}` | `"12%"`, or `"–"` when `of` is zero. |
| `sparkline_svg` | `{{ row.series \| sparkline_svg(width=80, height=20) }}` | A small inline SVG line in the current text colour. |

Tera's own filters and tests work as well, except anything that reads files or the environment.

## Limits

Templates travel with reports, so Reporter treats them as untrusted.

- A template is compiled on its own, so `{% include %}`, `{% import %}` and `{% extends %}` can't name another file.
- `for` loops nest at most two deep, `{% component %}` and `{% set_global %}` aren't allowed, `range()` gives at most 1,000 items, the output is at most 256 KB, and a render stops after 2 seconds. Only one template renders at a time.
- `{% set %}` works. Inside a loop the variable lasts for that one pass, so to add up a list use `sum`, as in `{% set all = rows | sum(attribute="total.value") %}`.
- The output passes through an HTML allowlist. Text, headings, lists, tables, `div` and `span`, and basic inline SVG survive, with `class`, `title`, `role`, some `aria-*` attributes and a `style` limited to layout, colour, font and border properties.
- In a `style`, a CSS variable is kept when it is written `var(--name)` or `var(--name, #hex)`, as the `theme` colours are. A variable with anything else as its fallback, such as a colour's name or another variable, isn't, and what follows it in that `style` is lost too.
- Only class names that start with `lr-` are kept, such as `class="lr-kpi"`; any other class name is removed. So a template can't borrow the app's or the page's own classes. In the app, a block's output is also kept inside its own box.
- Scripts, event attributes, links, images, `id` attributes and comments are removed. Any attribute whose value holds `url(`, `expression`, `@import`, `javascript:`, `data:` or a backslash is dropped whole.

When a template is missing or fails, the block shows its table with a warning saying why.
