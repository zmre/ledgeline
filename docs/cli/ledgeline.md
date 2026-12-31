---
title: The ledgeline command
description: "Reference for the ledgeline command: opening a journal, --server, import, export and sync, logging, environment variables and exit codes."
order: 10
tags: [imports, export]
---

# The ledgeline command

```text
ledgeline [OPTIONS] [JOURNAL]
ledgeline import -i STATEMENT -j JOURNAL [OPTIONS]
ledgeline export --qif DIR | --csv FILE -j JOURNAL [OPTIONS]
ledgeline sync -j JOURNAL COMMAND
```

With no command, `ledgeline` opens the app. `import`, `export` and `sync` each do one job without a window and exit.

```sh
ledgeline ~/books/main.journal      # open the app on these books
ledgeline                           # open the journal you used last
ledgeline import --help             # one command's options
ledgeline --version
```

Give it your main journal, not a file that one includes. See [Opening a journal](../index.md#opening-a-journal).

[Command line](index.md#getting-them) says how to get the program and where it is.

## Without a window

```sh
ledgeline --server ~/books/main.journal
```

`--server` (or `-s`) serves the app to a browser at `http://127.0.0.1:5000` and prints an address with an access token in it. `--host` and `--port` change where it listens. [Running without a window](../headless.md) covers these options, the token, and reaching the server from another computer.

## import

```sh
ledgeline import -i ~/Downloads/checking.csv \
  -o imports/checking.csv -r imports/checking.csv.rules -j main.journal
```

`import` does what the [New Transactions](../imports/new-transactions.md) screen does. It converts the statement to CSV, reads it through the rules file, skips what you imported before, and appends the rest to the journal. It prints:

```text
would import 3 new transactions from checking.csv:
wrote imports/checking.csv and appended 3 transactions to main.journal
```

You don't have to write the command by hand. Set the import up on the New Transactions screen once, and the preview shows the command that repeats it.

| Option                      | Does                                                                                                                                        |
|-----------------------------|---------------------------------------------------------------------------------------------------------------------------------------------|
| `-i`, `--input FILE`        | Required. The statement: CSV or TSV, OFX, QFX or QBO, a spreadsheet, a QuickBooks Journal report, or QIF. Up to 16 MiB.                     |
| `-j`, `--journal FILE`      | Required. The journal file to append to.                                                                                                    |
| `-o`, `--output FILE`       | Where to keep the converted CSV, inside the journal's folder. Use the same path every time, because Ledgeline records past imports by name. |
| `-r`, `--rules FILE`        | The hledger rules file to read it with.                                                                                                     |
| `--root-journal FILE`       | Your main journal, when `--journal` is one of the files it includes. Balances are worked out from it.                                       |
| `--statement N`             | Which account to import from a file that holds several, counting from 1. Default: the first.                                                |
| `--balance AMOUNT`          | The statement's closing balance. If the journal wouldn't match it, nothing is written. Needs `--balance-account`.                           |
| `--balance-account ACCOUNT` | The account that balance is for.                                                                                                            |
| `--balance-date DATE`       | The day that balance is for. Left out, it is the date the file gives for its balance, or that of its newest row.                            |
| `--write-assertion`         | Also record the statement in the journal: a `Statement balance` entry, with what the bank hadn't seen by then tagged `outstanding:`.        |
| `--strict`                  | Write nothing if the rules file doesn't use a check number or a memo the statement has. Without it, they are listed.                          |
| `--fill-details`            | Also add this statement's notes, check numbers and tags to transactions imported before that have none.                                     |
| `--sort`                    | Put the journal back in date order if the import left it out of order.                                                                      |
| `--into-reconciled`         | Import even when it changes an entry on a statement you have [reconciled](../journal/reconciling.md). Without it, nothing is written and it says which. |
| `--dry-run`                 | Say what would be imported, and write nothing. Fails with the reason if the import would be refused.                                        |

Running the same import twice is safe. The second run finds nothing new and appends 0 transactions. See [Re-downloading a statement](../imports/new-transactions.md#re-downloading-a-statement).

If your main journal includes a file for each year, name both:

```sh
ledgeline import -i ~/Downloads/checking.csv \
  -o imports/checking.csv -r imports/checking.csv.rules \
  -j 2026.journal --root-journal main.journal
```

`import` doesn't check that the balance assertions already in your journal still hold. In a script, run `hledger -f main.journal check` afterwards.

### Books from another app

`-o`, `-r` and the balance options are for statements. A [QuickBooks Journal report](../imports/quickbooks.md), a [QIF file](../imports/qif.md) and exports from [other accounting apps](../imports/other-apps.md) hold whole transactions, so they need no rules file, and these options are refused:

```sh
ledgeline import -i Journal.xlsx -j main.journal --dry-run
```

| Option                 | Does                                                                                                                                                                  |
|------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `--names keep\|rename` | QuickBooks only. Keep the export's own account names, or map each one through your aliases and `original:` tags. Default: whichever the journal already does, and `keep` for an empty one. |
| `--account-list FILE`  | QuickBooks only. The Account List report, which gives the accounts their types.                                                                                       |
| `--update-changed`     | Replace transactions you imported before that the export now shows differently. Without it, they are listed and left alone.                                           |
| `--fill-details`       | Also [fill in what transactions imported before are missing](../imports/qif.md#fill-in-missing-details): notes, check numbers, classes and reconciled marks.          |
| `--strict`             | QIF only. Write nothing if a transaction, date, total, note, check number or class of the file wouldn't be in the journal. Without it, anything missing is listed.    |
| `--skip-problems`      | QIF only. Import the rest of a file when some of its records can't be read. Without it, those records are listed and nothing is written.                             |

The command can't ask you what an account is. If one has no type yet, or no alias and no `original:` tag, nothing is written and the error names it. The first import of a set of books is easier in the app, where you choose these. After that, the command can repeat it.

## export

```sh
ledgeline export --qif out -j main.journal
ledgeline export --csv books.csv -j main.journal
```

| Option                 | Does                                                                                                          |
|------------------------|---------------------------------------------------------------------------------------------------------------|
| `-j`, `--journal FILE` | Required. The journal to export, with every file it includes.                                                 |
| `--qif DIR`            | Write [QIF](../exports/qif.md) into this folder, one file for each commodity, and report what QIF can't hold. |
| `--csv FILE`           | Write [CSV](../exports/csv.md) with one row for each posting. `-` writes to standard output.                  |
| `--force`              | Replace files that already exist. Without it, `export` refuses.                                               |
| `--mirror-transfers`   | QIF only. Write each transfer in both accounts, as Quicken does.                                              |

Give `--qif` or `--csv`, not both. `export` only reads the journal, and never runs hledger.

## sync

```sh
ledgeline sync -j main.journal now
```

`sync now` does what the **Sync now** button does on Imports → Accounts. It fetches every linked bank account, then runs your [fetchers](../imports/fetcher.md) and [watched folders](../imports/watched-files.md). You can set all of it up in the app, and use the command only for `now`.

| Command                        | Does                                                                                                                                          |
|--------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------|
| `now`                          | Sync everything. `--connection ID` syncs one bank connection, and no fetchers or folders.                                                     |
| `status`                       | Show the connections, linked accounts and sources, when each last synced, and any problem.                                                    |
| `connect TOKEN`                | Exchange a SimpleFIN setup token for an access key, keep it in the keychain, and list the accounts it can see. `--name` names the connection. |
| `reconnect ID TOKEN`           | Give a connection a new setup token, keeping its links.                                                                                       |
| `accounts ID`                  | List a connection's accounts, with a suggestion for each.                                                                                     |
| `link ID ACCOUNT_ID [OPTIONS]` | Link one account and run its first sync.                                                                                                      |
| `diagnostics ID`               | Print details to attach to a bug report, with credentials removed.                                                                            |

`link` takes these options:

| Option              | Does                                                                                                 |
|---------------------|------------------------------------------------------------------------------------------------------|
| `--account NAME`    | Required. The journal account its transactions go to.                                                |
| `--rules FILE`      | Required. The rules file to use, or the name of a new one such as `imports/checking.sync.csv.rules`. |
| `--target FILE`     | Required. The journal file new transactions are written to.                                          |
| `--start DATE`      | Required. The first date to import, as `YYYY-MM-DD`.                                                 |
| `--label TEXT`      | A name for the account.                                                                              |
| `--balance-sign -1` | For a bank that reports this balance with the wrong sign.                                            |

`--rules` and `--target` are paths from the journal's folder.

`diagnostics` prints text. The others print JSON. A run of `now` with one watched folder prints this:

```json
{
  "ok": true,
  "requestsToday": 0,
  "quotaWarning": false,
  "accounts": [],
  "problems": [],
  "sources": [
    {
      "id": "checking",
      "kind": "csv",
      "label": "Checking downloads",
      "watch": "downloads/checking*.csv",
      "rules": "imports/checking.csv.rules",
      "target": "main.journal",
      "enabled": true,
      "lastRun": "2026-12-28T06:20:20Z",
      "lastResult": {
        "imported": 2,
        "files": 1,
        "warnings": []
      }
    }
  ]
}
```

> [!IMPORTANT]
> `sync now` exits 0 even when an account or a source failed, because the others may have worked. A script has to read `ok`, for example with `jq -e .ok`.

Each `now` counts toward [SimpleFIN's daily limit](../imports/bank-sync.md#the-daily-limit), so once or twice a day is enough. If the app is open most days, you may not need the command: turn on [automatic sync](../imports/bank-sync.md#sync-now-and-automatic-sync) instead.

`connect`, `reconnect` and syncing a bank need a build with the keychain, which every release and the default Cargo build have.

## Logging

These work with every command. Log lines go to standard error.

| Option            | Prints                                                                          |
|-------------------|---------------------------------------------------------------------------------|
| (none)            | Errors and warnings only.                                                       |
| `-v`, `--verbose` | Information too. `-vv` adds debug lines, and `-vvv` everything.                 |
| `--debug`         | Debug lines, one line for each request, and the full text of each server error. |

Debug lines can hold account names, payees and amounts, so read a log before you share it. [Seeing what went wrong](../headless.md#seeing-what-went-wrong) has more.

## Environment variables

| Variable                             | Does                                                                                                                                                 |
|--------------------------------------|------------------------------------------------------------------------------------------------------------------------------------------------------|
| `LEDGELINE_TOKEN`                    | The access token for `--server`, instead of a new one each run. 16 to 128 letters, digits, `.`, `_` or `-`.                                          |
| `LEDGELINE_FIXTURE`                  | The journal to open when none is named.                                                                                                              |
| `LEDGELINE_LOG`, `RUST_LOG`          | What to log, when no option above says: `debug`, or a filter such as `ledgeline=debug`. `LEDGELINE_LOG` wins.                                        |
| `LEDGELINE_HLEDGER`                  | The hledger to use for the few things Ledgeline leaves to it. A path saved on the Imports screen wins over it.                                       |
| `LEDGELINE_CONFIG_DIR`               | Where settings are kept, instead of the [usual folder](../settings/settings-files.md#the-config-folder).                                             |
| `LEDGELINE_DATA_DIR`                 | Where this computer's own data is kept, such as its sync id.                                                                                         |
| `LEDGELINE_IGNORE_USER_HLEDGER_CONF` | Set to anything to ignore the `hledger.conf` in your home folder. One beside the journal still counts.                                               |
| `LEDGELINE_UPDATE_CHECK`             | `off` turns the [update check](../settings/updates.md) off.                                                                                          |
| `LEDGELINE_UI_PREFS_IN_BROWSER`      | For `--server`: [keep view settings in the browser](../settings/settings-files.md#keeping-view-settings-in-the-browser) and write no settings files. |

A job that should not depend on your own settings can point `LEDGELINE_CONFIG_DIR` and `LEDGELINE_DATA_DIR` at folders of its own.

## Exit codes

| Code | Means                                                                                                                                   |
|------|-----------------------------------------------------------------------------------------------------------------------------------------|
| 0    | Done. Also what `import` returns when nothing was new, and `sync now` when part of it failed.                                           |
| 1    | It couldn't be done, because a file is missing, a balance doesn't match or a file already exists, say. The reason is on standard error. |
| 2    | The command line has an unknown option, or a required one is missing.                                                                   |

## On Windows

The `ledgeline.exe` from the installer or the portable zip prints nothing at a prompt. Redirect its output to a file, or use a build without the window. See [Windows](index.md#windows).
