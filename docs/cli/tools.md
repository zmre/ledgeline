---
title: Helper programs
description: "The three programs without a window: ledgeline-fetcher for REST APIs, ledgeline-apple-email-import for Apple receipts, and ledgeline-repo-journal for a git repository's history."
order: 20
tags: [imports]
---

# Helper programs

These three have no window. Each one makes a plain file that hledger reads, so they work with or without Ledgeline. [Getting them](index.md#getting-them) says how to install each one.

## ledgeline-fetcher

Some services have an API but no useful download. The fetcher calls the API, as a recipe file describes, and prints the records as CSV. A rules file turns that CSV into journal entries. Recipes for Stripe, Mercury, Ramp, BILL and GitHub come with it.

Use the command when you import with hledger itself. In Ledgeline, add the recipe on **Imports → Accounts** instead, and `ledgeline sync now` runs it with everything else.

A recipe has one option on each line. This one is for an invented API:

```text
# payouts.largs
--url=https://api.example.test/v1/payouts
--records=data
--date=arrival_date
--id=id
--columns=date,id,amt=minor(amount, currency),cur=upper(currency),memo=tag(description)
```

```sh
ledgeline-fetcher @payouts.largs --since=2026-01-01
```

```text
date,id,amt,cur,memo
2026-03-03,po_1,1250.00,USD,Payout
```

| Command                                             | Does                                                                                          |
|-----------------------------------------------------|-----------------------------------------------------------------------------------------------|
| `ledgeline-fetcher @RECIPE.largs [FLAGS]`           | Fetch, and print the CSV. Flags after the recipe win over the ones in it.                     |
| `ledgeline-fetcher columns @RECIPE.largs`           | List the fields the API sends, with a sample of each, to help you write `--columns`.          |
| `ledgeline-fetcher auth add NAME --kind K --host H` | Save a login in the system keychain. It asks for the secret, or reads it from standard input. |
| `ledgeline-fetcher auth list`, `auth remove NAME`   | List the saved logins, or remove one.                                                         |

It exits 1 on any error and then prints no CSV, so hledger never imports part of a result. Warnings go to standard error.

A CI job has no keychain. For a login called `github`, set `LEDGELINE_FETCHER_TOKEN_GITHUB` to the token and `LEDGELINE_FETCHER_HOST_GITHUB` to the one host it may be sent to, such as `api.github.com`. The token is ignored without the host.

[Importing from an API](../imports/fetcher.md) explains recipes, logins and rules files. The [README](https://github.com/zmre/ledgeline/tree/main/crates/ledgeline-sync#readme) lists every flag.

## ledgeline-apple-email-import

A card statement says `APPLE.COM/BILL` and an amount. Apple's receipt email says what you bought. This tool reads those emails and writes CSV with one row for each item, its share of the tax included.

Save some receipts from your mail app as `.eml` files, then:

```sh
ledgeline-apple-email-import parse ~/receipts -o apple.csv
hledger -f main.journal import apple.csv --rules apple-receipts.csv.rules
```

The rules file is [in the repository](https://github.com/zmre/ledgeline/blob/main/crates/ledgeline-apple-email-import/examples/apple-receipts.csv.rules). Copy it and change its account names. With it, an item becomes:

```journal
2026-09-03 (MZZ0000014) Apple News+ | Apple News+  ; document:900000000014, category:Apple Service, apple-account:sam@example.com, subscription:monthly, renews:2026-10-03
    expenses:services:apple                       $2.99
    assets:clearing:apple                        $-2.99  ; order:MZZ0000014
```

Send the card's Apple charges to `assets:clearing:apple` too, and what is left there is a charge with no receipt, or a receipt with no charge yet.

| Command                | Does                                                                                                               |
|------------------------|--------------------------------------------------------------------------------------------------------------------|
| `parse FILE…`          | Read `.eml` files, folders of them, or mbox files.                                                                 |
| `fetch --account NAME` | Read them from a mailbox over IMAP, the last 90 days unless you give `--since DATE`. It never changes the mailbox. |
| `auth set NAME`        | Save that mailbox's password in the system keychain. It asks for the password.                                     |

Both `parse` and `fetch` print the CSV unless `-o FILE` names a file. They check that each receipt's items add up to its total. If one doesn't, nothing is written and the command exits 2. `--allow-partial` writes the others anyway, and `--rejects DIR` saves the ones it couldn't read.

`fetch` needs an accounts file, `apple-email-import.toml`. The [README](https://github.com/zmre/ledgeline/tree/main/crates/ledgeline-apple-email-import#readme) shows one, with steps for Gmail, Proton Mail and Apple's Mail.

Ledgeline reads these receipts itself, from a [dropped file](../imports/new-transactions.md#apple-receipt-emails) or a [watched folder](../imports/watched-files.md#apple-receipts). Use the command to fetch them from a mailbox, or to import with hledger alone.

## ledgeline-repo-journal

This tool writes a git repository's history as an hledger journal. Each commit is an entry, with the lines it added and removed for each file type. From GitHub it adds issues, pull requests, stars, releases and downloads. Then you can ask hledger, Ledgeline or Reporter about a project as you ask about money.

Run it in a clone of the repository:

```sh
ledgeline-repo-journal sync --file ~/journals/site.journal
```

Each run reads the journal back and appends only what is new:

```journal
2026-11-09 Sam-Rivera | Add a stylesheet  ; hash:50b175b4135a45b18e518075f9b687e7383d8719, user:Sam-Rivera
    (github:sam:site:commits)        1 commit
    (github:sam:site:loc:added:css)  1 line
    (github:sam:site:loc:total:css)  1 line
```

These are counts, not money, and the accounts have no type. A journal of your own can include the file without changing its balance sheet or income statement.

| Command      | Does                                                                                                                        |
|--------------|-----------------------------------------------------------------------------------------------------------------------------|
| `sync`       | Write one repository's history. `--file` is required.                                                                       |
| `user LOGIN` | Write one person's year across every repository they worked in. `--root` is required: the journal that includes the others. |

`sync` reads commits from the default branch on `origin`. These options are the ones you are most likely to want:

| Option              | Does                                                                |
|---------------------|---------------------------------------------------------------------|
| `--dry-run`         | Print what would be added, and write nothing.                       |
| `--no-github`       | Commits only. Nothing is asked of GitHub.                           |
| `--no-crates`       | Don't look up crates.io downloads, which it does for Rust projects. |
| `--fetch`           | Run `git fetch` first.                                              |
| `--ref REF`         | Read this branch instead.                                           |
| `--repo OWNER/NAME` | The name to file it under, when `origin` isn't on GitHub.           |

GitHub data comes through the [GitHub CLI](https://cli.github.com), so run `gh auth login` once first, or pass `--no-github`. Reporter has a [sample report over such a journal](../reporter/gallery.md). The [README](https://github.com/zmre/ledgeline/tree/main/crates/ledgeline-repo-journal#readme) explains the accounts and has more queries.
