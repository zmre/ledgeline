---
title: The journal
description: "Browse, add, edit and delete transactions in the Journal tab, and read the insights panel and totals footer."
order: 10
tags: [journal]
---

# The journal

The Journal tab is where Ledgeline opens. It lists every transaction in your hledger journal, newest first, under a filter bar and an insights panel.

![The Journal tab: filter bar at the top, the transaction table, and the totals footer with the Export .xlsx button](images/overview.png)

The page has four parts, top to bottom:

- The [filter bar](filtering.md) picks a date range, accounts and a search term.
- The insights panel summarizes what the filters selected.
- The transaction table lists the matching transactions.
- The totals footer counts them, nets them, and exports them.

Every screen refreshes within a few seconds while the window is visible. If you edit the journal in a text editor, the change shows up on whatever you are looking at, including reports and holdings, without a restart or switching screens.

## The transaction table

Each transaction is one row, or a header line and a line per posting when it isn't a simple transfer from one account to another (see [Compact rows and posting lines](#compact-rows-and-posting-lines)). The columns are:

| Column | What it shows |
| --- | --- |
| Date | The transaction's primary date. |
| Status | An empty box for unmarked, `!` for pending, a tick in a box for cleared, and a tick in a green circle once the entry is [reconciled](reconciling.md). |
| Description | The description, a comment marker when the transaction or a posting carries a comment, and a coloured dot when the [problems checks](problems.md) flagged it. |
| Accounts | The accounts involved. A simple two-account transaction reads `source → destination`. A split shows every account as a chip. In the list of [one account](#the-list-of-one-account), only the others. A **+N auto** badge counts postings that [automatic posting rules](automatic-postings.md) added. |
| Amount | The size of the transaction: the sum of its positive postings, per commodity. In the list of one account, what went into or out of that account. |
| Change, Balance | Only while an account is pinned: what the row did to that account, and its balance afterwards. See [Running balances](running-balances.md). |

An `id:` tag, which imports write to recognize an entry they have already added, isn't shown anywhere in the list, unless its value has a space in it, as in a note of your own. It stays in the file, the [editor](#the-transaction-editor) shows it, and you can still search for it, such as `tag:id=st-1`.

Hover the comment marker to read the comments. Hover a problem dot to read what the check found.

A thin stripe on a row's left edge marks work left to do: amber for an uncategorized transaction, faint for one you haven't reviewed. Both mark only transactions inside the review window, the last 365 days unless you change it. See [Reviewing transactions](review.md#row-stripes-and-mark-reviewed).

The **View** menu at the right of the table toolbar turns columns on and off, and holds the posting-line choices described below. Ledgeline remembers the choice. In a narrow window the table switches to one card per transaction.

The two buttons next to the gear switch between this list and a month [calendar](calendar.md).

The table only draws the rows on screen, so it stays fast on journals with tens of thousands of transactions.

### The list of one account

When the journal shows one bank account, card or other asset or liability account, that account is in every row. So the column leaves it out, its heading reads **Other accounts**, and each row shows only where the money went, or came from:

- `→ expenses:food` is money that went out of the account you chose.
- `← income:salary` is money that came into it.

A split drawn on one line shows all of its other accounts. If you chose a parent, such as `assets:bank`, every account below it is left out too. A move between two of them still shows both, as nothing else would be left. So does a row with no one way the money went, such as an exchange of dollars for euros inside the account: it shows every account and the size of the whole transaction, as in the full list.

This happens when you choose the account in the filter bar, follow a link from a report, or search for that account only with `acct:`, such as `acct:checking`. Plain text such as `checking` can find other transactions too, so it doesn't count. With several accounts chosen, or an income or expense account, every account shows as usual.

The amount is what went into or out of your account. For a $5,000 salary with $1,000 of tax taken off, that is the $4,000 that arrived.

Only the one-line rows change. Posting lines, the [editor](#the-transaction-editor) and exports still have every account. On cards, where there is no heading, a line above the list says which account is left out.

### How amounts look

A `commodity` directive such as `commodity $1,000.00` sets how its amounts look everywhere: the symbol's side, the decimal mark and the thousands separator. Without one, each amount keeps the symbol and decimal mark it was written with, and the thousands separator comes from your books:

- from the first amount written with one, such as `$2,500.00`, even if smaller amounts come first;
- none, if you write amounts of 1,000 or more without one, such as `$2500`;
- otherwise, with every amount under 1,000, groups of three: `,` when the decimal mark is `.`, and `.` when it is `,`.

The first two are how hledger reads it too. The last is Ledgeline's guess where hledger shows no separator. A search finds an amount with or without its separators: `2500` and `2,500` both find `$2,500.00`.

A number with one mark and three digits after it, such as `$1,000`, is one dollar to hledger and to Ledgeline: the single mark is read as the decimal mark. Write `$1,000.00`, or declare the commodity, to mean a thousand.

Amounts written as bare numbers, such as `2,500.00`, have no commodity symbol. hledger treats them as one commodity with an empty name, and so does Ledgeline: they show with no currency sign anywhere, in the journal, Insights, reports, charts and exports. `commodity 1,000.00`, with no symbol, sets how they look. A journal written entirely in bare numbers also gets new transactions in bare numbers.

## Compact rows and posting lines

A transaction that moves money from one account to another stays on one line, as described above. Any other transaction, such as a paycheck split into taxes or an invoice with several revenue lines, gets a header line and then one line per posting, in the same columns:

- **Description** holds the posting's note.
- **Accounts** holds the posting's account.
- **Amount** holds the posting's amount, with its sign. Negative amounts on these lines aren't red.

![The journal in Auto rows: one-line purchases above and below a paycheck drawn as a header line and four posting lines](images/detail-rows.png)

This is **Auto**, the default. A transaction stays on one line when its postings go from one account to another, none of them is virtual, and none holds more than one commodity. Postings that [automatic posting rules](automatic-postings.md) add don't count, so a sale with a sales-tax rule stays on one line with its **+N auto** badge.

Alternate transactions get a faint background, so each transaction reads as one block. The cursor highlights the whole block, and <kbd>j</kbd> and <kbd>k</kbd> still move one transaction at a time.

### The header line

The header line shows the date, status and description, as a one-line row does. It adds:

- the transaction's code, such as `(1042)`, muted, before the description;
- under Accounts, muted, the secondary date (`=2026-01-05`) and the transaction's tags. Hover to read them in full when they're cut off.

The header's Amount cell is empty. The amounts are on the posting lines.

### Posting lines

A posting line's note is made of, in order: the balance assertion, the lot (`{2026-01-15, "L1", $50.00}`, or each lot a sale took), the cost (`@ $315.00 = $-630.00`), the comment's text, and the tags written on that posting. Tags it inherits from the transaction or from an `account` declaration aren't repeated. Hover the note to read all of it.

The Date and Status cells stay empty unless the posting has a date or status of its own. Account names are shortened the same way for every posting of a transaction, so one account never shows two ways. Hover a name for the full path. A virtual posting keeps its `(account)` or `[account]` brackets. A posting added by an automatic posting rule is in italic, with an **auto** badge.

A posting whose amount is left blank in the file shows the amount hledger infers for it, in italic. Hover it to see that it isn't written in the file.

A sale of a commodity tracked by lot gets a gain posting that isn't in the file: hledger 2 infers it every time it reads the journal, and so does Ledgeline. It is drawn the same way, in italic, with an **inferred** badge. See [Lots](../holdings/lots.md).

![A sale's posting lines: the broker posting names the two lots it took, and the inferred gain posting is in italic with an inferred badge](images/lot-postings.png)

A posting with two commodities takes two lines, one per amount.

### Showing every posting

Press <kbd>d</kbd>, or choose **View → Show every posting**, to give every transaction posting lines, including the ones Auto keeps on one line. Press <kbd>d</kbd> again to go back. Ledgeline remembers the choice.

### One transaction at a time

<kbd>l</kbd> shows or hides the posting lines of the transaction under the cursor. It works on any transaction and in every mode: open one transaction while the rest of the list stays on one line each, or fold a long entry back into one line. Changing the rows mode, with <kbd>d</kbd>, the View menu or Settings, drops these choices, and every transaction is drawn the way the new mode draws it. A new filter does the same.

### Grouping by account

When an account appears more than once in a transaction, <kbd>Shift</kbd>+<kbd>L</kbd> folds the postings into one line per account, in the order the accounts first appear. A line that stands for several postings says how many, such as **3 postings**, where the note would be, and shows their net amount. Hover it to read each posting's note. Press <kbd>Shift</kbd>+<kbd>L</kbd> again to see every posting. The button that appears when you hover the header's description does the same.

![A payment with three deferred-revenue postings, grouped into one line for that account](images/grouped-entry.png)

Grouping a one-line transaction also opens it. A grouping stays while you change the rows mode. A new filter clears it.

### Debit and credit

Choose **View → Amounts → Debit and credit** to replace the Amount column with **Debit** and **Credit** columns. A positive amount is a debit. A negative amount is a credit, shown without its sign. This is hledger's own sign convention, so it works whether or not your accounts declare a type.

![The same journal with Debit and Credit columns: a stock sale credited at its cost of $630.00, the cash leg's inferred amount in italic](images/debit-credit.png)

The columns follow the same rules as the [export](export.md):

- An amount with a price is shown at its cost, and its quantity and price go in the note. Selling `-2 TSLA @ $315.00` is a $630.00 credit.
- A virtual posting in parentheses, which doesn't have to balance, is shown muted in its column.
- A grouped line shows the total debits and the total credits of its postings.

Debit and credit shows every posting of every transaction, whatever the rows mode says.

While the Debit and Credit columns show, the footer totals them. See [The totals footer](#the-totals-footer).

In a narrower window the headers read **Dr** and **Cr**. With a [running balance](running-balances.md) pinned in a narrow window, four amount columns don't fit, so the table shows signed amounts, and the Amount header's tooltip says why.

### With a running balance

While a running balance is pinned, Change and Balance sit on the header line. A posting line in the pinned account is marked ▸.

### Settings

The **Transactions** section of **Settings → Journal** has two choices, and the **Running balance** section a third (see [Showing it automatically](running-balances.md#showing-it-automatically)):

- **Rows**: **Auto** or **Compact**. Compact keeps every transaction on one line until you press <kbd>d</kbd> or <kbd>l</kbd>.
- **Amounts**: **Signed** or **Debit and credit**.

Each choice has a "Use for this ledger only" box, so a business ledger can show debits and credits while your household ledger doesn't. See [Keeping a setting for one ledger](../settings/settings-files.md#keeping-a-setting-for-one-ledger). The keys are `journalRows`, `journalAmounts`, `journalAutoRunning` and `journalDetail` (what <kbd>d</kbd> switches), listed under [The keys](../settings/settings-files.md#the-keys).

While posting lines can show, the View menu keeps the Accounts and Amount columns on, because the posting lines use them. To turn either off, choose Compact rows and Signed amounts, and turn off Show every posting.

In a narrow window, where the journal shows one card per transaction, the cards look the same in every mode, so the View menu offers only the columns there. A card leaves out the tags. Tap or click a card to see all its postings and tags.

## Editing transactions

Ledgeline writes your changes straight into the journal file. Editing is available when Ledgeline's own engine serves the app. Against a plain `hledger-web` server the table is read-only and the edit controls don't appear.

Each edit changes only the lines of the transaction you touched. Ledgeline re-reads the journal after every write and checks that the result parses and still says what you intended. If the file changed on disk since Ledgeline last read it, the edit is refused, the view refreshes, and a notice asks you to re-apply your change.

### Quick edits in the table

One click on a description or an account opens both as fields in the row, with the one you clicked selected and ready to type over. Press <kbd>Tab</kbd> to go from one to the other. Press <kbd>Enter</kbd> or click anywhere else to save, or <kbd>Esc</kbd> to leave the transaction as it was. The buttons under the row do the same.

- The account field suggests existing account names as you type. Every posting in that transaction on the old account moves to the new one.
- A transaction showing its posting lines opens its description only. A posting line's account can't be edited in place, and neither can the two accounts of a linked transfer.
- When you rename a transaction, Ledgeline keeps what the bank called the payee in a `payee-key:` tag, as [review](review.md) does, so it can suggest the same name next time.

Click the status icon to cycle it from unmarked to pending to cleared and back to unmarked. On a [reconciled](reconciling.md#changing-something-already-reconciled) entry, Ledgeline asks first.

A click anywhere else on a row selects it and shows **Edit details**, which opens the [transaction editor](#the-transaction-editor). So does a double-click anywhere on the row.

The same edits have [keyboard shortcuts](keyboard.md): <kbd>e</kbd> for the description, <kbd>c</kbd> for the category, and <kbd>s</kbd> for status, all on the row under the cursor. On a transaction showing its posting lines, <kbd>c</kbd> does nothing, since there is no one category to change.

In a narrow window, where each transaction is a card, a tap opens its details instead, with an **Edit** button.

### Undo

After a change, a bar at the foot of the page says what was done, with **Undo** beside it. The bar goes after eight seconds, but <kbd>z</kbd> still works: each press takes back one more change, up to the last 20. That covers adding, editing, deleting and reviewing transactions, linking transfers, renaming an account, the changes the AI assistant makes to transactions, and an import of a [QuickBooks](../imports/quickbooks.md), [QIF](../imports/qif.md) or [other app's](../imports/other-apps.md) export. An import is one change, even when it puts files back in date order.

Undo puts the file back exactly as it was. If something else has changed the file since, such as your text editor, Ledgeline leaves it alone and says so. It doesn't reach budgets, prices, rules files, settings, or the transactions a bank statement import adds. Ledgeline forgets the list when you quit.

### After a quick edit

The bar can also offer what often comes next:

- **Always do this for Blue Bottle** (<kbd>Shift</kbd>+<kbd>R</kbd>) opens the [rule builder](review.md), filled in from your change, so the next import makes it for you. It appears when Ledgeline finds a rules file the transaction could have come from.
- **Also change 6 like it** (<kbd>Shift</kbd>+<kbd>A</kbd>) makes the same change to the payee's other transactions that you haven't reviewed. It is one change, so one <kbd>z</kbd> takes it back.

Neither gets in the way: carry on, and they go with the bar. Close the bar with ✕ and that payee's offers stay away until you reopen Ledgeline.

### The transaction editor

Press <kbd>Enter</kbd> on the row under the cursor, double-click any row, or click **Edit details** on the selected one, to open the transaction in the editor. **Add transaction** above the table, or <kbd>n</kbd>, opens a blank one. The editor is the [review](review.md) card on its own, without a queue around it.

![The Edit transaction card for a paycheck with four postings: salary, federal tax, state tax and checking](images/transaction-editor.png)

The top of the card shows the payee, the amount and a row of details: the date, the status, the code and an optional secondary date. Click the status to cycle it from unmarked to pending to cleared. Below that you can edit:

- the description, which completes from the payees in your journal. hledger reads `payee | note` as a payee and a note;
- one row per posting, with an account, a commodity, an amount and a posting comment (⋯ adds one);
- tags, one chip each;
- the comment, which can run over several lines.

Type amounts with either decimal mark: `12,50` and `12.50` are both twelve and a half, and `1.234,50` and `1,234.50` are both the same thousand. Amounts show in the commodity's own mark. Only a single separator before exactly three digits could be read two ways, and the commodity's mark decides it: `1,234` is 1234 in dollars written `$1,000.00` and 1.234 in euros written `1.000,00 €`. Grouping that isn't in threes, such as `12,34,567`, is refused with a message.

Leave one posting's amount blank and hledger infers it, as it would in the file. The blank amount shows the value it balances to in grey and stays blank when you save. Its commodity can't be changed until you type an amount. **Add posting** adds a row and the ✕ removes one.

The editor keeps parts of a posting it doesn't let you edit:

- A cost annotation (`@` or `@@`) is written back unchanged.
- A virtual posting stays virtual, in `(account)` or `[account]` form.
- A balance assertion shows as a chip such as `== $500.00`. Its × removes it.
- Postings an [automatic posting rule](automatic-postings.md) adds are listed under the others, read-only, with a link to the rule.
- Gain postings that hledger 2's lot tracking infers are listed the same way, read-only, as "realised gain, inferred by lot tracking".

A posting in a commodity other than the journal's own money, such as shares, has a `{…}` button that adds a **lot**: its date, a label and its cost. <kbd>Shift</kbd>+<kbd>L</kbd> does the same for the focused posting. See [Editing lots](../holdings/lots.md#editing-lots).

**Save**, or <kbd>Cmd</kbd>/<kbd>Ctrl</kbd>+<kbd>Enter</kbd>, writes your changes and closes the editor. <kbd>Esc</kbd> leaves a field, and a second <kbd>Esc</kbd> closes the editor. If you changed something, it asks before throwing the change away. The editor's own keys are listed under [Keyboard shortcuts](keyboard.md#transaction-editor).

#### Mark reviewed

The **Mark reviewed** checkbox in the footer shows whether the transaction has a `reviewed:` tag, and a save writes what it shows:

- Checking it adds `reviewed:` with today's date.
- Unchecking it removes the tag.
- A transaction that was already reviewed keeps its original date while the box stays checked.
- An ignored transaction (`reviewed:ignore`) shows the box checked and labelled **Ignored**.

The box is disabled while a posting is uncategorized. <kbd>v</kbd> toggles it. A new transaction starts unchecked.

#### Suggestions

The card suggests a category the way a review card does. On a new transaction, pick a payee from the description's list and the card offers the category that payee usually gets. If the payee is a recurring charge, the suggestion also includes its usual amount and the account it's paid from, for example "streaming · $15.49 from liabilities:visa". Click it, or press <kbd>Tab</kbd> in the first account, to fill those in. <kbd>Cmd</kbd>/<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> takes the selected suggestion and saves in one step. It doesn't change the Mark reviewed box.

When you edit an existing transaction, the card also offers [Similar](review.md#similar-transactions) transactions to apply the same change to, and **Remember as a rule** when the transaction came from an import. Neither appears on a new transaction.

Ledgeline refuses a transaction that doesn't balance and shows the reason on the card. A new transaction goes into the file that holds its neighbours by date. If your journal `include`s one file per year, a 2026 transaction lands in the 2026 file.

### Reviewing transactions

**Categorize** and **Check new entries**, next to **Add transaction**, bring up uncategorized and unreviewed transactions one card at a time. You can categorize, rename and mark each one reviewed from the keyboard, and fix similar transactions in the same step. See [Reviewing transactions](review.md).

### Reconciling an account

**Reconcile**, next to the review buttons, checks a bank or card account against its statement. You tick what's on the statement until the two agree. See [Reconciling an account](reconciling.md).

### Matching transfers

**Find Matches**, next to the review buttons, pairs the two halves of each transfer between your own accounts, one imported from each bank feed, and links them with a `match:` tag. The journal then shows each linked pair as one row, such as *checking → amex*. See [Transfer matching](transfer-matching.md).

### Revenue and expense recognition

On accrual books, the toolbar has a **Recognition** button. It posts each month's share of prepaid revenue and prepaid expenses from schedules you set up in the editor, and matches invoices to their payments. See [Revenue and expense recognition](accrual-recognition.md) and [Invoice matching](invoice-matching.md). Household and cash-basis ledgers don't show it.

### Deleting a transaction

There are two ways to delete. Either way, <kbd>z</kbd> [brings it back](#undo).

- In the table, put the cursor on the row and press <kbd>x</kbd>. A bar above the table names the transaction and offers **Delete** and **Keep**. Press <kbd>x</kbd> again to confirm, or <kbd>Esc</kbd> to back out.
- In the editor, choose ⋯ → **Delete transaction**, or press <kbd>Shift</kbd>+<kbd>X</kbd>. The footer asks you to **Confirm delete** or **Keep**. Press <kbd>Shift</kbd>+<kbd>X</kbd> again to confirm, or <kbd>Esc</kbd> to back out.

## The insights panel

The panel above the table has two tabs. Click the panel's header to collapse it. The header keeps showing the active tab's headline figure, and Ledgeline remembers whether you left it open.

On a wide window, the tabs and the chart's controls sit in the panel's header, and clicking anywhere else in the header still collapses it. The figures stand beside the chart, and the chart is taller in a taller window. In a narrow window all of it stacks.

While the panel is open on a wide window, the table keeps nearly a window's height of its own, and the page scrolls down to it. Moving the cursor (<kbd>j</kbd>, <kbd>k</kbd>, <kbd>G</kbd>) brings the table into view. With the panel collapsed, the whole page fits the window.

**Activity** summarizes the filtered transactions:

- Income, Expenses and Net for the period, in the currency most of its income and expense accounts hold, or in the one you show it in. Shares, tokens and reward points never lead.
- A pie chart of where the money went, or a line chart over time by day, week or month. Click an account in the legend to show it alone, click others to add them, and click it again to bring everything back. On a wide window the pie's legend also gives each account's amount.
- A commodity picker when the period uses more than one, and a category picker (expenses by default).
- A **Depth** slider that rolls the chart up to fewer, broader accounts.
- A **Group by** picker, to see the same money by payee or by tag ([below](#by-payee-or-by-tag)).

**Balances** shows how much cash you have right now. It ignores the filter bar and reads the whole journal as of today. It lists cash on hand, short-term liabilities and net cash, then each bank and card account with its balance and the date it last changed. A balance confirmed by a balance assertion in the journal is marked *checked*. The icon beside an account [reconciles](reconciling.md) it. Click an account, or press <kbd>Enter</kbd> on it, to filter the journal to that account and add its [running balance](running-balances.md) to the table. While an account is pinned, the totals are hidden and the pie becomes a line of that account's [balance over time](running-balances.md#balance-over-time).

Which accounts count as cash or short-term debt comes from the `type:` and `bsterm:` account tags, the same ones the [balance sheet](../reports/balance-sheet.md) uses. See [Accounts](../settings/accounts.md) for declaring them. A negative cash balance shows in red here and also appears in [Problems](problems.md).

### By payee or by tag

The first picker by the chart says what it groups by: accounts, payees, or one of your tags.

**Group: auto** is by account until a search or an account filter leaves only one account to draw. Then it shows who the money went to: search for `acct:giving` and each charity has a bar. The line chart always stays by account.

- Payees and tags are bars, longest first. The last one, such as **Other (37 payees)**, holds the rest; click it for the full list. The bars add up to the total beside the chart.
- A refund makes its payee's bar shorter. If a payee gave back more than it took, its bar goes to the left, and the percentages are left out, because the other bars then add up to more than the total.
- Names that differ only in capitals or spaces are one payee. **Combine similar names** also joins names that differ in numbers and punctuation, such as `Harbor Fuel #12` and `Harbor Fuel #47`.
- The picker offers a tag when at least half of the money has it, with two or more values: at most five tags, and never the ones Ledgeline and hledger use for themselves. A tag can be on the posting, the transaction or the account, and the closest one counts. Money without it is **(no tag)**.
- Click a bar to add its payee or tag to the search. A search finds whole transactions, so when a tag is on a single posting, the total can then be more than the bar was.

`hledger balance type:x --pivot payee` gives the same figures, and `--pivot` takes a tag's name too.

### Commodities in the insights panel

The panel opens as recorded, each amount in the commodity it was written in. When what it shows holds two or more commodities, a **Commodities** button sits beside the tabs (<kbd>Shift</kbd>+<kbd>C</kbd>), with the choices the [reports](../reports/index.md#commodities-and-valuation) have: **Show in** one commodity, **At cost** and **Include**. A journal in one commodity doesn't show the button, and the panel looks as it always has.

- **Show in** on Activity values each posting at its own date, as `hledger is --value=then,₹ --infer-market-prices` does, so Income, Expenses, Net and both charts read in one commodity.
- On Balances, it values each account's balance as of today. An account whose balance is zero keeps its row.
- The journal's rows and totals footer stay as recorded whatever you pick.
- A commodity no price reaches stays as recorded, and a line under the header names it. A value taken from a purchase price, for want of a market price, is named there too.

The chart draws one commodity, the one its commodity picker shows. When other commodities have activity in the category on screen, a line by the legend names them ("Drawn in $. Not drawn: EUR."). When a price could convert them, the line also points to Show in.

Activity and Balances share the choice, and it is remembered for each ledger, as each report's is (see [Settings files](../settings/settings-files.md#the-keys)).

## The totals footer

The footer under the table shows:

- How many transactions match the filters.
- The date range they cover.
- An **Export** menu, to save the filtered transactions as an Excel workbook or an hledger journal. See [Exporting the journal](export.md).
- Debit and credit totals, while the table shows Debit and Credit columns.
- The **Visible Journal Total**.

The Visible Journal Total is income minus expenses across the filtered transactions, in the journal's main commodity. Expenses pull it negative and income pulls it positive, so a refund cancels the charge it reverses. When you filter by accounts, only postings to those accounts count. Filter to one store and the total is your net spending there.

A dash means the filtered postings net to exactly zero, or there are none.

### Debit and credit totals

With **Debit and credit** amounts on, the footer also totals the two columns, one line per commodity:

> Totals for assets:receivable &nbsp; Debits $12,400.00 · Credits $9,150.00 · Net Dr $3,250.00

- **Which postings count.** With accounts selected in the filter, only the postings to those accounts count, and the label names them. With none selected, every posting of every filtered transaction counts, and the label says just "Totals". Debits then equal credits, apart from virtual postings in parentheses, which don't have to balance.
- **Net.** The difference shows only when debits and credits differ, on the side it falls: **Net Dr** for more debits, **Net Cr** for more credits. For an asset account filtered to one customer, Net Dr is what that customer still owes.
- **Costs and rounding.** An amount with a price counts at its cost, as in the columns. Each amount is rounded to its commodity's display precision before it is added, the same way the [Excel export](export.md#costs-and-other-commodities) adds them, so the footer and the downloaded file agree to the cent.

The totals cover every filtered transaction, not just the rows on screen. They don't show with signed amounts, or in the narrow card layout, which has no Debit and Credit columns.

## Related pages

- [Filtering the journal](filtering.md)
- [Running balances](running-balances.md)
- [Reviewing transactions](review.md)
- [Reconciling an account](reconciling.md)
- [Transfer matching](transfer-matching.md)
- [Revenue and expense recognition](accrual-recognition.md)
- [Invoice matching](invoice-matching.md)
- [Problems](problems.md)
- [Keyboard shortcuts](keyboard.md)
- [Exporting the journal](export.md)
- [Importing statements](../imports/index.md)
