---
title: Invoice matching
description: "Link each invoice or bill to the payment that settled it, or let payments match by invoice number and oldest first: the three matching choices, proposals by invoice number, customer and amount, fees on short payments, payments made before the bill, Link all, and finding open invoices with hledger."
order: 19
tags: [journal, account-tags, accrual]
---

# Invoice matching

On accrual books an invoice and its payment are two transactions. The invoice debits accounts receivable, and the payment credits it when the money arrives. Bills work the same way through accounts payable. Until the two are paired, you can't tell from the books which invoices are still open.

Ledgeline proposes the pairs and links them with the same `match:` tag [transfer matching](transfer-matching.md) uses, with accounts receivable and accounts payable acting as the clearing accounts. Both transactions stay as they are. A link adds one tag to each side's receivable (or payable) posting.

Invoice matching appears when the [recognition helpers](accrual-recognition.md#when-the-helpers-appear) do, which is when an account is a receivable or payable, by `kpi: receivable` or `kpi: payable` or by its name.

## Links are optional

You don't have to link anything for your receivables to read correctly. Books imported from QuickBooks or another app have no `match:` tags, and many people never add them. Ledgeline Invoicer, Ledgeline Reporter's aging, and the receivable figures they show all decide which invoice a payment pays with one shared setting, **Match payments by** (in the Invoicer, **Matching payments without a link**):

| Choice                                       | Key value     | A payment pays                                                                                                         |
|----------------------------------------------|---------------|------------------------------------------------------------------------------------------------------------------------|
| Link, then invoice number, then oldest first | `invoice-tag` | the invoice it links to; else the invoice its `invoice:` tag names; else its customer's oldest open invoice. The default. |
| Links only                                   | `links`       | only the invoice it links to. A payment without a link is an unapplied credit.                                         |
| Oldest first                                 | `fifo`        | its customer's oldest open invoice, always. Links and invoice numbers are ignored.                                     |

The customer is the `customer:` tag on the payment, else its payee (the description, up to any `|`). A payment that pays more than its invoice leaves the rest as an unapplied credit, which the next invoice for that customer uses up. Credit notes reduce what a customer owes; they are never counted as owed themselves.

### Refunds

A refund is a receivable debit whose other side pays money out of a cash account (one declared `type: C`, or that hledger reads as cash), with no revenue in the transaction. It is never a new invoice, even when it carries an `invoice:` tag:

1. It uses up the customer's unapplied credit, as it stood on the refund's date. Payments, invoices and refunds are applied in date order, so an overpayment refunded in February isn't handed to an invoice sent in March first.
2. If no credit covers it, it hands back money already paid on an invoice: the one its `invoice:` tag names, else the customer's invoice paid most recently. That much of the invoice is owed again from the refund's date, and the invoice's `paid:` mirror in the Invoicer shows what was paid and kept.
3. Only what is left after both is owed back on its own, as an item with no invoice number.

A refund's `invoice:` tag is never read as a second booking of that invoice.

Whatever the choice, what is owed less the unapplied credits is the receivable account's balance, so the figures always agree with Ledgeline's balance sheet. With *Links only* on books that have no links, every invoice looks open and every payment looks like a credit. The two cancel, but the open invoices are wrong, which is why it isn't the default.

Where a payment was matched without a link, the Invoicer says so: each payment in an invoice's Books panel is marked *by invoice number* or *oldest first*, and Home counts the invoices settled each way.

A link always wins, so linking is still how you settle the unusual cases: a payment for an older invoice than the oldest, or one invoice paid by a customer other than the one billed. The proposals on this page don't change with the setting.

The setting is under **Settings → Books → Invoice matching** here, and in the Invoicer under **Settings → These books → Payments**. See [The matching settings](#the-matching-settings).

## Where to find it

- The **Invoices** page in the main navigation.
- The **Invoices** tab of the Recognition overlay on the Journal (<kbd>a</kbd>).

Both show the same list.

## Invoice matching and Ledgeline Invoicer

This page doesn't write invoices. It works with the invoices and bills already in your journal. [Ledgeline Invoicer](../invoicer/index.md) is the separate app that writes them: customers, drafts, PDFs from your templates, and billing tracked time. On accrual books, each invoice you send from the Invoicer is booked into the journal, and then it shows up here to match.

**Open Ledgeline Invoicer** at the top of the Invoices page opens the books you have open in the Invoicer. It needs the Invoicer installed. On a Mac, Windows or Linux it needs the desktop app; on iPhone and iPad it needs the Invoicer app, and the books added as a folder. In a browser (`--server`) the button isn't shown, and the page links to the Invoicer's documentation instead.

![The Invoices page: Tailspin Invoice 2001 paired with a payment $30 short, with the fee account; Wingtip Invoice 2002 paired with its payment, exact and clear; the Gusto payroll bill, paid 3 days before it; the open invoices and payments below](images/invoice-matching.png)

## How pairs are proposed

An invoice is a debit to accounts receivable (or a credit to accounts payable) with no `match:` tag. A payment is the opposite posting on the same account, in a transaction with a cash leg, also with no `match:` tag. Each must be a real posting with one amount and no cost.

Ledgeline pairs an invoice with a payment on the same account and in the same commodity, one to one, and ranks the candidates by:

1. **Invoice number.** The same `invoice:` tag on both, or the payment's description containing the invoice number as a whole word.
2. **Customer or vendor.** The same `customer:` (or `vendor:`) on both. When a payment has no tag, the customer that earlier matched payments from the same payee belonged to.
3. **Amount.** An exact amount first, then a payment short of the invoice by no more than the fee tolerance (3% by default). A payment larger than its invoice is shown, but it can't be linked.
4. **Days apart.** The fewest days between the two.

A pair is **clear** when it's the only good candidate for both sides, the amount is exact, and the invoice number or the customer matches. Anything else is marked **check**, which means you should look at it before you link it.

### Payments made before the invoice

Usually a payment comes after its invoice, but not always. A payroll provider, for example, debits your bank account and sends the bill a few days later. Ledgeline accepts a payment up to 4 days before its invoice, and the card says "Paid 3 days before the invoice".

Change the limit with **Paid up to N days before the invoice** in the page header, or in [Settings → Books](#the-matching-settings) (`settlementLeadDays`, 0 to 60). An exact payment just before a bill outranks a different-sized payment two weeks after it.

### Looking back

The list covers the last 180 days. Change it with **Look back** in the page header (`settlementLookbackDays`). "All time" looks at the whole journal. The limit applies to both sides of a pair.

### The matching settings

**Settings → Books → Invoice matching** holds how payments are matched without a link (see [Links are optional](#links-are-optional)) and the three numbers this page starts from:

| Setting                                                                             | Key                      | Default |
|-------------------------------------------------------------------------------------|--------------------------|---------|
| Match payments by                                                                   | `receivableMatching`     | Link, then invoice number, then oldest first |
| Look for payments up to N days after the invoice                                    | `settlementLookbackDays` | 180     |
| Paid up to N days before the invoice still counts                                   | `settlementLeadDays`     | 4       |
| Treat a payment up to N% short of its invoice as paid, with the difference as a fee | `settlementToleranceBps` | 3%      |

They apply to every ledger. Tick **Use for this ledger only** under one of them to keep its value for the open ledger alone: Ledgeline writes it into the `[ui]` table of that ledger's `ledgeline.toml`, creating the file if needed. Untick it to go back to the shared value. See [Keeping a setting for one ledger](../settings/settings-files.md#keeping-a-setting-for-one-ledger).

[Ledgeline Invoicer](../invoicer/index.md) matches payments to invoices with the same Match payments by, lookback and lead settings, under **Settings → These books → Payments** there. It doesn't use the fee tolerance. Instead, it offers a short payment as a part payment. A change in either app, or a value kept for one ledger, applies to both. See [Payment matching, shared with Ledgeline](../invoicer/settings.md#payment-matching-shared-with-ledgeline).

## Linking a pair

**Link** writes `match:ID` on the invoice's and the payment's receivable (or payable) postings. Both transactions get the same id.

While the link is written, the card shows **Linking…** and the other cards wait with "One moment". When the list comes back, the linked card is gone.

### Short payments and fees

A payment that is short of its invoice by no more than the fee tolerance is offered with the difference as a fee. The card names the fee account: the one used for fees on the last linked payment on that account, or empty when there's none, in which case you type one. **Link** then edits the payment in the same write:

- its receivable posting is set to the invoice amount, written out even if it was left blank;
- a posting for the difference goes to the fee account.

The two receivable postings then cancel exactly:

```journal
2026-07-20 Tailspin payment
    assets:bank:checking          $2,970.00
    expenses:payment fees            $30.00
    assets:accounts receivable   $-3,000.00  ; customer: Tailspin, match: xa53h2
```

Set the tolerance with **Fee tolerance** in the page header, or in [Settings → Books](#the-matching-settings) (`settlementToleranceBps`, in hundredths of a percent: 300 is 3%).

### Link all

**Link all clear** links every clear pair in the list, after asking. It links exactly the pairs you see, in one write to the journal, so it takes about as long as a single link. If the journal changed since the list was read, it refuses and the list refreshes. Nothing is proposed again partway through. A pair that only becomes clear because its rival was just linked is proposed the next time the list loads.

## Details

Each side of a card shows one posting: the invoice line or the payment line. To see the rest of each transaction, every account, amount and comment, click **Details** on either side. Both sides open together, with the matched posting highlighted, so you can read the invoice and the payment side by side. Click **Details** again, or press <kbd>d</kbd> while the card has focus, to close them.

![A card with Details open: the Tailspin invoice and its payment shown in full, the receivable posting highlighted on each side](images/invoice-details.png)

**Show details** in the page header opens every card at once. It lasts until you reload. **Open in editor** under each transaction opens it in the transaction editor.

The rows under the cards, **Open invoices and bills** and **Payments with no invoice**, have a Details toggle of their own.

## In the editor

The transaction editor's Accrual section shows the same information for one transaction:

- On an invoice or bill: its invoice number, the customer or vendor, and **Paid** or **Unpaid**.
- On a payment: its invoice candidates, with **Link**.

See [Revenue and expense recognition](accrual-recognition.md#setting-up-a-schedule) for the rest of that section.

## Unlinking

Open either transaction in the editor. Its match line lists the link with **Unlink**, which removes the `match:` tag from both sides and leaves both transactions otherwise as they are. A fee posting that a link added stays. Delete it by hand if you no longer want it.

Unlike a transfer, a linked invoice and payment stay two rows in the journal. See [Transfer matching](transfer-matching.md#what-each-answer-writes) for the tags themselves.

## Open invoices with hledger

The links are plain tags, so hledger can list what's still open: every receivable posting with no `match:` tag. On the synthetic books in `fixtures/accrual/`, with hledger 2.0 (1.52 gives the same output):

```
$ hledger -f books.journal reg tag:kpi=receivable not:tag:match
2026-06-15 Tailspin Invoice ..  ..ccounts receivable     $3,000.00     $3,000.00
2026-07-20 Tailspin payment ..  ..ccounts receivable    $-2,970.00        $30.00
2026-09-05 Wingtip Invoice 2..  ..ccounts receivable     $1,500.00     $1,530.00
2026-09-25 Wingtip Toys paym..  ..ccounts receivable    $-1,500.00        $30.00
2026-10-15 Adatum Invoice 2003  ..ccounts receivable     $5,000.00     $5,030.00
2026-11-02 Fourth Coffee Inv..  ..ccounts receivable     $1,800.00     $6,830.00
```

```
$ hledger -f books.journal bal tag:kpi=receivable not:tag:match
           $6,830.00  assets:accounts receivable
--------------------
           $6,830.00
```

`tag:kpi=receivable` matches the account's own `kpi:` tag, so the query follows whichever accounts you declared. The list includes payments not yet linked to an invoice. Once Tailspin and Wingtip are linked, only the Adatum and Fourth Coffee invoices remain. Use `tag:kpi=payable` for bills.

## Related pages

- [Revenue and expense recognition](accrual-recognition.md)
- [Transfer matching](transfer-matching.md)
- [Settings files](../settings/settings-files.md#the-keys)
