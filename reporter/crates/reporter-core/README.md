<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/reporter/web/static/ledgeline-reporter-icon.svg" width="96" alt="Ledgeline Reporter">

# ledgeline-reporter-core

The core of Ledgeline Reporter: report files (markdown with
`ledgeline-report` blocks), the block grammar, the allowlist that checks
which [hledger](https://hledger.org) arguments a block may use, the table
model, the SVG renderer, template blocks, snapshots and trackers. It spawns
no processes by default; the `hledger` feature adds the engine that runs
blocks on the hledger binary. It is published as a building block of
[`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter) and
[`ledgeline`](https://crates.io/crates/ledgeline), and its API may change
between releases.

## Links

- Project: https://github.com/zmre/ledgeline
- Reporter docs: https://zmre.github.io/ledgeline/reporter/
- Releases: https://github.com/zmre/ledgeline/releases
- The app: [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter)
- Builds on: [`ledgeline-core`](https://crates.io/crates/ledgeline-core)

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
