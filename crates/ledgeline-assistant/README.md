<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline-assistant

The optional assistant shared by the Ledgeline apps: a chat panel that
answers questions about [hledger](https://hledger.org) and the apps, reads
the books through a small fixed set of tools, and proposes changes the user
approves. This crate holds the model providers, the agent loop, the tools,
proposals and the `/api/ai` routes; an app hosts it by implementing
`AssistantHost`. It is an internal building block of
[`ledgeline`](https://crates.io/crates/ledgeline) and
[`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter), and its
API may change between releases.

## Links

- Project: https://github.com/zmre/ledgeline
- Assistant docs: https://zmre.github.io/ledgeline/assistant/
- Releases: https://github.com/zmre/ledgeline/releases
- Builds on: [`ledgeline-core`](https://crates.io/crates/ledgeline-core)

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
