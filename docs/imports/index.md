---
title: Imports
description: "Bring bank, card, QuickBooks, QIF and other apps' exports into your hledger journal, and manage the CSV rules files that read them."
order: 20
tags: [imports]
---

# Imports

The Imports screen turns a statement you downloaded into transactions in your journal. It reads your existing `*.rules` files the way `hledger import` does, so an import done here gives the same result as one run from a terminal.

Imports has three tabs. Press <kbd>1</kbd>–<kbd>3</kbd> to switch between them. A plain link to Imports opens New Transactions.

- [Accounts](bank-sync.md) lists your bank and card accounts: the ones linked through SimpleFIN Bridge, which sync new transactions for you, and the ones you import by hand, with when each last had a transaction. It also holds the [API fetchers](fetcher.md) and [watched files](watched-files.md) that sync imports alongside your banks. The desktop app only.
- [New Transactions](new-transactions.md) is where you drop a statement file, choose the rules file that reads it, preview the proposed transactions and write them.
- [Edit Rules](rules-editor.md) lists the `*.rules` files beside your journal and lets you edit their settings, column mapping, default accounts and `if` rules.

Account aliases used to be a third tab here. They now live under [Settings → Account Aliases](../settings/account-aliases.md), and Ledgeline forwards an old bookmark to the Imports tab there.

## What you need first

Imports don't need hledger. Ledgeline has its own reader for hledger's CSV rules, checked against hledger's own results, and it reads your rules files and statements itself.

The reader also reads three rules hledger added after 2.0: `merge by` and `merge while`, which join a transaction's rows into one, and `each row`, which makes a posting from each row. They suit exports that spread a transaction over several rows, such as a QuickBooks Journal report. The hledger the macOS and Windows apps bundle reads them too; a released hledger (2.0 and earlier) can't, so with one of those, a file that uses them can't also use one of the features below, which are left to hledger.

A few rules-file features aren't in Ledgeline's reader yet: an unusual `encoding`, `timezone` and time zones in dates, and regular expressions written with features that mean something different outside hledger (`(?i)` flags, for example). A rules file that uses one is imported with hledger instead when hledger is installed (the macOS and Windows apps bundle hledger 2), and otherwise the import says which line it couldn't read. When hledger does the import, Ledgeline asks it to write new entries in the layout hledger 1 used and passes `--ignore-lots`, so an import never writes the gain postings and lot details that hledger infers for a commodity [tracked by lot](../holdings/lots.md). See [hledger 2](../hledger-2.md).

Ledgeline also needs a journal file it can write to. If it was started without one, New Transactions explains that there is nowhere for an import to go, and Edit Rules still works read-only.

## Supported formats

Ledgeline converts whatever you drop into one CSV, then reads that CSV with the rules file you choose.

| Format | Extensions | Notes |
| --- | --- | --- |
| Delimited text | `.csv`, `.tsv`, `.ssv` | Ledgeline guesses the delimiter and the text encoding and tells you when it guessed. |
| OFX family | `.ofx`, `.qfx`, `.qbo` | Each transaction's `FITID` becomes a `fitid` column, which makes re-downloads safe. The check number, name and memo are [columns too](create-rules.md#which-column-is-which). See [re-downloads](new-transactions.md#re-downloading-a-statement). |
| Spreadsheets | `.xls`, `.xlsx`, `.xlsm`, `.xlsb`, `.ods` | Ledgeline reads one sheet and says which. |
| QuickBooks Online Journal report | `.xlsx` | Detected from the file's contents and handled by its own panel. See [Importing from QuickBooks](quickbooks.md). |
| QIF and QMTF | `.qif`, `.qmtf` | A whole set of books from Banktivity, Quicken, Moneydance or GnuCash, handled by the same panel as QuickBooks. See [Importing a QIF file](qif.md). |
| Xero, GnuCash, hledger CSV, YNAB, Monarch, Copilot | `.csv` | Recognised from the column headings and handled by the same panel as QuickBooks. Ordinary bank CSVs still go to the rules screen. See [Importing from other apps](other-apps.md). |

Ledgeline refuses PDF statements. The numbers in a PDF aren't reliably where they appear to be, so Ledgeline asks you to download CSV, OFX/QFX or a spreadsheet from your bank instead. The research behind that decision is in [PDF extraction](../development/pdf-extraction.md).

## What Ledgeline will not do

There is no raw text editor for rules files or journals. The Edit Rules tab covers the settings, the column mapping, the two default accounts and an ordered list of `if` rules. The tab shows anything it can't model safely as read-only and saves it byte for byte. For everything else, open the file in your editor.

Ledgeline also never runs a rules file's `source ... | COMMAND` line, because that would let a file run arbitrary programs. To import from an API, Ledgeline runs the [fetcher](fetcher.md) itself instead. [Security](../development/imports-internals.md#security) in the developer notes explains the full set of guards.

## Pages in this section

- [New transactions](new-transactions.md): drop a statement, check the preview, write it.
- [Bank sync](bank-sync.md): link accounts through SimpleFIN Bridge so new transactions arrive on their own, and fix a connection when it breaks.
- [Importing from an API](fetcher.md): fetch records from Stripe, Mercury, Ramp, GitHub and other APIs with a `.largs` recipe and its rules file, or have the assistant write them.
- [Watch for files](watched-files.md): import CSV downloads or Apple receipt emails from a folder in your books on every sync.
- [Creating a rules file](create-rules.md): let Ledgeline draft a rules file for a statement that has none.
- [Editing rules](rules-editor.md): what the rules editor can change and what it leaves alone.
- [Importing from QuickBooks](quickbooks.md): bring in a QuickBooks Online Journal export and choose where its accounts go.
- [Importing a QIF file](qif.md): bring in the accounts, categories, splits and transfers of a QIF or QMTF export.
- [Importing from other apps](other-apps.md): bring in a Xero, GnuCash or hledger posting-row CSV, or a YNAB, Monarch or Copilot transactions export.

How the import pipeline works internally, and why, is in [Imports internals](../development/imports-internals.md).
