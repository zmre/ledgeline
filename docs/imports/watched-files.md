---
title: Watch for files
description: "Import CSV downloads or Apple receipt emails from a folder inside your books on every sync: globs and folders, files left in place, duplicates skipped by hledger's .latest and dedup uid, Sync now and automatic sync."
order: 18
tags: [imports, watched-files, csv, apple, sync]
---

# Watch for files

A watched source imports files you save into your books folder, on every sync, without dropping each one on [New transactions](new-transactions.md). Point it at the place your bank's CSV downloads land, or at a folder of Apple receipt emails, and choose the rules file that reads them. **Sync now** and automatic sync then import whatever is new.

There are two kinds:

- **CSV files**: a pattern such as `downloads/chase-*.csv`, read with the rules file you choose.
- **Apple receipts**: a folder of `.eml` files, the "Your receipt from Apple." emails saved from your mail app. Each receipt becomes one row per item, read with the Apple receipts rules file.

For an API instead of files, see [Importing from an API](fetcher.md).

## Setting one up

In **Imports → Accounts**, choose **Watch for files**, then:

1. pick the kind, CSV files or Apple receipts;
2. give the pattern or folder to watch, relative to your books folder;
3. pick the rules file and the journal the entries go to.

The pattern or folder must be inside the books folder: no `..`, no absolute paths, and no hidden folders. To import your bank's downloads, save them into a folder inside your books (your browser can ask where to save each file).

For Apple receipts, Ledgeline can write the bundled `apple-receipts.csv.rules` for you when you set the source up. Edit its `if` blocks to route each category to your own expense accounts.

## What a sync does

On each **Sync now**, and on automatic sync if it's on, Ledgeline runs your watched sources after your linked bank accounts. For each source it:

1. finds every file that matches the pattern (or every `.eml` in the folder);
2. reads each one through the rules file, the same way [New transactions](new-transactions.md) does;
3. writes the new entries to the journal you chose.

Your files are **left in place**. Ledgeline never moves, renames or deletes them, and keeps no list of which files it has seen. A file that was imported before simply has nothing new in it the next time.

## Duplicates

Skipping what was already imported is hledger's job, exactly as with `hledger import` in a terminal:

- **By date**: hledger's `.latest` file remembers the newest date imported, and rows on or before it are skipped.
- **By id**, when the rules file has `dedup uid %id` and the CSV has an id column: hledger remembers every id it has imported and skips a row it has seen, whatever its date. Use it when a download can include an older row you haven't imported yet, which the date alone would skip, or a row dated in the future, such as a scheduled payment. By date, a source that has imported a future row stops until that date, and says so.

hledger keeps that progress per data file name. Ledgeline hands it every file of one source under the same stable name, so `chase-2026-03.csv` and `chase-2026-04 (1).csv` count as one stream: overlapping downloads import each row once. Between runs, the progress is kept in the `.ledgeline-sync-<device>.toml` files in your books, so every computer sharing them skips the same rows. See [A ledger shared between computers](bank-sync.md#a-ledger-shared-between-computers).

Overlap is fine and even useful. Download a few days more than you need, and let hledger drop the repeats.

## Apple receipts

Your card shows one `APPLE.COM/BILL` charge. Apple's receipt email says what it was for. With the receipts watched, each line item becomes its own transaction against a clearing account:

1. In your card's rules, send Apple's charges to `assets:clearing:apple`.
2. Save Apple's receipt emails as `.eml` files into the watched folder (drag them out of Mail, for example).
3. Sync. Each item is booked from the clearing account to its expense, with its share of the tax, and tagged `order:` with Apple's order id.

When every charge has its receipt, `assets:clearing:apple` is back to zero. [Transfer matching](../journal/transfer-matching.md#itemized-receipts-the-order-tag) pairs each card charge with its receipt's items through the shared `order:` tag.

A receipt whose items don't add up to its total is rejected rather than imported. Refunds, hardware orders and receipts paid partly with store credit aren't supported yet.

### Receipts from other storefronts

A `$` on a receipt is the dollar of the storefront it came from: CAD on a Canadian receipt, AUD on an Australian one. `¥` is JPY in Japan and CNY in China. Receipts name their storefront in their links and in the email's headers. A receipt that names no storefront, or two that disagree, reads `$` as USD and `¥` as JPY, and the sync says how many receipts were read that way. Other symbols, such as `€`, `£`, `HK$` and `₹`, are always one currency.

When the guess is wrong, say which currency `$` and `¥` are with `currency` on the source in `ledgeline.toml`. Ledgeline never writes this key, so add it by hand:

```toml
[[sync.source]]
id = "apple"
kind = "apple-email"
currency = "CAD"
# … the rest as Ledgeline wrote it
```

The code is three capital letters. It wins over what the receipts say.

The bundled rules file writes any dollar (USD, CAD, AUD, NZD, HKD, SGD or TWD) as `$`, the dollar your journal already uses. An amount in any other currency is written with its code: `EUR 9.99`, or `9,99 EUR` if that's how your journal writes euros. If your journal uses a symbol, such as `€9.99`, set it in the rules file:

```
if %currency ^EUR$
  currency €
```

## When something is wrong

The source's row in Imports → Accounts says what stopped it:

| Problem | What to do |
| --- | --- |
| A file or folder is missing | The rules file, the journal, or the watched folder was moved or renamed. Edit the source to point at it again. |
| Outside the books folder | The pattern names something outside the books folder (or through a link out of it). Watch a folder inside the books instead. |
| An error from hledger | The rules file can't read the file. Open the file on [New transactions](new-transactions.md) with that rules file to see the full message, and fix the rules in [Edit Rules](rules-editor.md). |
