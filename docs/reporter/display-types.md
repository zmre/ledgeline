---
title: Display types
description: "Every Ledgeline Reporter display type with a rendered example (Table, Value, ValueChange, Average, Top, Bar, Line, Pie, ActualVsGoal, Streak, Calendar, Template) and every option each one takes."
order: 20
tags: [reporter]
---

# Display types

A display block turns a block's data into a table, a number or a chart. This page shows each type with the block that drew it, then lists its options. The pictures come from invented books, drawn for 8 December 2026 by `ledgeline-reporter render`. In the app the colours follow your theme, and you can hover over a mark or move between marks with the arrow keys.

Every chart reads one table: a row per account (or per pivot value), a column per period. The [report commands](commands.md) produce tables of the same shape, so every type works with them too.

## Options every type takes

These work on every chart type. A [table](#table) takes only `id`.

| Option | Values | Does |
| --- | --- | --- |
| `title` | text | The heading over the chart. |
| `height` | pixels, 60 to 1200 | The chart's height. |
| `colors` | slot numbers and names | Series colours in order: theme palette slots `1` to `14`, or `other`, `in`, `out`. Separate them with spaces or commas: `colors=3 1 other`. |
| `legend` | `yes`, `no`, `bottom`, `right` | Show the series names. By default the legend shows below the chart when there are two or more series. |
| `labels` | `yes`, `no` | Print each value on its mark. By default some labels show where they fit, such as line ends. |
| `format` | `number`, `duration`, `percent` | `duration` shows hours as `1h 30m`. `percent` adds `%` without scaling, so use it with hledger's `-%`. |
| `precision` | a whole number | Decimal places shown. |
| `unit` | text | The word after the number, in place of the commodity's name. It agrees with the number: `1 cloner`, `33 cloners`. |
| `commodity` | a commodity | Which commodity to show when the data has several, such as `$` or `mi`. It picks one and doesn't rename it; that's `unit`. |
| `invert` | `yes`, `no` | Flip the signs, so income and liabilities show positive. |
| `limit` | a whole number | At most this many series; the rest fold into "(other)". Streak and ActualVsGoal leave the rest out, and Streak shows six unless you set it. |
| `fill` | `yes`, `no` | In a dashboard, grow the chart into the height its cell has to spare. See [Views and layout](views.md#filling-a-cell). |
| `id` | an id | Pins the [block id](blocks.md#block-ids). |

When the data holds more than one commodity and you don't give `commodity=`, the chart shows the first commodity in the totals row, and a warning names the others and the `commodity=` to write.

A source that converts its amounts, to cost (`-B`) or to market value (`-V`, `-X`, `--value`, `--gain`), shows what they were converted to. Amounts with no cost or price can't be converted, so the chart leaves them out without a warning. The [expanded block](writing.md#expanding-a-block) and the block editor's preview say what is missing, such as "Not included: amounts in HRS with no cost.", and the table there lists those amounts. To chart them instead, name their commodity: `commodity=HRS`. You still get the warning when the amounts were converted to more than one commodity, or when none were converted.

### Periods still to come

`-p "this year"` gives a table a column for every month, December included. In May, Value, ValueChange, Average, `Top by=last`, Line and Calendar leave out June to December when nothing is in them, so the latest period is May and the average is over five months. A period with something in it stays, such as a `--forecast` entry in October, and so do the periods before it: the latest is then October.

- Bar, and totals such as `Value of=total`, keep every period.
- A Line keeps the whole range while only one of its periods has begun, because a line needs two points.
- Balances (`-H`, `--cumulative`, `bs`) carry on into the periods to come, so those keep every period. End the report today to stop there: `-b 2026-01-01 -e tomorrow`.

## Table

No display block, or `Table`, shows the table itself.

```text
bal expenses:groceries expenses:dining expenses:coffee -M -b 2026-09-01 -e 2026-12-01 -T
```

| Account | 2026-09 | 2026-10 | 2026-11 | Total |
| --- | ---: | ---: | ---: | ---: |
| expenses:groceries | $475.00 | $575.00 | $445.00 | $1,495.00 |
| expenses:dining | $287.00 | $265.00 | $196.00 | $748.00 |
| expenses:coffee | $64.50 | $66.75 | $70.50 | $201.75 |
| **Total** | $826.50 | $906.75 | $711.50 | $2,444.75 |

| Option | Values | Does |
| --- | --- | --- |
| `totals` | `yes`, `no` | Show the totals rows. Default `yes`. |
| `transpose` | `yes`, `no` | Swap rows and columns. |
| `group` | a field | Group a detail report's rows, each group under a heading with a subtotal. See [Grouping a table](#grouping-a-table). |

A block with charts also shows its table beside them in the app. [Expand](writing.md#expanding-a-block) (<kbd>f</kbd>) shows the table at full size.

### Grouping a table

`group=` works on detail reports: `register`, `aregister`, `print` and the open-items reports. It gathers the rows by one field, in the order each value first appears, and gives every group a bold heading and a **Total** row that adds up its amounts. Snapshots group the table the same way.

```text
reg expenses -b 2026-11-01 -e 2026-12-01

Table
  group=payee
```

| Field | Groups by |
| --- | --- |
| `account` | The posting's account (or the table's row header, such as `Other accounts` for `aregister`). |
| `payee` | The description up to a `\|`, as hledger reads payees. |
| `description` | The whole description. |
| `date`, `month`, `year` | The transaction date, or its month (`2026-11`) or year. |
| `code` | The transaction's `(code)`. |
| a column name | A text column a report command adds, such as an open item's `Number` or `Due`. |

Rows with no value for the field go in a group called "(none)". Running columns (register's `Total`, aregister's `Balance`) don't add up once rows are regrouped, so a grouped table leaves them out. `totals=no` keeps the headings and drops the subtotals.

Tags aren't in the table. To group by a tag, pivot on it in the source and group by account: `reg expenses --pivot client` with `group=account`. A balance report has a row per account already, and a `ledger` already has a section per account, so `group=` on them shows the table as it is, with a warning.

## Value

One number: by default the latest period's total. With a goal it adds a bar toward it.

```text
bal fitness:run -M -b 2026-12-01 -e 2027-01-01

Value
  title="Miles this month" goal=50
```

![A Value tile: 18.2 mi, Dec 2026 so far, 36% of a 50 mi goal](images/lr-value.svg)

| Option | Values | Does |
| --- | --- | --- |
| `of` | `last`, `total`, `average`, `first` | Which number: the latest period (default), the total over the periods (for balances, as with `-H`, the last one), the mean per period, or the first period. |
| `goal` | a number | A target to measure against. |
| `better` | `up`, `down` | Which way is good. Defaults to the account's `better:` tag. |

## ValueChange

The latest number against an earlier one, with an arrow and "better" or "worse".

```text
bal body:weight -M -H -b 2026-06-01 -e 2027-01-01

ValueChange
  title="Weight" better=down
```

![A ValueChange tile: 178.0 lb, down 0.9 lb (0.5%) against November, marked better](images/lr-value-change.svg)

| Option | Values | Does |
| --- | --- | --- |
| `compare` | `previous`, `year-ago` | Against the period before the last (default) or the same period a year earlier (for weeks, 52 weeks earlier). |
| `show` | `abs`, `pct`, `both` | The change as an amount, a percentage, or both (default). |
| `better` | `up`, `down` | Which way is good. Defaults to the account's `better:` tag. |

## Average

The mean per period, on a bar running from the lowest period to the highest.

```text
bal expenses:groceries -M -b 2026-06-01 -e 2026-12-01

Average
  title="Groceries per month"
```

![An Average tile: $500.17 a month, on a range from $445.00 to $584.00](images/lr-average.svg)

| Option | Values | Does |
| --- | --- | --- |
| `range` | `minmax`, `p10p90` | The bar's ends: lowest to highest period (default), or the 10th to 90th percentile. |
| `skip-empty` | `yes`, `no` | Leave out periods with nothing recorded, such as nights without a Watch. By default they count as zero. |

## Top

Rows ranked by size, as horizontal bars.

```text
bal expenses -b 2026-09-01 -e 2026-12-01

Top
  title="Where the money went" count=4 others=yes
```

![A Top chart: rent, groceries, dining, utilities, and an (other) bar](images/lr-top.svg)

| Option | Values | Does |
| --- | --- | --- |
| `count` | a whole number | How many rows. Default 5. |
| `by` | `total`, `last` | Rank by the total (default) or by the latest period. |
| `others` | `yes`, `no` | Add an "(other)" bar for the rest. |

On a `register` or an `aregister`, Top ranks the transactions. The bars are then your biggest expenses, or biggest anything else you list, each named by its date and description:

```text
reg expenses -b "this year"

Top
  title="Biggest transactions" count=10
```

A transaction with several matching postings is one bar, their sum.

## Bar

Periods across, a bar per row in each.

```text
bal expenses:groceries expenses:dining expenses:coffee -M -b 2026-07-01 -e 2026-12-01

Bar
  title="Food by month" stacked
```

![A stacked Bar chart of groceries, dining and coffee for July to November](images/lr-bar.svg)

| Option | Values | Does |
| --- | --- | --- |
| `stacked` | `yes`, `no` | Stack the rows in one bar per period. |
| `horizontal` | `yes`, `no` | Draw the bars sideways. |
| `goal-line` | a number | Draw a line at this value. |

Bar and Line show at most eight rows by default (`limit=` changes it, up to 13). They keep the largest rows by total, in table order, and fold the rest into one grey "(other)" series. The rows shown take the palette's colours in order, so a large row late in a long table still gets a colour; only "(other)" is grey.

A Bar with a single period draws a bar per row.

With `-t`, hledger's parent rows include their children, so charts keep only each parent's own share, labelled `parent (other)`, and leave the parent out when it has none. Without `-t` (hledger's default), a parent row already holds only its own postings and is charted as it is.

## Line

Periods across, a line per row. A register (`reg`) draws its running total by date.

```text
reg body:weight -b 2026-06-01

Line
  title="Weigh-ins" points goal-line=175
```

![A Line chart of weekly weigh-ins falling from 187 to 178 lb, with a dashed goal line at 175 lb](images/lr-line.svg)

| Option | Values | Does |
| --- | --- | --- |
| `area` | `yes`, `no` | Fill under the line. |
| `cumulative` | `yes`, `no` | Add up the periods as it goes, as a running total. |
| `points` | `yes`, `no` | Mark each point. |
| `goal-line` | a number | Draw a line at this value. |

A line needs two points. With a single period, Line shows "Needs two or more periods (add -M, -W or -D)" and a warning instead of a lone dot; a register with a single row says "Needs two or more dated rows". Add an interval to the source or widen its dates.

## Pie

Each row's total as a share of the whole.

```text
bal expenses -b 2026-11-01 -e 2026-12-01

Pie
  title="November spending" donut
```

![A donut chart of November spending, $2,598.50 in total, rent 63%](images/lr-pie.svg)

| Option | Values | Does |
| --- | --- | --- |
| `donut` | `yes`, `no` | Draw a ring with the total in the middle. |
| `others-after` | a whole number | Slices past this many fold into "(other)". Default 7. |

## ActualVsGoal

Budget bars, as Ledgeline's Budget tab draws them. It reads a `--budget` report, so each account needs a `~` goal. See [Goals](goals.md).

```text
bal expenses:groceries expenses:dining expenses:coffee fitness:run -M --budget -b 2026-12-01 -e 2027-01-01

ActualVsGoal
  title="December against the goals"
```

![ActualVsGoal bars for December: groceries, dining and coffee with pace ticks, and miles run against a 48 mi goal](images/lr-actual-vs-goal.svg)

Each bar shows the period that holds today, or the last period. The dark marker is the goal. The small tick is the pace: how far along the goal you'd be by today if you spread it evenly over the period.

- For `better=down` accounts, such as spending, a bar is good while at or under pace, a warning ahead of pace, and bad over the goal.
- For `better=up` accounts, such as miles run, a bar is good on or ahead of pace, and a calm colour behind it, never red.

The words under each bar ("$395.00 left", "ahead of pace", "over") say the same thing, so the colour never carries the meaning alone.

| Option | Values | Does |
| --- | --- | --- |
| `pace` | `yes`, `no` | Show the pace tick. Default `yes`. |
| `better` | `up`, `down` | Which way is good, for every bar. By default each account's `better:` tag, else `down` for expense and liability accounts, by their `type:`, and `up` for the rest. |
| `span` | `current`, `all` | `current` (default) shows the period holding today. `all` sums every column, paced over the whole range. |

## Streak

How many periods in a row were done, back from today, with a dot per period.

```text
bal habits:meditate -D -b 2026-09-01 -e 2026-12-09

Streak
  title="Meditation" show=both score=yes
```

![A Streak: 24 days current, 24 best, a habit-strength ring at 93%, and a row of done and missed dots](images/lr-streak.svg)

- A period is done when its value isn't zero, or with `of=goal`, when it meets its `~` goal. Periods with no goal, such as weekends under an `every weekday` goal, are rest periods: skipped, and they never break a streak.
- On a `better: down` account the goal is a limit: a period is done at or under it and missed over it. A period with nothing logged is skipped, because it may only be one you didn't log.
- The period holding today counts once it's done. Until then it shows as "not yet" and doesn't break the streak.
- Periods between the last entry and today count as missed. Periods after today, such as the rest of `-p "this month"`, don't count at all.

| Option | Values | Does |
| --- | --- | --- |
| `of` | `nonzero`, `goal` | What counts as done. Default `nonzero`. |
| `show` | `current`, `best`, `both` | The current streak (default), the best, or both. |
| `score` | `yes`, `no` | Add a habit-strength ring, as the Loop habit tracker computes it: each done period pulls the score up and each missed one pulls it down, with a half-life of 13 periods. With `of=goal`, a part of the goal earns part of the credit. |

Use `-D`, `-W` or `-M` in the source to choose the period.

## Calendar

A day-by-day heatmap, a column per week.

```text
bal habits:meditate -D -b 2026-06-01 -e 2026-12-09

Calendar
  title="Meditation" weeks=26
```

![A Calendar heatmap of 26 weeks of meditation, most days filled](images/lr-calendar.svg)

The last column is the week that holds today, or a later week if a day there has something on it, such as a forecast. The [days still to come](#periods-still-to-come) after that aren't drawn. With a goal, a day that meets it is full colour and days below it are lighter in three steps. On a `better: down` account the goal is a limit, so days within it are full colour and days over it are lighter. Without a goal, the non-zero days are split into quarters by size.

| Option | Values | Does |
| --- | --- | --- |
| `weeks` | 1 to 53 | How many weeks. Default 26. |
| `goal` | a number | A day meeting it is full colour. |
| `week-start` | `monday`, `sunday` | The first row. Default Monday. |

## Template

Your own HTML, from a template file in the folder. It is the only type whose options aren't fixed: every option other than `file` goes to the template.

```text
bal expenses -M -b 2026-06-01 -e 2026-12-01

Template
  file=blocks/kpi-cards.html count=3
```

| Option | Values | Does |
| --- | --- | --- |
| `file` | a path | The template, relative to the report, or to the folder with a leading `/`. It must end in `.html`. |

[Template blocks](templates.md) explains what a template sees and what it may output, with this example in full.

## Account tags the charts read

Two account tags change charts without any option:

- `better: up` or `better: down` sets which way is good for ValueChange, Value goals, ActualVsGoal, and the goals of Streak and Calendar.
- `target: 175` is the goal a Value tile measures against when the block has no `goal=`. Without a `better:` the tile shows how far along the value is and doesn't call it met or over.

Subaccounts inherit both, tag by tag. A `better=` or `goal=` option on the block wins over the tag.
