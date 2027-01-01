---
title: Ledgeline manual
description: "The Ledgeline user manual: a fast, local desktop app for viewing, editing, importing into and reporting on hledger journals."
order: 0
tags: []
---

<img src="images/ledgeline-icon.svg" alt="Ledgeline logo" width="128">

# Ledgeline

**Local by design. Fast by nature. Free by choice.**

Ledgeline is a desktop app for [hledger](https://hledger.org) plain-text accounting. It opens your journal file, shows it in a native window, and lets you browse, edit, import into and report on it. Everything runs on your own machine: one binary holds the engine and the UI, and your journal never leaves your disk. Ledgeline goes online only for things you turn on, such as price updates, bank sync or the [update check](settings/updates.md).

Ledgeline reads the journal itself and reproduces hledger's numbers exactly, with exact decimal arithmetic. It doesn't assume where your files live or how your accounts are named. When it writes, it writes ordinary hledger syntax that the `hledger` command reads the same way.

<video autoplay loop muted playsinline poster="images/demo-poster.png" width="1280" style="max-width:100%;height:auto" aria-label="A transaction typed into the plain-text journal appears in Ledgeline; then, from the keyboard only: search, reports, holdings, reviewing uncategorized transactions, and the budget">
  <source src="images/demo.webm" type="video/webm">
  <source src="images/demo.mp4" type="video/mp4">
  <img src="images/demo.gif" alt="Ledgeline demo">
</video>

## Install

**macOS (Apple silicon).** Download `Ledgeline-<version>-arm64.dmg` from the [latest GitHub release](https://github.com/zmre/ledgeline/releases/latest). It needs macOS 14 or later. Open it and drag **Ledgeline** to Applications. The same window holds two optional apps, which you can drag across too if you want them:

| App                                          | What it's for                                                 |
|----------------------------------------------|---------------------------------------------------------------|
| **Ledgeline**                                | Your books: accounts, reports, budget and investments         |
| [Ledgeline Invoicer](invoicer/index.md)      | Optional. Send invoices and track time                        |
| [Ledgeline Reporter](reporter/index.md)      | Optional. Build reports and dashboards                        |

All three are signed and notarized, and each works without the others. To update, download the new DMG and drag across every app you use, replacing the old copies. Up to 0.5.1, each app had its own DMG. There is no Intel build since 0.4.0; on an Intel Mac, use Nix or Cargo below.

**Windows (x64 and Arm).** Download `Ledgeline-<version>-windows-x64.msi` (most PCs) or `-windows-arm64.msi` (Snapdragon and other Arm PCs) from the [latest GitHub release](https://github.com/zmre/ledgeline/releases/latest) and run it. It installs for your user only, with no administrator prompt, and bundles its own `hledger` 2. The installers aren't signed yet, so SmartScreen says "Windows protected your PC": choose **More info → Run anyway**. Ledgeline Invoicer and Ledgeline Reporter have their own MSIs on the same page. All three apps need the Microsoft Edge WebView2 runtime, which Windows 11 includes; on Windows 10, the app links to Microsoft's installer if it's missing.

**Windows, portable.** `Ledgeline-<version>-windows-x64-portable.zip` (or `-arm64-`) installs nothing. Unzip it anywhere you can write to, a USB stick included, and run `ledgeline.exe`. The `Ledgeline` folder holds all three apps and `hledger`, and its `data` subfolder holds their settings and recent files. Recent files on the same drive as the folder still open when the stick gets a different drive letter. Bank-sync and AI keys stay in each PC's Windows Credential Manager, so set them up again on a new PC. Windows marks files from a downloaded zip, so SmartScreen asks about each app the first time. To skip that, right-click the zip, choose **Properties → Unblock**, then unzip it. Delete `data` to keep settings in your Windows profile instead.

**Nix (macOS and Linux).** Run it straight from the flake:

```sh
nix run --accept-flake-config github:zmre/ledgeline/stable -- ~/finance/2026.journal
```

`/stable` follows the newest release. Leave it off to run the latest `main`, or use a version tag such as `/v0.5.0` to pin one release.

`--accept-flake-config` lets Nix download prebuilt binaries from the project's cache instead of compiling. On macOS, `nix build github:zmre/ledgeline` produces `result/Applications/Ledgeline.app`, which you can open or copy to Applications. The Nix package holds all three apps, so `nix build` also gives you `Ledgeline Invoicer.app` and `Ledgeline Reporter.app`, and `nix profile install` installs all three. See [Getting it](invoicer/index.md#getting-it) for running the invoicer and [Ledgeline Reporter](reporter/index.md) for Reporter.

**Cargo (Linux, Intel Macs).** Without Nix, install from crates.io (on Windows this needs [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the C++ workload):

```sh
cargo install ledgeline                                                       # desktop window; on Linux needs webkitgtk-4.1, gtk3, libsoup-3 and libxdo
cargo install ledgeline --no-default-features --features watcher,external-tools  # no window; serves the UI to your browser
```

The headless build prints a `http://127.0.0.1:PORT/#token=…` address. Open it in your browser. The other two apps install the same way, with `cargo install ledgeline-invoicer` and `cargo install ledgeline-reporter`.

Ledgeline doesn't need hledger installed, imports included. A few rules-file features and some of the assistant's reports still run hledger when it's there. The macOS and Windows apps and the Nix package come with hledger 2 (a development build, 2.0.99). A Cargo install looks for `hledger` 1.40 or newer on your `PATH`, and you can point it at a binary. See [Imports](imports/index.md#what-you-need-first).

Since 0.5.0, Ledgeline reads every journal the way hledger 2 does. A journal without lots reads the same as before. See [hledger 2](hledger-2.md) for what changed.

**iPhone and iPad.** All three apps run on both. For now, you build them from a checkout. See [Mobile apps](mobile/index.md). Android is planned.

## Opening a journal

Pass the journal on the command line, as in the `nix run` example above. Ledgeline follows its `include` directives, so open your main file, not one of the files it includes.

With no argument, Ledgeline reopens the last journal you used. The first time, with nothing to reopen, the desktop app opens the [New ledger](new-ledger.md) wizard instead, which can also open sample data to try. In the desktop app, **File → Open** (<kbd>Cmd</kbd>+<kbd>O</kbd> on macOS, <kbd>Ctrl</kbd>+<kbd>O</kbd> on Linux) picks another one, and **File → Open Recent** lists the ones you've had open. On macOS, double-clicking a `.journal` or `.hledger` file opens it in Ledgeline. Ledgeline is also offered under **Open With** for `.ledger` and `.j` files. If another app (a text editor, say) keeps opening your journals, choose **Ledgeline ▸ Make Ledgeline the Default for Journal Files**.

On a Mac, your books can be in a file that needs a password. Ledgeline asks for it when it opens them and locks them when you quit. See [Put a password on your books](protecting-your-books.md).

On Linux the window has no title bar or menu bar until you press <kbd>F10</kbd>.

Ledgeline watches the journal for changes. If you edit it in another editor, the app reloads. If it can't read the changed file, a banner names the file, the line and what is wrong. You keep seeing the books from before the change, and can't edit them in Ledgeline, until you fix it.

The journal can `include` a CSV file too, converted by the rules file beside it. Those transactions are read-only. See [Included CSV data](hledger-2.md#included-csv-data).

### Files outside the journal's folder

An `include` can read a file outside the main journal's folder, as it can in hledger. Keep a folder per year and share one rules file between them:

```
; 2026/main.journal
include ../shared/rules.journal
```

Ledgeline reads `../shared/rules.journal` from the folder above, the same file hledger reads. An absolute path (`include /Users/me/books/shared.journal`) and your home folder (`include ~/books/shared.journal`) work too, and so does a glob (`include ../shared/*.journal`). A relative `include` inside a file outside the folder is read from that file's own folder, as hledger reads it. `~someone/` is refused, as it is in hledger.

A symbolic link in the folder brings in a file from somewhere else too. If `shared.journal` in your folder links to `~/Dropbox/shared.journal`, or `archive` links to a folder on another drive, then `include shared.journal` and `include archive/2026.journal` work as they do in hledger. The link stays a link, and the app shows the file as `shared.journal`, never where the link points. Rules and projection files in a linked folder are listed the same way.

A wildcard follows links as hledger does. `include bank/*.journal` reads the linked files in `bank`, and `include */*.journal` looks in linked folders. `**` enters the linked folders at the first level it searches and no deeper, so links that lead in a circle are no problem. A link that leads nowhere is ignored. When a wildcard matches something the limits below don't allow, Ledgeline reads the rest and reports it in [Problems](journal/problems.md#wildcard-include-not-read-in-full).

**Settings → Journal** says when your journal reads files outside its folder, naming each one as your journal wrote it (`../shared/rules.journal`) or by the link's name in your folder.

There are limits:

- Ledgeline won't read a hidden folder or file, one whose name starts with a dot, such as `~/.ssh` or a `.git` folder. A dot folder that your journal's folder is itself inside doesn't count, so books in `~/.finance/books` can include `~/.finance/shared`.
- Ledgeline won't read a system folder: `/etc`, `/usr`, `/var`, `/bin`, `/sbin`, `/System`, `/Library` and the like on a Mac or Linux, and `Windows`, `Program Files` and `ProgramData` on Windows. Every step of a chain of links is checked, so a link that passes through a system folder on its way somewhere else is refused too. Temporary folders (`/var/folders`, `/var/tmp`) are allowed, and so is your own `~/Library`, where iCloud Drive keeps its files.
- Ledgeline won't read a network share or a device: `//server/share/…`, `\\server\share\…`, `\\?\…` and `\\.\…` are refused as written, and so is a link that points to one. On Windows, just looking a network path up sends your sign-in to that server. Copy the file to your computer and include it from there.
- Only ordinary files are read, never a pipe, socket or device.
- An `include` inside a linked file is read only if Ledgeline can also reach it from your journal's folder without naming where the link points. If it can't, link that file (or its folder) into your journal's folder too.
- A path that uses `..` to leave a linked folder, such as `include archive/../rules.journal`, is refused when `archive` links to a folder kept somewhere else. hledger reads the file next to that other folder, not the one next to the link. Write the path without the link (`include rules.journal`).
- When a file outside the folder can't be read, the error gives the file and line number but not the line's text.
- Edits you make to a transaction in a file outside the folder, whether included by a path or through a link, are saved to that file. Nothing Ledgeline does on its own writes there: new and imported transactions, bank sync, price updates, recognition postings, lot tracking and the assistant's changes all stay in your journal's folder, and sorting by date leaves outside files as they are. Such a file can't be picked as the destination for an import, a bank sync or price updates; the import screen lists it as one that can't be written to. When an automatic change would have to touch an outside file, it stops and says so.
- Ledgeline never creates a file outside the folder or through a link.
- The iPhone and iPad apps can only read the folder you shared with them. They list each file or folder outside it, by the name your journal gives it (`../shared/rules.journal`, or a link's name in your folder), with a **Locate…** button. For a glob, they ask for the folder. Pick the file (or folder) in the Files picker and the app remembers it for those books, reads it from there and saves your edits to it. It asks again if the file moves. To forget a pick, long-press the books in the list and use **Located Files**. iCloud Drive may not sync a link at all, so a linked file can just be missing; it is asked for the same way. The same limits apply: no hidden folders, no new files created there, and no line text in errors.

## Running without a window

`ledgeline --server ~/finance/2026.journal` runs Ledgeline without a window and serves the app to your browser, on `http://127.0.0.1:5000` by default. Open the `#token=…` address it prints. Only programs on this computer can connect, and every request for your data needs that token. See [Running without a window](headless.md) for the options, reaching it from another computer, and what works differently from the desktop app.

## Getting around

The top bar has a tab for each part of the app. You can do most things from the keyboard. <kbd>?</kbd> shows the shortcuts for the page you're on, and two-key sequences such as <kbd>g</kbd> <kbd>b</kbd> jump between tabs. See [Keyboard shortcuts](journal/keyboard.md). In the desktop app, the **Help** menu opens this manual, a few of its main pages, the release notes and the issue tracker in your browser.

## Map of the manual

- [Starting a new ledger](new-ledger.md): File → New, from a personal, business or empty chart of accounts, or from another app's export.
- [Put a password on your books](protecting-your-books.md): keep them in a Mac file that needs a password, step by step, with notes for Windows and Linux.
- [Running without a window](headless.md): `ledgeline --server`, for using Ledgeline from a browser, with its access token, options and limits.
- [hledger 2](hledger-2.md): what changed in 0.5.0, including lot tracking, the new problems Ledgeline reports and using hledger 1.x.
- [Journal](journal/index.md): the transaction list, [filtering](journal/filtering.md), editing, [reconciling against a statement](journal/reconciling.md), [transfer matching](journal/transfer-matching.md), [revenue and expense recognition](journal/accrual-recognition.md), [invoice matching](journal/invoice-matching.md), [problems](journal/problems.md) the background checks find, [keyboard shortcuts](journal/keyboard.md), and [exporting the journal to XLSX](journal/export.md).
- [Imports](imports/index.md): [bringing in bank and card statements](imports/new-transactions.md), [creating](imports/create-rules.md) and [editing](imports/rules-editor.md) CSV rules files, [importing from an API](imports/fetcher.md), [watching a folder for downloads](imports/watched-files.md), and [importing from QuickBooks](imports/quickbooks.md).
- [Exports](exports/index.md): [QIF](exports/qif.md) for Banktivity, Quicken and other personal-finance apps, and [posting-row CSV](exports/csv.md) in hledger's `print -O csv` format.
- [Reports](reports/index.md): [filtering](reports/filtering.md) by account, payee or tag, [Insights](reports/insights.md), the [balance sheet](reports/balance-sheet.md), the [income statement](reports/income-statement.md), [cash flow](reports/cash-flow.md), [net worth](reports/net-worth.md), [subscriptions](reports/subscriptions.md), and [a chart from your own Reporter report](reports/custom.md).
- [Holdings](holdings/index.md): stocks and other assets, the [`holdings:` and `valuation:` tags](holdings/tags.md), [price updates](holdings/prices.md), [allocation](holdings/allocation.md), [benchmarks](holdings/benchmarks.md) and [lots](holdings/lots.md).
- [Budget](budget.md): goals written as hledger `~` rules, and how you're tracking against them.
- [Projections](projections/index.md): what-if scenarios for cash runway and net worth.
- [AI Assistant](assistant/index.md): the optional AI assistant, which answers questions, reads your books, builds tables and charts, and proposes changes you approve and can undo. Off until you set it up.
- [Accounting basics](accounting/index.md): a plain-language bookkeeping guide with hledger examples: [double entry and signs](accounting/double-entry.md), [cash and accrual](accounting/cash-and-accrual.md), [accruals and deferrals](accounting/accruals-and-deferrals.md), [depreciation](accounting/fixed-assets.md), [reconciliation and closing the year](accounting/reconciliation-and-closing.md), inventory, equity, loans, sales tax, payroll, investments and a [glossary](accounting/glossary.md). General education, not professional advice.
- [Settings](settings/index.md): [declaring accounts and their types](settings/accounts.md), and [account aliases](settings/account-aliases.md).
- [Invoicer](invoicer/index.md): Ledgeline Invoicer, the companion app that writes invoices as plain-text notes, books them into your journal and shows what you are owed.
- [Reporter](reporter/index.md): Ledgeline Reporter, the companion app for reports and dashboards written as markdown over your journals, with charts, PDF and Excel export, and a Metrics tab for tracking runs, habits, reading and anything else.
- [Mobile apps](mobile/index.md): all three apps on iPhone and iPad, what each does there, and how to build and install them. Android is planned.
- [Command line](cli/index.md): using Ledgeline from a terminal, with pages on [the `ledgeline` command](cli/ledgeline.md), [helper programs](cli/tools.md) for APIs, Apple receipts and git repositories, and [recipes](cli/recipes.md) for scheduled imports, reminders and CI.
- [Time tracking](time/index.md): the Invoicer's time tracker, with hours in hledger timedot and timeclock files, a dashboard, and billing time to invoices or paying contractors for it.
- [Changelog](changelog.md): what changed in each release, including what to know when upgrading.
- [Development](development/index.md): building, releasing, and how the internals work.

Several account tags change how Ledgeline groups and reports accounts, such as `bsgroup:`, `isgroup:`, `holdings:` and `valuation:`. Every page that explains one carries the `account-tags` tag.

The source code, issue tracker and releases are on [GitHub](https://github.com/zmre/ledgeline).
