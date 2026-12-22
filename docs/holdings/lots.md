---
title: Lots
description: "Lot tracking for stocks and other commodities: turning it on with Track lots, the reduction methods, the per-lot view with realised and unrealised gains, and adding, splitting and picking lots in the editor."
order: 15
tags: [holdings, journal]
---

# Lots

Each purchase of a security is a **lot**: so many units, bought on a date, at a cost. When you sell part of a holding, the lots the sale takes decide its cost and so its gain. hledger 2 tracks lots, and Ledgeline reads them as it does (see [hledger 2](../hledger-2.md)).

Without lot tracking, the Holdings tab uses the average cost of everything you hold in a commodity. With it, a sale takes particular lots, the cost left is the cost of the lots you still hold, and hledger records the realised gain on each sale.

## Turning lot tracking on

On **Holdings → Stocks**, move the cursor to a holding with <kbd>j</kbd> and <kbd>k</kbd>, and press <kbd>Shift</kbd>+<kbd>T</kbd>. The **Track lots** dialog opens on that holding.

![The Track lots dialog for VTI: the commodity, the method list on FIFO, and the Track lots button](images/track-lots.png)

Pick the method and press **Track lots**. Ledgeline writes one thing, a `lots:` tag on the commodity's `commodity` directive:

```journal
commodity VTI  ; lots: FIFO
```

If the journal has no `commodity` directive for it, Ledgeline adds one to the main journal file. No transaction changes. A tracked holding shows its method as a small badge beside its symbol.

On a tracked holding the same dialog says which method it uses now, and offers **Change method** and **Stop tracking**. Stop tracking removes the tag. The dialog only appears when Ledgeline can write to the journal.

You can write the tag by hand too. A commodity is also tracked when any amount in it carries a lot annotation in braces, such as `10 AAPL {$50}`, even without a tag.

## Methods

The method decides which lots a sale takes:

| Method | A sale takes |
| --- | --- |
| `FIFO` | the oldest lots first (first in, first out) |
| `LIFO` | the newest lots first (last in, first out) |
| `HIFO` | the lots with the highest cost first |
| `AVERAGE` | units at the average cost of the account's lots |
| `SPECID` | the lot the sale names. A sale that names none is an error |
| `FIFOALL`, `LIFOALL`, `HIFOALL`, `AVERAGEALL` | as above, across every account that holds the commodity instead of one account at a time |

A `lots:` tag with no value means FIFO. The method applies per account: a sale from `assets:broker` takes only that account's lots, unless the method is one of the `…ALL` ones.

An `account` directive can carry a `lots:` tag too. It sets the method for every tracked commodity in that account and its subaccounts, and overrides the commodity's method there. `lots: NONE` on an account turns lot tracking off in that account:

```journal
account assets:ira       ; lots: HIFO
account assets:checking  ; lots: NONE
```

Which method fits your taxes depends on your country and your broker. Ledgeline doesn't give tax advice. Check the cost basis your broker reports.

## Gains

A sale of a tracked commodity gets a gain posting that isn't in the file. hledger works it out from the sale price and the cost of the lots the sale took, and adds it to the first account declared `type: G`, or to `revenues:gain` if none is. Ledgeline does the same, and draws the posting in italic in the journal with an **inferred** badge. Don't write the gain posting yourself. If you do, hledger checks it against the gain it works out.

![A sale's posting lines in the journal: the broker posting names the two lots it took, and the inferred gain posting is in italic](../journal/images/lot-postings.png)

On the Stocks tab, a tracked holding's **Basis** is the cost of the lots it still holds, as the lots view and `hledger holdings` show it (an `AVERAGEALL` pool's average included, even when the account chooser shows only some of its accounts), and **Unrealized** and **Gain %** are measured from it. **Realized** is what sales made over the cost of the lots they took. For example, with three lots of 10 shares bought at $50, $60 and $70, FIFO selling 15 leaves a basis of $1,000 (5 at $60 and 10 at $70), where average cost would say $900. Holdings that aren't tracked keep using average cost.

## The lots view

Press <kbd>Shift</kbd>+<kbd>L</kbd> on **Holdings → Stocks**, or click **Lots** above the table, to show one row per lot instead of one per holding. Press it again to go back. The view only exists on the Stocks tab, and Ledgeline doesn't remember it between visits.

![The lots view: one AAPL lot with its acquired date, units, cost, value and gains, and the realised gains below it](images/lots-view.png)

| Column | Meaning |
| --- | --- |
| Symbol | The commodity |
| Account | The account holding the lot |
| Acquired | The lot's date, and its label if it has one |
| Units | The units still held in the lot |
| Cost each | The lot's cost per unit |
| Cost | The cost of the units still held, as written. A lot bought in another currency also shows it, smaller, in the currency of its value |
| Value | Their market value on the as-of date, in the currency the Stocks tab shows the holding in. A dash when there is no price |
| Unrealized | Value minus cost, both in the currency of the value |
| Realized | The gain already taken on units sold from this lot |

Below the table, **Realized gains to** the as-of date lists the total realised gain for each commodity in each account, including lots that have been sold in full.

The view follows the account chooser, the as-of date and the [Commodities](index.md#holdings-in-more-than-one-currency) choice. As recorded, each lot is in the currency its holding is quoted in; under **Show in**, it is in the chosen one. A lot bought in another currency has its cost converted at the rate on the lot's date, the way the Stocks tab converts a basis, so its Unrealized includes what the exchange rate did. Holdings that the **Include** boxes hide take their lots with them. Under `AVERAGE` and `AVERAGEALL` each lot keeps its own row, and the cost shown is the pool's average.

In the lots view, <kbd>j</kbd> and <kbd>k</kbd> move between lots, <kbd>g</kbd> <kbd>g</kbd> and <kbd>G</kbd> jump to the first and last, <kbd>Enter</kbd> opens the journal on the lot's account, and <kbd>Shift</kbd>+<kbd>T</kbd> opens Track lots for its commodity. **Track lots…** above the table does the same without a cursor.

## Editing lots

Most purchases need no lot syntax at all. Once a commodity has a `lots:` tag, an ordinary purchase such as `10 AAPL @ $150.00` is a lot dated on the day of the transaction, and an ordinary sale such as `-12 AAPL @ $170.00` takes lots by the method. You only need to say more when:

- an opening balance holds shares bought before the journal starts, at their own dates and costs;
- you want a sale to take a particular lot that the method wouldn't pick;
- you want to label a lot, for example with the broker's lot number.

Do these in the [transaction editor](../journal/index.md#the-transaction-editor) or on a [review](../journal/review.md) card.

### The lot line

A posting in a commodity other than the journal's own money has a `{…}` button before its amount. Click it, or press <kbd>Shift</kbd>+<kbd>L</kbd> on the card, to add a lot line under the posting. <kbd>Shift</kbd>+<kbd>L</kbd> works on the focused posting, or on the first one in such a commodity, and puts the cursor in the lot's date.

![The editor on an opening balance: the AAPL posting with its lot line below it, dated 2024-03-01 and labelled first, with Split and Remove](images/lot-editor.png)

The lot line has:

- **Date**: when the lot was acquired. Leave it blank for the transaction's date.
- **Label**: optional, one line, no double quotes.
- **Cost**: the cost per unit, and its commodity.
- **Split**: adds another posting of the same holding below this one, with a lot line of its own, for a second lot.
- **Remove**: takes the lot off the posting.

Save as usual. For an opening balance bought at two dates, Split once and fill in both lots. The result reads like this:

```journal
2026-01-02 Opening balances
    assets:broker      10 AAPL {2023-05-01, $40.00}
    assets:broker      5 AAPL {2024-03-01, "march", $50.00}
    equity:opening    $-650.00
```

### Picking the lot a sale takes

On a sale (a negative amount), the lot line also has **Pick a held lot…**. It lists the account's lots of that commodity as they stood the day before the sale, with their dates, labels, units and costs. Choosing one fills in the date, label and cost. A lot bought on the same day as the sale isn't listed.

Leave the lot line blank, or remove it, to let the method choose. With `SPECID`, every sale needs a lot.

### What Ledgeline writes

Ledgeline writes the least syntax that holds what you entered, so a journal stays readable and reads the same in hledger:

- A purchase in a tracked commodity, with no other date and no label, stays `10 AAPL @ $150.00`. hledger already reads it as a lot.
- A lot with a date other than the transaction's, a label, or in a commodity with no `lots:` tag is written in braces, with only the parts it needs: `10 AAPL {2024-03-01, "first", $50.00}`.
- A sale that takes the lot the method would take anyway stays `-5 AAPL @ $70.00`. A lot you picked is written in full: `-5 AAPL {2024-03-01, "march", $50.00} @ $70.00`.
- The gain posting is never written. hledger infers it.
- When Ledgeline writes a lot, it also writes the amount of the posting that balances it, such as `equity:opening  $-650.00`. Left blank beside a lot, an equity posting reads to hledger 2 as the shares moving out of equity rather than their cost, which isn't what an opening balance means.
- A lot you didn't change keeps exactly the spelling it had in the file, including Ledger's `{$50} [2024-03-01]` form.
- A lot you edit down to nothing a `lots:` tag doesn't already say goes back to a plain `@`, even if the file had braces.

## Related pages

- [hledger 2](../hledger-2.md): what changed in 0.5.0, and how hledger 1.x reads a book with lots
- [Holdings](index.md): the Stocks tab and its columns
- [Problems](../journal/problems.md#lot-tracking): errors lot tracking reports
- [Keyboard shortcuts](../journal/keyboard.md#holdings)
