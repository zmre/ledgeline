<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline-core

The journal engine behind the Ledgeline apps. It parses
[hledger](https://hledger.org) journals into an exact-decimal model and
computes native reports, budgets, holdings and projections. It also reads
CSV import rules and bank, spreadsheet, QIF and QuickBooks exports, and runs
the `hledger` binary when the `process` feature is on. It is published as a
building block of [`ledgeline`](https://crates.io/crates/ledgeline) and its
sibling apps; its API follows their needs and may change between releases.

## Links

- Project: https://github.com/zmre/ledgeline
- Docs: https://zmre.github.io/ledgeline/
- Releases: https://github.com/zmre/ledgeline/releases
- Used by: [`ledgeline`](https://crates.io/crates/ledgeline), [`ledgeline-invoicer`](https://crates.io/crates/ledgeline-invoicer), [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
