<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline-shell

The desktop and local-server shell shared by the Ledgeline apps: the
per-process access token and `Host` guard, the CSP and other security
headers, serving an embedded SPA, app directories, the recent-files store,
an opt-in update check and, with the `gui` feature, the wry/tao window and
menus. It is an internal building block of
[`ledgeline`](https://crates.io/crates/ledgeline),
[`ledgeline-invoicer`](https://crates.io/crates/ledgeline-invoicer) and
[`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter), and its
API may change between releases.

## Links

- Project: https://github.com/zmre/ledgeline
- Docs: https://zmre.github.io/ledgeline/
- Releases: https://github.com/zmre/ledgeline/releases
- Builds on: [`ledgeline-core`](https://crates.io/crates/ledgeline-core)

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
