<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline

Ledgeline is a fast, local, keyboard-first desktop app for
[hledger](https://hledger.org) plain-text accounting. It works on your
existing hledger journals and adds graphical views, reports, budgets,
holdings, projections and imports; hledger itself stays the source of truth.
The same binary runs as a native window or, with `--server`, as a headless
local server whose UI you open in a browser.

```sh
cargo install ledgeline                                                          # desktop window; on Linux needs webkitgtk-4.1, gtk3, libsoup-3 and libxdo
cargo install ledgeline --no-default-features --features watcher,external-tools  # no window; serves the UI to your browser
ledgeline ~/books/main.journal
```

Imports don't need hledger. A few CSV rules features do: for those, Ledgeline
uses an `hledger` 1.40 or newer on your `PATH`. The macOS and Windows installers
on the releases page bundle one.

## Links

- Project: https://github.com/zmre/ledgeline
- Docs: https://zmre.github.io/ledgeline/
- Releases: https://github.com/zmre/ledgeline/releases
- Companion apps: [`ledgeline-invoicer`](https://crates.io/crates/ledgeline-invoicer), [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
