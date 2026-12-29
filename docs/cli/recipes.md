---
title: Command line recipes
description: "Eight worked examples of scripting Ledgeline, the Invoicer, Reporter and the helper programs: a nightly import, statement checks, overdue reminders, other apps, CI, habits, repository history and month end."
order: 30
tags: [imports, invoicer, reporter]
---

# Command line recipes

Each recipe has a script to start from. They use [jq](https://jqlang.org) to read JSON. Change the paths to yours, and try each one on a copy of your books first.

The Invoicer has [more recipes](../invoicer/scripting.md) of its own, for finding invoices with `grep` and reporting on them with hledger.

## Import everything each night

This imports each night's new transactions before you open the app, and fails if a bank, fetcher or folder stopped working.

First set up what to import in the app, on **Imports → Accounts**: [banks](../imports/bank-sync.md), [API fetchers](../imports/fetcher.md) and [folders to watch](../imports/watched-files.md). Then save this as `~/bin/nightly-import.sh` and make it executable with `chmod +x`:

```sh
#!/bin/sh
# nightly-import.sh: import everything new, print one line for each source
PATH="$HOME/.local/bin:$HOME/.nix-profile/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"

result=$(ledgeline sync -j "$HOME/books/main.journal" now) || exit 1

echo "$result" | jq -r '(.accounts + .sources)[]
  | "\(.label): \(.problem.message // "\(.added // .lastResult.imported // 0) new")"'

echo "$result" | jq -e .ok > /dev/null
```

It prints one line for each account and source, and exits 1 if any of them failed:

```text
Checking downloads: 2 new
```

The last line checks `ok` because `ledgeline sync now` exits 0 even when one account failed. The script sets `PATH` because scheduled jobs don't read your shell's startup files.

On Linux, run it from cron. cron mails you what a job prints, if the machine can send mail:

```text
30 7 * * * $HOME/bin/nightly-import.sh
```

On a Mac, use a LaunchAgent instead. It runs in your login session, where bank sync can reach your keychain, and a run missed while the Mac slept happens when it wakes. Save this as `~/Library/LaunchAgents/com.example.nightly-import.plist`, with your own home folder in it:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.example.nightly-import</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/pat/bin/nightly-import.sh</string>
  </array>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Hour</key>
    <integer>7</integer>
    <key>Minute</key>
    <integer>30</integer>
  </dict>
  <key>StandardOutPath</key>
  <string>/tmp/nightly-import.log</string>
  <key>StandardErrorPath</key>
  <string>/tmp/nightly-import.log</string>
</dict>
</plist>
```

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.nightly-import.plist
```

- SimpleFIN's banks update overnight, so a run after 7:00 gets yesterday in full. Once a day stays well inside [its limit](../imports/bank-sync.md#the-daily-limit).
- macOS may block a background job from Documents, Desktop or iCloud Drive until you allow it under **System Settings → Privacy & Security**. The log then says "Operation not permitted".
- If Ledgeline is open most days, [automatic sync](../imports/bank-sync.md#sync-now-and-automatic-sync) does all this with no script.

## Import a statement only if it adds up

A statement gives its closing balance. If your books wouldn't end at that number, a row is missing or repeated. This script checks before it writes anything.

```sh
#!/bin/sh
# import-checking.sh STATEMENT BALANCE, such as: import-checking.sh ~/Downloads/checking.csv 1049.47
set -e
cd ~/books
ledgeline import -i "$1" \
  -o imports/checking.csv -r imports/checking.csv.rules -j main.journal \
  --balance "$2" --balance-account assets:checking
hledger -f main.journal check
```

When the balance is right, it imports and says so:

```text
would import 3 new transactions from checking.csv:
wrote imports/checking.csv and appended 3 transactions to main.journal
statement balance: $1049.47 matches the journal
```

When it's wrong, it writes nothing and exits 1:

```text
ledgeline: the statement balance $1050.00 does not match the journal's $1049.47, so nothing was written. Difference: $0.53.
```

A credit card's balance is negative: `--balance -3238.65`. Add `--write-assertion` to keep the balance in the journal, so that a later change to those transactions fails `hledger check`.

## Hear about overdue invoices

This prints who is late and by how much. Run it from cron, and you get that as a mail each Monday.

```sh
#!/bin/sh
# overdue.sh: print who is late, or nothing at all
ledgeline-invoicer -f "$HOME/books/books.journal" receivables --json |
  jq -r 'if .error then error(.error) else .open[] | select(.days_past_due > 0)
    | "\(.customer), invoice \(.number // "-"): \(.outstanding) owed, \(.days_past_due) days late" end'
```

On the [example books](https://github.com/zmre/ledgeline/tree/main/invoicer/fixtures/accrual), with `--today 2026-11-17`:

```text
Tailspin, invoice 2001: 3000.00 owed, 125 days late
Wingtip, invoice 106: 1200.00 owed, 78 days late
Wingtip, invoice 2002: 1500.00 owed, 43 days late
Contoso, invoice 107: 2000.00 owed, 3 days late
Adatum, invoice 2003: 5000.00 owed, 3 days late
```

It prints nothing when nobody is late, so cron sends no mail that week. Add the `PATH` line from the [nightly import](#import-everything-each-night) before you schedule it:

```text
0 9 * * 1 $HOME/bin/overdue.sh
```

`receivables` gives what is still owed after part payments. `list --overdue` is simpler, but its total is the whole invoice.

## Send your books to another program

Use this when your accountant has Quicken, or when you want to ask a question in SQL. The export doesn't change your journal, so you can make a new one at any time.

QIF, for Quicken, Banktivity, Moneydance or GnuCash:

```sh
ledgeline export --qif ~/exports/qif --force -j ~/books/main.journal
```

It writes one file for each currency, then lists [what QIF couldn't hold](../exports/qif.md).

CSV, with one row for each posting, into SQLite:

```sh
ledgeline export --csv - -j ~/books/main.journal > books.csv
sqlite3 -box :memory: '.import --csv books.csv postings' "
  select description, count(distinct txnidx) as times, round(sum(amount), 2) as total
  from postings
  where account like 'expenses:%' and commodity = '\$'
  group by description order by sum(amount) desc limit 5"
```

```text
╭──────────────────────────────────┬───────┬─────────╮
│           description            │ times │  total  │
╞══════════════════════════════════╪═══════╪═════════╡
│ Oakview Properties | rent        │    23 │ 42150.0 │
│ vehicle depreciation FY2025      │     1 │  4000.0 │
│ vehicle depreciation FY2026      │     1 │  3500.0 │
│ City Power & Light | electricity │    24 │ 2834.06 │
│ Acme Corp | September salary     │     2 │  2810.0 │
╰──────────────────────────────────┴───────┴─────────╯
```

SQLite adds these as ordinary floating-point numbers, which is fine for a question like this one. Take totals you will report from hledger or Ledgeline.

## Check reports in CI

If your reports and journals are in git, CI can run every report on each push. A journal that no longer parses, or a report with a mistake in a block, then fails the push that caused it.

```sh
ledgeline-reporter check --run .
```

It runs every report in the folder, writes nothing, and exits 1 if a block doesn't run. A block that runs and finds nothing still passes, such as one that names an account you have since renamed. The snapshot check below catches that.

For GitHub Actions, with Nix supplying Reporter and hledger:

```yaml
name: Reports
on: [push, pull_request]
jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: DeterminateSystems/determinate-nix-action@v3
      - run: >-
          nix shell --accept-flake-config github:zmre/ledgeline/stable
          --command ledgeline-reporter check --run .
```

Books hold private numbers. Use a private repository.

If your reports keep [snapshots](../reporter/snapshots.md), a second command says whether any report's results have changed since its snapshot:

```sh
ledgeline-reporter embed --check reports/*.md
```

```text
reports/spending.md: stale (report)
```

> [!NOTE]
> `embed --check` compares the snapshots with what the report shows today. A report over fixed dates (`-b 2026-01-01 -e 2027-01-01`) goes stale only when the books change. One over "the last 12 months" can go stale overnight with no change at all. Use `--check` for the first kind. For the second, have a scheduled job run `ledgeline-reporter embed reports/*.md` and commit the result.

Set [`aging-match`](../reporter/settings.md#ledgelinetoml) in `ledgeline.toml` if your reports use `aging` or `balances`. CI doesn't have your own settings.

## Log a habit from the shell

This makes logging an entry one short command. Put these in `~/.zshrc` or `~/.bashrc`:

```sh
alias meditated='ledgeline-reporter log meditate done --journal ~/life/habits.journal'
reading() { ledgeline-reporter log read "$@" --journal ~/life/habits.journal; }
```

```sh
meditated
reading 25m
reading 45m --date yesterday --note "On the train"
```

```text
habits:read → habits.timedot (its file: tag)
2026-12-26
    habits:read                      45m  ; On the train
```

The entry goes where the Metrics tab would put it, and an open Reporter window shows it within a second. Each run adds another entry, so running `meditated` twice counts twice. `ledgeline-reporter trackers` lists the names you can log to. See [Trackers and entries](../reporter/trackers.md) for setting one up.

Anything that can run a command can do the same, such as a Stream Deck button or a Raycast script. [Tracking time](../time/tracking.md#driving-it-from-raycast-alfred-or-a-stream-deck) shows this for the Invoicer's timer.

## Turn a repository into a journal

With a repository's history in a journal, hledger can say how many lines the project gained this month and who added them. A Reporter page can show that beside the project's revenue.

```sh
cd ~/src/site
ledgeline-repo-journal sync --file ~/journals/site.journal --no-github --no-crates
hledger -f ~/journals/site.journal bal -M commits loc:added
```

```text
Balance changes in 2026-11-01..2026-12-31:

                               ||              Nov       Dec 
===============================++============================
 github:sam:site:commits       ||         2 commit  1 commit 
 github:sam:site:loc:added:md  ||           3 line         0 
 github:sam:site:loc:added:css ||           1 line         0 
-------------------------------++----------------------------
                               || 2 commit, 4 line  1 commit 
```

The first run takes in the whole history. Later ones add what is new, so it can go in the nightly script. Drop the two `--no-` options to add issues, pull requests, stars and downloads. GitHub keeps traffic for only 14 days and downloads only as a running total, so your history of those starts with the first run. See [ledgeline-repo-journal](tools.md#ledgeline-repo-journal).

## Get ready to close the month

Closing a month takes the same four steps each time. This script runs them in order.

```sh
#!/bin/sh
# month-end.sh BOOKS DATE, such as: month-end.sh ~/books/books.journal 2026-11-30
set -e
hledger -f "$1" check                                  # the journal balances
ledgeline-invoicer -f "$1" reconcile                   # paid invoices are marked paid
ledgeline-invoicer -f "$1" recognize --through "$2"    # deferred revenue and prepaid costs are posted
ledgeline-invoicer -f "$1" receivables --aging         # what is still owed
```

`set -e` stops the script at the first step that fails. `reconcile` and `recognize` write to your files, so try them with `--dry-run` first. What they do is in [Booking](../invoicer/booking.md) and [Revenue and expense recognition](../journal/accrual-recognition.md).

When the numbers are right, [close the books through that date](../accounting/reconciliation-and-closing.md) so that nothing changes them by accident.
