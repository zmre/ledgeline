---
title: Command line
description: "Ledgeline's programs from a terminal: what each one does, when to use a command instead of the app, how to get each one, and where it is on macOS, Windows, Nix and Cargo."
order: 84
tags: [invoicer, reporter]
---

# Command line

Ledgeline, the Invoicer and Reporter are desktop apps, and each one is also a command. Three smaller tools have no window. The commands read and write the same files as the apps, so you can use both on the same books.

## Why use a command

- **To run a job on a schedule.** Import last night's transactions from a scheduled job, before you open the app:

  ```sh
  ledgeline sync -j ~/books/main.journal now
  ```

- **To hear about failures.** Every command has an exit code, so cron, a git hook or a CI job can act on it. This one fails when a report no longer runs:

  ```sh
  ledgeline-reporter check --run ~/books
  ```

- **To use the numbers in another program.** The Invoicer prints JSON for [jq](https://jqlang.org), and Ledgeline prints CSV for a database or a spreadsheet:

  ```sh
  ledgeline-invoicer -f ~/books/main.journal receivables --json
  ledgeline export --csv - -j ~/books/main.journal
  ```

- **To log something from the terminal.** One command logs a run, or starts the clock on a client:

  ```sh
  ledgeline-reporter log run "3.1 mi"
  ledgeline-invoicer -f ~/books/main.journal time toggle clients:acme
  ```

- **To run on a machine with no desktop.** Each app can [serve itself to a browser](../headless.md) instead of opening a window:

  ```sh
  ledgeline --server ~/books/main.journal
  ```

- **To feed hledger.** Two of the tools print CSV for an hledger rules file, and work without Ledgeline:

  ```sh
  ledgeline-apple-email-import parse ~/receipts | hledger -f csv:- --rules apple-receipts.csv.rules print
  ```

[Recipes](recipes.md) has complete scripts for jobs like these.

## The programs

| Program                        | What it does                                                                                       | Reference                                                                          |
|--------------------------------|----------------------------------------------------------------------------------------------------|------------------------------------------------------------------------------------|
| `ledgeline`                    | Opens the app, or serves it to a browser. Imports statements, syncs banks, exports to QIF and CSV. | [ledgeline](ledgeline.md), [Running without a window](../headless.md)              |
| `ledgeline-invoicer`           | Writes, checks, books and prints invoices. Tracks and bills time.                                  | [Invoicer command line](../invoicer/cli.md), [scripting](../invoicer/scripting.md) |
| `ledgeline-reporter`           | Runs reports, writes their snapshots and PDFs, logs tracker entries.                               | [Reporter command line](../reporter/cli.md)                                        |
| `ledgeline-fetcher`            | Turns a REST API's records into CSV for an hledger rules file.                                     | [Helper programs](tools.md#ledgeline-fetcher)                                      |
| `ledgeline-apple-email-import` | Turns Apple's receipt emails into CSV with one row for each item.                                  | [Helper programs](tools.md#ledgeline-apple-email-import)                           |
| `ledgeline-repo-journal`       | Writes a git repository's history, and its GitHub activity, as an hledger journal.                 | [Helper programs](tools.md#ledgeline-repo-journal)                                 |

Every one has `--help`, and so does each of its commands: `ledgeline import --help`.

## Getting them

| Program                        | macOS app | Windows installer | Nix package | crates.io                                    |
|--------------------------------|-----------|-------------------|-------------|----------------------------------------------|
| `ledgeline`                    | yes       | yes               | yes         | `cargo install ledgeline`                    |
| `ledgeline-invoicer`           | yes       | yes               | yes         | `cargo install ledgeline-invoicer`           |
| `ledgeline-reporter`           | yes       | yes               | yes         | `cargo install ledgeline-reporter`           |
| `ledgeline-fetcher`            | no        | no                | yes         | `cargo install ledgeline-sync`               |
| `ledgeline-apple-email-import` | no        | no                | yes         | `cargo install ledgeline-apple-email-import` |
| `ledgeline-repo-journal`       | no        | no                | yes         | no, only from Nix or a checkout              |

You don't need the fetcher or the receipts tool to use Ledgeline. The app runs [fetcher recipes](../imports/fetcher.md) and reads [Apple receipts](../imports/watched-files.md#apple-receipts) itself. The separate commands are for using hledger on its own.

### Nix

The package holds all six programs and puts them on your `PATH`:

```sh
nix profile install --accept-flake-config github:zmre/ledgeline/stable
```

To run one without installing anything:

```sh
nix shell --accept-flake-config github:zmre/ledgeline/stable --command ledgeline-reporter --help
```

### macOS

Each app's program is inside the app, and is not on your `PATH`:

| Program              | Where                                                                    |
|----------------------|--------------------------------------------------------------------------|
| `ledgeline`          | `/Applications/Ledgeline.app/Contents/MacOS/ledgeline`                   |
| `ledgeline-invoicer` | `/Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer` |
| `ledgeline-reporter` | `/Applications/Ledgeline Reporter.app/Contents/MacOS/ledgeline-reporter` |

Link the ones you use into a folder that is on your `PATH`. A program started through a link still finds the hledger that came with its app, and the link keeps working when you update the app.

```sh
mkdir -p ~/.local/bin
ln -s "/Applications/Ledgeline.app/Contents/MacOS/ledgeline" ~/.local/bin/
ln -s "/Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer" ~/.local/bin/
ln -s "/Applications/Ledgeline Reporter.app/Contents/MacOS/ledgeline-reporter" ~/.local/bin/
```

### Windows

The installers put each program in its own folder, and don't change your `PATH`:

| Program                  | Where                                                               |
|--------------------------|---------------------------------------------------------------------|
| `ledgeline.exe`          | `%LOCALAPPDATA%\Programs\Ledgeline\ledgeline.exe`                   |
| `ledgeline-invoicer.exe` | `%LOCALAPPDATA%\Programs\Ledgeline Invoicer\ledgeline-invoicer.exe` |
| `ledgeline-reporter.exe` | `%LOCALAPPDATA%\Programs\Ledgeline Reporter\ledgeline-reporter.exe` |

In the portable zip, all three are in the folder you unzipped.

These three are window programs, so Windows gives them no console. Typed at a prompt, a command runs but prints nothing, and the prompt comes back before it is done. Send the output to a file or a pipe to see it:

```text
"%LOCALAPPDATA%\Programs\Ledgeline\ledgeline.exe" export --csv - -j C:\finance\main.journal > books.csv
```

For scripting on Windows, the builds without a window are easier, because they are ordinary console programs. Install them with Cargo as below.

### Cargo

`cargo install` puts a program in `~/.cargo/bin`. The commands in the table above build the apps with their windows. On a server you can leave the window out, and then the build needs no GUI libraries:

```sh
cargo install ledgeline --no-default-features --features watcher,external-tools
cargo install ledgeline-invoicer --no-default-features --features server
cargo install ledgeline-reporter --no-default-features --features server
```

- Add `keychain` to the first list if this machine syncs a bank, because that is where the access key is kept.
- Without a window, the Invoicer and Reporter can't make PDFs. This Reporter build also leaves out bank sync and the assistant.

`ledgeline-repo-journal` isn't on crates.io. From a checkout of [the repository](https://github.com/zmre/ledgeline), run `cargo install --path crates/ledgeline-repo-journal`.

## Which books a command uses

In a script, always name the journal. The programs differ in what they do when you don't:

| Command                              | Names the journal with  | Without it                                                           |
|--------------------------------------|-------------------------|----------------------------------------------------------------------|
| `ledgeline import`, `export`, `sync` | `-j JOURNAL`            | An error.                                                            |
| `ledgeline`, `ledgeline --server`    | `ledgeline JOURNAL`     | `LEDGELINE_FIXTURE`, then the journal you opened last.               |
| `ledgeline-invoicer`                 | `-f JOURNAL`            | `LEDGELINE_FIXTURE`, then the journal you opened last in either app. |
| `ledgeline-reporter` report commands | the report's `journal:` | The folder's `ledgeline.toml`, then the only journal in the folder.  |
| `ledgeline-reporter log`, `trackers` | `--journal FILE`        | The same as for reports.                                             |

None of them reads `LEDGER_FILE`, the variable hledger uses, so a shell set up for hledger can't send a command to the wrong books.

## Pages in this section

- [ledgeline](ledgeline.md): every command and option of `ledgeline` itself.
- [Helper programs](tools.md): the fetcher, the Apple receipts tool and the repository journal.
- [Recipes](recipes.md): eight worked examples, including a nightly import and a report check in CI.
