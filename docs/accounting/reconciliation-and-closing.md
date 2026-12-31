---
title: Reconciliation, opening balances and closing the year
description: "Reconciling bank and credit card accounts against statements with balance assertions and cleared status, entering opening balances, closed periods, and closing the year: retained earnings and hledger close."
order: 50
tags: [accounting, reconciliation]
---

# Reconciliation, opening balances and closing the year

General educational material, not professional advice. See [Not professional advice](index.md#not-professional-advice).

## Reconciling bank and credit card accounts

**Reconciliation** is checking that your books agree with an outside record, usually a bank or card statement. If the statement says the account held $4,210.55 on March 31 and your books say something else, one of you is missing a transaction, has one twice, or has an amount wrong. The mistake is usually in your books, not the bank's.

Reconcile every account that has a statement: bank, credit card, loan, brokerage. Most people reconcile monthly, because one month is quick to check and a year of unreconciled entries is not.

The steps:

1. Take the statement's ending balance and date.
2. Compare each statement line with your entries for that account and period.
3. Add what's missing, remove duplicates, fix wrong amounts and dates.
4. Confirm your balance on the statement date equals the statement's.
5. Record that you did it, so you never re-check the same period.

Ledgeline's [Reconcile](../journal/reconciling.md) page takes you through these. You tick what's on the statement, it helps find what doesn't agree, and it records the result as described next.

## Balance assertions (recording a reconciled balance in hledger)

hledger records step 5 as a **balance assertion**. An `=` after a posting amount states what the account's balance must be after that posting. If it isn't, hledger reports an error and won't load the journal until you fix it.

```journal
2026-03-01 Opening balance
    assets:bank:checking            $4,000.00
    equity:opening balances

2026-03-14 Client payment
    assets:bank:checking            $1,500.00
    revenue:consulting

2026-03-28 Software subscription
    expenses:software                 $129.45
    assets:bank:checking

2026-03-31 Monthly fee
    expenses:bank fees                 $10.00
    assets:bank:checking              $-10.00 = $5,360.55
```

The last line says "after this fee, checking holds $5,360.55, as on the March statement". Any later edit that changes March's checking total breaks the assertion, so hledger flags any change to a month you have reconciled.

The Reconcile page, and an import that [checks a statement balance](../imports/new-transactions.md#check-the-statement-balance), write the assertion as an entry of its own named `Statement balance`. It also keeps the statement's own figure, because a check nobody has cashed is in your books and not on the statement. See [What Ledgeline writes](../journal/reconciling.md#what-ledgeline-writes).

In Ledgeline, [running balances](../journal/running-balances.md) show each assertion as passing or failing next to the balance, and [narrow to the gap](../journal/running-balances.md#narrow-to-the-gap) jumps to the date range where a failing assertion went wrong.

When you import books from Quicken, Banktivity, YNAB or GnuCash, Ledgeline records what they say is reconciled this way, with a tag on the entries that weren't. See [Reconciled entries](../imports/qif.md#reconciled-entries).

## Cleared and pending status

hledger also lets you mark each transaction's status: `*` for **cleared** (it appears on the statement) and `!` for **pending** (you've entered it but the bank hasn't processed it yet, such as an uncashed check). Many people mark entries cleared as they tick them off a statement.

```journal
2026-03-28 * Software subscription
    expenses:software                 $129.45
    assets:bank:checking

2026-03-30 ! Check 1007 to landlord
    expenses:rent                   $1,200.00
    assets:bank:checking
```

`hledger balance -C assets:bank:checking` then shows the cleared balance, which should equal the statement. The Journal tab lets you click a row's status icon, or press <kbd>s</kbd>, to cycle it. The [Reconcile](../journal/reconciling.md) page marks the entries you tick cleared when you finish. [Reviewing transactions](../journal/review.md) is a separate pass for categorizing imported entries.

## Opening balances (starting your books mid-stream)

Few people start their books on the day they open their first bank account. You start on some date with accounts that already hold money and debts already owed. An **opening balances** transaction sets each account's starting balance, with the difference going to equity.

```journal
2026-01-01 Opening balances
    assets:bank:checking            $5,240.00
    assets:bank:savings            $12,000.00
    liabilities:credit card          $-830.00
    liabilities:car loan          $-9,400.00
    equity:opening balances
```

The equity line comes out at `$-7,010`, which is your net worth on that date, equal to what you own minus what you owe. Take the figures from statements dated just before your start date. For an investment account, enter the holdings with their cost (see [Investments](investments.md)).

Ledgeline's [New ledger](../new-ledger.md) wizard and [bank sync](../imports/bank-sync.md) can write opening balances for you.

## Year-end close (closing the books)

At the end of a business's financial year, accountants **close the books**. They finish the adjusting entries, reconcile everything, produce the year's statements, and then reset the income statement so the new year starts from zero. The year's profit or loss moves into equity as **retained earnings**.

The reset is optional in hledger. Reports take a date range, so a 2027 income statement already ignores 2026 without any closing entry. People close for other reasons:

- Their accountant or tax return expects retained earnings as a figure in the books.
- They start a new journal file each year and need the balances carried over.
- They want a clear marker that the year is final.

## Closing a month or quarter: closed periods

Many businesses close each month or quarter as well as the year. Closing a period means declaring its figures final, usually once its accounts are reconciled and its statements sent. Nothing is posted. Accounting software records it as a date, often called a lock date, and Ledgeline calls it the **closed-through** date.

Set it with **Close books through…** in [Settings → Books](../settings/settings-files.md#books). Ledgeline asks first, then writes `closed-through` under `[books]` in the ledger's `ledgeline.toml`, creating the file if there isn't one. **Reopen…** removes it.

On or before that date:

- [Revenue and expense recognition](../journal/accrual-recognition.md#closed-periods) posts nothing. An entry that fell due there and was never posted becomes one adjustment dated today, and a changed schedule leaves the entries there as they are.
- [Ledgeline Invoicer](../invoicer/booking.md) won't send, re-book or void an invoice dated in the closed period.
- [Problems](../journal/problems.md#due-in-a-closed-period) lists recognition entries that fell due there and were never posted.

Closing a period doesn't hide its Problems findings. To stop seeing warnings about old entries, set the separate [Ignore problems through](../journal/problems.md#everything-before-a-date) date in the Problems drawer, where **Use closing date** copies the closed-through date in one click.

A closed period doesn't lock the journal. You can still edit or delete a transaction dated in it, in the Journal or in a text editor. Ledgeline asks before a change to a month you reconciled against a statement, and one made elsewhere shows up in Problems as [Reconciled period changed](../journal/problems.md#reconciled-period-changed). To catch a change to any other month, put a [balance assertion](#balance-assertions-recording-a-reconciled-balance-in-hledger) on its last day.

Settings → Books appears only when the [recognition helpers](../journal/accrual-recognition.md#when-the-helpers-appear) are on. On other books you can add `closed-through` to `ledgeline.toml` by hand, and the invoicer still honours it.

A closed-through date and hledger's closing entries, described below, are separate. Closing the books through 2026-12-31 writes no transaction, and `hledger close` doesn't set closed-through. At year end you may want both.

## Retained earnings (where profit goes at year end)

**Retained earnings** are the profits a business has kept rather than paid out to its owners, added up over its whole life. Each year's net income (revenue minus expenses) is added to it, and owner draws or dividends come out of it.

Ledgeline's [balance sheet](../reports/balance-sheet.md#the-equity-box) shows a computed retained earnings line even if you never close the year. It is all revenue minus all expenses up to the report date. That keeps assets equal to liabilities plus equity.

## Closing the year with hledger close --retain

`hledger close --retain` prints a transaction that moves every revenue and expense balance into `equity:retained earnings` (or an account you name with `--close-acct`). Give it the day after the year ends, and it dates the transaction on the last day of the year. Check the output, then add it to your journal.

```sh
hledger close --retain -e 2027-01-01
```

Here is a small business's year, followed by the transaction the command printed for it:

```journal
2026-01-01 Opening balances
    assets:bank:checking          $10,000.00
    equity:opening balances

2026-03-01 Consulting income
    assets:bank:checking          $62,000.00
    revenue:consulting

2026-04-01 Rent for the year
    expenses:rent                 $14,400.00
    assets:bank:checking

2026-05-01 Software for the year
    expenses:software              $1,548.00
    assets:bank:checking

2026-12-31 retain earnings  ; retain:
    expenses:rent                $-14,400.00 = $0.00
    expenses:software             $-1,548.00 = $0.00
    revenue:consulting            $62,000.00 = $0.00
    equity:retained earnings
```

The `= $0.00` assertions confirm each account is empty afterwards, and the blank amount works out to `$-46,052.00`, the year's profit. From then on the year's revenue and expenses read zero as of year end, and the profit is in equity.

Because the closing entry falls inside the year, it cancels the year's figures in any 2026 report. Leave it out with the `retain:` tag hledger puts on it, as in `hledger incomestatement -p 2026 not:tag:retain`.

Ledgeline's income statement counts the `retain:` entry like any other and can't leave it out, so in Ledgeline a period that includes the closing date shows the year's revenue and expenses as zero. Ledgeline's balance sheet already shows retained earnings without a closing entry, so add one only if someone outside Ledgeline needs the figure in the journal.

## Carrying balances to a new file with hledger close --clopen

If you keep one journal file per year, `hledger close --clopen` prints two transactions, one closing the asset and liability balances at the end of the old year, and one reopening them on the first day of the new year. Put the closing transaction at the end of the old file and the opening one at the start of the new file. hledger 2.0 and 1.52 also accept `--migrate` for this.

Ledgeline follows `include` directives, so one main file that includes each year's file is a common setup. If both halves of a pair are in files Ledgeline loads, it counts both, as hledger does. They cancel out on every other day, but balances on the closing date read zero, and that month and the next show the whole balance leaving and coming back, in the cash flow statement and the running balances among others. To hide them in the journal, search for `not:tag:clopen`. Ledgeline's reports have no such filter, so if you load every year anyway, a single growing journal works as well and needs no `--clopen`.
