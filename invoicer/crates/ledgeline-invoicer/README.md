<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/invoicer/web/static/ledgeline-invoicer-icon.svg" width="96" alt="Ledgeline Invoicer">

# ledgeline-invoicer

Ledgeline Invoicer writes invoices as plain-text markdown notes beside
your [hledger](https://hledger.org) books, exports them to PDF, and books
them into the same journal that hledger and
[Ledgeline](https://crates.io/crates/ledgeline) read. It is a desktop app, a
headless local server (`--server`) and a command line (`ledgeline-invoicer
--help`). It reads and writes the journal itself, so it does not need
hledger installed.

```sh
cargo install ledgeline-invoicer                                          # desktop window; on Linux needs webkitgtk-4.1, gtk3, libsoup-3 and libxdo
cargo install ledgeline-invoicer --no-default-features --features server  # no window (no PDF export); run it with --server
```

## Links

- Project: https://github.com/zmre/ledgeline
- Invoicer docs: https://zmre.github.io/ledgeline/invoicer/
- Releases: https://github.com/zmre/ledgeline/releases
- Companion apps: [`ledgeline`](https://crates.io/crates/ledgeline), [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
