---
title: Trackers and entries
description: "Tracking anything with Ledgeline Reporter: tracker tags and kinds (sum, level, check, duration, score, money), the Metrics tab, quick log, money entries, full entries of several postings, entry templates tagged template:NAME, and how to model books read and lifting sessions."
order: 80
tags: [reporter, account-tags]
---

# Trackers and entries

hledger can count more than money. Miles run, pounds weighed, pages read, days meditated: each is an amount in an account, and hledger sums, filters and budgets them the same way. Reporter's Metrics tab is where you log those amounts and see how they're going.

## Trackers are account tags

A tracker is an account with a `track:` tag on its `account` directive. hledger ignores the tag, and subaccounts inherit it.

```journal
commodity 1.0 mi
commodity 1.0 lb

account fitness:run        ; track: sum, unit: mi, tags: type route, better: up
account body:weight        ; track: level, unit: lb, better: down, target: 175
account habits:meditate    ; track: check
account mood               ; track: score, unit: pts, scale: 1-5
account projects:writing   ; track: duration, file: time/2026.timedot
account expenses:coffee    ; track: money, from: assets:cash
```

| Tag | Means |
| --- | --- |
| `track:` | The kind: `sum`, `level`, `check`, `duration`, `score` or `money`. `none` keeps an account out of Metrics, and its subaccounts too unless they have a kind of their own. |
| `unit:` | The commodity entries are written in and totals count. Without it, the commodity most of the account's amounts use (a tie goes to the default commodity from a `D` directive, then to the latest). Amounts in any other commodity are left out of the totals, and a warning names them. An account tagged `track: check` never takes a unit from its entries, or from a parent account that isn't tagged a check itself: each check is a plain `1`, and entries in any commodity count. |
| `better:` | `up` or `down`: which way is good. Charts colour changes and goals by it. |
| `target:` | A level to reach, such as `175`. hledger can't express it as a budget, so it's shown, not checked. |
| `tags:` | Which tag names to offer as chips when you log, separated by spaces. |
| `file:` | Which file entries go in, relative to the file that declares the account. It must already be one of the journal's files. |
| `from:` | For `money`, the account the money comes from. |
| `scale:` | For `score`, the allowed range, such as `1-5`. |

Tag values can't hold commas, which separate tags, so lists use spaces.

You can set all of these in Settings → Accounts (<kbd>g</kbd> <kbd>a</kbd>), which shows a Tracking section for accounts that are or look like trackers. **Save as a tracker** there writes the tags for you.

## Kinds

| Kind | An entry is written as | Charted as |
| --- | --- | --- |
| `sum` | `(fitness:run)  3.1 mi` | the total per period: Bar, Value, Streak, ActualVsGoal |
| `level` | `(body:weight)  = 179.5 lb`, a balance assignment | the reading over time (`-H`, or a register): Line, ValueChange, Average |
| `check` | `(habits:meditate)  1`, or `habits:stretch  1h` in a timedot file | done or not per day: Streak, Calendar |
| `duration` | `projects:writing  45m` in a timedot file, a clock-in and clock-out pair in a timeclock file, or `(projects:code)  1.5 h` in a journal | hours: Bar, Value with `format=duration` |
| `score` | `(mood)  4 pts`, refused outside `scale:` | the mean per period |
| `money` | `expenses:coffee  $4.50` with the `from:` account as the other leg | the usual money reports |

hledger reads every entry in a timedot or timeclock file as hours. For a `duration` tracker with `unit: min`, the card, its goal and streak, the recent entries and widgets turn those hours into minutes. Reports run hledger, so they, and the charts in the tracker's detail, show the hours: keep a tracker in minutes in a journal file if you want to chart it against its goal.

Parentheses make a posting *virtual*: hledger records it without needing a balancing posting. That's how a run or a weigh-in can be a one-line entry.

An account without a `track:` tag still shows in Metrics when every posting to it is virtual. Reporter infers the kind: balance assertions or assignments make a level; timedot or timeclock postings make a duration, or a check when every posting is 1; postings that are always `1` make a check; anything else is a sum. An account with any real posting is money, and shows only when you tag it. `track: none` stops the guess.

## Where entries go

An entry goes into the first of these that can hold it:

1. the file named by the `file:` tag;
2. the file holding the account's latest posting;
3. the file that declares the account;
4. the main journal.

Entries are inserted in date order. If Ledgeline's **Keep in date order** setting (Settings → Journal, `autoSortJournal`) is on, Reporter sorts the file afterwards, as Ledgeline does. A level never goes into a timedot file, and a plain duration never goes into a timeclock file, which needs a start and an end.

Your own entries may write through to a journal outside the folder, as Ledgeline's do. Nothing Reporter writes on its own ever does. On the command line, `ledgeline-reporter log` says so on stderr when it writes to a file outside the folder (a `../` include, or a link out), naming the real file.

If an entry's unit has no `commodity` directive, Reporter writes the entry and then asks whether to declare it (`commodity 1.0 mi`). hledger accepts an undeclared unit silently, but it then can't tell `12 mi` from a typo.

## The Metrics tab

Metrics (<kbd>g</kbd> <kbd>m</kbd>) has a card per tracker: its value for the period, a ring toward the goal, the streak, and the last seven days as dots. A card's period is its goal's period, else a day for a check and a week (from Monday) for the rest. A check's button always says whether *today* is done: with a weekly goal, the ring and the summary show the week.

| Key | Does |
| --- | --- |
| <kbd>f</kbd> | Filter the cards. The filter has the focus when Metrics opens; <kbd>Enter</kbd> opens the first match, <kbd>Escape</kbd> or <kbd>↓</kbd> clears it and moves to the cards. |
| <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd> | Move to the card left, below, above or right, by where the cards are on screen. |
| <kbd>1</kbd> to <kbd>9</kbd> | Focus a card, numbered in reading order. The numbers show on the cards. |
| <kbd>Space</kbd> | Check off a check tracker for today. |
| <kbd>i</kbd> | Type a value; <kbd>Enter</kbd> logs it for today. |
| <kbd>o</kbd> or <kbd>Enter</kbd> | Open the tracker's detail. |
| <kbd>s</kbd> | Change the sort: recently logged (how Metrics opens), name, kind. Cards keep their places while you log. |
| <kbd>⌘Z</kbd> | Undo the last entry. |
| <kbd>N</kbd> | New tracker. |

**Undo** puts the file back as it was before the entry, for the last 20 entries since the app started. It refuses once the file has changed since, and you undo by hand.

**New tracker** (<kbd>N</kbd>) asks for an account, a kind (sum, level, check, duration or score), a unit and an optional goal, then writes the `account` directive and the goal. The account and the unit complete from those the journal already uses; type any other name to make a new one. A money tracker needs `from:`, which you set in Settings → Accounts.

### A tracker's detail

The detail page shows the tracker by day, week, month or year (<kbd>D</kbd> <kbd>W</kbd> <kbd>M</kbd> <kbd>Y</kbd>): a summary, the trend, the goal, streaks with a calendar, and recent entries. By week or month the summary is the last 7 or 30 days, today included, so a Monday or the 1st doesn't read as just today. It logs like the card does. <kbd>G</kbd> sets a [goal](goals.md), and <kbd>Escape</kbd> goes back.

**Save as report** (<kbd>S</kbd>) writes the same blocks into a new report, named after the account, in a folder you pick.

## Quick log

**Quick log** (<kbd>q</kbd>, <kbd>⌘L</kbd>, or the + button at the bottom right) logs anything in one line, from either tab:

```text
3.1 run type:trail yesterday ; hill loop
weight 179.5
meditate
```

- The tracker is the word or words that name one tracker: the full account, a commodity alias, or the end of the name (`run` for `fitness:run`).
- The value is a number with or without its unit (`3.1`, `3.1 mi`), a duration (`45m`, `1h30m`, `9:00-10:30`), or nothing for a check. A duration is written in hours, or in minutes for a tracker with `unit: min`.
- A comma works as the decimal mark (`3,1`) when that is how your books write the tracker's unit: by its `commodity` directive, else a `decimal-mark` directive, else its own amounts, else every other commodity that shows decimals. A point (`3.1`) always works. In books that write a point, `3,1` is refused, since it could be 3.1 or 31, and `1,250` is 1250. The cards, full entry, goals and `ledgeline-reporter log` read numbers the same way, and entries are written with the books' mark.
- `name:value` words are tags on the entry.
- A date word moves the entry: `yesterday`, a weekday (`mon`, the latest one up to today), `12-03`, or an ISO date. The date shows as a chip you can change.
- Anything after `;` is the note, written as the transaction's description.

A word right after the number must be the tracker's unit or a plain alias of its commodity, so `bike 12 mi` on a km tracker is refused rather than logged as 12 km. Any other word Reporter can't place is refused too.

The logger shows the entry it will write as you type. <kbd>Enter</kbd> writes exactly the entry shown, and the open report updates at once.

### Money entries

Quick log takes money too:

```text
cash $5 coffee
checking $1,200.50 rent 12-01
```

Each word that isn't the amount, a date, a tag or the note matches an account: the full name, the last part of the name, or a close enough spelling. The expense account receives the money; else a revenue account pays it; else the first word typed pays. `cash $5 coffee` writes:

```journal
2026-12-08
    expenses:coffee         $5.00
    assets:cash
```

A word that matches several accounts lists them. <kbd>↑</kbd>, <kbd>↓</kbd> and <kbd>Enter</kbd> pick one. A bare number takes the commodity last used on either account. A `money` tracker with `from:` needs only its own name: `coffee 4.50`.

### Several journals

A folder can hold several journals, and two of them can track the same account, such as `admin` in both `business.journal` and `personal.journal`. The logger then names each tracker's journal. When a line fits both, it asks which one: pick with <kbd>↑</kbd>, <kbd>↓</kbd> and <kbd>Enter</kbd>. Nothing is written until you do.

### Favourites

The logger lists ten slots. Slots 1 to 5 are favourites you pin; 6 to 0 are what you logged most recently. <kbd>⌘⌥1</kbd> to <kbd>⌘⌥0</kbd> pick a slot from the logger or from anywhere in the app. Then type a number and press <kbd>Enter</kbd>, or press <kbd>Space</kbd> to check off a check.

<kbd>⌘⌥P</kbd> pins or unpins the entry you've picked or typed. A favourite can be a tracker with its commodity, a money pair, or an [entry template](#entry-templates). A favourite logs to the journal it was pinned from. Favourites are kept per folder in `ui-prefs.toml`, never in the folder itself.

## Full entry

Some entries need several postings: a finished book is `1 book` and `540 min`; a lifting session is reps, volume and weight. **Full entry** turns the logger into a small form. Open it with <kbd>Tab</kbd> from the quick line, the Full entry toggle, or <kbd>Q</kbd> from anywhere.

The form has the date chip, a description, tags (`name:value, …`), a note, and rows. Each row has:

- an account, completed from the accounts the books declare or use (<kbd>↓</kbd> and <kbd>Enter</kbd> pick one);
- an amount and a commodity, completed the same way, which starts as the account's `unit:`, else its last commodity;
- **Level**, which writes a balance assignment (`= 225 lb`), as a level tracker does;
- **Real**, which writes a real posting instead of a virtual one;
- a posting comment, such as `3x5`.

| Key | Does |
| --- | --- |
| <kbd>⌘Enter</kbd> | Add a row after this one. |
| <kbd>⌘⌫</kbd> | Remove the row. |
| <kbd>⌥↑</kbd>, <kbd>⌥↓</kbd> | Move the row. |
| <kbd>Enter</kbd> | Write the entry shown. |

Rows are virtual by default, so they need no balancing. Real rows must balance, or exactly one real row must have no amount; the logger says why before it writes anything. A level row is always virtual. A zero amount is refused, as in quick log.

The whole entry is one transaction. It goes into the first row's tracker file by the [rules above](#where-entries-go), and <kbd>⌘Z</kbd> undoes it.

## Entry templates

A template is an ordinary transaction tagged `template:NAME`. It's real data and it's also the shape for the next entry, so there is no separate file or setting.

```journal
2026-12-08 Lift  ; session:A, template:Lift
    (fitness:lift:squat:reps)        15 rep
    (fitness:lift:squat:volume)    3375 lb
    (fitness:lift:squat:weight)    = 225 lb
```

- **Using one.** Type its name in the quick logger: matching templates list under the line, and <kbd>Tab</kbd> or <kbd>Enter</kbd> opens the first in full entry. The description, tags (except `template:`), accounts, commodities and level and real flags are filled in. The amounts are empty with the template's own as placeholders, and <kbd>Tab</kbd> walks them. The new entry doesn't carry `template:`, so the template stays the one example.
- **Making one in full entry.** Tick "Save as template named …" before you write the entry.
- **Making one from an old entry.** In a tracker's detail, use **Use as template…** on a recent entry, or press <kbd>T</kbd> and choose one with <kbd>↑</kbd> and <kbd>↓</kbd>. It asks for a name and adds the tag to that transaction's header, changing nothing else. Entries in timedot and timeclock files, and entries from [included CSV data](../hledger-2.md#included-csv-data), can't be templates.
- **Pinning one.** <kbd>⌘⌥P</kbd> while a template is open pins it to a slot. Templates you've used show among the recents.

A template's entries go into the template's own file. Reporter finds templates by reading every transaction's tags each time, so editing or deleting a template in a text editor works. If two templates share a name, the latest by date wins and the Problems drawer says so. A template with balanced virtual postings `[like this]`, several amounts in one posting, or a cost is left out with a warning.

Template names and values come from your journals, which may come from someone else. Reporter shows them as plain text, keeps names to 64 characters, and refuses control characters.

## Modelling things to track

hledger adds up amounts, never tag values. Anything you want to chart has to be a posting amount, and the thing it measures belongs in the account name. Tags are for slicing: `--pivot` turns a tag into rows.

### Books

Count the book and its length as two postings:

```journal
account reading:books     ; track: sum, unit: book
account reading:minutes   ; track: sum, unit: min
account reading:pages     ; track: sum, unit: page

2026-12-08 The Left Hand of Darkness  ; author:Le Guin, format:audio
    (reading:books)        1 book
    (reading:minutes)    540 min
```

Then `bal reading:books -Y --pivot format` counts books by format, and `--pivot author` by author. Save the first one as a template named `Book` and the next book is the template's name, a title and two numbers.

### Lifting

Give each exercise its own accounts: `fitness:lift:EXERCISE:reps`, `:volume` and `:weight`.

- `reps` and `volume` are sums.
- `weight` is a level, written with `=`, so `bal fitness:lift:squat:weight -W -H` charted as a Line shows the working weight over time.
- Keep set detail such as `3x5` in the posting comment.

Volume is reps × weight, typed in for now. Reporter doesn't compute rows from other rows.

### Conversions

Prices convert units the way they convert currencies. With `P 2026-01-01 g_protein 4 kcal` in the journal, `bal food -X kcal` reports grams of protein as calories.

## From the command line

`ledgeline-reporter log` writes the same entries as the app, for scripts and importers, and `ledgeline-reporter trackers` lists the trackers. See [Command line](cli.md#log).
