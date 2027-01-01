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

The page says what the file holds, [whether all of it will arrive](#did-everything-arrive), and [where everything goes](#where-everything-goes). **What will be written** shows a few of the entries as they will be in your journal. Nothing is written until you press **Import**.

QIF dates have no declared order, so Ledgeline reads every date in the file and picks month/day or day/month, whichever fits them. If both fit, because no day in the file is above 12, it says so, names the order it chose, and opens **What will be written**. Check a few dates there. If they are wrong, export a wider date range.

Two-digit years are read as this century, up to 20 years from now, and as 19xx after that. Quicken's `1/ 5'98` style and `20190711` are understood, and so is an amount written `1'234.56`.

Amounts may use a decimal point or a decimal comma. Ledgeline works out which from the whole file, so `1,250` is a thousand or one and a quarter depending on how the other amounts are written. When nothing in the file settles it, an amount that could be either is listed as one it can't read.

### Records it can't read

A few bad records don't stop the rest. A record with no date, no amount, or a value that isn't a date or a number is listed with its line, its account and the text in the file, and is left out. So is one whose date only makes sense with the day and month the other way round from the rest. If more than one date in four is like that, the file is refused, because neither order fits.

A record with two dates or two totals is usually two records whose `^` line between them is missing. It is listed and left out, with both values, so that neither is lost without a word. Put the `^` back in the file and read it again. The same goes for a record with two or more amounts that can't be read: one correction can't stand for both.

The list comes first on the page. Each record says what leaving it out does to its account, such as "Without it, Checking will show 31.50 more than in the app it came from". You can:

- **Give the date** or **Give the amount**, when that is all it lacks;
- **Leave it out**, or press **Leave them all out**;
- correct it in the file and press **Read the file again**. Your answers and corrections stay. A browser may only read a changed file once you pick it again, and then the page asks you to.

The result lists what was left out, and **Copy them** and **Save them** keep the list. To bring a record in later, correct it in the file, or in the app it came from, and import again: Ledgeline skips what your journal already has. If the record is one side of a transfer, the other side is still imported.

## Where everything goes

Every account and category in the file has a row: its name, the account it becomes, what it is in plain words, how many entries use it, and what they come to.

- **Your accounts** are the ones the file holds. If some of an account's entries are marked reconciled, its row gives the reconciled balance and asks whether it matches your last statement.
- **Please check** has the names the file leaves unclear, each with the reason: an account that transfers name but the file doesn't hold, entries with no category, a category that looks like money moving between your accounts.
- **Categories we are sure of** are folded away. Press **Show** to see and change them.

You don't have to answer every question. A name you leave alone goes where its row says, and the note beside **Import** says how many are open. Only a name with no account at all stops the import.

To change a row, click its account and type another, or click what it is and pick from the list: spending, income, money moving between your accounts, an account you closed, and so on. Picking what a name is changes the account to suit. **Show examples** lists a few of its entries. When two names go to one account, the page says so before you import, because their entries can't be told apart afterwards.

The whole page works from the keyboard. It starts at the first thing to answer, and each answer moves on to the next.

| Key | Does |
| --- | --- |
| <kbd>j</kbd> <kbd>k</kbd> | Next and previous row |
| <kbd>y</kbd> | It looks right, or it matches the statement |
| <kbd>n</kbd> | It doesn't match the statement |
| <kbd>Enter</kbd> | Change the account, or correct the record |
| <kbd>t</kbd> | Say what it is |
| <kbd>e</kbd> | Show a few of its entries |
| <kbd>x</kbd> | Select it, to answer several at once |
| <kbd>z</kbd> | Undo the answer |
| <kbd>s</kbd> <kbd>S</kbd> | Leave a record out, or every one |
| <kbd>v</kbd> | Show or hide the categories we are sure of |
| <kbd>/</kbd> | Find a name |
| <kbd>R</kbd> | Read the file again |
| <kbd>⌘ Enter</kbd> | Import (<kbd>Ctrl Enter</kbd> on Windows and Linux) |

**Import** declares each new account with its type, and keeps the file's name for it in an [`original:` tag](../settings/account-aliases.md#keeping-the-names-on-the-accounts-instead), so the next import from the same app asks nothing about it. A name also counts as known when an account is declared under that very name, or a plain `alias` line maps it.

The names you will see:

| In the file | Name on the page |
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

An existing account with the same last part is suggested if your journal has exactly one. Otherwise the suggestion is a new account, such as `assets:bank:Checking` for a bank register, `liabilities:credit cards:Visa` for a credit card, or `expenses:Groceries` for a spending category. For a category it goes by the file's own income or expense flag, or, without one, by whether its transactions add up to money in or money out. A category whose transactions nearly all have an equal and opposite one in another account within five days is money moving between your accounts, so its suggestion is under `equity:transfers`. What a category is called doesn't decide any of this.

What you say about a parent covers its children: with `Food` as `expenses:food`, `Food:Groceries` becomes `expenses:food:Groceries`. Change the child's own row if you want a different name.

A file exported from a single account, with no account list, takes its account name from its `Opening Balance` line, or failing that from the file name.

[Categorize and Review All](quickbooks.md#review-before-importing) work as they do for QuickBooks.

## Did everything arrive?

Before the import and after it, Ledgeline counts the file's own lines and looks for each transaction, note, check number and class in your journal, one by one. It also compares the date and total of each record with the entry written for it. The count doesn't use anything the import itself worked out, so a mistake in how Ledgeline reads the file shows up as something missing.

- **Everything arrived** means just that, and that each account comes to what the file has for it. **How that was counted** has the figures, and accounts for the rest: a transfer that is in the file twice is one entry, and records left out are counted apart.
- **2 accounts won't have the balance they have in the app the file is from** says how much each differs, why, and which records make the difference. See [Balances that differ](#balances-that-differ).
- **3 things didn't arrive** lists each one with its line number in the file. That is a fault in Ledgeline, so please report it. The line numbers and the letter each line begins with are enough.
- **How that was counted** also names the lines nothing uses, such as payees' addresses, and lists share splits first: the number of shares isn't changed, so you have to correct it yourself.
- When the journal can't be read again after the import, the page says that it couldn't be checked. Nothing is known to be missing then.

If you imported the file before with an older version, entries already in your journal may lack a note the file has. The page lists those, and [Fill in missing details](#fill-in-missing-details) can add them.

From a terminal, `--strict` makes anything missing an error, before a line is written, and a balance that differs for a reason you haven't been asked about. See [Books from another app](../cli/ledgeline.md#books-from-another-app).

### Balances that differ

The records of an account, its opening balance among them, add up to its balance in the app you exported from. Ledgeline adds them up from the file's own lines, and compares that with everything your journal has in the account from the first day in the file to the last. An account with an opening balance in the file had nothing before that, so there everything earlier counts too. Under each account in the list is whether the two are the same. When they aren't, the reason is one of these:

- **A transfer is in it twice.** The app has the two halves with different amounts, or more than two weeks apart, so nothing shows that they are one, and each was written. Delete one of the two entries. This is said even when two such transfers cancel out, because the balance is wrong in between.
- **A transfer isn't in the account's own list.** Another account has a transfer with this one, and this one doesn't. That is so in the app as well. Look there for which is right. If you typed a correction that makes up for it, the balance is right and nothing is said.
- **An entry of another account is in a category that goes to this account.** You gave a category the account of a register, so its entries count there too. Give the category another account.
- **An entry that isn't from the file has the amount of one that is.** You typed it, or a bank sync wrote it, and the file has the same. If they are the same, delete yours, or say so under [Probably the same](#probably-the-same) before you import. This too is said when several cancel out.
- **An entry isn't in the file.** Your journal has more than the app. That can be right.
- **An entry from before or after the days in this file looks like one in it.** You typed it or the bank has it, with the same amount and up to five days from one in the file: a bank often has a payment a few days later. Or it is a transfer that came with another account's file, and this file has one with about the same amount, up to four weeks from it, that can be its other half. The balance for the days of this file is right. If the two are the same, you have it twice, so delete one of them. If not, all is well.
- **A record has a minus that can mean two things.** Some apps put a minus on every fee and withdrawal of an investment account, and in others it means that money came back. Nothing else in the file says which, so look at the record and turn its amounts round if it is wrong. The balance can be right.
- **Records can't be read**, or **you changed entries** since an earlier import. The file has them another way.

A file that begins in the middle of an account's history is compared for its own days only. Several accounts of the app that go to one in your journal are compared as one. For an investment account it is the cash.

### Compare the balances

The result lists what each account holds now, to check against the app the file came from. If one differs, look first for entries you had in your journal before, and for records left out. If a reconciled balance doesn't match your statement, open the account on the [Reconcile page](../journal/reconciling.md), which helps you find what differs.

## What gets written

Each QIF transaction becomes one hledger transaction:

- the payee as its description, or the memo when there is no payee;
- the check number (`N`) as its code, `(1041)`;
- the transaction's memo as a comment on its first line, unless it is the description already;
- a posting to the account it was in;
- one posting per split line, each with its own memo, or one posting to the category or transfer account. Split lines to the same category with nothing to tell them apart are added up, but each transfer keeps a line of its own;
- the class (`LFood/Household`) as a `class:` tag on that posting. When the file has a tag list with both `Ann` and `Lake` in it, `LFood/Ann:Lake` is two tags, and the posting gets a `class:` for each. A class that only a split transaction's own category line has goes on the split in that category;
- an `id:` tag, described under [Importing again](#importing-again);
- amounts in your journal's default commodity, as for QuickBooks.

Text that would mean something to hledger is changed just enough to stay text. A payee that starts with `(`, `*` or `!` gets an empty code in front, `() (K.17)HARBOR MARKET`. In a memo, `8841: HARBOR` is written `8841 : HARBOR` so it isn't a tag, and `[12/31]` is written `[ 12/31]` so it doesn't change the posting's date. A `;` becomes a comma. An account name loses empty parts and double spaces: `Food:` is `Food`. The same goes for every import on this panel.

```journal
2026-01-05 * (1041) Harbor Market  ; Weekly shop and a hardware run, id: qif-3f1c0a9d2b7e4410
    assets:bank:checking          $-142.37
    expenses:food:Groceries         $96.12  ; Produce and pantry
    expenses:household:Supplies     $31.25  ; Light bulbs
    expenses:food:Snacks            $15.00
```

If a transaction's split lines don't add up to its total, the difference goes to `Uncategorized` with a memo saying so, and Ledgeline imports the file instead of refusing it.

### Categories and tax

What Quicken says a category is for becomes the note on its account. When the category is marked for tax, the account also gets tags for the form and the line on it:

```journal
account expenses:Gifts:Charity  ; Gifts to registered charities, type: X, tax: Schedule A, tax-line: Cash charity contributions
```

A QIF file has the line in words or as a number. Ledgeline knows the common US numbers. It writes any other as it is, `tax: 4592`, and a category that is only marked as tax-related gets `tax: yes`. To add up a year by tax line, pivot on the tag: `hledger bal tag:tax --pivot tax-line`.

### Notes

A transaction can have more notes than its memo: a second memo line, a memo that wrapped onto the next line, or the message under a payee's address. All of them are written after the memo, with ` / ` between them.

### Cleared status

`C*` and `Cc` (cleared) are written as hledger's `*`. So are `CX` and `CR`, and what is [reconciled](#reconciled-entries) is recorded besides. `C!` is written as pending, `!`.

The two sides of a transfer clear on two statements. When both have the same mark, it goes on the transaction. When they differ, each goes on its own posting:

```journal
2026-01-20 (12) To savings  ; Roof, id: qif-42d7a0da2a5cea0f
    * assets:bank:checking    $-50.00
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

2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:800.00, from-import:
    assets:bank:checking      $0.00  = $760.00
```

Everything in checking through January 12 is reconciled, except the groceries. `statement:` is the total of what is reconciled, so it should be the balance on the statement you last reconciled. The `= $760.00` is the balance of the whole account, with the groceries in it. `from-import:` says that Ledgeline worked these figures out. If someone later changes, adds or deletes an entry from before that day by hand, hledger stops and reports the difference.

Your next statement picks up from there on the [Reconcile](../journal/reconciling.md) page. You can also reopen the imported one there and check it against the paper. Once you have, the balance is yours: the `from-import:` tag goes, and later imports don't change it.

To see an account's reconciled balance from a terminal, leave out what is outstanding:

```sh
hledger -f main.journal balance assets:bank:checking not:tag:outstanding -e 2026-01-13
```

If more of an account's transactions are not reconciled than are, or your journal has entries in it that the file doesn't know about, the marks are the other way round: each reconciled line gets `reconciled:` with the date, and the entry has an `only-tagged:` tag, which says that nothing else is reconciled. Use `tag:reconciled` in place of `not:tag:outstanding`.

Each account's row gives its last reconciled day and balance before you import, and asks:

> Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. Does that match your last statement?

That balance is what is reconciled, so it can be far from what the account holds now. The line under it is the [whole balance](#balances-that-differ), reconciled or not. Compare the reconciled one with the statement, and answer **Yes** or **No**. Either way you can import: the answer is for you, and isn't written. When the file has a last statement of its own with another figure for that day, the row says so. The figure is lower or higher than the statement's when:

- a reconciled record [can't be read](#records-it-cant-read) and is left out, which the panel tells you;
- the account's opening balance was never reconciled in the source app;
- the export starts after the account does, so what was reconciled before then isn't in the file.

You can import one file per account, or per year, in any order. When a file adds entries from before a day that an earlier import closed, both figures for that day are worked out again and saved with the entries, and the panel says so. A statement you reconciled yourself is different: its balance came from your bank, so it stays, the new entries are marked as not on that statement, and only the balance of the whole account moves. An import stops, and writes nothing, when it would change an entry on a statement you reconciled, or when a balance you wrote in the journal wouldn't be true any more.

Some accounts get their marks and no balance entry, and the panel says which:

- Two accounts of the file that you map to one account. Their statements are separate, so no one balance is right for both.
- Shares in an investment account. Its cash is recorded like a bank account's.
- An account your journal already has reconciled through a later day.
- An account where the balance can't be shown to hold on that day, because its last transaction by then comes from a CSV file or from a file outside the journal's folder. The panel says so in the result.
- An account whose last reconciled day has a line of an entry from a later day. A paycheck of January 8 puts money in savings, and savings has it on January 5. hledger counts that line on the 5th, but it is written below everything of that day, so a balance check there would miss it. This happens to a few accounts when the two sides of a transfer have different dates.

Some investment actions, such as `DivX`, move money through another account and nothing in their own. A reconciled mark on one of those has no line to go on. The panel counts them.

### Transfers written twice

A transfer between two accounts that are both in the file appears in both registers; Banktivity always writes it that way. Ledgeline keeps one copy. A plain transfer is dropped when the other account's register has a transaction on the same date moving the same amount back to it: the other copy of the transfer, or a split line `S[Account]`. When both copies are plain transfers, the one earlier in the file is kept. Two identical transfers on the same day stay two, because each copy is matched once. The dropped copy's memo and check number, when they say something else, are written on the posting for its account, as above.

The two registers can have different dates for one transfer, such as when a bank takes a few days. A transfer with no other copy on its own day is paired with one that is left, up to two weeks away: as many as can be paired, and then the nearest. It is one transaction with the earlier date, and the posting for the other account has the other date, as `date: 2026-01-07`. A split keeps its own date. Each account then has the money on the day its register does, and each statement stays right. That is so even if the two weren't one transfer, as each register has what it had.

Capital letters and spaces in the name of the other account make no difference, as long as it can only be one account.

It works the same way when each account is in a file of its own, whichever you import first. The transaction in your journal then has the `id:` of both sides, so importing either file again changes nothing. If one file has only the plain transfer and the other has it as part of a split, such as a paycheck that puts some of itself in savings, the split is what stays. Its line for the other account has what that side said: the note, the check number as `No. 1042`, the payee when it is another one, the posting date and what is reconciled. A comment above an entry that a split replaces is kept too.

Losing a transfer is worse than having one twice, so two sides from two files are joined only when the entry in your journal is certain to be the other side. It has to have the `id:` a QIF import gave it, with the date it was imported with, and a split also its payee; its line has to be in exactly the account the new side is from, with the same amount; and no other transfer can have been joined to that line. Transfers of the same amount between the same accounts on the same day are paired one to one. It doesn't matter which goes with which.

Every other transfer that may be there already is written, and listed under [Probably the same](#probably-the-same) for you to decide. That happens when you have changed the entry since: its date, a split's payee, or the line for the other account, such as one you divided in two or gave a fee. It also happens when you typed the entry, and when two accounts of the file are one account in your journal.

A few are written twice and not listed there. [Balances that differ](#balances-that-differ) says when an account has one. Delete one of the two when you see:

- a transfer whose two sides are more than two weeks apart in the source app, or have different amounts;
- one you have moved by more than five days since;
- a transfer whose other side is in a file Ledgeline doesn't change;
- one you have changed both lines of, or one line more than once, or with an `id:` you edited by hand.

Two sides from two files can have different dates as well. They are joined, and each keeps its date, when the second file goes back far enough to show that its account has no such transfer on the first date. Otherwise the transfer is listed for you to decide. If you import a file of one account and later one of both, an entry you had already doesn't get the other date.

When you say that two are the same and they weren't, a later transfer can't be compared with the entry that is gone, so it isn't listed either.

The joined entry keeps the cleared mark (`*`) it had. If the entry with the split was imported first and only the other account's file says the transfer is cleared, that isn't copied. What is reconciled is.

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
| `Div`, `IntInc`, `CGLong`, `CGMid`, `CGShort`, `MiscInc` | Cash in, from `Investment Income:…` |
| `XIn`, `XOut`, `ContribX`, `WithdrwX`, `Cash` | Cash in or out, against the `L` account |
| `MargInt`, `MiscExp` | Cash out, to the `L` category or `Investment Expenses` |

The action says which way the money goes, and the amount has no sign. When it has one:

- A minus on income or on `RtrnCap` takes money back, as a corrected dividend does.
- A minus on a sale means that its commission was more than the shares were worth, if that adds up. Otherwise a purchase and a sale go the way their action says.
- A minus on a fee or a withdrawal means that money came back, unless your app writes one for all money that goes out. Ledgeline looks at the other half of the transfer, then at the purchases in the file, then at the other withdrawals and fees. An amount without a minus goes the way its action says. Some apps write a minus on everything that goes out. When the purchases in a file have one, the whole file is read that way, and a fee or a withdrawal without a minus is money that came back. Ledgeline 0.5.1 and earlier ignored the minus. If you imported the file with one of those, import it again: the entries that change are listed, and **Use the export's** puts them right. When every fee and withdrawal has a minus and the purchases have none, both are possible, so each is listed under [Balances that differ](#balances-that-differ) for you to check.

An action ending in `X` (`BuyX`, `SellX`, `DivX` …) moves the cash through the `L` account instead of the investment account's own cash. `MiscExpX` and `MiscIncX` can have both a category and an account there, as `LFees|[Checking]`: the fee is in `Fees`, and `Checking` paid it.

The commodity is the security's ticker from the file's `!Type:Security` list (`ACME`), or the name the record uses when the file has no list (`"ACME Index Fund"`, quoted because it has spaces). When the price times the shares isn't exactly the value, the total is written instead (`40 ACME @@ $2003.10`).

A trade with no security or no share count is written as the money it moves, with whatever the record says in the memo. A stock split, or an action Ledgeline doesn't know, is written as a zero-amount transaction with the action in its memo, so every record in the file shows up in your journal. Adjust holdings for a split by hand.

## Importing again

QIF has no transaction ids, so Ledgeline makes one for each transaction from its date, account, amount and payee, plus a count that tells identical transactions on the same day apart. The id is written as an `id:` tag starting `qif-`. Importing the same file again, or a later export that overlaps it, skips the transactions already in your journal. The comparison works exactly as described for [QuickBooks](quickbooks.md#importing-again), including the list of rows your journal holds differently and the **Keep mine** / **Use the export's** choice for each (`--update-changed` from a terminal). A different cleared mark is not a difference: you mark transactions as you reconcile them, and those marks stay, even on a transaction you update. So do the `reconciled:` and `outstanding:` tags. The one exception is a reconciled line that gets another amount: the statement it was on has the old one, so unless the file says the line is reconciled it is marked `outstanding:`, and the result says so.

Transactions you have reconciled in the source app since then are recorded as [reconciled](#reconciled-entries) the next time you import its export, along with the new ones. Books that were imported before Ledgeline recorded this are left as they are, unless you fill in missing details.

Importing one account's file and then the other account's file joins the two sides of each transfer between them, or asks you about the ones it can't be sure of. See [Transfers written twice](#transfers-written-twice).

If you change a transaction's date, amount or payee in the source app and export again, it gets a new id and is written again as a new transaction. Delete the old copy by hand.

### Fill in missing details

Ledgeline used to read less of a QIF file than it does now: many notes, check numbers, classes and reconciled marks were left behind. To add them to books you imported then, drop the same file again. Nothing is imported twice, and the page offers to **Fill in missing details**: "What you imported before is missing 211 notes, 91 check numbers and 1,509 reconciled marks that this file has."

**Show what would be added** lists every entry and what it gets. Then press **Fill in**. When the file has new transactions too, tick the box first, and the button reads **Import and fill in**. Everything is written in one save.

Only empty places are filled:

- A payee, date, amount or category is never changed, whether it is the file's or yours.
- A note, check number or class goes where there is none. Where you have written something else, yours stays, and the page counts what it left out.
- An account gets the note and tax tags its category has in the file, where it has none.
- An entry you have changed since is matched line by line, by amount. A line that is gone gets nothing.
- An entry in a file Ledgeline doesn't change, such as one outside your books' folder, is left alone.

The second time there is nothing left to fill in. It works for every whole-book import on this panel. From a terminal, use `--fill-details`.

### Probably the same

If you typed some entries by hand, or downloaded them from the bank, before you import the file, they have no id in common with it. The page lists the new entries that look like one of those under **Probably the same**, with yours beside each. Two look the same when they move the same amount in the same account, on the same day, or for the same payee up to five days apart, because a bank dates a check when it is paid. Each entry of yours stands for one of the file's at most.

Those in the list aren't added. Yours stay as they are and get the file's id, so the next import knows them. An `id:` that the bank gave one stays too. Tick any that is a different transaction to add it. An entry you change in the [review](#where-everything-goes) is always added. **Import** waits until you have the whole list in front of you.

Leaving out a transaction you really made is worse than having one twice, so everything else is added:

- Entries that look like ones an earlier file from the same app brought in. They have ids of their own, so a coffee on 1 February isn't last month's coffee from the same place.
- Entries with another amount, even on the same day with the same payee.
- Entries that look like ones in a file Ledgeline doesn't change, such as one outside your books' folder. It couldn't give yours an id.
- Entries that look like ones dated before or after everything in the file.

Some are the other way round. They are ticked at first and are added, so something may be there twice. If the two are one, clear the tick. Under each is what that does to your entry. Ledgeline never changes an entry of yours, except to give it the file's id, unless you clear a tick.

- A new entry that may be the other side of a transfer you have, when the file doesn't show that it is. See [Transfers written twice](#transfers-written-twice).
- A new entry that does more than the one you typed: you typed $100 to savings, and the file has the whole paycheck that $100 is a part of.
- A new entry that moves money in an account of yours, when neither your entry nor another one of yours has that. You typed a paycheck of $900 without its $100 for savings, and savings has no deposit of $100 within five days either. When there is one, all the money is there, so the new entry is left out and the deposit gets an id as well.

A paycheck you typed without its line for savings gets that line when you clear the tick. Your line for the rest, the only other one there is, has so much less. No line of yours is taken out, and none for another account of yours is changed. When Ledgeline can't tell which line the money is in, clearing the tick only gives your entry the file's id, and it says what isn't written and why.

It won't join two when that would lose something. If you have given a line a date of its own, a balance check or another amount, **Import** tells you which entry it is and writes nothing. Tick that one, and take one of the two out afterwards. The same goes for two new entries that you say are one line of yours.

After the import, the page lists each one it left out beside yours, and the count of what arrived has them as "left out, matched to yours". To add one after all, delete the `id:` tag shown under it from your own entry, import the file again, and tick it in the list.

The command line adds them all, and says how many there are.

## What QIF can't carry

- **Currencies.** QIF has no currency field. Every amount is written in your journal's default commodity (`D`), or in the currency it uses most, and never in the shares of an investment. Something with a cost counts as an investment unless Ledgeline knows it is a currency or your journal spends it more often than it buys it. For a second currency, import its file into a journal whose default is that currency, or edit the amounts afterwards.
- **Budgets, scheduled transactions and attachments.** Banktivity and Quicken don't export them.
- **Past statements.** The file says which entries are [reconciled](#reconciled-entries), not on which statement, so each account is recorded as reconciled once, on its last reconciled day.
- **Share lots and price history.** Shares come in with their cost (see [Investments](#investments)), but specific lots and stock splits don't, and a `!Type:Prices` list is skipped. hledger can still value holdings from the trade prices with `--infer-market-prices`.
- **Memorized transactions** (`!Type:Memorized`) are skipped.

## From a terminal

```sh
ledgeline import -i Banktivity.qif -j main.journal
```

The file is recognised as QIF from its name or contents. As with QuickBooks, `-o`, `-r` and the balance options are refused, every name has to be mapped first, and `--dry-run`, `--update-changed` and `--fill-details` work.

If some records [can't be read](#records-it-cant-read), nothing is written and every one of them is listed. Correct them, or give `--skip-problems` to import the rest without them.
