---
title: Importing a QIF file
description: Bring a whole set of books from Banktivity, Quicken, Moneydance or GnuCash into your hledger journal through a QIF or QMTF export.
order: 50
tags: [imports, qif, banktivity, quicken]
---

# Importing a QIF file

QIF (Quicken Interchange Format) is the one export that carries a whole set of personal-finance books: every account, the category list, splits, transfers between accounts, cleared status and classes. Banktivity, Quicken for Windows, Moneydance and GnuCash all write it. Quicken for Mac writes QMTF, a variant of it, which Ledgeline reads the same way.

Ledgeline reads the file itself and writes double-entry transactions straight into your journal, through the same panel as a [QuickBooks import](quickbooks.md). No rules file or CSV is involved.

> [!NOTE]
> **Exporting QIF**
>
> - **Banktivity:** File → Export → QIF. Select every account and the whole date range. Banktivity writes one file per currency; import each one.
> - **Quicken for Windows:** File → File Export → QIF File. Choose **All Accounts** and include transactions, the account list and the category list.
> - **Quicken for Mac:** File → Export → Quicken Transfer Format (`.qmtf`).
> - **Moneydance** and **GnuCash:** File → Export → QIF.

## Import the file

Open **Imports → New Transactions** and drop the `.qif` or `.qmtf` file, or press **Choose file…**. Ledgeline recognises QIF by its extension or by its first line (`!Type:…`, `!Account` or `!Option:…`), so a file renamed to `.txt` still works.

The panel shows how many transactions and postings it read and a sample of them. QIF dates have no declared order, so Ledgeline reads every date in the file and picks month/day or day/month, whichever fits them. If both fit, because no day in the file is above 12, it warns you and names the order it chose. Check a few sample dates. If they are wrong, export a wider date range.

Two-digit years are read as 1969–2068. Quicken's `1/ 5'98` style and `20190711` are understood, and so is an amount written `1'234.56`.

### Records it can't read

A few bad records don't stop the rest. A record with no date, no amount, or a value that isn't a date or a number is listed with its line, its account and the text in the file, and is left out. So is one whose date only makes sense with the day and month the other way round from the rest. If more than one date in four is like that, the file is refused, because neither order fits.

Read the list before you press **Import**. It is shown again in the result. To bring a record in, correct it in the file, or in the app it came from, and import again: Ledgeline skips what your journal already has. If the record is one side of a transfer, the other side is still imported.

## Map the accounts and categories

Every name the file uses appears in the **Map QIF accounts** table until your journal maps it. Each row starts with a suggestion: an existing account with the same last name segment if your journal has exactly one, otherwise a new name from the file's own account type, such as `assets:bank:Checking` for a bank register, `liabilities:credit cards:Visa` for a credit card, or `expenses:Groceries` for a spending category. Change any you disagree with, clear a row to leave it for later, and press **Map accounts**. Each mapping is saved as a plain `alias` line, exactly as for [QuickBooks](quickbooks.md#map-the-quickbooks-accounts), and you can review it later in [Settings → Account Aliases](../settings/account-aliases.md). A name is also known without an alias when an account is declared under that very name, or has it in an [`original:` tag](../settings/account-aliases.md#keeping-the-names-on-the-accounts-instead).

Declare the accounts you want first in [Settings → Accounts](../settings/accounts.md), with their types, so the reports classify them.

The names you will see:

| In the file | Name in the table |
| --- | --- |
| An account (`!Account`, or the register a transaction is in) | Its name, such as `Checking` |
| A transfer, `L[Savings]` | The other account's name, `Savings`, so one mapping covers the account and every transfer into it. A `/` inside the brackets, as in `L[Joint A/B]`, is part of the name |
| A category, `LFood:Groceries` | The category path, `Food:Groceries` |
| A category spelled exactly like an account, or like one that a transfer names | The name with ` (category)` added, so the two can be mapped apart |
| No category | `Uncategorized`, or the file's own `?` or `(null)`. All of them are suggested as `expenses:Uncategorized` |
| An opening balance | `Equity:Opening Balances` |
| A later correction, a transaction whose transfer names its own account | `Equity:Balance Adjustments` |
| A security held in an investment account | `Brokerage:ACME`, the account and the security |
| Investment income | `Investment Income:Dividends`, `:Interest`, `:Capital Gains` or `:Miscellaneous` |

The suggestion for a category goes by the file's own income or expense flag, or, without one, by whether its transactions add up to money in or money out. A category whose transactions nearly all have an equal and opposite one in another account within five days is money moving between your accounts, so its suggestion is under `equity:transfers`. What a category is called doesn't decide any of this.

A mapping on a parent covers its children, by hledger's own alias rule: mapping `Food` to `expenses:food` turns `Food:Groceries` into `expenses:food:Groceries`. Map the child separately if you want a different name.

A file exported from a single account, with no account list, takes its account name from its `Opening Balance` line, or failing that from the file name.

**Import** stays disabled until every name is mapped. [Categorize and Review All](quickbooks.md#review-before-importing) work as they do for QuickBooks.

## What gets written

Each QIF transaction becomes one hledger transaction:

- the payee as its description, or the memo when there is no payee;
- the check number (`N`) as its code, `(1041)`;
- a posting to the account it was in, carrying the transaction's memo;
- one posting per split line, each with its own memo, or one posting to the category or transfer account;
- the class (`LFood/Household`) as a `class:` tag on that posting. When the file has a tag list with both `Ann` and `Lake` in it, `LFood/Ann:Lake` is two tags, and the posting gets a `class:` for each;
- an `id:` tag, described under [Importing again](#importing-again);
- amounts in your journal's default commodity, as for QuickBooks.

Text that would mean something to hledger is changed just enough to stay text. A payee that starts with `(`, `*` or `!` gets an empty code in front, `() (K.17)HARBOR MARKET`. In a memo, `8841: HARBOR` is written `8841 : HARBOR` so it isn't a tag, and `[12/31]` is written `[ 12/31]` so it doesn't change the posting's date. A `;` becomes a comma. An account name loses empty parts and double spaces: `Food:` is `Food`. The same goes for every import on this panel.

```journal
2026-01-05 * (1041) Harbor Market  ; id: qif-3f1c0a9d2b7e4410
    assets:bank:checking          $-142.37  ; Weekly shop and a hardware run
    expenses:food:Groceries         $96.12  ; Produce and pantry
    expenses:household:Supplies     $31.25  ; Light bulbs
    expenses:food:Snacks            $15.00
```

If a transaction's split lines don't add up to its total, the difference goes to `Uncategorized` with a memo saying so, and Ledgeline imports the file instead of refusing it.

### Notes

A transaction can have more notes than its memo: a second memo line, a memo that wrapped onto the next line, or the message under a payee's address. All of them are written after the memo, with ` / ` between them.

### Cleared status

`C*` and `Cc` (cleared) are written as hledger's `*`. So are `CX` and `CR`, and what is [reconciled](#reconciled-entries) is recorded besides. `C!` is written as pending, `!`.

The two sides of a transfer clear on two statements. When both have the same mark, it goes on the transaction. When they differ, each goes on its own posting:

```journal
2026-01-20 (12) To savings  ; id: qif-42d7a0da2a5cea0f
    * assets:bank:checking    $-50.00  ; Roof
    assets:bank:savings        $50.00  ; Roof fund / No. 88
```

### Reconciled entries

hledger has no reconciled mark, so Ledgeline records what the file says is reconciled in tags and [balance assertions](../accounting/reconciliation-and-closing.md#balance-assertions-recording-a-reconciled-balance-in-hledger), which hledger reads and checks like any others. For each account it adds one entry on the day of its last reconciled transaction, and marks the transactions up to then that were *not* reconciled as `outstanding:`.

```journal
2026-01-05 * Paycheck
    assets:bank:checking    $1000.00
    income:salary          $-1000.00

2026-01-08 Groceries
    assets:bank:checking    $-40.00  ; outstanding:2026-01-12
    expenses:food            $40.00

2026-01-12 * To savings
    assets:bank:checking   $-200.00
    assets:bank:savings     $200.00

2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:800.00
    assets:bank:checking      $0.00  = $760.00
```

Everything in checking through January 12 is reconciled, except the groceries. `statement:` is the total of what is reconciled, so it should be the balance on the statement you last reconciled. The `= $760.00` is the balance of the whole account, with the groceries in it. If someone later changes, adds or deletes an entry from before that day, hledger stops and reports the difference.

Your next statement picks up from there on the [Reconcile](../journal/reconciling.md) page.

To see an account's reconciled balance from a terminal, leave out what is outstanding:

```sh
hledger -f main.journal balance assets:bank:checking not:tag:outstanding -e 2026-01-13
```

If more of an account's transactions are not reconciled than are, or your journal has entries in it that the file doesn't know about, the marks are the other way round: each reconciled line gets `reconciled:` with the date, and the entry has an `only-tagged:` tag, which says that nothing else is reconciled. Use `tag:reconciled` in place of `not:tag:outstanding`.

The panel shows each account's last reconciled day and balance before you import, and again in the result:

> Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. Does that match your last statement?

Compare it with the statement. The figure is lower or higher than the statement's when:

- a reconciled record [can't be read](#records-it-cant-read) and is left out, which the panel tells you;
- the account's opening balance was never reconciled in the source app;
- the export starts after the account does, so what was reconciled before then isn't in the file.

Some accounts get their marks and no balance entry, and the panel says which:

- Two accounts of the file that you map to one account. Their statements are separate, so no one balance is right for both.
- Shares in an investment account. Its cash is recorded like a bank account's.
- An account your journal already has reconciled through a later day.
- An account where the balance can't be shown to hold on that day, because its last transaction by then comes from a CSV file or from a file outside the journal's folder. The panel says so in the result.

Some investment actions, such as `DivX`, move money through another account and nothing in their own. A reconciled mark on one of those has no line to go on. The panel counts them.

### Transfers written twice

A transfer between two accounts that are both in the file appears in both registers; Banktivity always writes it that way. Ledgeline keeps one copy. A plain transfer is dropped when the other account's register has a transaction on the same date moving the same amount back to it: the other copy of the transfer, or a split line `S[Account]`. When both copies are plain transfers, the one earlier in the file is kept. Two identical transfers on the same day stay two, because each copy is matched once. The dropped copy's memo and check number, when they say something else, are written on the posting for its account, as above.

Ledgeline does not recognise a transfer whose two sides have different dates in the file, and writes both.

### Opening balances

Quicken and Banktivity start each account with an `Opening Balance` transaction whose transfer names the account itself (`L[Checking]` in the Checking register). Ledgeline writes its other side to `Equity:Opening Balances`, which you map like any other name.

A later transaction that names its own account is a correction, which Quicken makes when you reconcile and accept a difference. Its other side is `Equity:Balance Adjustments`. If you imported the file with an earlier version, which called these opening balances too, the ones already in your journal stay where they are.

### Investments

A trade that moves shares is written with the shares as a commodity, the same way you would write a purchase by hand, so the [holdings report](../holdings/index.md) sees share counts and costs:

```journal
2026-01-05 Buy  ; id: qif-…
    assets:investments:Brokerage:ACME Index Fund    40 "ACME Index Fund" @ $50.00
    expenses:Investment Expenses:Commissions        $4.95
    assets:investments:Brokerage                    $-2004.95
```

| Action | Written as |
| --- | --- |
| `Buy` | Shares into `Account:Security` at the record's price, the commission to `Investment Expenses:Commissions`, the total out of cash |
| `Sell` | Shares out of `Account:Security` at the sale price, the commission as above, the proceeds into cash. No realized-gain posting is written. The holdings report works the gain out from average cost, or, for a commodity [tracked by lot](../holdings/lots.md), hledger 2 infers the gain posting from the lots the sale takes |
| `ReinvDiv`, `ReinvInt`, `ReinvLg`, `ReinvSh` | Shares into `Account:Security`, paid from `Investment Income:…` |
| `ShrsIn`, `ShrsOut` | Shares into or out of `Account:Security`, against `Equity:Opening Balances`, at the record's price (or total). With neither, the shares carry no cost (`@@ $0`) |
| `Div`, `IntInc`, `CGLong`, `CGShort`, `MiscInc` | Cash in, from `Investment Income:…` |
| `XIn`, `XOut`, `Cash` | Cash in or out, against the `L` account |
| `MargInt`, `MiscExp` | Cash out, to the `L` category or `Investment Expenses` |

An action ending in `X` (`BuyX`, `SellX`, `DivX` …) moves the cash through the `L` account instead of the investment account's own cash.

The commodity is the security's ticker from the file's `!Type:Security` list (`ACME`), or the name the record uses when the file has no list (`"ACME Index Fund"`, quoted because it has spaces). When the price times the shares isn't exactly the value, the total is written instead (`40 ACME @@ $2003.10`).

A trade with no security or no share count is written as the money it moves, with whatever the record says in the memo. A stock split, or an action Ledgeline doesn't know, is written as a zero-amount transaction with the action in its memo, so every record in the file shows up in your journal. Adjust holdings for a split by hand.

## Importing again

QIF has no transaction ids, so Ledgeline makes one for each transaction from its date, account, amount and payee, plus a count that tells identical transactions on the same day apart. The id is written as an `id:` tag starting `qif-`. Importing the same file again, or a later export that overlaps it, skips the transactions already in your journal. The comparison works exactly as described for [QuickBooks](quickbooks.md#importing-again), including the list of rows your journal holds differently and the **Keep mine** / **Use the export's** choice for each (`--update-changed` from a terminal). A different cleared mark is not a difference: you mark transactions as you reconcile them, and those marks stay, even on a transaction you update. So do the `reconciled:` and `outstanding:` tags.

Transactions you have reconciled in the source app since then are recorded as [reconciled](#reconciled-entries) the next time you import its export, along with the new ones. Books that were imported before Ledgeline recorded this are left as they are: the panel says how many entries are reconciled in the file and not in the journal.

A transfer's id ignores which side it was read from, so importing one account's file and then the other account's file doesn't write the transfer twice.

If you change a transaction's date, amount or payee in the source app and export again, it gets a new id and is written again as a new transaction. Delete the old copy by hand.

## What QIF can't carry

- **Currencies.** QIF has no currency field. Every amount is written in your journal's default commodity. For a second currency, import its file into a journal whose default is that currency, or edit the amounts afterwards.
- **Budgets, scheduled transactions and attachments.** Banktivity and Quicken don't export them.
- **Past statements.** The file says which entries are [reconciled](#reconciled-entries), not on which statement, so each account is recorded as reconciled once, on its last reconciled day.
- **Share lots and price history.** Shares come in with their cost (see [Investments](#investments)), but specific lots and stock splits don't, and a `!Type:Prices` list is skipped. hledger can still value holdings from the trade prices with `--infer-market-prices`.
- **Memorized transactions** (`!Type:Memorized`) are skipped.

## From a terminal

```sh
ledgeline import -i Banktivity.qif -j main.journal
```

The file is recognised as QIF from its name or contents. As with QuickBooks, `-o`, `-r` and the balance options are refused, every name has to be mapped first, and `--dry-run` and `--update-changed` work.

If some records [can't be read](#records-it-cant-read), nothing is written and every one of them is listed. Correct them, or give `--skip-problems` to import the rest without them.
