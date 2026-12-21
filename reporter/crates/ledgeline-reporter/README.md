<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/reporter/web/static/ledgeline-reporter-icon.svg" width="96" alt="Ledgeline Reporter">

# ledgeline-reporter

Ledgeline Reporter turns [hledger](https://hledger.org) queries into
reports and dashboards written as markdown, with charts, PDF and Excel
export, and a Metrics tab for logging anything you track. Each chart comes
from a block of hledger arguments, so the same question works in a terminal.
It is a desktop app, a headless local server (`--server`) and a command line
(`query`, `check`, `render`, `embed`, `log`, `export`).

```sh
cargo install ledgeline-reporter   # desktop window; on Linux needs webkitgtk-4.1, gtk3, libsoup-3 and libxdo
ledgeline-reporter ~/books
```

Most reports need hledger 2 on your `PATH` (or `$LEDGELINE_HLEDGER`).

## Links

- Project: https://github.com/zmre/ledgeline
- Reporter docs: https://zmre.github.io/ledgeline/reporter/
- Releases: https://github.com/zmre/ledgeline/releases
- Companion apps: [`ledgeline`](https://crates.io/crates/ledgeline), [`ledgeline-invoicer`](https://crates.io/crates/ledgeline-invoicer)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
