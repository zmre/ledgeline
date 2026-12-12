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

## Create the accounts you want first

QuickBooks account names such as `1520 Computer & Office Equipment` won't match the accounts in your journal. Decide what each one should be called in hledger before you map them.

Declare those accounts in [Settings → Accounts](../settings/accounts.md) first. Use hledger's account types (asset, liability, equity, revenue, expense, cash) and hledger-style names such as `assets:equipment:computers`. Their declared types are what the reports use to classify them.

You can map to a name you haven't declared. The import still works, but that account is then only implicit in your journal, with no declared type.

## Map the QuickBooks accounts

Any QuickBooks account your journal doesn't map yet appears in the **Map QuickBooks accounts** table. Each row shows the QuickBooks name and a field for your account, which suggests accounts already in your journal as you type. Fill in as many rows as you like and press **Map accounts**.

![The Map QuickBooks accounts table, first three rows, with the Your account field circled](images/quickbooks-mapping.png)

Each mapping is saved as a plain hledger alias in your main journal, the file you opened. If Ledgeline can't write that file, it uses the first included file that already declares aliases and is writable.

```journal
alias 1520 Computer & Office Equipment = assets:equipment:computers
```

That is the same directive the [Account Aliases](../settings/account-aliases.md) settings tab shows and edits, so you can review or change a mapping there later. Mapped accounts drop off the table as soon as they are saved.

A mapping on a parent account covers its QuickBooks sub-accounts too, following hledger's own alias rule. With the alias above, `1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr` becomes `assets:equipment:computers:1521 Computer & Equipment - Accum Depr`. Map the sub-account separately if you want a different name for it.

Only plain aliases count. A `/regex/` alias in your journal is never applied to QuickBooks names, so an account it would have matched still shows as unmapped.

The **Import** button stays disabled until every account in the export is mapped.

![The disabled Import button with its note: Map every account above before importing.](images/quickbooks-import-button.png)

## Review before importing

Once every account is mapped, **Review Unknowns** and **Review All** appear above **Import**. They open the same card-by-card [review](../journal/review.md) as a CSV import, over the transactions the export would write. Press <kbd>u</kbd> or <kbd>r</kbd> to open them from the keyboard.

A QuickBooks transaction counts as uncategorized when its account maps to an unknown account, such as an alias that sends QuickBooks' Uncategorized Expense to `expenses:unknown`. You can categorize, rename and mark transactions reviewed, and fix similar ones already in your journal. Nothing is written until you press **Import**, and **Import** is always available. See [Review before writing](new-transactions.md#review-before-writing) for how the write applies your edits.

**Remember as a rule** isn't offered here, because a QuickBooks import has no rules file. Change the mapping in [Account Aliases](../settings/account-aliases.md) instead.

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

Each row has a choice: **Keep mine** (the default) or **Use the export's**. **Keep all mine** and **Use all the export's** set every row at once. Nothing is written until you press **Import**, which then replaces each row set to **Use the export's** with the export's dates, description, postings and memos (`--update-changed` from a terminal replaces every one). Its cleared or pending status, code, secondary date and the comment beside its `id:` tag are kept, because QuickBooks doesn't export them. Keep yours for any transaction you recategorized by hand, because the update would put the export's accounts back. The result panel lists the Trans # of each transaction it replaced.

Some rows can't take the export's version, and say why:

- More than one transaction in your journal has the same `id:` tag, so there is no way to tell which one to replace.
- Only the status, code or comment differs. A replacement keeps all three, so it would change nothing.

A difference usually means you edited the transaction after importing it, so Ledgeline keeps your version. That includes marking it cleared with `*`, and changing an account mapping after the first import. Both make the old transactions differ from what the export now produces. It also happens when the transaction changed in QuickBooks after you imported it, for example when someone added a line to a journal entry. Your journal keeps the old version until you update it.

Matching by Trans # has one limit. QuickBooks numbers transactions per company, so the same Trans # can exist in two different companies. Import each company into its own journal.

## From a terminal

You can run the same import from the command line:

```sh
ledgeline import -i Journal.xlsx -j main.journal
```

Ledgeline detects the QuickBooks format from the file. The `-o`, `-r` and balance options are refused for this format, because there is no CSV, rules file or single statement balance. Every account still has to be mapped first. `ledgeline import --help` lists the remaining options, including `--dry-run` and `--update-changed`.
