---
title: Reconciling an account
description: "Check a bank or card account against its statement: tick what's on it, find out why it doesn't add up, and finish. What gets written, and what happens when a reconciled entry changes later."
order: 16
tags: [journal, reconciliation]
---

# Reconciling an account

Reconciling means checking your books against a bank or card statement. You tick each entry that is on the statement. When the ticked entries add up to the balance printed on it, everything up to that day is right, and Ledgeline remembers it.

Do it once for each statement. A month takes a few minutes, and it catches missing entries, duplicates and mistyped amounts while you still remember them.

Open it with **Reconcile** above the journal table, or press <kbd>g</kbd> <kbd>c</kbd>. In a narrow window it is in the **Review** menu.

## 1. Pick the account

The page lists your bank and card accounts, with the ones that need attention first. Each shows the last day it was reconciled, how many entries are waiting, and its balance now. When [bank sync](../imports/bank-sync.md) is set up, it also shows what the bank last said, marked "from bank sync".

Banks are the accounts whose [type](../settings/accounts.md) is Cash, and cards are your short-term liabilities. **Show all** (<kbd>a</kbd>) adds the rest of your assets and liabilities, such as a loan.

## 2. Say what the statement says

Enter the date the statement ends and the balance on it, then press <kbd>Enter</kbd>.

A date that hasn't come yet is refused. With a mistyped year, everything until then would count as reconciled.

For a card or a loan, enter what you owe as a positive number, as the statement prints it. Ledgeline shows payments and charges the same way round as the statement.

If bank sync knows a recent balance, the page offers it with **Use it**. It is the bank's figure for that day and not a statement, so check it against the paper first.

### The first time

An account with years of entries doesn't need years of ticking. If the entries you've already marked cleared come to a sensible total, the page offers it: "The entries you have marked cleared through November 30 come to $2,310.45. Is that what the statement says?" **Yes, start from there** reconciles them all in one step. If the statement says something else, type its balance and tick from there.

Entries from long before the statement are folded into one line. They never stop you from finishing. Books you [imported from Quicken](../imports/qif.md#reconciled-entries) or another app start where that app left off.

## 3. Tick what's on the statement

Work down the statement. Press <kbd>Space</kbd> to tick the entry under the cursor and move to the next one, or click it.

- <kbd>Shift</kbd>+<kbd>Space</kbd> ticks every entry from the top down to the cursor.
- <kbd>Shift</kbd>+<kbd>A</kbd> ticks everything shown, or unticks it.
- <kbd>/</kbd> finds an entry by payee or amount. Type `42.10` and press <kbd>Enter</kbd> to tick it, then type the next amount.
- **Tick the 23 that came from your bank** ticks every entry a bank feed brought in.

The bar at the top shows what's ticked, what the statement says and the difference between them. Leave an entry unticked when it isn't on the statement, such as a check nobody has cashed. It waits for the next one.

Is something on the statement but not in your books? **Add missing** (<kbd>n</kbd>) opens a new entry with the account and date filled in, and ticks it once you save.

Entries dated just after the statement are listed at the end, because banks and people don't always agree on the day. **Date it** (<kbd>d</kbd>) moves one onto the statement's last day.

You can stop at any time. The date, the balance and your ticks are kept on this device, even if you quit or the journal changes meanwhile. If an entry you had ticked is changed or deleted outside Ledgeline, the page says which one and keeps the rest. Doing an older statement again keeps its own ticks, so the one you were in the middle of is still there afterwards.

## 4. If it doesn't match

When the difference isn't zero, click **Help me find it** or press <kbd>f</kbd>. Ledgeline looks for things that would explain exactly that amount:

- an entry you missed, or ticked by mistake;
- an entry dated just after the statement;
- the same entry twice;
- money in entered as money out, or in the wrong account;
- two digits swapped, or a decimal point in the wrong place;
- two or three entries that add up to it;
- a slip in the balance or date you typed.

Each comes with a button that puts it right, and a number key that does the same. These are possibilities and not answers, so check each against the statement. If there were too many entries to search in time, the page says the list may not be complete. Tick what you're sure of and it looks again.

### Writing the difference off

Some differences aren't worth the time. **Add an adjustment…** (<kbd>a</kbd>) adds one entry for exactly the difference, dated the statement's last day and named "Balance adjustment". It is ticked for you, the difference is then zero, and you can finish. **Undo**, or <kbd>z</kbd>, takes it out again.

The entry goes against the account your last adjustment used, or `equity:balance adjustments` the first time. You can type another. An equity account keeps the amount out of your income and spending, and an expense or income account counts it there.

```journal
2026-10-31 * Balance adjustment
    assets:bank:checking        $-12.34
    equity:balance adjustments  $12.34
```

If you tick or untick something afterwards, the entry stays as it is and the difference shows again. Delete the entry if you find the real cause. Ledgeline won't add one that would make a balance assertion elsewhere in your journal fail, and says which.

## 5. Finish

**Finish** (<kbd>Cmd</kbd>+<kbd>Enter</kbd>, or <kbd>Ctrl</kbd>+<kbd>Enter</kbd> on Linux and Windows) turns on when the difference is zero. The page then offers the next account that needs you. **Undo**, or <kbd>z</kbd>, takes the whole thing back.

To redo the last statement later, open the account and choose **Do it again**. **Take it back** forgets that it was reconciled. Both work on the newest statement only, so take back later ones first.

## What Ledgeline writes

Reconciling writes plain hledger. The ticked entries are marked cleared (`*`), and one entry records the statement:

```journal
2026-10-31 * Statement balance  ; assert:, reconciled:2026-10-31, statement:3315.80
    assets:bank:checking    $0.00  = $2165.80
```

`statement:` is the balance on the statement. The [balance assertion](../accounting/reconciliation-and-closing.md#balance-assertions-recording-a-reconciled-balance-in-hledger) after it is what the whole account held that day, which here includes $1,150 of checks that hadn't cleared. Each of those is tagged `outstanding:` with the statement's date. When one arrives on a later statement, the tag becomes `reconciled:` with that date. On a transfer between two of your accounts, only the line of the account you reconciled is marked cleared, because the other one has its own statement.

If you use the cleared mark for something else, turn off **When I finish reconciling, mark entries cleared** in Settings → Journal. The statement is recorded either way.

An import that [checks the statement balance](../imports/new-transactions.md#check-the-statement-balance) can record the statement too. It writes the same entry and the same tags, but marks nothing cleared.

A statement you haven't finished is kept in a small file beside your journal, `.ledgeline-reconcile-` and the device's name, with the extension `.toml`. Ledgeline deletes it when you finish.

## Changing something already reconciled

In the journal, a reconciled entry has a tick in a green circle. You can still change its description, category, note or tags, and nothing asks.

If you change its amount, date or account, delete it, or add an entry to a period that's already reconciled, Ledgeline asks before saving, because the statement would stop adding up. It also asks when you change the `statement:` tag on the entry that recorded the statement, because that is the balance the rest is checked against:

- **No, it wasn't on that statement** saves the change and corrects the record. The entry waits for the next statement. It's offered when the statement still adds up that way, such as for an entry you're adding.
- **Yes, check March again** saves the change and opens that statement so you can go through it again.
- **Save it anyway** appears when neither of those can be done, for example when a later statement was reconciled too. The statement stops matching, hledger may refuse the journal, and [Problems](problems.md#reconciled-period-changed) lists it until you put it right.
- **Don't save**, or **Don't delete**, leaves everything as it was.

An import never asks about new entries. One dated in a reconciled period wasn't on that statement, so Ledgeline tags it `outstanding:`, corrects the balance recorded for that day, and the entry waits for the next statement. The import names each statement it did that to. If the statement didn't match and the new entries are exactly what it was missing, they go on it instead and aren't tagged. If it still doesn't match, it stays off by the same amount, and [a recorded balance that was already wrong](../imports/new-transactions.md#write-the-changes) isn't changed. If you know it is a duplicate, delete it. An import that changes an entry on a statement you reconciled does ask first. From a terminal, [`ledgeline import`](../cli/ledgeline.md#import) refuses that unless you give `--into-reconciled`.

Ledgeline can't ask when the change comes from a text editor. The account is then marked **Changed since**, and Problems reports it. Open the account to see how far off it is and which entry probably did it. From there you can say that it wasn't on that statement, delete it as a duplicate, or reopen the statement. When the first two make the statement match again, Ledgeline corrects the balance recorded for that day too.

## Reconciling and reviewing

They answer different questions. [Reviewing](review.md) asks what an entry was for. Reconciling asks whether it really happened, for that amount. An entry you've reconciled isn't offered for review, unless it still has no category.

## Read-only books

When the journal can't be edited, you can still tick entries against a statement and see whether they add up. Nothing is written, and the ticks are gone when you leave.

## Related pages

- [Keyboard shortcuts](keyboard.md#reconcile)
- [Problems](problems.md#reconciled-period-changed)
- [Reconciliation, opening balances and closing the year](../accounting/reconciliation-and-closing.md)
- [Bank sync](../imports/bank-sync.md)
