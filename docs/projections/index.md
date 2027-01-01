---
title: Projections
description: "The Projections tab: what-if scenarios stored as plain hledger journal files, where they live, and how Ledgeline saves them."
order: 60
tags: [projections]
---

# Projections

The Projections tab answers one question: _if things carry on like this, when
does the cash run out?_ You can change the assumptions and watch the answer
change. The top half is the answer: the runway, and the same balance sheet,
income statement and cash flow statement the Reports tab shows, run forward.
Below it is the scenario those readings are made of, a list of what you
expect, seeded from your budget plus whatever your budget does not cover.
Start with the readings, then work down to the entries behind a number
([From a number to the entries behind it](#from-a-number-to-the-entries-behind-it)).
Press <kbd>g</kbd> <kbd>p</kbd> to get here from anywhere, and <kbd>1</kbd> to
<kbd>6</kbd> to switch between the readings (see
[Keyboard shortcuts](../journal/keyboard.md)).

A scenario is **an ordinary hledger journal file that nothing includes**, so it
can be edited in your own editor, diffed, committed, and read by `hledger`
itself. Editing a what-if scenario never changes your main journal or your
budget.

A [filter](../reports/filtering.md) you left on in Reports doesn't apply here: a
projection is made from all your books. A line at the top says so while one is on.

![The Projections tab seeded from the journal: the scenario picker, the controls bar, the six reading tabs and the runway sentence and chart, with the scenario list starting below them](images/seeded.png)

This section has five pages:

- this one: the readings, the scenario list, the editor, where scenario files live and how saving works;
- [The scenario file format](file-format.md): the `~` rules, the tag vocabulary, growth, and reading a scenario with hledger;
- [What moves cash](cash.md): counter-accounts, the defaults Ledgeline picks, and where a projection starts;
- [Asset rows](asset-rows.md): balances that compound, contributions, and `opening:` overrides;
- [Comparing with actuals](compare.md): re-running the scenario from the first actual period and setting it beside what happened.

## The six readings

| Tab | What it shows |
|---|---|
| **Runway** | when your cash runs out, in a sentence, above a chart of your cash balance. Cash accounts only; investments are not runway. |
| **Balance sheet** | the Reports tab's balance sheet at the end of every period, side by side |
| **Income statement** | the Reports tab's income statement, one column per period plus a Total |
| **Cash flow** | the Reports tab's statement of cash flows over the same periods |
| **Accounts** | every account, one row each, one column per period: balances for assets and liabilities, what moved for the rest |
| **Journal** | the transactions the scenario generates, in date order, one block per transaction |

The statements are computed by the same code as on the Reports tab, with the
same groups, sections, valuation and balance check, over your real
transactions up to the projection's start and the scenario's projected
transactions after it. They begin with a few **actual** periods, so you can see
where the forecast starts from: the **Actuals** control sets how many (two by
default; `0` shows the forecast alone). A rule and the word **Projected** mark
the first projected column. The projection starts at the first period that is
not yet complete; [What moves cash](cash.md#where-the-projection-starts) gives
the exact rule.

**Interval** and **Periods** set the columns for every reading. The depth
slider rolls up the income statement's and cash flow statement's lines and the
Accounts rows. **Compare vs actuals** turns every reading into a comparison of
the actual periods with the scenario as it would have projected them; see
[Comparing with actuals](compare.md).

**Export .xlsx**, beside the tabs, downloads the reading you're looking at as an
Excel workbook. Every projected period is labelled **(projected)**, so nobody
reading the file can mistake a forecast for an actual. The Runway workbook lists
the periods the chart shows: the actual ones, the real opening balance the
projection starts from, then the projected ones. The Journal downloads in
the same accountant-ready layout as the Journal tab's own export, holding exactly
the transactions your search lists.

![The Runway reading over the default 24 months: the controls bar, the six reading tabs, the sentence saying cash never turns negative, and the projected cash chart](images/runway.png)

![The projected balance sheet's Assets section over two actual and four projected months, with Actual and Projected labels above the columns and a rule before July 2026](images/balance-sheet.png)

### Commodities

The income statement opens **as recorded**: each amount in the commodity it was
written in, one line per commodity. Its actual columns are the Reports P&L for
the same months, figure for figure, under the same choice (the Reports P&L
opens in your books' main currency, so pick the same one on both to compare). The balance sheet, the cash flow statement
and the runway are valued at market in one commodity, as before.

When the income statement holds two or more commodities, the controls bar has
a **Commodities** button. Press <kbd>m</kbd> to open it (<kbd>c</kbd>
duplicates a scenario entry here). It has the same three parts as on Reports;
see [Commodities and valuation](../reports/index.md#commodities-and-valuation).

- **Show in** converts the income statement into one commodity. An actual
  posting is converted at its own date. A projected one is converted at its
  date too, from the prices known before the projection starts plus the ones a
  `growth:` rate grows from them, so the forecast never uses a price from after
  the cutoff. Show in also values the balance sheet, the cash flow statement
  and the runway in that commodity, each column at its end.
- **At cost** and **Include** change the income statement only.

The tab remembers its choice for each ledger, and a link carries it. An income
statement downloaded under another choice than as recorded says which choice
it was made under. If Show in can't convert a commodity, its amounts stay as
they are and a yellow banner above the income statement names it. A journal
and scenario in one commodity have no button, and the income statement reads
as before.

The run endpoint, `POST /api/projections/run`, takes the choice in its body as
the Reports P&L does: `valueIn`, `atCost: true`, and `only` or `except` as
lists of commodities. `""` is bare numbers, in `valueIn` and in the lists. An
empty list filters nothing. Without them, the income statement is as recorded.

### Accounts

This reading is the plain ledger the statements are built from, over the same
columns, with the same Actual and Projected marking. Accounts are grouped by type, and each
group reads the way that kind of account is read:

| Section | Each period's column | The last column |
| --- | --- | --- |
| Assets, Liabilities | the **balance** at the end of the period, everything before it included | **Δ**: how much the balance changed from the start of the first period to the end of the last, every figure marked "Δ" |
| Equity, Revenue, Expenses | what **moved** in the period | **Total**: the sum of the periods |

Each section has a total row. There's no grand total, because adding balances
to movements means nothing. Every account is a row in a tree, cut off at the
depth slider. Amounts are shown as written, one line per commodity, and are not
valued into one currency. Signs are hledger's: revenue and liabilities read
negative. A short note above the table says all this on the page.

**Show empty accounts** adds the accounts nothing touches in these periods:
every account the journal declares or has ever posted to, and every account the
scenario books to. They show as zero rows, which is how to see what the
projection leaves out. This is `-E --declared`, plus any undeclared account
your journal used outside these periods, which hledger leaves out.

The **Accounts** dropdown narrows the table to the accounts you tick, and the
arrow on a parent row folds its accounts away, as on the [Accounts tab on
Reports](../reports/accounts.md#controls).

The same report, over your recorded transactions only, is the
[Accounts tab on Reports](../reports/accounts.md).

[What moves cash](cash.md#where-the-projection-starts) gives the exact hledger
commands for both readings and for the Journal, and the three ways they differ.

### Journal

This reading lists only the generated transactions, never your real ones. It is
`hledger print --forecast=<cutoff>..<end> --auto tag:generated`, in hledger's
order: by date, then by where each rule sits in the file. Each transaction shows
its date, its description (the rule's note, or `projection`), and a badge for
what produced it: the rule's period (`~ monthly`), `event` for a dated event,
or `growth` for an asset row's appreciation. Click the badge to go to that
entry in the scenario list. Every posting follows on its own
line with its account and amount. The list is read-only and shows 100
transactions per page. Over a very long horizon it stops at the first 5,000 and
says so.

![The Journal reading: "Generated transactions 1–48 of 48", then each generated transaction's date, description and ~ monthly badge above its postings](images/journal.png)

The Accounts and Journal readings are computed only while their tab is open.
Switching to one runs the projection again.

The depth slider also sets how finely a **new** scenario is seeded. At depth 2
you get `expenses:housing`, and at depth 3 you get `expenses:housing:rent`. Once
the seed exists, it's only a starting point. You can put rows on any account
you like, mixing a parent such as `expenses:food` with leaves such as
`expenses:travel:flights`. The statements show a parent's own projected amount
as its own row, next to its children. Moving the slider later doesn't re-seed
the list. If you haven't edited the seed yet, and it didn't come from a file,
a **Re-seed at depth N** button appears beside the slider.

A link to an older `tab=net` or `tab=worth` reading opens Runway.

## From a number to the entries behind it

When a projected figure looks wrong, there are three ways from it to the
entries that make it.

**Click an account** in the balance sheet, the income statement, the cash flow
statement or the Accounts reading. The scenario list below then shows only the
entries that post to that account or one of its subaccounts, the
counter-account included, and scrolls to them. The account shows as a chip
beside the filter chips; its ✕ shows everything again. In the three statements
you can also move to the row with <kbd>j</kbd> and <kbd>k</kbd> and press
<kbd>Enter</kbd>. After that, <kbd>j</kbd>, <kbd>k</kbd> and <kbd>Enter</kbd>
work the list, until you click a reading or pick one with <kbd>1</kbd> to
<kbd>6</kbd>. A statement can have a
row the scenario plans nothing for, such as `expenses:housing:rent` when the
scenario plans `expenses:housing`. The list then says no entries post there and
offers the nearest parent account that has some. On the Reports tab, the same
click and <kbd>Enter</kbd> open the journal instead.

**The Journal reading's badges** (`~ monthly`, `event`, `growth`) are buttons:
each one goes to the scenario entry that generated the transaction.

**Amounts that look out of line** get a pill. Ledgeline compares each recurring
rule with what your journal did in the whole months before the projection
starts, up to 12 of them. When a posting moves its account at least three times
as much as usual (`10× usual`) or at most a third as much (`8% of usual`), or
an income or expense posting moves the opposite way to everything its account
did (`sign reversed`), the posting carries a pill, and a note above the
readings lists the accounts with a **Show them** button. Hover over a pill to
see both monthly figures. An extra zero on a mortgage payment, a dropped digit,
a yearly premium entered on a `~ monthly` rule, and income typed as a positive
amount all show up this way.

Two or more rules on one account that each move it about as much as usual get
a pill too (`2 rules, 2× usual`), on every rule that posts to the account. That
is usually a copy: a rule duplicated and not turned off, or one you wrote
beside the seeded rule for the same bill. Together they come to about twice the
history, which is under the three times that counts as high.

How the comparison works:

- Both figures are per month. A rule counts at its own frequency, so a
  `~ yearly` rule is a twelfth of its amount a month, `~ every 2 weeks` pays 26
  times a year, and a rule that ends soon still counts at its full monthly
  rate. A rule that fires less than once a year, such as `~ every 2 years`, is
  not checked.
- An account is read with its subaccounts, and every rule on it that runs at
  the same time is added up, so two rules that split one category between them
  are compared together. Rules that follow one another are not added up: a
  raise written as `~ monthly to 2027-01-01` and `~ monthly from 2027-01-01`
  counts only the rule running when the projection starts (or, if neither is,
  the first to start), whether or not the two share a `; line:` tag.
- The two-rule pill needs at least two rules that each come to three quarters
  of the usual amount or more on their own, so a split such as $600 of
  groceries and $300 of dining against $900 of history is not flagged.
- Money in and money out are compared separately. A credit card payment rule
  is compared with the card's past payments, not with its balance, which
  charges also move. On asset and liability accounts money moving both ways is
  normal (borrowing and repaying, saving and withdrawing), so they never get a
  `sign reversed` pill.
- Only recurring rules are checked. One-offs, asset rows and automatic
  postings are not. Neither are cash, equity and conversion accounts, accounts
  with no type (none declared, and none a name such as `expenses:` implies),
  the engine's default counter-account, or an account with no history in that
  commodity.
- History is your real transactions, opening and closing entries left out. An
  account is averaged over the months since it first moved, so a lease that
  began two months ago is not compared with a year in which it didn't exist,
  and over at least a year for an account with a yearly rule on it. An account
  with less than three months of history is not compared at all, and a
  difference smaller than 1% of your monthly spending is never flagged.

A pill is a hint, not an error. A planned raise or a spending cut you mean to
make shows up the same way, and stays until the plan and your history agree.

## The scenario list

The list is the scenario file, top to bottom, in the file's order. Each entry is
one piece of the file, shown the way the file writes it:

- a **rule** (`~ monthly`, `~ yearly from 2027-01-01`) with its postings, their
  amounts, any growth rate, and the counter-account last, after a `→`. A rule
  that isn't monthly also says what each amount comes to a month:
  `~ every 2 weeks` at $4,000.00 shows `≈ $8,666.67/mo`, because it pays 26
  times a year, not 24. Hover over it to see the count. The figure appears once
  the projection has run;
- a **one-off** (`~ 2027-04-15`), badged `one-off`;
- an **automatic posting** (`=`), read as a sentence ("When income:salary is
  projected") and badged `auto`. **rule text** under it shows the rule as the
  file has it;
- a **section heading** or a **note**: comments that stand on their own;
- **file text**: anything else the file holds, such as `account` directives.
  It is read-only here and never moves. Edit it in the file.

A comment directly above a rule is shown on that rule's card, in italics, and
belongs to it. [Comments and section headings](file-format.md#comments-and-section-headings)
has the rules.

![A scenario file in the list: the filter chips, the file's account declarations as read-only file text, the Income, Spending and Saving and investing headings, a turned-off alternative, a step change, an automatic posting, a one-off, a note and an asset rule](images/list.png)

**Every posting is badged by its account's type**: income, expense, asset,
cash, liability, equity, gain or conversion. The counter-account line is
badged too. The types are your journal's `account` declarations, with the
scenario file's own declarations on top. An account with no type gets a `?`
badge; hover over it to see how to declare one.

**Amounts are signed as the file writes them.** Income reads `−$5,660.00`,
because hledger writes revenue negative. A minus means money moves out of that
account. It is not a warning, so it is not red.

**A rule with no `→` line balances on its own.** Its postings sum to zero, as
a transfer from checking to savings does, so nothing goes to a counter-account.
A rule that doesn't balance shows its counter-account. Ledgeline's default is
shown greyed with "(default)" after it. [What moves cash](cash.md) explains how
Ledgeline picks one.

A turned-off entry is dimmed, its first line struck through, and badged `off`.
A step change is two cards, each with a `step 1 of 2` chip. The chip jumps to
the other step, and hovering one card outlines the other.

### Filters

The chips above the list count the entries of each kind in the file. After
All comes **Unusual**, the rules with an [out-of-line amount](#from-a-number-to-the-entries-behind-it),
then one chip per account type present, then One-off, Auto, Off and Notes. A
chip with nothing under it is hidden. Choosing one shows only the matching entries.
Section headings stay, so you can still see where you are. An entry matches a
type when any of its postings has that type, the counter-account included, so a
deferred-revenue rule is under both Income and Liability. The chip you choose is
kept in the address bar (`?show=liability`).

The **Accounts** dropdown before the chips narrows the list to the entries that
post to the accounts you tick, counter-accounts included, and the chips then
count only those. Press <kbd>a</kbd> to open it. It is what a click on an
account in a reading sets. Unlike the chip, the accounts you choose are not
kept in the address bar.

While a filter is on, entries can't be moved, because Ledgeline cannot tell
where you want an entry to go relative to ones you can't see. Choose **All** and
clear the account filter to reorder.

### Changing the list

Each card has an **Edit** button and a `⋯` menu with Edit, Duplicate,
Duplicate as alternative, Turn off (or Turn on), Add a step change…, Merge with
the other step, Move up, Move down and Delete. Double-clicking a card opens it
too. Drag a card by its grip (`⠿`) to move it anywhere in the file.

**+ Add** adds a recurring flow, an asset, a one-off, an automatic posting, a
note or a section heading. The new entry goes below the selected entry, or at
the end of the list.

- **Duplicate** opens the editor on a copy, placed directly below the original.
- **Duplicate as alternative** does the same and turns the original off when
  you press Done. [Duplicate as alternative](file-format.md#duplicate-as-alternative)
  shows what that is for.
- **Turn off** comments the entry out in the file, so neither Ledgeline nor
  hledger uses it. **Turn on** puts it back exactly as it was.
- **Add a step change…** asks for a date and splits the rule there. The rule
  as it is runs up to that date. The new step starts on it and opens in the
  editor, so you can change its amount. An asset rule has no step change.

### The editor

The editor is a dialog over one entry. It edits a draft. Nothing in the list or
the readings below changes until you press **Done** (or <kbd>⌘</kbd> <kbd>Enter</kbd>),
and then the whole change is one edit and one new projection. **Cancel**,
<kbd>Escape</kbd> or a click outside the dialog throws the draft away. Cancel on
a duplicate leaves no copy, and Cancel on Duplicate as alternative leaves the
original turned on.

![The editor open on an asset rule: Enabled, Comment above this entry, Repeats/From/To, Description, two asset postings with their balance and gains account, the Counter-account and Header comment boxes, and the Writes box showing the rule's text](images/editor.png)

For a rule, the editor has:

- **Enabled**, the same switch as Turn off;
- **Comment above this entry**, the comment that sits above the rule in the
  file and moves with it. Type it without `;` prefixes;
- **Repeats**, **From** and **To** (exclusive). A period these controls can't
  state is shown as hledger text, which you can edit;
- **Description**, the text after the period;
- the **postings**: account, amount, growth rate, and the **asset** switch. An
  asset posting also has **Balance** and a gains account ([Asset
  rows](asset-rows.md)). Each posting has an optional comment, and ↑ and ↓
  reorder them;
- **Counter-account**, the rule's posting with no amount;
- **Header comment**, a comment on the `~` line.

Type amounts as the file writes them, with a minus for money out of an account:
`-5660` on `income:salary`, `1150` on `expenses:taxes:federal`. Changing an
account never changes its amount's sign. When the postings balance, the
Counter-account box says "None needed", and none is written unless you type
one.

A one-off has a date, a description, postings and a counter-account. An
automatic posting has the rule form described in [Automatic
postings](file-format.md#editing-rules-on-the-projections-page). A note or
section heading is a text box, with a switch between the two.

**Writes** shows the exact text a save puts in the file for this entry. Until
you change something, it is the entry's text from the file. After a change, the
engine renders the draft with the same code a save uses, so the box and the
saved file can't disagree. If the engine refuses the draft, the box says why in
red and Done stays disabled until you fix it.

### Keys

With focus outside any text box, these keys work on the list (<kbd>?</kbd>
lists them all):

| Keys | Action |
|---|---|
| <kbd>j</kbd> / <kbd>↓</kbd>, <kbd>k</kbd> / <kbd>↑</kbd> | next or previous entry |
| <kbd>g</kbd> <kbd>g</kbd> / <kbd>G</kbd> | first or last entry |
| <kbd>Enter</kbd> or <kbd>e</kbd> | edit the entry (expand it, for file text) |
| <kbd>J</kbd> / <kbd>K</kbd> | move the entry down or up |
| <kbd>c</kbd> | duplicate |
| <kbd>C</kbd> | duplicate as alternative |
| <kbd>t</kbd> | turn off or on |
| <kbd>x</kbd> then <kbd>x</kbd> | delete (the first press asks) |
| <kbd>n</kbd> | open the **+ Add** menu |
| <kbd>a</kbd> | open the **Accounts** filter |
| <kbd>Escape</kbd> | cancel a delete, or clear the selection |

## Where the files live, and what Ledgeline will write

### The scan

Ledgeline looks for `*.journal` files **in your main journal's own directory
tree**, the same root an `include` is confined to. Files named
`projection-<something>.journal` are listed first, under "Projections"; every
other journal is listed under "Other journals" so you can load a budget file or
last year's ledger and project from it.

The scan is deliberately narrow. You may notice these limits:

- **Symbolic links are skipped**, files and directories alike, and the listing
  says so. This is stricter than `include`, which resolves them. A walk that
  follows links has to deal with cycles and with a target swapped between the
  walk and the write. Skipping links avoids those problems.
- **Hidden entries are skipped** (`.git/`, `.direnv/`, `.anything.journal`), as
  are `node_modules/`, `target/`, `vendor/`, `dist/`, `build/` and
  `__pycache__/`.
- **It descends eight directories** and lists at most 200 files, examining at
  most 20,000 directory entries. If a cap trips, the picker says the list is
  incomplete rather than showing a subset that looks complete.
- **No path outside the journal directory is ever reachable**, and no absolute
  path ever appears in the app or in an error message.
- **The recognition file is never listed.** Its `~` rules are schedules for
  [revenue and expense recognition](../journal/accrual-recognition.md), not a
  scenario: their past occurrences are already posted, so projecting from it
  would count them again. To see recognition ahead in a projection, copy the
  file to a `projection-<name>.journal` and remove the rules' `to` dates (or
  keep them, to stop at each contract's end).

### Saving

**Saving is always Save As.** The Projections tab never writes to
`budget.journal`, to your main journal, or to anything reachable by `include`
from it. Those files are offered for **loading** and are marked read-only, so
a what-if scenario cannot change them.

The name sets both the display name and the file name. `Series A with a
hiring ramp` becomes `projection-series-a-with-a-hiring-ramp.journal`: lowercase,
runs of non-alphanumerics collapsed to `-`, the ends trimmed. The dialog shows
you the resulting path **before** it writes.

- **Ledgeline never creates a directory.** The dialog offers the folders the
  scan already found a journal in. To use a new folder, create it yourself in
  your file manager or shell.
- **It never overwrites on a create.** Ledgeline opens the file with `O_EXCL`,
  so the kernel refuses atomically if a file is already there. You get "a file
  already exists there" and nothing is touched.
- **A save rewrites only what changed.** Your own comments, `account`
  directives, transactions, blank lines, tabs, column alignment and CRLF line
  endings all survive. An entry you did not edit is written back byte for byte,
  even if you moved it, and a save that changes nothing writes nothing at
  all.
- **A copy under a new name keeps what the file declares**: its `account`
  lines, except those your main journal already has, its `decimal-mark`, and
  its `commodity` formats for the currencies it uses. Other file text, such as
  transactions, isn't copied.
- **The header is rewritten on every save**: `created:` is carried forward from
  the file, and `updated:` is set to today by the engine's clock, not your
  browser's.
- **If the file changed on disk** since you opened it, the save is refused with
  a conflict and nothing is written. Re-open it and re-apply your change.

A `; projection:` name may not contain a comma, because hledger ends a tag's
value at one and the name would read back truncated. Ledgeline refuses the save
rather than silently shortening it.

### Your default scenario

You can have the tab open one scenario for you by default. Open the scenario and click the star next to the scenario picker. The picker
then shows it as "<name> (default)". Click the filled star again to stop.
Settings → Projections shows the same choice and can change it, or set it to
None.

![The scenario file bar: the picker, the default star circled, Save and Save as](images/default.png)

- **What opens.** When Ledgeline starts, or you reload the page, the tab opens
  your default scenario. If you go to another tab and come back, it keeps
  whatever you had open, unsaved edits included. With no default, it reopens
  the last scenario you had open, or starts from
  your journal.
- **The star works while you have unsaved edits.** It writes one line into the
  file's header (`; default-scenario: true`) and nothing else, so your edits
  stay on screen, still unsaved, and the next Save keeps both the edits and the
  star.
- **Only a scenario file you can save can be the default**: a
  `projection-*.journal` file that is not part of your main journal. For a
  budget file or another journal, the star is disabled and says why. Save as
  makes a scenario file you can star.
- **Save as does not copy the star.** The new file starts out as not the
  default.
- **The default lives in the file.** Renaming the file keeps it as the default.
  Deleting it leaves you with no default, and the tab goes back to opening the
  last scenario.
- **If a default can't be opened** (say, a hand edit broke it), the tab says so
  and opens the last scenario instead. The file stays marked until you fix it or
  clear the star.
- **Two defaults.** If more than one file is marked (two machines syncing the
  same folder can do this), the first by file name opens, and the tab and
  Settings say so. Star the one you want, and the others lose their mark.

The line is plain hledger: a comment at the top of the file, which hledger
ignores. [The scenario file format](file-format.md#the-tag-vocabulary)
describes it.

### Single-date rules load as one-offs

A single-date rule, `~ 2027-03-01  Series A`, is a **one-off**, and the list
badges it so. A recurring rule you give a single-date period loads back as a
one-off after a save. The engine treats the two the same, so no projected
figure moves.
