---
title: Home
description: "The Ledgeline Invoicer home page: drafts, what is outstanding and what was paid recently, the aging of what you are owed, recently updated invoices, days sales outstanding, average days to pay, and the settings that change them."
order: 40
tags: [invoicer]
---

# Home

Home is the app's first page. It answers three questions: what is waiting to be sent, what you are owed, and what came in recently. Every figure on it is a link to the invoices behind it.

What you are owed comes from your books, the same figures Ledgeline shows. In accrual books that means every receivable still open, including ones booked without an invoice file, such as an opening balance or an import from another app. In cash books it means sent invoices less the payments applied to them.

Every figure is as of the end of today. An invoice dated after today isn't owed yet: it isn't in the outstanding figure, the aging, DSO, a customer's balance or the open and overdue lists, and it counts from its own date. You can still find it in the invoice list under **Sent**. A payment dated after today hasn't been received yet, so it doesn't settle anything or count as a credit until its date.

Your books don't need `match:` links for these figures to be right. A payment pays the invoice it links to, else the invoice number it names, else the customer's oldest open invoice. The Matching payments without a link [setting](settings.md#payments) changes that; [Matching payments to invoices](../journal/invoice-matching.md) explains the three ways.

## Getting paid

The top row has three cards, one for each step money goes through:

| Card        | Shows                                                                 | Opens                                          |
|-------------|-----------------------------------------------------------------------|------------------------------------------------|
| Drafts      | The total of your drafts, how many, and the date of the oldest.       | the invoice list, drafts only                  |
| Outstanding | Everything still owed, how many items, and how much of it is overdue. | the invoice list, open invoices only           |
| Paid        | Money received in the period, and how many invoices it paid into.     | the invoice list, invoices paid in that period |

The **Paid in the** menu picks the period: the last 7, 30, 90 or 365 days, plus the number of days in your Paid window [setting](settings.md#dashboard) if it is another. The period ends today and counts both ends, so the last 30 days on 22 November starts on 24 October. Your choice is kept in the page's address, so Back returns to the previous one.

"Paid" counts money received, on the day it was received:

- In accrual books, every payment linked to a receivable, including receivables with no invoice file. Those are counted separately and noted under the card.
- In cash books, the payments applied to invoices, before any fee booked separately. A $2,910 payout with a $90 card fee counts as $3,000.
- A partial payment counts its invoice, which is still open.
- Credits, write-offs and voids are not money received.

## Outstanding

The outstanding panel draws what you are owed as one bar on a scale: the overdue part in red, the part not yet due in yellow. The scale runs to the total, or to at least 10,000 in your currency, so a small balance looks small. Hover over a part of the bar, or Tab to it, to see its amount, its count and its share. <kbd>Esc</kbd> hides the tooltip.

The large figure beside the bar is the total outstanding. Next to it, the aging list breaks the total down by how late it is:

| Row     | Holds                          |
|---------|--------------------------------|
| Current | not yet due                    |
| 1–30    | 1 to 30 days past the due date |
| 31–60   | 31 to 60 days past due         |
| 61–90   | 61 to 90 days past due         |
| 91+     | 91 days or more past due       |

Each row opens the invoices in it. The Aging ranges [setting](settings.md#dashboard) changes the ranges.

### Adding up to the receivable balance

Payments that pay no invoice (a prepayment, an overpayment, a payment whose customer has nothing open) are unapplied credits. A refund uses up the customer's credit first; with none left, it reopens the invoice it refunds, so that invoice is owed again rather than a new one appearing. See [Refunds](../journal/invoice-matching.md#refunds). They aren't taken off any one invoice, so when there are some, a line under the panel shows how the figures add up:

> Outstanding $22,850.00 · unapplied credits −$4,470.00 · receivable balance $18,380.00

The receivable balance is your receivable account's balance today, the figure Ledgeline's balance sheet shows. A receivable posting that isn't a whole invoice or payment (a journal adjustment, say) is shown as **not itemised**, so the line still adds up. When some invoices were settled by invoice number or oldest first rather than by a link, a note says how many.

### Items not in the invoice list

If some of what is owed was booked without an invoice file in these books, a line under the panel says how much and how many items. The invoice list shows invoice files only, so those items count on Home but don't appear in the list. Click the line, or press <kbd>Enter</kbd> on it, to read why and how to see them: Ledgeline's journal, or `hledger register` on the receivable account.

Every figure links to the invoices behind it in its own currency. A figure whose items are all booked without a file (an aging row, a part of the bar, the oldest overdue) opens that explanation instead of an empty list.

With more than one currency, each gets its own panel, and the invoice list opened from it shows that currency only, with a chip to remove the filter.

## Recently updated

This section shows six cards for the invoices that changed most recently, newest first. Each card shows the number, the customer, what happened last and when ("Paid 2026-11-05"), the amount, and a coloured band with the status in words: paid, open, partly paid, overdue, draft or void. A void invoice's amount is struck through.

"What happened last" is the latest of: the invoice's date, the last time its file was saved, the day it was sent, the last payment, and the day it was voided. Nothing after today counts.

## The tiles

| Tile                | Shows                                                                                                                                                                             |
|---------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Oldest overdue      | How many days the oldest overdue item is past due, with its number, customer, amount and due date. It opens that invoice, or the explanation above when it has no file.          |
| DSO                 | Days sales outstanding: what is owed today divided by what you billed over the last 90 days, times 90. Voids count in neither. The `dso-days` setting changes the 90.             |
| Average days to pay | The average number of days from an invoice's date to the payment that completed it, over every invoice ever paid in full. Voids are left out.                                     |
| Recognition due     | Shown when your books have a recognition schedule: how many scheduled revenue and expense entries are due through today, and how many more fall in a closed period.               |

The recognition count is the one Ledgeline shows under **Journal → Recognition**: every entry dated on or before today that isn't posted yet and isn't in a closed period, for customers and vendors alike, so the two apps always agree. An entry falls due on its own date, the first day of the period it covers, not at the period's end.

**Open in Ledgeline** on the recognition tile opens these books in Ledgeline, where **Journal → Recognition** posts the entries. The button needs Ledgeline installed and the desktop app. In a browser (`--server`) the tile tells you where to go instead. See [Revenue and expense recognition](../journal/accrual-recognition.md).

## Time

If you [track time](../time/index.md), a row of three tiles appears under the receivables. It isn't there until time tracking is set up and some time is recorded, so books that don't track time never show it.

| Tile               | Shows                                                                                                                                                                                                                  | Opens                                             |
|--------------------|------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|---------------------------------------------------|
| Hours this week    | Everyone's hours from Monday through Sunday, and the change from last week up to the same weekday. On a Thursday it compares with last Monday to Thursday.                                                             | the time Overview on This week                    |
| Billable this week | The share of this week's hours on billable accounts, the hours behind it, and the change from last week in percentage points.                                                                                          | the time Overview on This week, split by billable |
| Unbilled           | Billable time for a customer that isn't on an invoice yet, as money at each account's item rate, with the hours and how many customers. It says when some time has no rate, or when billable time has no customer yet. | Entries, unbilled time only                       |

**Bill…** on the Unbilled tile opens the page that bills it, customer by customer. See [Billing time](../time/billing.md). With nothing unbilled the tile says *Nothing to bill*.

The row loads separately, so the rest of the page doesn't wait for it, and it updates when a time file changes.

## Settings

Change these in **Settings → These books → Dashboard**, then Save. See [Settings](settings.md#dashboard). They are kept under `[invoicer]` in the books' `ledgeline.toml`:

| Setting            | Default        | Changes                                                                                                                                                                 |
|--------------------|----------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `aging-buckets`    | `[30, 60, 90]` | The aging ranges. Each number is the last day of a range after Current. `[15, 45]` gives Current, 1–15, 16–45 and 46+. One to eight numbers, each larger than the last. |
| `dso-days`         | `90`           | The number of days DSO looks back over.                                                                                                                                 |
| `paid-window-days` | `30`           | The period the Paid card starts on, 1 to 3660 days. It is also added to the menu's choices.                                                                             |

```toml
[invoicer]
aging-buckets = [15, 30, 60]
dso-days = 30
paid-window-days = 90
```

The aging ranges apply to Home only. `ledgeline-invoicer receivables` and Ledgeline keep the fixed ranges in the table above.

## Keys

| Keys                                                     | Does                                                             |
|----------------------------------------------------------|------------------------------------------------------------------|
| <kbd>1</kbd> <kbd>2</kbd> <kbd>3</kbd>                   | Open Drafts, Outstanding, Paid                                   |
| <kbd>w</kbd> / <kbd>W</kbd>                              | A longer / shorter paid period                                   |
| <kbd>j</kbd> / <kbd>k</kbd>, <kbd>↓</kbd> / <kbd>↑</kbd> | Next / previous recently updated card; <kbd>Enter</kbd> opens it |

All the shortcuts are on [Keyboard shortcuts](keyboard.md).

## The same figures from the command line

`ledgeline-invoicer receivables --aging` prints the open items, the aging, DSO and average days to pay. Add `--json` for a script. See [Command line](cli.md#receivables).
