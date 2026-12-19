---
title: Changelog
description: "What changed in each Ledgeline release: breaking changes, new features and fixes, for Ledgeline and Ledgeline Invoicer."
order: 85
tags: []
---

# Changelog

What changed in each release of Ledgeline and Ledgeline Invoicer, newest first. Downloads are on the [GitHub releases page](https://github.com/zmre/ledgeline/releases), and [Install](index.md#install) has instructions for your system. This list starts at 0.4.0.

## 0.5.1 (unreleased)

### New

- **Fetchers and watched folders on Imports → Accounts.** **+ Add a fetcher** runs a `.largs` recipe and **+ Watch for files** imports new CSV files or Apple receipt emails from a folder in your books, each with its rules file. They're listed under **Sources** with Run now, pause, edit and remove, and Sync now runs them after the banks. A connection or fetcher set up on another device says so quietly instead of showing a problem. A fetcher added on another device runs here only after **Allow on this device**, which names the hosts its recipe contacts, and asks again whenever the recipe changes. See [Bank sync](imports/bank-sync.md#fetchers-and-watched-folders) and [Allowing a fetcher on each device](imports/fetcher.md#allowing-a-fetcher-on-each-device).
- **The assistant can write an API import for you.** With permission to propose changes, the assistant can propose a new fetcher recipe (`.largs`) and its rules file. It loads the recipe and runs the rules through hledger before you see them, only ever creates new files inside your books folder, and never writes a `source … |` command. Approve to write them, Undo to remove them. See [Importing from an API](imports/fetcher.md) and [Watch for files](imports/watched-files.md), both new pages.
- **Keep QuickBooks' own account names.** A QuickBooks import can now write each transaction under the account names QuickBooks uses, declaring each account once with a type you confirm, instead of mapping every account with an alias. Ledgeline suggests the mode from your journal: keep for a new ledger, rename for books that already have their own accounts, and whatever the journal already does after that. Names hledger can't read as they are (a `;`, a `#`, a leading parenthesis) are changed the same way every time, and the panel lists each change. From a terminal, use `--names keep` or `--names rename`. See [Keep QuickBooks names, or rename them](imports/quickbooks.md#keep-quickbooks-names-or-rename-them).
- **QuickBooks' Account List gives the accounts their types.** Add the Account List report beside the Journal export (in the panel, or with `--account-list` from a terminal) and its Type, Detail type and Description declare the accounts the import adds, with the type, the balance sheet and income statement tags, the `kpi:` roles and a note. It works in both modes; an account your journal already declares is never declared again, and only gains tags it lacks when the types agree. Without the list, Ledgeline suggests each type from the account number, then from the postings, and waits for you to confirm every one. See [Add the Account List](imports/quickbooks.md#add-the-account-list).
- **Hide problems you've accepted.** In the Problems drawer, **Ignore…** hides one check, or every check, on a transaction by writing a `problems:` tag on it, and the same tag on an `account` directive hides that account's findings. **Ignore problems through** hides every warning and info on entries up to a date, with a one-click **Use closing date**. Errors always show, the drawer says how many findings are hidden and can show them, and Review Unknowns leaves out what Problems hides. See [Ignoring problems](journal/problems.md#ignoring-problems).
- **A `stable` ref for Nix.** `github:zmre/ledgeline/stable` now follows the newest release, so `nix profile install` and `nix run` can track releases instead of `main`. See [Install](index.md#install).
- **Running balance for one account, automatically.** With one account selected, the journal shows its running balance without pinning it first. Turn it on under **View → Running balance for one account** or under **Settings → Journal**; it can be pinned per ledger. The chip says "(auto)", and its ✕ turns the setting off. See [Running balances](journal/running-balances.md#showing-it-automatically).
- **Debit and credit totals.** When the journal shows Debit and Credit columns, the totals footer adds each commodity's debit and credit totals for the selected accounts, at cost, and the net when they differ. See [The journal](journal/index.md#debit-and-credit-totals).
- **Export as an hledger journal.** The journal's **Export** menu can save the filtered transactions as a plain `.journal` file that hledger reads as the same books, as well as the Excel workbook. See [Export](journal/export.md#as-an-hledger-journal).
- **Import Apple receipt emails.** Drop Apple's receipt emails (`.eml`, several at once, or an exported mailbox) on Imports → New Transactions to import them as one row per item, read with the Apple receipts rules file. A receipt that can't be read is skipped and named above the preview, and the rest import. With no rules file yet, Create starts from the bundled one, which skips items already imported by their order id and line (`dedup uid`), so a receipt that arrives late is still imported. The rules editor keeps `dedup` lines too. See [Apple receipt emails](imports/new-transactions.md#apple-receipt-emails).
- **Imported conversions show their cost.** An imported entry that moves one commodity against another, such as dollars out and euros in, is written with the cost hledger works out for it (`$-1,000.00 @@ 925,50 EUR`), so the file says what hledger reads. To write the two amounts alone, turn off **Settings → Journal → Imported costs**. See [Imported costs](imports/new-transactions.md#imported-costs).
- **Errors you can read and report.** A page that fails shows the error's real message, the page and **Retry** and **Copy details** buttons, instead of "500 Internal Error". A Settings tab that fails shows its message in place of the tab, and the other tabs keep working. Errors in the app's pages and on the server are printed in the terminal Ledgeline was started from, and `-v`, `-vv` and `--debug` print more. See [Seeing what went wrong](headless.md#seeing-what-went-wrong). Ledgeline Invoicer and Reporter show the same error page and print to their terminal too; `LEDGELINE_LOG=debug` prints more there.

- **Rules for transactions spread over several rows.** A rules file can join a transaction's rows with `merge by %id` (rows sharing an id) or `merge while %id ^$` (a header row, then detail rows), and make a posting from each row with an `each row` block, as in a QuickBooks Journal report or `hledger print -O csv` output. These rules are proposed for hledger and not in a released hledger yet, so only Ledgeline's reader imports such a file for now. The rules editor keeps them as written. See [What you need first](imports/index.md#what-you-need-first).

### Changed

- **Imports no longer need hledger.** Ledgeline reads your rules files and statements with its own reader for hledger's CSV rules, checked against hledger's results: New Transactions, bank sync, watched folders, fetchers, the rule previews and the assistant's rules-file check all work with no hledger installed. A rules file using something the reader doesn't do yet (an unusual `encoding`, `timezone`, some regular expression features) is imported with hledger when it's installed. Entries are written in your journal's own style for each commodity, as `hledger import` writes them: the symbol on the side and with the spacing the journal uses (`925,50 EUR` for a journal that declares `commodity 1.000,00 EUR`), and its decimal mark and digit groups, and the `.latest` and `.seen` files stay the ones `hledger import` reads. See [What you need first](imports/index.md#what-you-need-first).
- **`ledgeline-fetcher` comes from the `ledgeline-sync` crate.** The crate that holds the fetcher now holds Ledgeline's bank sync engine too, so Ledgeline Reporter can sync without Ledgeline. `cargo install ledgeline-sync` installs the `ledgeline-fetcher` command, unchanged, and the Nix package still provides it. Fetcher logins stay where they were in your keychain.
- **"Metrics through" in the startup metrics.** The heading's note on the last month with recurring revenue said "Closed through", which read like the books' closing date. It now says "Metrics through".
- **Choose, row by row, which QuickBooks and QIF changes to take.** A re-import now lists each transaction your journal holds differently, with a Field / In your journal / In the export table that highlights what changed, **Show whole transactions**, and **Open in journal**. Each row has **Keep mine** (the default) or **Use the export's**, applied when you press **Import**; this replaces the single "Update transactions that changed" checkbox. CSV imports list their conflicts the same way, without the choice. See [Importing again](imports/quickbooks.md#importing-again).
- **Dates show their year when it isn't this year.** Short dates such as "Nov 17" now read "Nov 17, 2025" when they fall in another year, in Recognition, Invoices, the journal's cards, review and matching. The Needs a schedule list and the open invoices and payments lists put a year heading above each year instead.
- **A running balance with a search counts matching transactions only.** The balance runs over the transactions the search finds, as `hledger register -H` does, and a date range opens with the matching balance before it. The Balance column's tooltip says so. See [Running balances](journal/running-balances.md#with-a-search).
- **The Excel export marks each transaction by its `id:`.** A transaction with one unique `id:` tag (from a bank sync or an import) is marked by it instead of its number, so importing your own export back through the QuickBooks importer recognises transactions already there. See [Export](journal/export.md#the-transaction-marker).
- **The bundled hledger is hledger's development version.** The macOS and Windows apps and the Nix package now ship hledger 2.0.99, built from a pinned commit of hledger's `main` branch, which is faster and lighter on large price histories than 2.0. One visible difference: when a commodity gets two lots on the same day, `print` (and Ledgeline's journal view) now shows the automatic lot label, such as `{2024-09-09, "0001", $5}`, on the purchases that create them, not only on the later sales and transfers that name them. Ledgeline reads lots the same way.
- **Update prices writes each symbol to its own file.** A symbol's new price goes to the file that already holds its latest price. A symbol with no prices yet gets its own `prices/SYMBOL.prices` when your journal includes `prices/*.prices`, the layout hledger 2's `get` command uses. A journal with no prices at all now gets that layout on the first press: a `prices/` folder with one file per symbol and one `include prices/*.prices` line in the main journal, instead of `prices.journal`. Journals that already keep prices elsewhere keep them there. Automatic updates follow the same rules, and also create the file for a newly held symbol in a `prices/` folder your journal already includes. The summary names the file each price went to. See [Prices and valuation](holdings/prices.md#where-the-prices-are-written).
- **Payments match invoices without links.** A payment to accounts receivable now pays the invoice it links to, else the invoice its `invoice:` tag names, else the customer's oldest open invoice. Books imported from QuickBooks, with no `match:` links, now read correctly in Ledgeline Invoicer and in Reporter's aging. A new shared setting, **Match payments by** (**Matching payments without a link** in the Invoicer), keeps the old links-only reading or always matches oldest first. See [Links are optional](journal/invoice-matching.md#links-are-optional).
- **Lot names drop digit group marks, as hledger now writes them.** A lot subaccount reads `{2026-01-15, $1500}`, not `{2026-01-15, $1,500}`, so the name reads back the same whatever the commodity's style. Names written the old way still read. Ledger's fixed lot price (`{=$50}`) is no longer accepted by hledger; Ledgeline opens such a journal and lists the entry under Problems.

### Fixed

- **Commodity aliases written under the `commodity` line.** A `; alias:` (or any tag) on a comment line directly under a `commodity` directive now applies, as hledger reads it, so amounts in that unit convert and balance. A `format` line under the directive gives its style, instead of stopping the journal from opening.
- **Valuing in a commodity alias.** Valuation can now show amounts in an alias (minutes for hours, `J` for `kJ`, `K` for thousands of dollars), and convert through one, using the alias as a fixed exchange rate when market prices can't do the conversion, as hledger does. Market prices still win wherever they apply.
- **Sales recorded with trading accounts balance.** A lot sale written with equity conversion postings that record the units at their cost basis, plus a gain posting, now reads as hledger reads it, whether or not the basis is written (`-10 FUND @@ $1400`). Conversion postings that record the sale price instead are flagged, naming the basis they should record.
- **Lots given away or paid as a fee in kind are counted at cost.** Units that leave a lot account without a price, to an expense or another account that doesn't hold lots, are now recorded at their lots' cost basis, with no gain, as hledger now does. The entry is shown as written; reports at cost no longer see it unbalanced.
- **Rules files with `separator ;` read their statement.** Ledgeline stages every statement as a comma-separated file, and the rules file's `;` separator was applied to that copy, so each row read as one field. The separator now describes the bank's file only.
- **A `source` in an included rules file names the data file.** The rules editor's preview and the Journal view's rule check now find the file a `source` line in an included file names, as hledger does.
- **Currency exchanges without `@@` count at cost.** An entry that converts between two commodities with no cost written (`-90.00 EUR` from one account, `$100.00` into another) is a conversion, and hledger works out its cost on every read. Ledgeline now does too, so the figures at cost (the balance sheet's check line, the cash flow statement's exchange line, reports valued at cost), the prices worked out from costs (Other holdings, net worth, Insights) and the holdings cost basis treat it as if `@@ $100.00` were written. The journal shows the entry as written, and Ledgeline never writes the cost into your files. Problems now reports the two-commodity entries hledger refuses: both amounts going the same way, or a third amount left over beside them. See [Unbalanced](journal/problems.md#unbalanced).
- **Amount expressions keep their decimal places.** In an amount expression, multiplying or dividing two plain numbers now keeps the left number's places, as hledger does: `(100.00 / 3)` is 33.33, where Ledgeline read 33.
- **Reporter's own commands read dates as hledger does.** In `aging`, `ledger`, `trial-balance` and the other commands Reporter computes, `-p "from 2026-02"` after `-e 2026-04` now keeps the end date instead of dropping it, and `-b "3 months ago"` starts at the beginning of that month, as it does in hledger blocks. `--layout` in a block is now refused with the reason (Reporter controls hledger's output), as the [commands page](reporter/commands.md#flags-you-cant-use) already said.
- **`amt:` queries can name a commodity.** An auto posting rule such as `= expenses amt:>$50`, or `amt:<200 EUR`, was never applied, because its query was read as unreadable. Such a term now compares only the amounts in that commodity, as hledger does, so the rule applies.
- **Rules files with `dedup uid` preview what they will import.** The import preview now carries hledger's `.seen` record beside the CSV, as it already did `.latest`, so rows hledger has already imported no longer show as new in the preview and then vanish at **Import**.
- **The import follows edits to its rules files.** Editing a rules file, or a rules file it `include`s, while an import was open changed nothing on screen, and the header's refresh button didn't help. The rules-file cards kept their old samples and scores until you dropped the file again, and the dry run kept its old transactions. Both now update by themselves within a few seconds of a change. The cards keep their order and your choice, and a rules file created while the import is open appears as a new card. The dry run keeps your review edits where they still apply. The refresh button updates both straight away. See [When you edit the rules file](imports/new-transactions.md#when-you-edit-the-rules-file).
- **An account declared twice no longer crashes Settings → Accounts, and Problems says where.** hledger allows the same `account` directive in two files (each year's file declaring its accounts, say) or twice in one file. Ledgeline now reads them the way hledger does: one account, every declaration's tags, and the type hledger picks when they disagree. Before, Ledgeline used the last declaration's type and the editor wrote to the last one. A new warning, [Account declared more than once](journal/problems.md#account-declared-more-than-once), names the account and every file and line. The editor changes the first declaration and lists the others. The accounts table also no longer crashes when one declaration repeats the same tag.
- **Imports with an `id:` line no longer duplicate rows when Ledgeline can't read hledger's proposal.** The dry run explains why id matching is off, and **Write changes** is refused instead of importing every row again. The review queue says why it is empty in the same case.
- **The dry run's skipped-rows warning counts the right rows.** It used to count rows your journal already holds by id as missing as well. Rows a `skip` rule drops are now counted separately, and the review still lines up each transaction with its CSV row.
- **A rule whose output can't be read** shows the reason in the rule preview instead of a server error.
- **A save that spans several files is all or nothing.** If writing one file fails, the files already written are put back. If one can't be put back, the error names it instead of saying nothing was saved.
- **Recording an invoice or bill no longer books it twice on a retry** after the recognition file was edited elsewhere. The save now stops before writing anything.
- **Recording an invoice or bill with a deferred line is all or nothing.** If the recognition file can't be written, the journal is put back and nothing is booked. If the journal can't be put back either, saving the same invoice or bill again adds only its missing schedule. It is not booked a second time, and a numbered one is not refused as a duplicate.
- **The assistant can't hide a date or status in a description.** A proposed description with `;`, a leading `*` or `!`, or a `(code)` is refused, since it would add a comment, such as a `date:` tag, or set a status the proposal doesn't show. A bulk tag edit can no longer set `date:` or `date2:` either.
- **Account types guessed from names now match hledger 2.** A top-level name has to be the whole word, so `incometax:federal` is no longer income. `debts` is a liability, `assets:check` and `assets:cheque` are Cash, and `equity:trading` and `income:gains` get hledger's Conversion and Gain types. See [Account types](settings/accounts.md#account-types).
- **Gain (`G`) and Conversion (`V`) accounts are classified everywhere.** Insights' revenue changes, subscriptions, holdings and the review and accrual cards treated them as unknown.
- **The assistant dates a posting by its own `date:` tag**, as the desktop reports do, when it totals or lists transactions by period.
- **A bank sync no longer evicts a statement you are reviewing**, and opening an iCloud journal that isn't downloaded yet asks you to retry instead of failing.
- **Insights shows "new" for a category with nothing to compare against**, instead of a 0.0% change.
- **The startup metrics Excel export leaves gross margin blank in a month with negative revenue**, as the screen does.
- **Reporter: flat tables no longer show negative "(other)" rows.** A parent's own share is only worked out in a tree, where its children are listed under it.
- **Reporter: Show entries on a balance sheet or a `-H` report lists entries from the beginning**, since those figures include everything before the period. The sheet says so.
- **Reporter: a tracker without a `unit:` counts in the commodity most of its entries use.** One entry in another commodity used to switch the tracker to it and hide everything else. Amounts left out are now named in a warning.
- **Reporter: holding Space on a check tracker logs it once.** Key repeat (and a second press before the first entry was saved) could write the entry twice.
- **Reporter: income and liability goals work.** A negative goal, as hledger writes them, is reached by going further below zero, and the card's ring fills toward it.
- **Invoicer Home adds up to the receivable balance.** On books without links, Home could show millions outstanding and overdue against a receivable balance of zero, and its figures opened an empty invoice list. Home now shows outstanding less unapplied credits next to the receivable balance. Each figure opens the list in its own currency, or explains what the list can't show. A refund of an overpayment is no longer counted as a new open invoice, credit notes are never counted as owed, and invoices without terms are booked with a due date. See [Home](invoicer/dashboard.md#adding-up-to-the-receivable-balance).
- **Problems drawer stuck loading.** When the list of findings failed to load, the drawer showed its spinner forever. It now says what went wrong and offers **Retry**.
- **The journal no longer shows "Loading transactions" forever when loading fails.** The error is shown with a **Retry** button.
- **Long import errors are shown, not replaced.** An import that failed with a long hledger message showed only "responded 400". The message now shows, with the last 15 lines of hledger's output.
- **Failed refreshes say so.** When a screen that is already showing figures fails to refresh, it now says it couldn't refresh and offers **Retry**, instead of quietly keeping the old figures. This covers the Holdings lots view, the classification pie, the benchmark list, a budget goal's recent activity, the Update prices button after a failed load, and the Invoicer's home, time pages and tracker.
- **A newer settings file or engine no longer breaks a screen.** An account type, an automatic posting problem or an accrual reason that this version does not know is shown as unknown instead of failing the Accounts, Automatic postings or Books screen. A bank sync time that can't be shown appears as a dash.
- **Invoices in decimal-comma books.** Hours billed from time are written in the journal's decimal mark (`1,50`), so books that write `1.000,00 €` no longer read 0.83 hours as 83. Quantities, rates, percentages and amounts that could be read two ways, such as `0.5` there or `$2,99` in dollar books, are refused with a message instead of being read as 5 or $299. See [Files](invoicer/files.md#row-kinds).
- **Time bills the exact time.** An invoice row's hours are written as hours and minutes (`0:50`) when two decimal places can't hold them, so 50 minutes at $300 bills $250.00, not $249.00. Contractor bills are priced the same way. See [Billing time](time/billing.md).
- **Amounts typed in decimal-comma books.** Ledgeline's transaction, review, budget, projection and automatic-posting forms used to drop every comma, so `12,50` in books that write `1.000,00 €` was saved as 1250. Either mark now reads as the decimal mark wherever only one reading is possible, and the commodity's mark decides `1,234`. Amounts in those forms show in the commodity's mark. See [The transaction editor](journal/index.md#the-transaction-editor).
- **Apple receipts from a storefront whose `$` isn't the US dollar.** The Apple receipt importer read every `$` as USD and every `¥` as JPY, so a Canadian or Australian receipt was imported in US dollars. A `currency = "CAD"` setting on an account in `apple-email-import.toml`, or `--currency CAD` on `fetch` and `parse`, now says what `$` and `¥` mean. `€` and `£` are unchanged, and without the setting `$` is still USD and `¥` JPY.
- **Decimal marks elsewhere.** The assistant refuses an amount the books would read differently from what it wrote (`$2,99` in dollar books), and its receipt check no longer matches `12,99 €` to 1299. The Apple receipt importer reads `€ 4,99` as 4.99, not 499. A bank account linked with an opening balance in decimal-comma books gets that balance in the books' mark, and in the file's own line endings. A bare amount under a `D` directive without a decimal mark follows the `decimal-mark` directive.
- **Total and deposit rows.** **Total:**, **Total (USD)** and **Grand total** are total rows instead of items that doubled the total. A bold row that repeats the sum above it, or reads like a total but isn't one, gets a warning. A **Less deposit** row without a minus sign takes the deposit off. A hand-written amount with more places than the currency, such as `$10.005`, is rounded, so its total's mismatch clears on recalculation.
- **Refunds to customers are no longer new invoices.** A receivable debit paid out of a cash account with no revenue is a refund, even with an `invoice:` tag. It uses up the customer's credit as it stood on its date, before a later invoice can take that credit; with no credit left, it reopens the invoice it names, or the one paid most recently. It no longer opens a phantom invoice, and an `invoice:` tag on it no longer makes the Invoicer refuse that invoice as booked twice. The `paid:` mirror shows what was paid and kept. See [Refunds](journal/invoice-matching.md#refunds).
- **Customer names match the same way everywhere.** Time accounts, billing time, the unbilled list and open deposits now match a customer's name ignoring case and spaces at either end, as the customer list and balances already did. See [Time accounts](time/entries-and-accounts.md).
- **Invoices dated after today aren't owed yet.** The Invoicer's outstanding figure, aging, DSO, customer balances and open and overdue lists all count as of the end of today, so each figure equals the list it opens. A sent invoice dated later is listed under **Sent** and counts from its own date; a payment dated later counts from its date too. See [Home](invoicer/dashboard.md).
- **Unbilled time is estimated from the exact time.** The To bill page priced each line from hours cut to nine places, so five minutes at $10.50 showed $0.87 instead of $0.88.

## 0.5.0

Released 2026-12-06.

### Upgrading

Ledgeline now reads every journal the way hledger 2.0 reads it, and bundles hledger 2.0 on macOS and Windows. [hledger 2](hledger-2.md) has the details.

- A journal without lots (no `{…}` annotations and no `lots:` tags) shows the same numbers as before.
- Journals that use hledger 2's new syntax (dated or labelled lots, amount expressions, `_` digit groups, `assert`, `apply year`) now open instead of failing.
- Your journal's `alias` lines now apply in the journal view and the reports, as they do in hledger.
- CSV export puts `debit` before `credit`, as hledger 2 does.
- hledger 1.x (1.40 or newer) still works for imports. On a book with lots, Problems warns that hledger 1.x reads the book differently.

### New

- **Lot tracking.** A commodity with a `lots:` tag, or with `{…}` lot annotations, is tracked by lot as hledger 2 does. Sales take lots by FIFO, LIFO, HIFO, AVERAGE or SPECID, and hledger's inferred gain postings appear in the journal (in italic) and the reports. See [Lots](holdings/lots.md). ([#163](https://github.com/zmre/ledgeline/pull/163))
- **Lots in Holdings and the editor.** Holdings → Stocks shows each holding's lots with <kbd>L</kbd>, and <kbd>T</kbd> turns tracking on for a holding. The transaction editor can date, label, split and pick lots.
- **Realized gains.** Holdings splits gains into unrealized and realized, with a Realized gain tile, and positions closed during the period now count. On a book with lots, a holding's cost basis comes from its lots. See [Cost basis](holdings/basis.md).
- **Files outside the journal folder.** This is a major loosening of prior security restrictions. An `include` with a `../`, absolute, `~/` or glob path, or a symbolic link to a file or folder elsewhere, is read on the desktop as hledger reads it. Edits are saved to those files; imports, bank sync, prices, sorting, lot tracking and the assistant never write outside the main folder. Links into hidden or system folders and network paths are refused. **Settings → Journal** lists the outside files, and on iPhone and iPad a **Locate…** button asks for each one. See [Files outside the journal's folder](index.md#files-outside-the-journals-folder). ([#164](https://github.com/zmre/ledgeline/pull/164))
- **Balance assignments.** A posting written `acct  = AMOUNT` with no amount gets its amount from the account's running balance, as in hledger, for `=`, `==`, `=*` and `==*`, in transactions and in periodic rules. Such journals used to be refused with "more than one posting with no amount". A projection scenario file with an assignment is still refused, with a message saying so. ([#164](https://github.com/zmre/ledgeline/pull/164))
- **Help menu.** Both desktop apps have a **Help** menu that opens the manual, a few of its main pages, the release notes and the issue tracker in your browser. ([#165](https://github.com/zmre/ledgeline/pull/165))
- <kbd>Cmd</kbd>+<kbd>,</kbd> (<kbd>Ctrl</kbd>+<kbd>,</kbd> on Linux and Windows) opens Settings, and the desktop app has a **Settings…** menu item. See [Keyboard shortcuts](journal/keyboard.md#everywhere).
- Problems has new checks for hledger 2: [Assert directive](journal/problems.md#assert-directive), [Syntax hledger 2 refuses](journal/problems.md#syntax-hledger-2-refuses), [Lot tracking](journal/problems.md#lot-tracking) and [hledger 1.x and lots](journal/problems.md#hledger-1x-and-lots).

### Changed

- The Holdings Gain % tile is labelled *vs. start value + cost added* instead of "money-weighted", which describes what it measures.
- Commodities without a `commodity` directive get a thousands separator: the one in the first amount written with it, none if you write `$2500`, otherwise groups of three. Search finds an amount with or without its separators. See [How amounts look](journal/index.md#how-amounts-look). ([#164](https://github.com/zmre/ledgeline/pull/164))
- At phone widths, the journal's View menu offers only columns, and tags show in the detail sheet instead of on the cards.

### Fixed

- CSV rules: an `if` block continues past empty and comment lines, as hledger 2 reads it, so the rules editor shows the whole block.
- When a folder holds more files than Ledgeline lists, projection scenarios, rules files and time files nearest the journal are kept instead of ones deep in a subfolder.
- Bare-number amounts (no commodity symbol) show with no currency sign instead of `$`, and charts no longer fail on them with "missing field `commodity`". `commodity 1,000.00` with no symbol now sets their style, so `1,135` reads as 1135 instead of a one point one-hundred thirty-five decimal number. Without prices, the valuation base is the book's most-posted currency. ([#164](https://github.com/zmre/ledgeline/pull/164))
- A last-opened journal that fails to open at launch no longer makes the desktop app quit silently. The window opens on the [New ledger](new-ledger.md) wizard with a dialog displaying the error.
- Imports: previewing a CSV again while the previous preview was still running could fail with the staged CSV "not found". ([#165](https://github.com/zmre/ledgeline/pull/165))

## 0.4.1

Released 2026-12-02.

### New

- **Journal detail mode.** Transactions with more than two postings show a line per posting. <kbd>d</kbd> shows every posting, <kbd>l</kbd> expands one transaction and <kbd>L</kbd> groups its postings by account. An optional Debit and Credit layout replaces signed amounts. The Columns menu is now **View**. See [Journal](journal/index.md). ([#150](https://github.com/zmre/ledgeline/pull/150))
- **Keep in date order.** Settings → Journal → **Keep in date order** re-sorts a file after imports, bank sync, assistant changes and date edits, so `hledger check ordereddates` keeps passing. Off by default. ([#148](https://github.com/zmre/ledgeline/pull/148))
- **Update check.** Both apps can check GitHub for a newer release on startup. They ask once, the answer covers both apps, and nothing is checked without it. Nix installs never check. See [Updates](settings/updates.md). ([#151](https://github.com/zmre/ledgeline/pull/151))
- **Portable Windows zip.** Ledgeline, Ledgeline Invoicer and hledger in one folder that installs nothing and keeps its settings beside the apps. ([#153](https://github.com/zmre/ledgeline/pull/153))
- **Budget goal edits.** The goal dialog can remove a goal and change its period, and shows which file the goal is saved in. See [Budget](budget.md). ([#154](https://github.com/zmre/ledgeline/pull/154))
- **Richer sample data, shared by both apps.** The sample books now have a budget, subscriptions, a saved projection and a small business with invoices in every state. Ledgeline Invoicer's desktop app gains **File → Open Sample Books**. ([#147](https://github.com/zmre/ledgeline/pull/147))
- The Invoices tab explains what it does and has an **Open Ledgeline Invoicer** button.
- iOS: the books list shows which app you are in. ([#149](https://github.com/zmre/ledgeline/pull/149))

### Changed

- **Budget** values other currencies into the goal's commodity with the journal's `P` prices, matching `hledger bal --budget -V`. Without a price, the row says so instead of showing "on plan".
- **hledger 2.0 compatibility.** Imports and the assistant keep working when your installed hledger is 2.0. This is not support for hledger 2.0 yet, only tolerance for the new syntax it supports. ([#155](https://github.com/zmre/ledgeline/pull/155))

### Fixed

- Try with sample data uses your local date, not UTC, so late on a month's last day the sample is no longer a month ahead.

## 0.4.0

Released 2026-12-01.

### Upgrading

- **No Intel Mac build.** Both DMGs are Apple silicon only. On an Intel Mac, install with Nix or Cargo.
- **Edited invoice templates may need changes.** Ledgeline Invoicer now renders invoices with Tera 2. Starter templates you haven't edited are upgraded for you. `ledgeline-invoicer check` flags an edited one that no longer renders (`old-template-syntax`), and [Upgrading from 0.3 or earlier](invoicer/templates.md#upgrading-from-0-3-or-earlier) lists the changes.

### New

- **Windows.** MSI installers for both apps, for x64 and Arm PCs, with hledger bundled. ([#145](https://github.com/zmre/ledgeline/pull/145))
- **Ledgeline Invoicer on crates.io:** `cargo install ledgeline-invoicer`.
- **AI assistant.** An optional chat assistant that answers questions from your books, builds tables and charts, and proposes changes you approve and can undo. It works with a local model server or a hosted service, and stays off until you set one up. It also runs on iPhone and iPad. See [Assistant](assistant.md). ([#139](https://github.com/zmre/ledgeline/pull/139), [#140](https://github.com/zmre/ledgeline/pull/140))
- **Accounting basics**, a plain-language bookkeeping guide in this manual. See [Accounting basics](accounting/index.md).
- **Time tracking** in Ledgeline Invoicer: hours in hledger timedot and timeclock files, a tracker, an overview, and billing time to invoices or paying contractors for it. See [Time tracking](time/index.md). ([#137](https://github.com/zmre/ledgeline/pull/137))
- **Ledgeline Invoicer for iPhone and iPad**, sharing the books list with Ledgeline. ([#141](https://github.com/zmre/ledgeline/pull/141))
- **Crypto on Holdings.** Coins tagged `type: crypto` are priced as Yahoo's pair in your base currency, with weekend closes and enough decimals for small prices. Reinvested dividends and staking rewards count as return. See [Crypto](holdings/crypto.md). ([#136](https://github.com/zmre/ledgeline/pull/136))
- **Holdings charts.** A Value / Performance switch (<kbd>v</kbd>), a y-axis that no longer starts at zero, colour that follows the period's gain, buy and sell markers, a Holdings filter, and delayed intraday quotes on the 1-week and 1-month views. ([#135](https://github.com/zmre/ledgeline/pull/135))
- **Readable report outlines.** The P&L, Cash Flow and Balance Sheet print each account level once and use an account's `name:` tag as its label. The P&L gains a depth slider and an optional Budget column. ([#138](https://github.com/zmre/ledgeline/pull/138))
- **Top Payees** on Insights: the ten payees you spent most with in the period, against the period before. ([#134](https://github.com/zmre/ledgeline/pull/134))
- **Ledgeline Invoicer customers** show as a contact card, with formatted notes, PO attachments, and contracts or attachments stored outside the books folder.
- **Invoice templates with a logo**, and drafts that follow the company note. Sent invoices can take the company's new details with **Update from company**.

### Changed

- Muted text and body text in every theme now meet a 4.5:1 contrast ratio.
- The Balance Sheet leaves out accounts that are zero in every column shown.

### Fixed

- The Cash Flow depth slider now changes the report.
- A wallet move with a fee paid in coins no longer makes the coin's cost basis unknown.
- Commodity symbols with digits (`"PEPE24478"`) keep their tags, and Update prices writes them quoted, as hledger requires.
- A company logo added after a draft invoice was created now appears on that draft.
