---
title: Exporting the journal
description: "Download the filtered journal as an Excel workbook laid out like QuickBooks Online's Journal report, or as a plain hledger journal."
order: 40
tags: [journal, export, quickbooks, hledger]
---

# Exporting the journal

The **Export** menu in the journal's totals footer saves the transactions you are looking at in one of two formats:

- **Excel workbook (.xlsx)**, laid out like QuickBooks Online's Journal report, so an accountant can read it without learning hledger.
- **hledger journal (.journal)**, a plain text journal that hledger, Ledgeline and any other plain-text accounting tool can read. See [As an hledger journal](#as-an-hledger-journal).

![The journal's totals footer with an arrow pointing at the Export menu](images/export-button.png)

In the iOS and iPadOS app both formats are in the page's menu, as **Export to Excel** and **Export as hledger journal**, and the file goes to the share sheet.

## What gets exported

The export contains exactly what the table shows. The date range, account and search [filters](filtering.md) all apply. A [report's filter](../reports/filtering.md#from-a-figure-to-the-journal) does too, and the file says so in its name and at its top. To export everything, choose **All time** and clear the other filters first. The menu is hidden when no transactions match.

Each transaction is exported whole. An account filter picks which transactions go in, but every posting of a chosen transaction is written, so each group still balances.

Transactions are written oldest first, the way a journal reads. The table shows them newest first.

## Saving the file

The suggested file name follows the date range: `journal-2026-01-01-to-2026-03-31.xlsx` for a range, or `journal-all-dates.xlsx` for all time. An hledger journal gets the same name ending in `.journal`. In the desktop app a save dialog asks where to put it. If you run Ledgeline in a browser, the browser's download settings decide.

## The Excel layout

The first three rows are a title band: the journal's name, the word "Journal", and the date range. With a running balance pinned, the date line also names the pinned account and commodity. Row 5 holds the column headers, and it stays frozen while you scroll.

Each transaction is a group of rows:

1. A marker row with the transaction's marker alone in the first column. See [The transaction marker](#the-transaction-marker).
2. One row per posting.
3. A `Total for` row with the group's debit and credit totals.

A `TOTAL` row with the grand totals closes the sheet, followed by a line saying when Ledgeline generated it.

### Columns

| Column | Contents |
| --- | --- |
| (unlabelled) | The group markers: each transaction's marker, `Total for` and `TOTAL`. |
| Transaction date | The posting's date, which is the transaction date unless the posting has its own. |
| Transaction type | Always `Journal Entry`. |
| Num | The transaction's code, if it has one. |
| Name | The transaction description. |
| Description | The posting's comment, or the transaction's comment when the posting has none. |
| Account Name | The hledger account. Virtual postings keep their `(account)` or `[account]` form. |
| Debit | Positive amounts. |
| Credit | Negative amounts, shown without the minus sign. |
| Change, Balance | Only with a [running balance](running-balances.md) pinned: the pinned account's change and balance, on each `Total for` row. |
| Quantity | Only when some posting has a cost. See below. |
| Item class, Customer full name, Vendor | Only when some exported transaction has a `class:`, `customer:` or `vendor:` tag. |

Debits and credits follow hledger's signs, so you don't need account types for them to come out right. A posting with more than one commodity gets one row per commodity.

### The transaction marker

The first column names each transaction, the way QuickBooks puts its own transaction number there. Ledgeline uses:

- **The transaction's `id:` tag**, when it has exactly one and no other exported transaction has the same one. Transactions get an `id:` from a [bank sync](../imports/bank-sync.md), an [import](../imports/index.md) whose rules add one, the [QuickBooks import](../imports/quickbooks.md) (the QuickBooks transaction number), or from you, typed into the transaction's comment as `; id: INV-1042`.
- **Otherwise, the transaction's number in the journal**: 1 for the first transaction hledger reads, 2 for the next, and so on through every included file. It is the same number `hledger print` and `hledger reg` call `txnidx`.

An `id:` is preferred because it stays with the transaction. The number is only a position, and it changes when a transaction is added earlier in the journal, so the same transaction can have a different number in next month's export. A transaction with two `id:` tags (a bank sync can add a second), or an `id:` that two exported transactions share, gets its number instead, because neither id names one transaction. If an `id:` happens to equal another transaction's number, the one with the `id:` also gets its own number, so no two groups ever share a marker.

This matters when the file comes back. The QuickBooks import reads the marker into the imported transaction's `id:` tag, and recognises a transaction it has already imported by that tag. Import a workbook exported from your books into those same books, and every transaction that had an `id:` is found as already there rather than added twice. Transactions marked by their number have no such link: their numbers may have moved, and could even match an unrelated `id:`, so check those before you commit an import of your own export.

### Costs and other commodities

A posting with a cost is written at its cost. Buying `10 AAPL @ $150.00` debits the brokerage `$1,500.00` and credits the bank `$1,500.00`, so the group balances the way an accountant expects. The Quantity column keeps the original `10 AAPL @ $150.00` text.

Amounts are rounded to the precision each commodity displays with, and totals are summed from those rounded amounts. A `Total for` row with a single commodity is a live `SUM` formula over the rows above it, as in QuickBooks, so it re-totals if someone edits a cell. A total that mixes commodities is written as text, such as `1,500.00 $, 10 AAPL`.

### Tags as QuickBooks columns

The three dimension columns come from hledger tags, read from the posting first and then from the transaction. These are the same tags the [QuickBooks import](../imports/quickbooks.md) writes, so a journal imported from QuickBooks exports with its classes, customers and vendors in place.

## As an hledger journal

Choose **hledger journal (.journal)** for a text file `hledger -f` reads as the same books: the same transactions, accounts and balances. It suits handing your books to someone who uses hledger or Ledger, keeping a copy of one year, or starting a new journal from part of an old one.

The file starts with a comment saying when it was exported, how many transactions it holds, and which filters were in force. Then come the directives it needs to be read on its own, then the transactions, oldest first.

- **Names are canonical.** Accounts are written with their full names, after any `alias` and `apply account`, and commodities by their main symbol. The file needs none of those directives, so it reads the same wherever you put it.
- **Commodity and account directives come along.** Every commodity the transactions use gets a `commodity` directive, so `1.000,00 EUR` can't be misread, and a journal that declares `decimal-mark ,` keeps it. Every declared account the transactions post to, or sit under, keeps its `account` directive with its tags, so account types survive.
- **Amounts left out stay out.** A posting you wrote without an amount is exported without one, and hledger works it out again.
- **Generated postings are left out.** Postings that `=` [automatic posting](automatic-postings.md) rules add aren't written, and nor are the rules. Postings that hledger's lot tracking adds are left out too, and hledger adds them again when it reads the file. Use `--auto` on the original journal if you need the rule postings.
- **Balance assertions are kept only in a full export.** A filtered export is missing the transactions an assertion counts, so its assertions would fail. They are left out, and a balance assignment (`= $2,250.00` with no amount) is written with the amount it worked out instead.
- **Not exported:** price (`P`) directives, periodic (`~`) transactions, and comment lines that sit between transactions. Comments and tags on a transaction or posting are kept.

Each transaction is written the way Ledgeline's editor writes one, so the spacing may differ from your own files.

## Related pages

- [Filtering the journal](filtering.md)
- [Importing from QuickBooks](../imports/quickbooks.md)
- [Reports](../reports/index.md), each of which has its own export
