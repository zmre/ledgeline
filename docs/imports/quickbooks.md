---
title: Importing from QuickBooks
description: Export the Journal report from QuickBooks Online and bring it into your hledger journal.
order: 40
tags: [imports, quickbooks]
---

# Importing from QuickBooks

Ledgeline imports the **Journal** report from QuickBooks Online. That report is already double-entry: every transaction appears as a numbered group of debit and credit rows followed by a total row. hledger's CSV rules can't read that shape, so Ledgeline reads it itself and writes the transactions straight into your journal. No rules file or CSV is involved.

> [!NOTE]
> **Exporting the Journal from QuickBooks Online**
>
> 1. Go to **Reports** and search for **Journal**.
> 2. Set the report period. **All dates** is a good choice. Re-importing skips transactions that are already in your journal, matched by QuickBooks' transaction number (Trans #), which Ledgeline stores as an `id:` tag.
> 3. Optionally, use **Customize** to add the **Vendor**, **Customer** and **Class** columns. Ledgeline keeps them as tags when they are present.
> 4. Run the report.
> 5. Choose **Export**, then **Export to Excel**, to download an `.xlsx` file. Use the Excel export rather than CSV, because it includes more of the data Ledgeline needs.

## Import the file

Open **Imports → New Transactions** and drop the `.xlsx` file, or press **Choose file…**. Ledgeline recognises a QuickBooks Journal report from the file's contents, whatever it is named, and the QuickBooks panel replaces the usual rules-file flow.

The panel shows how many transactions and postings it read, plus a sample of the transactions it will write. If every date in the export could be read as either day/month or month/day, it warns you and names the order it chose. Check a few sample dates. If they are wrong, export a wider date range so that some date has a day above 12.

![The QuickBooks Journal import panel: the export instructions, the counts of transactions and postings read, and the first sample transactions](images/quickbooks-preview.png)

## Keep QuickBooks names, or rename them

The panel asks how to name accounts:

- **Keep QuickBooks names** writes each transaction with the account names QuickBooks uses, such as `1520 Computer & Office Equipment`, and declares each account once with its type. No aliases are written. See [Keeping QuickBooks names](#keeping-quickbooks-names).
- **Rename accounts** maps each QuickBooks account to an account of yours with a plain alias. See [Renaming accounts](#renaming-accounts).

![The Account names choice between keeping QuickBooks names and renaming, the suggested one marked, with a line explaining the selected mode](images/quickbooks-name-mode.png)

Ledgeline suggests one, and marks it **(suggested)**. A ledger that already uses the export's names (declared or posted to) keeps them. One whose aliases already map them renames. A first import into a ledger with no transactions keeps the names, since there is no chart of accounts there to map onto. A first import into books that have transactions of their own renames, so the QuickBooks names don't sit beside yours. Switching modes before you import costs nothing: Ledgeline reads the export again in the other mode.

Nothing is stored to remember the choice. The journal itself is the record: after a first import that kept names, the journal uses them, so the next import suggests keeping them again.

Only QuickBooks exports can keep their names. Other whole-book imports, such as QIF, always map their accounts.

## Add the Account List

The Journal report names accounts but doesn't say what kind each one is. QuickBooks' **Account List** report does. Add it beside the export and Ledgeline uses its **Type**, **Detail type** and **Description** to declare the accounts the import adds. It is optional.

> [!NOTE]
> **Exporting the Account List from QuickBooks Online**
>
> 1. Go to **Reports** and search for **Account List**.
> 2. Run the report, then choose **Export**, then **Export to Excel**. A CSV export works too.

In the QuickBooks panel, press **Add Account List…** and choose the file. Ledgeline finds the header row by its column names, so extra or missing optional columns (Description, Total balance) don't matter, and it skips the title, the TOTAL row and the footer. **Replace…** reads a different file and **Remove** lets go of it. Nothing is written until you declare or import.

The panel then says how many accounts the list has and how it lines up with the export:

- accounts in the list that this export never uses. These are listed but not declared.
- accounts in the export that the list doesn't name. Their types fall back to the account number and the postings, as with no list.

The Account List names a sub-account as `Parent:Child` with the number in its own column, while the Journal report puts every number in front of its own part of the name. Ledgeline rebuilds the Journal report's spelling, such as `1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr`, to match the two.

From a terminal, give it with `--account-list FILE`.

### Types and tags from the Account List

Each QuickBooks Type and Detail type becomes an hledger type and the tags Ledgeline's reports read:

| QuickBooks Type | Detail type | hledger type | Tags |
| --- | --- | --- | --- |
| Bank | any | Cash (C) | |
| Accounts receivable (A/R) | any | Asset (A) | `bsgroup: Accounts receivable`, `kpi: receivable` |
| Other Current Assets | Undeposited Funds | Cash (C) | |
| Other Current Assets | Inventory | Asset (A) | `bsgroup: Inventory` |
| Other Current Assets | Prepaid Expenses | Asset (A) | `bsgroup: Other current assets`, `kpi: prepaid` |
| Other Current Assets | any other | Asset (A) | `bsgroup: Other current assets` |
| Fixed Assets | any | Asset (A) | `bsterm: noncurrent`, `bsgroup: Fixed assets` |
| Fixed Assets | Accumulated … | Asset (A) | as above, plus `valuation: depreciation` |
| Other Assets | any | Asset (A) | `bsterm: noncurrent`, `bsgroup: Other assets` |
| Other Assets | Accumulated … | Asset (A) | as above, plus `valuation: depreciation` |
| Accounts payable (A/P) | any | Liability (L) | `bsgroup: Accounts payable`, `kpi: payable` |
| Credit Card | any | Liability (L) | `bsgroup: Credit cards` |
| Other Current Liabilities | Deferred or unearned revenue | Liability (L) | `bsgroup: Other current liabilities`, `kpi: deferred-revenue` |
| Other Current Liabilities | any other | Liability (L) | `bsgroup: Other current liabilities` |
| Long Term Liabilities | any | Liability (L) | `bsterm: noncurrent`, `bsgroup: Long-term debt` |
| Equity | any | Equity (E) | |
| Income | any | Revenue (R) | |
| Other Income | any | Revenue (R) | `issection: other` |
| Cost of Goods Sold | any | Expense (X) | `issection: cogs` |
| Expenses | Advertising/Promotional | Expense (X) | `kpi: sales-marketing` |
| Expenses | Legal & Professional Fees, Office/General Administrative Expenses | Expense (X) | `kpi: ga` |
| Expenses | Interest Paid | Expense (X) | `issection: interest` |
| Expenses | Income Tax Expense | Expense (X) | `issection: tax` |
| Expenses | any other | Expense (X) | |
| Other Expense | Depreciation, Amortization | Expense (X) | `issection: depreciation` |
| Other Expense | Income Tax Expense | Expense (X) | `issection: tax` |
| Other Expense | any other | Expense (X) | `issection: other` |

What the tags do is described in [Holdings tags](../holdings/tags.md) (`valuation:`), [Startup metrics](../reports/startup-metrics.md) (`kpi:`) and [Settings → Accounts](../settings/accounts.md) (`bsgroup:`, `bsterm:`, `issection:`). A tag a parent account already gives isn't repeated on its sub-accounts. The account's Description becomes the declaration's note, which Settings → Accounts shows and edits.

## Keeping QuickBooks names

In keep mode the panel lists every account the import will write, with:

- its name. A name hledger can't read as it is gets changed, and the panel lists each change above the table. A `;` becomes `,`, a `#` becomes `No.`, a leading `(` or `[` and its closing partner are dropped (hledger would read the line as a virtual posting), and runs of spaces become one. The same QuickBooks name always becomes the same account, so re-imports keep matching.
- its type, in a menu.
- where the suggested type came from.
- the QuickBooks type and detail type, the tags and the note it will be declared with.

Parent accounts appear too, marked **(parent)**, so `6000 Sales and Marketing` is declared along with `6000 Sales and Marketing:6001 Sales & Marketing Tools`.

![The accounts to declare in keep mode with an Account List attached: each account with its type menu, where the type came from, and the tags it will be declared with](images/quickbooks-keep-accounts.png)

### Every type is yours to confirm

The suggested type comes from, in order:

1. the Account List, using the table above;
2. the account number: an account whose own name starts with a number of three or more digits is an asset when that number starts with 1, a liability with 2, equity with 3, revenue with 4, and an expense with 5 to 9;
3. the postings: an account whose postings add up to a credit is suggested as revenue, one adding up to a debit as an expense. This is a weak guess, so check it.

An account with nothing to go on has an empty menu, and **Import** waits until you pick a type for it. A type that is only a guess from the postings is marked in amber, and the page starts there. Check each row and change any type that is wrong. Picking a type other than the list's drops the list's tags for that account, since they describe the list's type.

### What Import declares

**Import** writes one `account` directive per account, with its type, tags and note, and then the transactions, in one save:

```journal
account 2005 Northbank Credit Card  ; type: L, bsgroup: Credit cards
account 6300 Professional Fees  ; type: X, kpi: ga
account 6300 Professional Fees:6310 Legal Fees  ; Outside counsel only
account 1520 Computer & Office Equipment  ; type: A, bsterm: noncurrent, bsgroup: Fixed assets
account 1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr  ; valuation: depreciation, Straight line - three years
```

A sub-account inherits its parent's type and tags, so `6310 Legal Fees` repeats neither. The note is the list's Description; a `;` in it becomes `,` and a `:` that would read as a tag becomes ` -`.

The declarations go where [Settings → Accounts](../settings/accounts.md) puts a new account: beside the nearest declared parent, else in the file that already declares accounts, else in a file with no transactions (such as a new ledger's `accounts.journal`), else the main journal. They never go into a file outside your books' folder.

An account your journal already declares is never declared again. When the Account List has tags it lacks, the panel lists them under **Already declared**, and **Import** adds them to the existing directive. When the list's type disagrees with the declared one, the declaration is left as it is and the panel says so.

A QuickBooks account your journal already maps with an alias keeps that mapping.

## Renaming accounts

### Create the accounts you want first

QuickBooks account names such as `1520 Computer & Office Equipment` won't match the accounts in your journal. Decide what each one should be called in hledger before you map them.

Declare those accounts in [Settings → Accounts](../settings/accounts.md) first. Use hledger's account types (asset, liability, equity, revenue, expense, cash) and hledger-style names such as `assets:equipment:computers`. Their declared types are what the reports use to classify them.

You can map to a name you haven't declared. With the [Account List](#add-the-account-list) added, Ledgeline declares that new account for you, with the list's type, tags and description, when you press **Import**. The type is shown on each row. An account your journal already declares is left exactly as it is. Without the list, its type comes from its name or from what you say it is.

### Map the QuickBooks accounts

Every QuickBooks account has a row under **Where everything goes**. The ones your journal doesn't know yet are under **Please check**. Click **Choose an account** and type one of yours, with the accounts already in your journal offered as you type, or click **What is it?** and pick from the list, and Ledgeline suggests an account. [Everything on that page](qif.md#where-everything-goes) works from the keyboard.

![Three QuickBooks accounts to check, with the account each one becomes, the first one circled](images/quickbooks-mapping.png)

Nothing is written until you press **Import**. It keeps each QuickBooks name on your account, in an `original:` tag:

```journal
account assets:equipment:computers  ; type: A, original: 1520 Computer & Office Equipment
```

You can see and change these in [Settings → Accounts](../settings/accounts.md). The next export asks nothing about them. A plain `alias` line for a QuickBooks name works too, and [Account Aliases](../settings/account-aliases.md) shows those.

What you say about a parent account covers its QuickBooks sub-accounts too. With `1520 Computer & Office Equipment` as above, `1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr` becomes `assets:equipment:computers:1521 Computer & Equipment - Accum Depr`. Change the sub-account's own row if you want a different name for it.

Of the aliases, only plain ones count. A `/regex/` alias in your journal is never applied to QuickBooks names, so an account it would have matched still shows as unmapped.

**Import** stays disabled until every account in the export has one of yours, and the note beside it says how many are left.

![The disabled Import button with its note, which says how many names need an account first](images/quickbooks-import-button.png)

## Review before importing

Once every account is mapped, **Review Unknowns** and **Review All** appear above **Import**. They open the same card-by-card [review](../journal/review.md) as a CSV import, over the transactions the export would write. Press <kbd>u</kbd> or <kbd>r</kbd> to open them from the keyboard.

A QuickBooks transaction counts as uncategorized when its account maps to an unknown account, such as an alias that sends QuickBooks' Uncategorized Expense to `expenses:unknown`. You can categorize, rename and mark transactions reviewed, and fix similar ones already in your journal. Nothing is written until you press **Import**, and **Import** is always available. See [Review before writing](new-transactions.md#review-before-writing) for how the write applies your edits.

**Remember as a rule** isn't offered here, because a QuickBooks import has no rules file. Change where its QuickBooks account goes instead.

The cards always show each transaction as the export has it, even one you edited in an earlier review of the same import. Your edits are kept and written with the import.

## What gets written

Press **Import**. Ledgeline writes each new transaction into the journal file where its date belongs. In a journal split into yearly `include`d files, a multi-year export lands in the right year files.

Each transaction carries:

- an `id:` tag holding QuickBooks' Trans #;
- each line's own memo (QuickBooks' Description column) as that posting's comment;
- `class:`, `customer:` and `vendor:` tags on each posting, when those columns were in the export;
- a `customer:` tag from the line's Name on revenue, deferred revenue and receivable lines (see [Customer names on each line](#customer-names-on-each-line));
- the payee name as its description, or the QuickBooks transaction type plus the first memo when there is no payee;
- amounts in your journal's default commodity (its `D` directive), or else the commodity your journal uses most.

```journal
2017-01-03 Office Depot  ; id: 615
    assets:equipment:computers        $49.99  ; Monitor arms, vendor: Office Depot
    assets:bank:checking             $-49.99  ; Monitor arms
```

Every line of a QuickBooks transaction becomes its own posting, even when several lines use the same account. Lines are combined only when they have the same account, memo and tags. Such lines would read identically anyway, and combining them avoids writing a row of `$0.00` postings.

### Customer names on each line

Every line of a QuickBooks journal entry has its own **Name**, and on an invoice or a revenue recognition entry that Name is the customer. When a line has a Name and no Customer column value, Ledgeline writes the Name as a `customer:` tag on that posting, but only if its mapped account is one of these:

- a revenue account
- an account tagged `kpi: deferred-revenue`
- a receivable: an account tagged `kpi: receivable`, or an asset account whose last name segment contains `receivable` and that has no other `kpi:` tag

The account is checked against your journal's own declarations, so declare and tag the accounts before importing. Names on expense lines, usually vendors and employees, do not get a `customer:` tag.

```journal
2026-01-31 Globex  ; id: 2210
    liabilities:deferred-revenue          $2,000.00  ; customer: Globex
    revenue:subscriptions:enterprise     $-2,000.00  ; Annual plan, January, customer: Globex
```

This is what the [startup metrics](../reports/startup-metrics.md#customer-tags) on Insights read to build per-customer figures, so books kept in QuickBooks get them without editing each import. Lines with different customers are never combined, even when they use the same account and memo.

A tag value ends at a comma in hledger, so commas in a class, customer or vendor name are written as spaces: `Acme, Inc.` becomes `customer: Acme Inc.`.

Re-importing an export made before this version updates those journal entries once. Earlier versions combined same-account lines with the same memo into one posting, so an entry whose lines name different customers now has more postings than your journal's copy (for example 4 → 6). It is reported as changed, and choosing **Use the export's** for it (below) splits it into the per-customer lines. After that, re-imports find it unchanged. A Name that only adds a `customer:` tag to a line that wasn't combined is not a change, so those entries keep their old comments.

The result panel says how many transactions were imported. If any journal file ended up out of date order, it offers to re-sort that file. With **Settings → Journal → Keep in date order** on, Ledgeline re-sorts every file the import wrote to, and the panel says how many transactions moved.

## Importing again

Before writing, Ledgeline compares every transaction in the export with the transactions already in your journal, by their `id:` tag. The comparison covers every file in the journal.

- A transaction whose id isn't in the journal is written.
- A transaction already in the journal, unchanged, is skipped.
- A transaction already in the journal with different details is listed under **rows your journal holds differently** and left alone, unless you choose the export's version for it (below). From a terminal, each one is listed by id along with what differs, such as `postings: journal has 2, export has 18`.

This means you can export **All dates** every time, or overlapping periods, without creating duplicates.

Each row in that list shows its Trans #, the journal's date and description, and a table of what differs: **Field**, **In your journal** and **In the QuickBooks export**, with the differing words highlighted. A date from another year shows its year, such as Nov 17, 2025. **Show whole transactions** shows the journal's transaction and the export's in full, side by side. **Open in journal** opens the journal's copy in the editor. If the journal has changed since the list was made, so that the transaction is no longer the one with that Trans #, Ledgeline reads the export again instead of opening the wrong one. The list also refreshes by itself whenever the journal changes.

Each row has a choice: **Keep mine** (the default) or **Use the export's**. **Keep all mine** and **Use all the export's** set every row at once. Nothing is written until you press **Import**, which then replaces each row set to **Use the export's** with the export's dates, description, postings and memos (`--update-changed` from a terminal replaces every one). Its cleared or pending status, code, secondary date and the comment beside its `id:` tag are kept, because QuickBooks doesn't export them. So are a line's `reconciled:` and `outstanding:` tags, unless its amount changes: then the line is marked outstanding instead, because no statement had it at the new amount, and the result says so. Keep yours for any transaction you recategorized by hand, because the update would put the export's accounts back. The result panel lists the Trans # of each transaction it replaced.

Some rows can't take the export's version, and say why:

- More than one transaction in your journal has the same `id:` tag, so there is no way to tell which one to replace.
- Only the status, code or comment differs. A replacement keeps all three, so it would change nothing.

A difference usually means you edited the transaction after importing it, so Ledgeline keeps your version. That includes marking it cleared with `*`, and changing an account mapping after the first import. Both make the old transactions differ from what the export now produces. It also happens when the transaction changed in QuickBooks after you imported it, for example when someone added a line to a journal entry. Your journal keeps the old version until you update it.

Two more things can happen when books and export overlap. **Fill in missing details** adds what the export has and an entry imported before doesn't, such as a memo, only where nothing is written. **Probably the same** lists new transactions that look like ones you typed yourself or read from the bank, and leaves them out unless you tick them. Both work [as they do for QIF](qif.md#fill-in-missing-details). A number of up to seven digits in an `id:` tag is taken for a Trans #, so an entry with one is never in the second list. A bank's own reference numbers are longer.

Matching by Trans # has one limit. QuickBooks numbers transactions per company, so the same Trans # can exist in two different companies. Import each company into its own journal.

## From a terminal

You can run the same import from the command line:

```sh
ledgeline import -i Journal.xlsx -j main.journal
```

Ledgeline detects the QuickBooks format from the file. The `-o`, `-r` and balance options are refused for this format, because there is no CSV, rules file or single statement balance. `ledgeline import --help` lists the remaining options, including `--dry-run`, `--update-changed` and `--fill-details`.

`--names keep` or `--names rename` picks the mode. Without it, the command uses the mode the panel would suggest. `--account-list FILE` reads the Account List:

```sh
ledgeline import -i Journal.xlsx -j main.journal --names keep --account-list "Account List.xlsx"
```

- With `--names keep`, there is nobody to confirm a type, so the command declares only accounts whose type the Account List gives (or that their listed sub-accounts settle). If any account is left without one, it writes nothing and names each, with the type its number or postings suggest. Give an Account List that names them, declare them yourself, or rename instead.
- With `--names rename`, every account still has to be mapped first. With `--account-list`, each new account an alias points at is declared from the list.

`--dry-run` lists the accounts it would declare and writes nothing, declarations included. The command line it prints always includes `--names`, so running it again repeats the same choice.
