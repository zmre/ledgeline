---
title: Settings
description: "The Settings screen: the Accounts editor for your chart of accounts, the Account Aliases editor that maps bank names onto your accounts, the hledger config tab for --auto and report depths, automatic postings, the default projection scenario, and the optional assistant."
order: 70
tags: [account-tags]
---

# Settings

Open Settings with the gear button at the right end of the top bar, with <kbd>Cmd</kbd>+<kbd>,</kbd> (<kbd>Ctrl</kbd>+<kbd>,</kbd> on Linux and Windows), or with <kbd>g</kbd> <kbd>,</kbd>. In the desktop app it is also **Settings…** in the Ledgeline menu on macOS and in the File menu on Linux and Windows.

Settings has up to twelve tabs. Press <kbd>1</kbd>–<kbd>9</kbd> to switch between the first nine you can see, counting from the left, or click the tab. The numbers follow the tabs on screen, so with Books hidden, Assistant is <kbd>9</kbd>. Tabs after the ninth have no number key: Journal and General never have one, and Assistant doesn't while Books shows. The open tab is kept in the address as `?tab=accounts`, `?tab=aliases`, `?tab=hledgerConf`, `?tab=auto`, `?tab=projections`, `?tab=appearance`, `?tab=prices`, `?tab=sync`, `?tab=books`, `?tab=assistant`, `?tab=journal` or `?tab=general`, so a reload brings you back to the same one. The iOS app has no Prices, Sync or General tab. The Books tab shows only while the [revenue and expense recognition](../journal/accrual-recognition.md) helpers are on, or books in a protected file are open.

| Tab | What it edits | Page |
| --- | --- | --- |
| Accounts | The `account` directives in your journal: each account's type, the report tags Ledgeline reads, other tags, and a note | [Accounts](accounts.md) |
| Account Aliases | The `alias` directives in your journal, which map the names a bank uses onto your own account names during an import | [Account aliases](account-aliases.md) |
| hledger config | The `hledger.conf` file hledger reads for every command: whether automatic postings apply (`--auto`), and each report's starting depth (`--depth`) | [hledger config](hledger-config.md) |
| Automatic postings | The `=` auto-posting rules in your journal: add, edit and delete them, see what each one added, and whether `--auto` is on | [Automatic postings](../journal/automatic-postings.md) |
| Projections | Which scenario file the Projections tab opens when Ledgeline starts. A change applies at once. None means the tab reopens the last scenario, or starts from your journal | [Your default scenario](../projections/index.md#your-default-scenario) |
| Appearance | The colour theme and the interface scale | [Themes](themes.md) |
| Prices | Whether stock prices are kept up to date in the background, how many past weeks get a weekly price, and whether Holdings may send your tickers to Yahoo Finance for classifications and intraday values | [Automatic price updates](../holdings/prices.md#automatic-price-updates) |
| Sync | Whether linked bank accounts sync in the background and how often, where downloaded statements are saved and for how long, and your SimpleFIN connections, with **Disconnect…** | [Bank sync](../imports/bank-sync.md#sync-now-and-automatic-sync) |
| Books | The closed-through date, and the recognition and invoice matching preferences. With [protected books](../protecting-your-books.md) open, **Erase leftover copies…** | [`[books]`](settings-files.md#books), [Leftover copies](settings-files.md#leftover-copies) |
| Assistant | Whether the optional assistant is on, and its profiles: which model server it talks to, and what it may do with your books | [Setting up the assistant](../assistant/setup.md) |
| Journal | Whether transactions that aren't a simple transfer from one account to another show a line per posting, signed amounts or Debit and Credit columns, and whether Ledgeline keeps journal files in date order after imports, bank syncs, assistant changes and date edits | [Compact rows and posting lines](../journal/index.md#compact-rows-and-posting-lines), [Re-sorting by date](../imports/new-transactions.md#re-sorting-by-date) |
| General | Whether Ledgeline checks for a newer version when it starts, and **Check now**; and whether <kbd>Shift</kbd>+<kbd>E</kbd> opens files in your own editor | [Checking for updates](updates.md), [Editing in your own editor](external-editor.md) |

Accounts, Account Aliases and Automatic postings write to your journal files directly; hledger config writes to your `hledger.conf`; Projections writes one header line in your scenario files. Each save checks that the file has not changed on disk since Ledgeline read it. If it has, Ledgeline writes nothing, and the screen offers a button to reload and discard your edit. If Ledgeline was started without a journal open for editing, you can't change anything on these tabs. Each tab then shows what the journal declares and says it is read-only.

Ledgeline also keeps a few settings of its own in TOML files: the hledger path, and the view settings it remembers, such as which columns and panels you left open. A ledger can override any of those with a file of its own. See [Settings files](settings-files.md).

Account Aliases used to be a tab on the [Imports](../imports/index.md) screen. An old bookmark to that tab now opens Settings → Account Aliases instead.
