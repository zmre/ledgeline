<div align="center">

<img src="web/static/ledgeline-icon.svg" alt="Ledgeline logo" width="128">

# Ledgeline (hledger GUI)

**Local by design. Fast by nature. Free by choice.**

[![CI](https://github.com/zmre/ledgeline/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/zmre/ledgeline/actions/workflows/ci.yml)
[![Audit](https://github.com/zmre/ledgeline/actions/workflows/audit.yml/badge.svg?branch=main)](https://github.com/zmre/ledgeline/actions/workflows/audit.yml)
[![Docs](https://github.com/zmre/ledgeline/actions/workflows/docs.yml/badge.svg)](https://zmre.github.io/ledgeline/)
[![Latest release](https://img.shields.io/github/v/release/zmre/ledgeline?sort=semver)](https://github.com/zmre/ledgeline/releases/latest)
[![crates.io](https://img.shields.io/crates/v/ledgeline.svg)](https://crates.io/crates/ledgeline)
[![Manual](https://img.shields.io/badge/docs-manual-blue)](https://zmre.github.io/ledgeline/)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-green.svg)](LICENSE)

</div>

A fast, local, privacy-centric desktop app for [hledger](https://hledger.org) / [ledger](https://ledger-cli.org) plain-text accounting. It is 100% compatible with hledger, but adds graphical views, enhanced reports, forecasts, and expanded import capabilities in a keyboard-first UI.

<p align="center">
  <a href="https://zmre.github.io/ledgeline/"><img src="docs/images/demo.webp" alt="A transaction typed into the plain-text journal appears in Ledgeline; then, from the keyboard only: search, reports, holdings, reviewing uncategorized transactions, and the budget" width="960"></a>
</p>

This repository also ships two companion apps. [Ledgeline Invoicer](#invoicer) keeps invoices as plain-text notes beside your books and records them in the same hledger journal. [Ledgeline Reporter](#reporter) turns markdown notes with hledger queries in them into reports and dashboards.

## Why

I built this because I was dissatisfied with existing GUIs. They often hard-code where files are and how they link. Some are ugly. Few handle stocks well. If they allow editing, it's limited and buggy.

I like the command line and editing in the terminal, but sometimes I want graphs, a nicer view, and something my wife (personal finances) and coworkers (business books) can use. Ledgeline is the app I built for that.

> [!Note]
> I built this for myself and based it on patterns I've built by hand in the past (see [mbr](https://github.com/zmre/mbr-markdown-browser/)), but I leveraged AI to accelerate this project.


## Features

In most cases, changes to files in a separate editor show up right away in the UI across all interfaces.

Ledgeline makes no assumptions about how your accounts are set up or where your files live. If it works in hledger, it should work in Ledgeline.

### The [Journal](https://zmre.github.io/ledgeline/journal/) tab

![The Journal tab: filter bar, transaction table and totals footer](docs/journal/images/overview.png)

The Journal tab lets you browse or find transactions, with charts that summarize what's loaded. The command line does much of this (minus the charts) as well or better.

The editor and the review system are what the command line lacks. I want categorizing and reviewing to be fast.

Ledgeline recommends accounts based on previous transactions. When you change a description or account, it offers to apply the same change to similar transactions, so you can work in batches. You can also turn those changes into rules for the next import.

Other Journal features:

* [Live filtering](https://zmre.github.io/ledgeline/journal/filtering/)
* [Export](https://zmre.github.io/ledgeline/journal/export/) filtered journal entries to Excel
* Background checks for [problems](https://zmre.github.io/ledgeline/journal/problems/)
* Quick [balances](https://zmre.github.io/ledgeline/journal/) for cash accounts


### The [Holdings](https://zmre.github.io/ledgeline/holdings/) tab

![The Holdings tab: market value, cost basis and gain, allocation by holding, top gainers and value over time](docs/holdings/images/stocks.png)

The Holdings tab has two sub-tabs, Stocks and Other.

* Stocks: track value over time, download [updated prices](https://zmre.github.io/ledgeline/holdings/prices/), view graphs showing [allocation](https://zmre.github.io/ledgeline/holdings/allocation/) by holding, asset class, sector, and more. Also shows top gainers and losers.
* Stocks also lets you [compare](https://zmre.github.io/ledgeline/holdings/benchmarks/) your returns to the markets.
* Other: other investments and assets including property, vehicles, partnerships, etc. For a business, it tracks equipment, inventory, and so on. It tracks value over time.

### The [Budget](https://zmre.github.io/ledgeline/budget/) tab

Edit periodic rules (hledger `~` rules) as budgets, then compare your actual spending and income to your goals, with pretty progress bars.

### The [Projections](https://zmre.github.io/ledgeline/projections/) tab

The Projections tab lets you create files of periodic rules similar to budgets, but used to project transactions into the future for scenario modeling and forecasting.

It agrees with hledger's `--forecast` projections in most ways, but adds one feature. You can set a compounding rate and time period to model increases in asset values, expenses, or income over time.

Reports that project into the future:

* Runway (useful for businesses / startups)
* Balance sheet
* Income statement
* Cash flow
* Accounts (balances and sums)
* Journal (projected transactions)

### The [Reports](https://zmre.github.io/ledgeline/reports/) tab

Most of these reports reproduce what you can do with hledger in the terminal. Subscriptions, which finds your recurring payments, has no hledger equivalent. Each report has charts, and you can customize its groupings with account tags, so the reports can match how different kinds of businesses present their numbers.

* **[Insights](https://zmre.github.io/ledgeline/reports/insights/)** is a dashboard showing useful stats and summaries like total revenue, expenses, net worth, investment performance, biggest changes, top transactions, etc., for a chosen timeframe and compared to the prior timeframe.
* **[Balance sheet](https://zmre.github.io/ledgeline/reports/balance-sheet/)** lines up with hledger by default. However, there are tags that can be added to group accounts so they better line up with existing balance sheets from other tools like Quickbooks. Supports export to Excel.
* **[Profit and Loss](https://zmre.github.io/ledgeline/reports/income-statement/)** shows sources of revenue and expenses, rolled up and compared to previous periods, either as one total or split into monthly, quarterly or yearly columns with % change. Sankey diagrams visualize inflows and outflows.  You can tag accounts to customize how they show up in the P&L to make things prettier or to make more sophisticated business statements. Supports export to Excel.
* **[Cash Flow](https://zmre.github.io/ledgeline/reports/cash-flow/)** captures net income, adjusted by the change in receivables, payables, deferred revenue, equipment, loans and every other non-cash balance-sheet account, sorted into operating, investing and financing, and reconciled to cash balances. Customizable with tags on accounts. Exportable to Excel.
* **[Net Worth](https://zmre.github.io/ledgeline/reports/net-worth/)** shows assets and liabilities over time, with relevant values. A chart above the table stacks the accounts.
* **[Subscriptions](https://zmre.github.io/ledgeline/reports/subscriptions/)** looks through journal entries to find recurring entries of similar description and price that happen monthly or annually to sum up what you're getting charged for on a recurring basis. Variable cost items like utility bills may not be caught, but for the things it detects, it says when the next charge is and how much it costs annually.

### The [Imports](https://zmre.github.io/ledgeline/imports/) tab

Imports are where Ledgeline differs most from hledger. Ledgeline reads your hledger rules files itself, so imports work without hledger installed, and it adds a few things.

For example, in hledger, you can't import a binary file even if you have a script that can transform it from, say, Excel to CSV.  hledger also doesn't work with QuickBooks exports or QFX format (both XML), which I find superior to CSV since they have transaction IDs that make for better duplicate checks. hledger also makes simple assumptions about dates that can cause problems.

The Imports tab accepts many more file types and tries to find an existing rules file that matches. You choose from its suggestions or make a new rules file. You get a preview of what will be written, can sort the journal after writing, and, to make scripting easier, Ledgeline shows the command-line arguments that would reproduce the import with all the choices you made.

QuickBooks Online Journal exports have [their own importer](https://zmre.github.io/ledgeline/imports/quickbooks/) for when you're moving from QuickBooks or keeping a plain-text copy of your QuickBooks books. These exports are too complex to reduce to simple CSVs.

### Keyboard driven

I dislike using the mouse, even in GUIs, so you can navigate everything in Ledgeline with the keyboard alone. If you find something that needs the mouse, please file an issue. I'm a vim user, so expect <kbd>j</kbd>/<kbd>k</kbd> type options to help you move up and down lists and <kbd>/</kbd> to trigger a search field. And like vim, we sometimes use sequences. For example, <kbd>gb</kbd> (`g` followed by `b`) will switch to the budget tab.

Press <kbd>?</kbd> to see the keyboard shortcuts for the tab you're in. The full list is in the [keyboard shortcuts docs](https://zmre.github.io/ledgeline/journal/keyboard/).

## Invoicer

[Ledgeline Invoicer](https://zmre.github.io/ledgeline/invoicer/) is a companion app in this repository for billing customers. Each invoice is a markdown note in your books folder, and each customer is a person or organization note, so you can edit them by hand, keep them in git and `grep` them.  Sending an invoice books it into the same hledger journal Ledgeline reads, as an accrual receivable or, in cash books, when the payment arrives. The invoicer reads payments back from the books and marks each invoice paid, partly paid or unpaid so an account sync with your bank flows straight back to the invoice tracker.

It has a bill table that does its own discounts, subtotals, tax and deposits; PDF export through templates you can [customize](https://zmre.github.io/ledgeline/invoicer/templates/) without writing a whole page; a receivables [dashboard](https://zmre.github.io/ledgeline/invoicer/dashboard/) with aging, DSO and what was paid recently; Ledgeline's keyboard shortcuts; and a [command line](https://zmre.github.io/ledgeline/invoicer/cli/) that does nearly everything the app does, with JSON output for [scripts](https://zmre.github.io/ledgeline/invoicer/scripting/). It shares Ledgeline's themes and settings file.

<a href="https://zmre.github.io/ledgeline/invoicer/"><img src="docs/invoicer/images/demo.webp" alt="The Invoicer from the keyboard: what is owed, an invoice written and sent, the page the customer gets, its markdown file and journal entry, and tracked hours billed" width="800"></a>

You don't need the invoicer to use Ledgeline. [Install](#install) covers getting it.

## Reporter

[Ledgeline Reporter](https://zmre.github.io/ledgeline/reporter/) is a companion app for reports and dashboards. A report is a markdown note with blocks of hledger arguments in it, and Reporter draws each block as a table, chart, number or calendar. View a report as a document, a dashboard or slides, and [export](https://zmre.github.io/ledgeline/reporter/export/) it to PDF or Excel. Its Metrics tab logs anything you track, such as runs, habits or reading, as hledger entries with [goals and streaks](https://zmre.github.io/ledgeline/reporter/trackers/). A [command line](https://zmre.github.io/ledgeline/reporter/cli/) runs the same reports from scripts.

<a href="https://zmre.github.io/ledgeline/reporter/"><img src="docs/reporter/images/demo.webp" alt="A markdown report becomes a dashboard in Reporter; then the entries behind a number, a chart changed, slides, and a run logged from the keyboard" width="800"></a>

You don't need Ledgeline to use Reporter, or Reporter to use Ledgeline.

## iPhone and iPad

All three apps run on iPhone and iPad, on the same files as the desktop apps. They aren't in the App Store, so you build and install them from this repository with Xcode. [Mobile apps](https://zmre.github.io/ledgeline/mobile/) has the steps and what each app does there. Android versions are planned.

## Documentation

The user manual is published at **<https://zmre.github.io/ledgeline/>**. The same pages are in [`docs/`](docs/index.md) in this repository, so you can also read them on GitHub.


Ledgeline is a local app, but its UI is a web UI, which makes it cross-platform and lets it use good charting libraries. It serves a same-origin API that is compatible with hledger-web for everything hledger-web does (`/version`, `/transactions`, `/prices`), and adds endpoints under `/api` for reports, budgets and editing. The API requires a token so it stays private, but you can expose it for remote viewing if you want.

## Install

The [install section of the manual](https://zmre.github.io/ledgeline/) has detailed instructions.

**macOS (Apple silicon).** Download `Ledgeline-<version>-arm64.dmg` from the [latest GitHub release](https://github.com/zmre/ledgeline/releases/latest). It needs macOS 14 or later. The app is signed and notarized and bundles its own `hledger` 2 (a build of hledger's development branch, 2.0.99). Open the DMG and drag **Ledgeline** to Applications. There is no Intel build since 0.4.0; on an Intel Mac, use Nix or Cargo below.

The same DMG holds two optional apps. Drag them across too if you want them: **Ledgeline Invoicer**, for sending invoices and tracking time, and **Ledgeline Reporter**, for reports and dashboards. Both are signed and notarized. The invoicer doesn't need hledger, because it reads and writes the journal itself; Reporter bundles `hledger` 2.

**Windows (x64 and Arm).** Download `Ledgeline-<version>-windows-x64.msi` (most PCs) or `-windows-arm64.msi` (Snapdragon and other Arm PCs) from the [latest GitHub release](https://github.com/zmre/ledgeline/releases/latest) and run it. It installs for your user only, with no administrator prompt, and bundles its own `hledger` 2 (2.0.99, as on macOS). The installers aren't signed yet, so SmartScreen says "Windows protected your PC": choose **More info → Run anyway**. Ledgeline Invoicer and Ledgeline Reporter have their own MSIs on the same page.

**Windows, portable.** `Ledgeline-<version>-windows-x64-portable.zip` (or `-arm64-`) installs nothing. Unzip it anywhere you can write to, a USB stick included, and run `ledgeline.exe`. The `Ledgeline` folder holds all three apps and `hledger`, and its `data` subfolder holds their settings and recent files. Recent files on the same drive as the folder still open when the stick gets a different drive letter. Bank-sync and AI keys stay in each PC's Windows Credential Manager, so set them up again on a new PC. Windows marks files from a downloaded zip, so SmartScreen asks about each app the first time. To skip that, right-click the zip, choose **Properties → Unblock**, then unzip it. Delete `data` to keep settings in your Windows profile instead.

**Nix (macOS and Linux).** Point at the flake (details below). The default package holds all three apps, so this installs Ledgeline, the invoicer and Reporter:

```sh
nix profile install --accept-flake-config github:zmre/ledgeline/stable
```

`github:zmre/ledgeline/stable` tracks the newest release. Drop `/stable` to follow `main` instead, or pin one release with `/v0.5.0`.

**Cargo (Linux, Intel Macs, anywhere Rust builds).** All three apps are on crates.io, [`ledgeline`](https://crates.io/crates/ledgeline), [`ledgeline-invoicer`](https://crates.io/crates/ledgeline-invoicer) and [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter):

```sh
cargo install ledgeline                                                          # desktop window; on Linux needs webkitgtk-4.1, gtk3, libsoup-3 and libxdo
cargo install ledgeline --no-default-features --features watcher,external-tools  # no window; serves the UI to your browser
cargo install ledgeline-invoicer                                                 # the invoicer's desktop window; same Linux libraries
cargo install ledgeline-invoicer --no-default-features --features server         # the invoicer with no window (no PDF export); run it with --server
cargo install ledgeline-reporter                                                 # Reporter's desktop window; same Linux libraries
cargo install ledgeline-reporter --no-default-features --features server         # Reporter with no window (no PDF export); run it with --server
```

On Windows, `cargo install` needs [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the "Desktop development with C++" workload (it supplies `link.exe`); the MSIs above need nothing. The headless builds print an address to open in your browser. Ledgeline and its imports work without hledger, except for a [few rules-file features](https://zmre.github.io/ledgeline/imports/#what-you-need-first), which use hledger 1.40 or newer from your `PATH`. The invoicer never needs hledger. Reporter needs hledger 2 for the reports it doesn't compute itself.

If there's demand, I can add Homebrew support and possibly other Linux repositories (for example, the AUR).

**To run it directly with Nix:**

```sh
nix run --accept-flake-config github:zmre/ledgeline/stable -- ~/finance/2026.journal   # opens the desktop window on the specified journal (or don't specify and you can open from inside the app)
```

`nix run` starts Ledgeline only. To run the invoicer or Reporter without installing it:

```sh
nix shell --accept-flake-config github:zmre/ledgeline/stable --command ledgeline-invoicer ~/books/books.journal
nix shell --accept-flake-config github:zmre/ledgeline/stable --command ledgeline-reporter ~/books
```

`--accept-flake-config` opts you into our [binary cache](#nix-binary-cache-skip-the-build) so this
downloads prebuilt binaries instead of compiling. Drop it if you'd rather build everything yourself.

### Linux notes

The default package puts `ledgeline`, `ledgeline-invoicer` and `ledgeline-reporter` in `bin/`, with a desktop entry and icons for each. All three apps use the same window code, so the notes below apply to each.

The window opens with **no title bar and no menu bar**. The app draws its own header, and an in-window GTK menu bar is out of place under a tiling Wayland
compositor. Press <kbd>F10</kbd> to show both (and again to hide them). You need the menu bar to open a file with the mouse. Otherwise, use <kbd>Ctrl</kbd>+<kbd>O</kbd> to pick a ledger file to open.

The Linux package wraps all three app binaries so that nixpkgs' Mesa is available as a **last-resort** EGL driver, appended to the search path and never substituted for it, so your host driver still wins wherever there is one. Without it, WebKitGTK aborts its web process on any non-NixOS host and you get a blank window. This is also why `.#ledgeline` and `.#invoicerWithSpa` (the bare, unwrapped binaries) are not the things to install.

### Mac Nix notes

**Build the macOS app bundles** to open or drag into `/Applications`:

```sh
nix build github:zmre/ledgeline                    # or, in a local checkout: nix build
open result/Applications/Ledgeline.app             # macOS — real UI embedded
open "result/Applications/Ledgeline Invoicer.app"
open "result/Applications/Ledgeline Reporter.app"
```

The same build also links the command-line entry points, `result/bin/ledgeline`, `result/bin/ledgeline-invoicer` and `result/bin/ledgeline-reporter`.

### Nix binary cache (skip the build)

Every push to `main` uploads its build products to [`zmre.cachix.org`](https://app.cachix.org/cache/zmre), so the commands above can **download** the Rust engine and the wry/tao GUI stack instead of compiling them. `flake.nix` already declares the cache and its public key, but Nix ignores substituters coming from a flake it doesn't trust unless you pass `--accept-flake-config` (or answer yes when it asks interactively).

To trust the cache permanently instead, put this in `~/.config/nix/nix.conf`:

```
extra-substituters = https://zmre.cachix.org
extra-trusted-public-keys = zmre.cachix.org-1:WIE1U2a16UyaUVr+Wind0JM6pEXBe43PQezdPKoDWLE=
```

or, on NixOS / nix-darwin, the equivalent `nix.settings.{extra-substituters,extra-trusted-public-keys}`.

> [!NOTE]
> `substituters` is a trusted setting: on a multi-user Nix install your user has to be in
> `trusted-users` for either method to take effect. Otherwise Nix prints
> `ignoring untrusted flake configuration setting 'extra-substituters'` and builds from source,
> which is fine, but slower.

CI pushes the Linux and macOS `ledgeline` binaries, the macOS distributable (`.#macDist`, which holds `Ledgeline.app`, `Ledgeline Invoicer.app` and `Ledgeline Reporter.app`) and the crane dependency layer. Coverage is best-effort. Cachix garbage-collects, so it eventually evicts older revisions.

## Development (or if you don't have nix)

```sh
direnv allow          # or: nix develop path:.
just --list           # available tasks
just engine-test      # cargo test over the workspace
just check            # type-check the three web apps and packages/ui
just pre-push         # what CI gates on, minus the Invoicer's browser tests; the git pre-push hook runs it
just docs             # live preview of the manual
cd web && bun run build && cd .. && cargo build --release && ./target/release/ledgeline ~/.../Ledger/main.journal
```

The [development section of the manual](https://zmre.github.io/ledgeline/development/) covers the internals:

- **[Architecture](https://zmre.github.io/ledgeline/development/architecture/)**: how core, the server and the hosts fit together, and where a native UI would plug in.
- **[Building](https://zmre.github.io/ledgeline/development/building/)**: the Nix + Crane build cache, the `nix build .#{ledgeline,clippy,tests,fmt,macApp}` outputs, CI, and how the SPA is built and embedded.
- **[Releasing](https://zmre.github.io/ledgeline/development/releasing/)**: `scripts/release.sh`, the signed and notarized DMG, and crates.io publishing.
- **[Imports internals](https://zmre.github.io/ledgeline/development/imports-internals/)**: the CSV rules-file editor, including its format-preserving model, what it will and won't edit, and the guards on its write path.
- **[Docs site](https://zmre.github.io/ledgeline/development/docs-site/)**: how this manual is built with mbr and published.
- **[Invoicer code layout](https://zmre.github.io/ledgeline/development/invoicer/)**: the invoicer's crates, its SPA and the shared `packages/ui`.
- **[Reporter code layout](https://zmre.github.io/ledgeline/development/reporter/)**: Reporter's crates, its SPA and its report engines.

## Architecture

Ledgeline has three layers:

- **`ledgeline-core`**: the product. Journal storage behind a `Vault` trait, parsing, safe in-place edits, and every report and view (exact decimals throughout). No platform code, no HTTP.
- **`ledgeline`** (in `crates/ledgeline-server`): a tokio/axum API over core, with immutable journal snapshots and injected app directories. Cargo features add the desktop window (`gui`), a file watcher (`watcher`) and the `hledger` subprocess (`external-tools`).
- **Hosts**: the desktop app opens the native OS webview (via wry, part of the tauri project) on a loopback port and shows the embedded Svelte app; `--server` runs the same API headless; `ledgeline-ffi` runs the router in-process for the iOS app.

The invoicer adds two crates under `invoicer/crates/`. `invoicer-core` holds the invoice model, booking into the journal (through `ledgeline-core`) and payment reconciliation. `ledgeline-invoicer` is its command line and desktop app. It boots through `ledgeline-shell`, the same window, token and CSP code Ledgeline uses, and uses [mbr](https://github.com/zmre/mbr-markdown-browser/) to render the invoice and note pages and to export PDFs. See [Invoicer code layout](https://zmre.github.io/ledgeline/development/invoicer/).

Reporter adds two more under `reporter/crates/`. `reporter-core` holds the report format, the trackers and the engines that answer a report's queries, its own and hledger. `ledgeline-reporter` is its command line and desktop app, built on `ledgeline-shell` and mbr like the invoicer. See [Reporter code layout](https://zmre.github.io/ledgeline/development/reporter/).

The Svelte app only presents what the API computes. All assets are built into the single binary. See [Architecture](https://zmre.github.io/ledgeline/development/architecture/) in the manual for the details.

## License

Copyright (c) 2026 Patrick Walsh. Licensed under the
[GNU Affero General Public License v3.0 or later](LICENSE)
(AGPL-3.0-or-later), with an
[additional permission for app stores](APP_STORE_PERMISSION.md): anyone,
forks included, may distribute Ledgeline through an app store, as long as
the source of each version they ship stays available under the AGPL outside
the store. Contributions come in under the same terms; see
[Contributing](CONTRIBUTING.md).

### Name and icons

The license covers the code, not the Ledgeline, Ledgeline Invoicer and
Ledgeline Reporter names and icons. Unofficial builds and forks need their
own app ID (bundle identifier), so they never collide with an official
release. An unmodified build must say "unofficial" in its name; a modified
one needs a different name and icon.
