---
title: Filtering reports
description: "One search field narrows every report, Holdings and Budget to the accounts, payees or tags you type, and stays on as you move between them."
order: 5
tags: [reports, holdings, budget]
---

# Filtering reports

The field at the top of Reports, Holdings and Budget narrows what those pages show. Type `payee:acme` and the P&L is what Acme paid you and what you paid them. The filter stays on when you switch tabs or go from Reports to Budget, so you can read every report about the same thing.

Press <kbd>/</kbd> to go to the field and <kbd>\</kbd> to clear it. On a phone, or in a narrow window, the empty field folds into a magnifier button in the header.

While a filter is on, a line beside the field says so, with how many transactions it finds: "Filtered by payee:acme, 24 of 280 transactions". The line stays under the header as you scroll. **Clear**, or the field's ✕, turns the filter off too.

A filter is never saved. It lasts until you clear it, open other books or quit, and Ledgeline always starts unfiltered. It is part of the page's address (`q`), so a reload keeps it and a link you share carries it.

## What to type

Type a plain word and pick from the list: accounts, payees, tags, stocks, currencies and account types your books hold, each with the number of transactions it finds. A stock is listed by its name and its symbol, and either finds it. It is the same list as [the journal's search](../journal/filtering.md#suggestions), and <kbd>?</kbd> in the empty field shows examples from your own books.

If you'd rather write it yourself, the field reads [hledger queries](https://hledger.org/hledger.html#queries). A filter picks postings the way `hledger balance` does with the same query, so the figures match hledger's:

| Filter | Shows |
| --- | --- |
| `food` | Accounts with "food" in their name |
| `payee:acme` | Every posting of the transactions with Acme |
| `payee:'acme\|globex'` | Either payee |
| `tag:trip=munich` | What is tagged with that trip |
| `expenses not:tax` | Expense accounts other than taxes |
| `cur:AAPL` | One stock, or one currency: the whole symbol, in any letter case |

A bare word is an account name here, as it is in `hledger balance`. In the journal's search it is text anywhere in the transaction. If a word isn't in any account's name, the field offers what it may have meant: a payee, a tag or a stock with that name, or the text anywhere.

A filter can't hold a `date:` term, because each report has date controls of its own. When a filter can't be read, the field says why, and the figures already on the page stay, greyed. Ledgeline waits until you press <kbd>Enter</kbd>, leave the field or stop typing before it says so.

## What each page does with it

| Page | Under a filter |
| --- | --- |
| P&L, Net Worth, Accounts, Insights, Subscriptions, Startup metrics | Count only what the filter picks. Insights leaves investments out and says so. |
| Balance Sheet | Shows what those postings add up to. The balance sheet of a payee or a tag is only part of your books, so two extra lines make it balance (below). |
| Cash Flow | Counts what the filter picks, with the same two lines when there is something to put on them. |
| [Holdings](../holdings/index.md) | Follows a filter on accounts and stocks, such as `retirement` or `cur:AAPL` ([below](#stocks-on-holdings)). A filter on payees, amounts or transaction tags picks single transactions, and a holding needs all of its own, so the page shows no figures then, and says why. |
| [Budget](../budget.md) | Follows a filter on accounts. A goal is for a whole account, so for any other filter the page shows no figures, and says why. |
| [Projections](../projections/index.md) | Ignores the filter and says so. A projection is made from all your books. |

The two extra lines are:

- **Starting balances**: what these accounts held when the books began.
- **From the rest of your books**: money that moved between what you are showing and everything else. Paid in is positive, taken out is negative.

## Stocks on Holdings

On Holdings the list puts stocks first. Type `apple` or `aapl`, pick **Apple Inc. · AAPL**, and the page is about that stock: `cur:AAPL`. Pick another and you have both. With an account beside it, `retirement cur:AAPL` is that stock in those accounts, and `not:cur:AAPL` is everything else.

A filter keeps each stock in each account whole or leaves it out, so a stock's cost, gains and dividends are the same as without the filter, even though a sale's cash and a dividend are in other accounts. The table, totals, charts, lots and export all count the same holdings. On the Other tab, an account shows what it holds of the commodities the filter keeps.

A plain word is still an account's name, as everywhere else. If you type `aapl` and press <kbd>Enter</kbd> without picking, and no account that holds stocks has that name, the page offers the stock and one press shows it.

## From a figure to the journal

Opening an account from a filtered report lists exactly the entries the figure counted, and the journal's total is the same number. The journal shows a chip, **From the report: payee:acme**. Its ✕, or <kbd>\</kbd>, removes it and leaves the account and the dates as they are. A search you type in the journal applies on top of the chip.

## Exports

An Excel file made from a filtered report says so in its title ("Income Statement (filtered)"), on the line under it ("Only: payee:acme") and in the file name. The journal's own exports say it too while the chip is on.
