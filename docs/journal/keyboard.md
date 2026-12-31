---
title: Keyboard shortcuts
description: "Every keyboard shortcut in Ledgeline, by page, and how to see the ones that apply right now."
order: 30
tags: [journal]
---

# Keyboard shortcuts

You can use all of Ledgeline from the keyboard. The keys follow vim where vim has an equivalent: <kbd>j</kbd> and <kbd>k</kbd> move, <kbd>/</kbd> searches, and some commands are two-key sequences that start with <kbd>g</kbd>.

## Press `?` for help

<kbd>?</kbd> opens a sheet listing the shortcuts that work on the current page, grouped by area. Press <kbd>Esc</kbd> or <kbd>?</kbd> again to close it. The sheet only lists keys that do something right now, so the edit keys don't appear when the journal is read-only.

![The keyboard shortcuts sheet on the Journal tab, with Global, Navigation, Journal and Filters groups](images/keyboard-help.png)

Shortcuts are ignored while you type in a text field, date field or dropdown, so <kbd>j</kbd> in the search box types a "j". Click outside the field to get the shortcuts back. In the search box, <kbd>Esc</kbd> does the same. While its [suggestions](filtering.md#suggestions) show, <kbd>↓</kbd> and <kbd>↑</kbd> choose one, <kbd>→</kbd> lists a payee's spellings, and <kbd>Enter</kbd> or <kbd>Tab</kbd> puts it in.

## Sequences

A sequence such as <kbd>g</kbd> <kbd>j</kbd> means press <kbd>g</kbd>, release it, then press <kbd>j</kbd>. A small indicator shows that <kbd>g</kbd> is waiting for its second key. The wait times out after about a second if you change your mind.

## Everywhere

| Keys                                                     | Action                                           |
| -------------------------------------------------------- | ------------------------------------------------ |
| <kbd>?</kbd>                                             | Show or hide keyboard shortcuts                  |
| <kbd>g</kbd> <kbd>j</kbd>                                | Go to Journal                                    |
| <kbd>g</kbd> <kbd>c</kbd>                                | Go to [Reconcile](reconciling.md)                |
| <kbd>g</kbd> <kbd>r</kbd>                                | Go to Reports                                    |
| <kbd>g</kbd> <kbd>h</kbd>                                | Go to Holdings                                   |
| <kbd>g</kbd> <kbd>i</kbd>                                | Go to Imports (when the engine supports imports) |
| <kbd>g</kbd> <kbd>b</kbd>                                | Go to Budget                                     |
| <kbd>g</kbd> <kbd>p</kbd>                                | Go to Projections                                |
| <kbd>g</kbd> <kbd>,</kbd> or <kbd>Cmd</kbd>+<kbd>,</kbd> | Go to Settings                                   |

<kbd>Cmd</kbd>+<kbd>,</kbd> is <kbd>Ctrl</kbd>+<kbd>,</kbd> on Linux and Windows. Unlike the other keys here, it also works while you type in a field.

## Journal

These need a cursor row. <kbd>j</kbd> or <kbd>k</kbd> puts one on the table, and clicking a row moves it there. Double-clicking a row is the same as <kbd>Enter</kbd> on it.

| Keys                                                 | Action                                       |
| ---------------------------------------------------- | -------------------------------------------- |
| <kbd>j</kbd> or <kbd>↓</kbd>                         | Next transaction                             |
| <kbd>k</kbd> or <kbd>↑</kbd>                         | Previous transaction                         |
| <kbd>Ctrl</kbd>+<kbd>d</kbd> or <kbd>Page Down</kbd> | Half a page down                             |
| <kbd>Ctrl</kbd>+<kbd>u</kbd> or <kbd>Page Up</kbd>   | Half a page up                               |
| <kbd>g</kbd> <kbd>g</kbd>                            | First transaction                            |
| <kbd>G</kbd>                                         | Last transaction                             |
| <kbd>Esc</kbd>                                       | Cancel a pending delete, or clear the cursor |
| <kbd>Enter</kbd>                                     | Edit the whole transaction                   |
| <kbd>e</kbd>                                         | Edit the description in the row              |
| <kbd>c</kbd>                                         | Edit the category (account) in the row, on a one-line row |
| <kbd>z</kbd>                                         | [Undo](index.md#undo) the last change, then the one before it |
| <kbd>Shift</kbd>+<kbd>R</kbd>                        | After an edit in the row: always do this for the payee, when a rules file fits |
| <kbd>Shift</kbd>+<kbd>A</kbd>                        | After an edit in the row: make the same change to similar transactions |
| <kbd>Shift</kbd>+<kbd>E</kbd>                        | Open the transaction's file in [your own editor](../settings/external-editor.md), at its line, when one is set |
| <kbd>s</kbd>                                         | Cycle status: unmarked, pending, cleared     |
| <kbd>x</kbd>                                         | Delete. Press <kbd>x</kbd> again to confirm. |
| <kbd>n</kbd>                                         | Add a transaction                            |
| <kbd>u</kbd>                                         | Categorize                                   |
| <kbd>r</kbd>                                         | Check new entries                            |
| <kbd>m</kbd>                                         | Find Matches                                 |
| <kbd>Shift</kbd>+<kbd>M</kbd>                        | Find match for the cursor's transaction      |
| <kbd>a</kbd>                                         | Recognition, on accrual books                |
| <kbd>l</kbd>                                         | Show or hide a transaction's postings, or expand or collapse a transfer or recognition row |
| <kbd>Shift</kbd>+<kbd>L</kbd>                        | Group a transaction's postings by account, or show them all again |
| <kbd>d</kbd>                                         | Show every posting of every transaction, or go back |
| <kbd>v</kbd>                                         | Switch between the list and the calendar     |
| <kbd>Shift</kbd>+<kbd>C</kbd>                        | Choose the insights panel's commodities, when it is open and offers a choice |

The editing keys (<kbd>Enter</kbd>, <kbd>e</kbd>, <kbd>c</kbd>, <kbd>s</kbd>, <kbd>x</kbd>, <kbd>z</kbd>, <kbd>n</kbd>, <kbd>u</kbd>, <kbd>r</kbd>, <kbd>m</kbd>, <kbd>a</kbd>) only work when the journal can be edited. See [The journal](index.md#editing-transactions). <kbd>z</kbd>, <kbd>u</kbd>, <kbd>r</kbd>, <kbd>m</kbd>, <kbd>a</kbd> and <kbd>Shift</kbd>+<kbd>C</kbd> don't need a cursor row, and each of the last five is off when its button is disabled. <kbd>Shift</kbd>+<kbd>R</kbd> and <kbd>Shift</kbd>+<kbd>A</kbd> work while the bar at the foot of the page offers them. On a recognition group row, <kbd>Enter</kbd> expands it rather than opening the editor.

<kbd>Shift</kbd>+<kbd>M</kbd> works on a row with a transfer half that isn't linked or ignored yet. See [Find match for one transaction](transfer-matching.md#find-match-for-one-transaction).

<kbd>l</kbd> works on a linked transfer row, which shows both halves of a transfer as one row, and on either half once it is expanded. See [Transfer matching](transfer-matching.md#linked-transfers-in-the-journal).

On any other transaction, <kbd>l</kbd> shows its posting lines or folds them back into one line, whatever the rows mode. <kbd>Shift</kbd>+<kbd>L</kbd> works when an account appears more than once in the transaction. <kbd>d</kbd> gives every transaction posting lines. On a transaction showing its posting lines, <kbd>c</kbd> does nothing, since there is no one category to change. <kbd>j</kbd> and <kbd>k</kbd> move one transaction at a time, never one posting line. See [Compact rows and posting lines](index.md#compact-rows-and-posting-lines).

In the [calendar](calendar.md), only <kbd>n</kbd>, <kbd>z</kbd>, <kbd>u</kbd>, <kbd>r</kbd>, <kbd>m</kbd> and <kbd>v</kbd> from this table apply. The calendar adds its own:

| Keys                         | Action         |
| ---------------------------- | -------------- |
| <kbd>h</kbd> or <kbd>←</kbd> | Previous month |
| <kbd>l</kbd> or <kbd>→</kbd> | Next month     |
| <kbd>t</kbd>                 | This month     |

<kbd>Enter</kbd> and <kbd>n</kbd> open the [transaction editor](#transaction-editor). While a row's description and category are open as fields, <kbd>Tab</kbd> moves between them, <kbd>Enter</kbd> saves and <kbd>Esc</kbd> cancels. With a list of accounts open, <kbd>Enter</kbd> takes the highlighted one and <kbd>Esc</kbd> closes the list first.

## Review

These work in the [review](review.md) of the journal or of an import. Most are single keys, which work when no field has focus. Press <kbd>Esc</kbd> to leave a field first. The keys with <kbd>Cmd</kbd> also work while you type. <kbd>Cmd</kbd> is <kbd>Ctrl</kbd> on Linux and Windows.

| Keys | Action |
| --- | --- |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd>, <kbd>y</kbd> or <kbd>Enter</kbd> | Reviewed, or save the changes (the left footer button) |
| <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> or <kbd>Y</kbd> | Accept the selected suggestion, mark reviewed, save, next |
| <kbd>→</kbd>, <kbd>n</kbd> or <kbd>l</kbd> | Skip |
| <kbd>←</kbd>, <kbd>p</kbd> or <kbd>h</kbd> | Previous card |
| <kbd>z</kbd> | Revert the card's changes |
| <kbd>d</kbd> | Edit the description |
| <kbd>a</kbd> | Edit the unknown account, or the first posting's |
| <kbd>1</kbd> to <kbd>9</kbd> | Edit that posting's account |
| <kbd>$</kbd> | Edit the first posting's amount |
| <kbd>Shift</kbd>+<kbd>L</kbd> | Add or edit a posting's lot: its date, label and cost |
| <kbd>t</kbd> | Add a tag |
| <kbd>m</kbd> | Edit the comment. <kbd>Enter</kbd> in it starts a new line. |
| <kbd>Shift</kbd>+<kbd>D</kbd> | Edit the date, status, code and secondary date |
| <kbd>!</kbd> | Cycle the status: unmarked, pending, cleared |
| <kbd>#</kbd> | Edit the code |
| <kbd>Tab</kbd> | In a field, accept the completion. In an unknown account, fill in the selected suggestion, then cycle to the next. |
| <kbd>s</kbd> | Open or close Similar |
| <kbd>Space</kbd> | Check or uncheck the focused similar row, while Similar is open |
| <kbd>Shift</kbd>+<kbd>A</kbd> | Check or uncheck every similar row |
| <kbd>Shift</kbd>+<kbd>R</kbd> | Remember as a rule, when a rules file fits the card. Not for QuickBooks imports. |
| <kbd>i</kbd> | Ignore: tag `reviewed:ignore` and move on |
| <kbd>Esc</kbd> | Leave the field. With no field focused, close the review. |
| <kbd>?</kbd> | Show the keyboard shortcuts |

<kbd>Enter</kbd> presses the focused button or checkbox when one has focus. <kbd>Esc</kbd> on a card with unsaved edits asks before closing. A second <kbd>Esc</kbd> keeps editing.

## Reconcile

These work on the [Reconcile](reconciling.md) page. <kbd>?</kbd> there lists the ones that apply at each step.

In the list of accounts:

| Keys | Action |
| --- | --- |
| <kbd>j</kbd> or <kbd>↓</kbd>, <kbd>k</kbd> or <kbd>↑</kbd> | Next or previous account |
| <kbd>Enter</kbd> | Open the account |
| <kbd>a</kbd> | Show all accounts, or only banks and cards |

While you type the statement's date and balance, <kbd>Enter</kbd> starts and <kbd>Esc</kbd> goes back. Then, on the entries:

| Keys | Action |
| --- | --- |
| <kbd>j</kbd> or <kbd>↓</kbd>, <kbd>k</kbd> or <kbd>↑</kbd> | Next or previous entry |
| <kbd>Space</kbd> | Tick the entry, or untick it, and go to the next |
| <kbd>Shift</kbd>+<kbd>Space</kbd> | Tick everything down to the cursor |
| <kbd>Shift</kbd>+<kbd>A</kbd> | Tick all the entries shown, or none |
| <kbd>/</kbd> | Find an entry by payee or amount. <kbd>Enter</kbd> ticks it when it's the only match. |
| <kbd>Enter</kbd> | Open the entry |
| <kbd>n</kbd> | Add an entry that is missing |
| <kbd>d</kbd> | Date an entry onto the statement, on one dated just after it |
| <kbd>f</kbd> | Find what is off, or close the suggestions |
| <kbd>1</kbd> to <kbd>5</kbd> | Take the suggestion with that number |
| <kbd>a</kbd> | Add an adjustment for the difference, or close it again |
| <kbd>y</kbd> | Tick the entries offered, when some add up exactly |
| <kbd>o</kbd> | Show or fold older entries |
| <kbd>b</kbd> | Change the statement's date or balance |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd> | Finish. <kbd>Ctrl</kbd>+<kbd>Enter</kbd> on Linux and Windows. |
| <kbd>Esc</kbd> | Close the suggestions or the adjustment, or save for later and leave |
| <kbd>z</kbd> | [Undo](index.md#undo) the last change to the journal |

When a reconciled statement [no longer matches](problems.md#reconciled-period-changed):

| Keys | Action |
| --- | --- |
| <kbd>w</kbd> | It wasn't on that statement |
| <kbd>x</kbd> | It's a duplicate: delete it |
| <kbd>Enter</kbd> | Open the entry |
| <kbd>r</kbd> | Reopen the statement |
| <kbd>Esc</kbd> | Back to the accounts |

When Ledgeline [asks before changing something reconciled](reconciling.md#changing-something-already-reconciled), each answer shows its key. <kbd>Esc</kbd> leaves everything as it was.

## Find Matches

These work in [Find Matches](transfer-matching.md#find-matches), which pairs the two halves of each transfer. As in review, the single keys work when no field has focus.

| Keys | Action |
| --- | --- |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd>, <kbd>y</kbd> or <kbd>Enter</kbd> | Link the pair, saving any edited descriptions. On the first screen, <kbd>Enter</kbd> starts the cards. |
| <kbd>a</kbd> | On the first screen, link all clear matches. It asks first. |
| <kbd>x</kbd> | Not a match: remember that these two are not a pair |
| <kbd>→</kbd>, <kbd>n</kbd> or <kbd>l</kbd> | Skip, until Find Matches is next opened |
| <kbd>c</kbd> | Choose the next alternative, when more than one half fits |
| <kbd>1</kbd>, <kbd>2</kbd> | Edit the left or right description |
| <kbd>z</kbd> | Revert the descriptions |
| <kbd>Esc</kbd> | Leave the field. With no field focused, close Find Matches. |
| <kbd>?</kbd> | Show the keyboard shortcuts |

Find match for one transaction has its own keys:

| Keys | Action |
| --- | --- |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd>, <kbd>y</kbd> or <kbd>Enter</kbd> | Link the selection, when it adds up. <kbd>Enter</kbd> presses the focused button or ticks the focused box first. |
| <kbd>c</kbd> | Choose the next exact partner or combination |
| <kbd>x</kbd> | Not a match, when one exact partner is selected |
| <kbd>i</kbd> | Ignore this side. It asks first. |
| <kbd>Esc</kbd> | Leave the field, cancel a confirm, or close |
| <kbd>?</kbd> | Show the keyboard shortcuts |

## Recognition

These work in the Recognition overlay ([Revenue and expense recognition](accrual-recognition.md#posting-due-entries)).

| Keys | Action |
| --- | --- |
| <kbd>1</kbd>, <kbd>2</kbd>, <kbd>3</kbd> | Due, Needs a schedule, Invoices |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd> | Post the checked entries (Due tab) |
| <kbd>d</kbd> | On an invoice card with focus: show or hide both transactions in full |
| <kbd>Esc</kbd> | Close |
| <kbd>?</kbd> | Show the keyboard shortcuts |

<kbd>d</kbd> works the same way on the [Invoices](invoice-matching.md#details) page.

## Transaction editor

The [transaction editor](index.md#the-transaction-editor) is the review card on its own, so it takes the same keys for its fields. It has no queue, so it has no Skip, previous card or Ignore. These are its keys:

| Keys | Action |
| --- | --- |
| <kbd>Cmd</kbd>+<kbd>Enter</kbd> or <kbd>Enter</kbd> | Save (Add, for a new transaction) |
| <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | Accept the selected suggestion and save. The Mark reviewed box stays as it is. |
| <kbd>v</kbd> | Check or uncheck Mark reviewed |
| <kbd>Shift</kbd>+<kbd>X</kbd> | Delete the transaction. Press it again to confirm. |
| <kbd>z</kbd> | Revert the changes |
| <kbd>d</kbd> | Edit the description |
| <kbd>a</kbd> | Edit the unknown account, or the first posting's |
| <kbd>1</kbd> to <kbd>9</kbd> | Edit that posting's account |
| <kbd>$</kbd> | Edit the first posting's amount |
| <kbd>Shift</kbd>+<kbd>L</kbd> | Add or edit a posting's lot: its date, label and cost |
| <kbd>t</kbd> | Add a tag |
| <kbd>m</kbd> | Edit the comment |
| <kbd>Shift</kbd>+<kbd>D</kbd> | Edit the date |
| <kbd>!</kbd> | Cycle the status: unmarked, pending, cleared |
| <kbd>#</kbd> | Edit the code |
| <kbd>s</kbd>, <kbd>Space</kbd>, <kbd>Shift</kbd>+<kbd>A</kbd> | Open Similar, check a row, check every row |
| <kbd>Shift</kbd>+<kbd>R</kbd> | Remember as a rule, when a rules file fits the transaction |
| <kbd>Esc</kbd> | Leave the field. With no field focused, close the editor. |
| <kbd>?</kbd> | Show the keyboard shortcuts |

A new transaction opens with the description focused, so you can start typing at once. <kbd>Shift</kbd>+<kbd>X</kbd>, Similar and Remember as a rule only apply to a transaction that's already in the journal.

## Filters

| Keys         | Action                            |
| ------------ | --------------------------------- |
| <kbd>/</kbd> | Focus the search box: the journal's, or the [filter](../reports/filtering.md) on Reports, Holdings and Budget |
| <kbd>\</kbd> | Clear the filter. In the journal, remove the filter a report brought with it. |
| <kbd>a</kbd> | Open the account picker, in the journal and on Holdings |
| <kbd>b</kbd> | Pin the one filtered account's running balance, or unpin it |

<kbd>b</kbd> works when exactly one account is in the filter, or when a [running balance](running-balances.md) is already showing. On an automatic running balance (the chip says "(auto)"), <kbd>b</kbd> turns the automatic setting off.

In the search box, <kbd>↓</kbd> and <kbd>↑</kbd> choose a [suggestion](filtering.md#suggestions), <kbd>Enter</kbd> or <kbd>Tab</kbd> takes it, <kbd>?</kbd> in the empty box shows examples, and <kbd>Esc</kbd> leaves the box and keeps what you typed.

## Reports

| Keys                         | Action                                                            |
| ---------------------------- | ----------------------------------------------------------------- |
| <kbd>1</kbd> to <kbd>8</kbd> | Insights, Balance Sheet, P&L, Cash Flow, Net Worth, Accounts, Subscriptions, Custom |
| <kbd>j</kbd> or <kbd>↓</kbd> | Next row                                                          |
| <kbd>k</kbd> or <kbd>↑</kbd> | Previous row                                                      |
| <kbd>g</kbd> <kbd>g</kbd>    | First row                                                         |
| <kbd>G</kbd>                 | Last row                                                          |
| <kbd>Esc</kbd>               | Clear the cursor                                                  |
| <kbd>Enter</kbd>             | Expand a group, or show the account in the journal                |
| <kbd>c</kbd>                 | Choose commodities, on every tab but Custom, when there is a choice |

On the Balance Sheet and P&L, <kbd>Enter</kbd> on a group row expands it and on an account row opens the journal. On the other tables, it opens the journal filtered to that account.

## Holdings

| Keys                          | Action                                          |
| ----------------------------- | ----------------------------------------------- |
| <kbd>1</kbd>, <kbd>2</kbd>    | Switch to the Stocks or Other tab               |
| <kbd>j</kbd> or <kbd>↓</kbd>  | Next holding                                    |
| <kbd>k</kbd> or <kbd>↑</kbd>  | Previous holding                                |
| <kbd>g</kbd> <kbd>g</kbd>     | First holding                                   |
| <kbd>G</kbd>                  | Last holding                                    |
| <kbd>Esc</kbd>                | Clear the cursor                                |
| <kbd>Enter</kbd>              | Show this holding's transactions in the journal |
| <kbd>Shift</kbd>+<kbd>L</kbd> | Show the lots held, or the holdings again       |
| <kbd>Shift</kbd>+<kbd>T</kbd> | Track this holding's lots, or change the method |
| <kbd>c</kbd>                  | Choose commodities, when the tab holds two currencies or more |
| <kbd>f</kbd>                  | Count only this holding in the chart and totals, or all again |
| <kbd>Shift</kbd>+<kbd>F</kbd> | Choose the holdings the chart and totals count  |

## Imports

| Keys                         | Action                                   |
| ---------------------------- | ---------------------------------------- |
| <kbd>1</kbd>, <kbd>2</kbd>   | New Transactions, Edit Rules             |
| <kbd>j</kbd> or <kbd>↓</kbd> | Next rule                                |
| <kbd>k</kbd> or <kbd>↑</kbd> | Previous rule                            |
| <kbd>g</kbd> <kbd>g</kbd>    | First rule                               |
| <kbd>G</kbd>                 | Last rule                                |
| <kbd>J</kbd>                 | Move the rule down                       |
| <kbd>K</kbd>                 | Move the rule up                         |
| <kbd>Enter</kbd>             | Open or close the rule                   |
| <kbd>Esc</kbd>               | Close the open rule, or clear the cursor |
| <kbd>u</kbd>                 | Categorize this import                   |
| <kbd>r</kbd>                 | Review all of this import                |

The rule keys work in the rules list on the Edit Rules tab. <kbd>u</kbd> and <kbd>r</kbd> work once a dry run is ready on New Transactions. See [Review before writing](../imports/new-transactions.md#review-before-writing).

## Budget

| Keys                          | Action                                                                                          |
| ----------------------------- | ----------------------------------------------------------------------------------------------- |
| <kbd>Shift</kbd>+<kbd>E</kbd> | Open the goal's file in [your own editor](../settings/external-editor.md), at the goal's line, when one is set |
| <kbd>c</kbd>                  | Choose commodities, when the books hold two or more                                             |

The goal is the row holding focus (<kbd>Tab</kbd> to its figure or its Edit button), or else the row under the pointer. A row with several goals opens at the first.

## Projections

| Keys                         | Action                                                                    |
| ---------------------------- | ------------------------------------------------------------------------- |
| <kbd>1</kbd> to <kbd>6</kbd> | Runway, Balance sheet, Income statement, Cash flow, Accounts, Journal     |
| <kbd>j</kbd> or <kbd>↓</kbd> | Next entry in the scenario list                                           |
| <kbd>k</kbd> or <kbd>↑</kbd> | Previous entry                                                            |
| <kbd>g</kbd> <kbd>g</kbd>    | First entry                                                               |
| <kbd>G</kbd>                 | Last entry                                                                |
| <kbd>Enter</kbd> or <kbd>e</kbd> | Edit the entry                                                        |
| <kbd>J</kbd> / <kbd>K</kbd>  | Move the entry down or up                                                 |
| <kbd>c</kbd>                 | Duplicate                                                                 |
| <kbd>C</kbd>                 | Duplicate as alternative                                                  |
| <kbd>t</kbd>                 | Turn the entry off or on                                                  |
| <kbd>x</kbd> <kbd>x</kbd>    | Delete the entry (press twice)                                            |
| <kbd>n</kbd>                 | Open the **+ Add** menu                                                   |
| <kbd>a</kbd>                 | Open the scenario list's **Accounts** filter                              |
| <kbd>Shift</kbd>+<kbd>E</kbd> | Open the scenario's file in [your own editor](../settings/external-editor.md), once it is saved |
| <kbd>Esc</kbd>               | Cancel a delete, or clear the cursor                                      |

In the balance sheet, income statement and cash flow statement, <kbd>j</kbd>, <kbd>k</kbd> and <kbd>Enter</kbd> move through the rows, and <kbd>Enter</kbd> on an account shows the scenario entries that post to it. From then on the list's keys are the list's; click a reading, or pick one with <kbd>1</kbd> to <kbd>6</kbd>, to give them back to the statement. In the Accounts reading, <kbd>Tab</kbd> to an account and press <kbd>Enter</kbd>. In the entry editor, <kbd>⌘</kbd> <kbd>Enter</kbd> is Done and <kbd>Esc</kbd> is Cancel. Like every shortcut, the list's keys are ignored while you're typing in a field. Click outside the field first.

## Settings

| Keys                         | Action                                                 |
| ---------------------------- | ------------------------------------------------------ |
| <kbd>1</kbd> to <kbd>9</kbd> | Switch to the first nine tabs you can see, in order    |

The numbers follow the tabs on screen, so a hidden tab (Books, or Prices and Sync on iOS) doesn't use one. See [Settings](../settings/index.md).

## Desktop app menus

The desktop window adds menu shortcuts. <kbd>Cmd</kbd> on macOS is <kbd>Ctrl</kbd> on Linux.

| Keys                                                      | Action                                          |
| --------------------------------------------------------- | ----------------------------------------------- |
| <kbd>Cmd</kbd>+<kbd>,</kbd>                               | Settings                                        |
| <kbd>Cmd</kbd>+<kbd>N</kbd>                               | Start a [new ledger](../new-ledger.md)          |
| <kbd>Cmd</kbd>+<kbd>O</kbd>                               | Open a journal                                  |
| <kbd>Cmd</kbd>+<kbd>R</kbd>                               | Reload                                          |
| <kbd>Cmd</kbd>+<kbd>[</kbd> / <kbd>Cmd</kbd>+<kbd>]</kbd> | Back / forward (macOS)                          |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>Alt</kbd>+<kbd>→</kbd> | Back / forward (Linux)                          |
| <kbd>Ctrl</kbd>+<kbd>Q</kbd>                              | Quit (Linux)                                    |
| <kbd>F10</kbd>                                            | Show or hide the title bar and menu bar (Linux) |

## Related pages

- [The journal](index.md)
- [Reviewing transactions](review.md)
- [Reconciling an account](reconciling.md)
- [Filtering the journal](filtering.md)
