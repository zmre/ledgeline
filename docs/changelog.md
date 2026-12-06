---
title: Changelog
description: "What changed in each Ledgeline release: breaking changes, new features and fixes, for Ledgeline and Ledgeline Invoicer."
order: 85
tags: []
---

# Changelog

What changed in each release of Ledgeline and Ledgeline Invoicer, newest first. Downloads are on the [GitHub releases page](https://github.com/zmre/ledgeline/releases), and [Install](index.md#install) has instructions for your system. This list starts at 0.4.0.

## 0.5.0 (unreleased)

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
- **New problems:** A book with problems still opens instead of causing launch to abort.

### Changed

- The Holdings Gain % tile is labelled *vs. start value + cost added* instead of "money-weighted", which describes what it measures.

### Fixed

- CSV rules: an `if` block continues past empty and comment lines, as hledger 2 reads it, so the rules editor shows the whole block.
- When a folder holds more files than Ledgeline lists, projection scenarios, rules files and time files nearest the journal are kept instead of ones deep in a subfolder.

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
