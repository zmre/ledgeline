---
title: Importing from an API (fetcher)
description: "Import records from a REST API (Stripe, Mercury, Ramp, BILL, GitHub and others) with ledgeline-fetcher: .largs recipes, their paired .rules files, keychain logins, the bundled recipes, dedup, and how the assistant can write a recipe for you."
order: 17
tags: [imports, fetcher, largs, api, rules]
---

# Importing from an API (fetcher)

Some services have no CSV download worth using, but they do have an API: Stripe, Mercury, Ramp, BILL, GitHub and many more. `ledgeline-fetcher` calls such an API and turns the records it sends back into a CSV. An hledger rules file then turns that CSV into journal entries, exactly as it would for a statement you downloaded.

Two files make one import:

- A **recipe**, `x.largs`, says which API call to make, how to page through the answer, where the records are, and which columns to write. It holds no secrets and no bookkeeping.
- A **rules file**, `x.rules` beside it, is an ordinary hledger CSV rules file. It picks the accounts, the date each entry takes, the signs, and what to skip.

The fetcher is built into Ledgeline, and it is also a command-line program for use with hledger on its own.

## Using a fetcher in Ledgeline

1. Put the recipe and its rules file in your books folder. Start from a [bundled recipe](#bundled-recipes) when one fits, or [ask the assistant](#asking-the-assistant-to-write-one) to write them.
2. Store the API's login in your keychain (see [Logins](#logins)).
3. In **Imports → Accounts**, choose **Add a fetcher**, then pick the recipe, its rules file, and the journal the entries go to.

**Sync now** (and automatic sync, if it's on) runs every fetcher after your linked bank accounts. Each run fetches what is new since the last import, reads it through the rules file and writes the new entries, the same way [New transactions](new-transactions.md) does. A fetcher whose login is missing shows **needs login** with the command that adds it.

### Allowing a fetcher on each device

A fetcher in shared books contacts whatever hosts its recipe names, and the recipe came with the books, from whoever added it. So each device asks before it runs a fetcher it didn't set up. The row reads "Added on another device — contacts api.example.com", naming the hosts the recipe would reach, and **Run now** waits. **Allow on this device** lets **Sync now** and automatic sync run it here. Until then, automatic sync skips it without a message, and **Sync now** leaves it out without calling the run a failure.

The approval covers the recipe as it was when you allowed it: the `.largs` file, every file it includes with `@`, its `--body` files and a local `--spec`. If any of them changes, for example after a `git pull` or another person's edit, the fetcher asks again and names the hosts the new version contacts. If the recipe changed after the notice appeared, **Allow on this device** refuses and the row shows the new version. A fetcher you add, or point at a different recipe, on this device is allowed as you save it.

Approvals are saved in this device's `ui-prefs.toml` (`syncApproved`, per ledger), never in the shared `ledgeline.toml`. Watched folders only read files in your books, so they need no approval.

Ledgeline runs the recipe itself. It never runs a rules file's `source | ledgeline-fetcher …` line, or any other `source … |` command, because that would let a file run arbitrary programs. The bundled rules files start with that line for use with hledger on its own; delete it from the copy you use in Ledgeline.

## The .largs format

A recipe follows hledger's args-file rules:

- one argument per line, written `--flag=value`;
- lines starting with `#` are comments, and blank lines are ignored;
- no quotes, ever (inside a `.largs` file, quoting is neither needed nor allowed);
- `@other.largs` on its own line includes another recipe file, so several recipes can share one (`@stripe.largs`). Relative paths resolve against the file that names them.

Placeholders are written `${...}`:

- `${since}` and `${until}` are the date range being fetched, with an optional format: `${since:%Y-%m-%d}`, `${since:unix}`, `${since:unix_ms}` or `${since:iso}`.
- `${NAME}` is a value set with `--var=NAME=VALUE`. A later `--var` of the same name wins, so a recipe can set defaults that a caller overrides.
- In detail calls, `--id` and `--group`, record fields can be used too: `${sha}`, `${repository.name}`.

A short recipe, for an invented API:

```
# Payouts, one row each.
--url=https://api.example.test/v1/payouts
--auth=example
--param=created_after=${since:unix}
--paginate=cursor:data[-1].id:starting_after:has_more
--records=data
--date=arrival_date
--id=id
--columns=date,id,amt=minor(amount, currency),cur=upper(currency),memo=tag(description)
```

### The main flags

| Flag | What it does |
| --- | --- |
| `--url=URL` or `--op=ID` with `--spec=PATH\|URL` | The list call: a URL, or an operation in an OpenAPI document. |
| `--param=NAME=VALUE`, `--header=Name: value`, `--body=@file.json`, `--method=M` | The request. Parameters go in the query (or fill a spec's path parameters). |
| `--auth=PROFILE` | The keychain login to use. A recipe names a profile; it never holds a secret. |
| `--paginate=KIND` | `none`, `link-header`, `next-url:PATH`, `cursor:PATH:PARAM[:MORE]`, `page:PARAM[:START]` or `offset:PARAM`. |
| `--rate=N/PERIOD` | Request pacing, such as `30/min` or `200/10s`. |
| `--records=PATH` | Where the records are in the response, such as `data` or `items`. |
| `--date=PATH`, `--tz=ZONE` | The record's date, converted to `local` (the default), `utc` or an offset. |
| `--id=PATH` | A stable id column, also used to drop repeats. |
| `--since=WHEN`, `--until=WHEN` | The range: `latest` (the default), `all` or a date; `today` (the default), `yesterday` or `-Nd`. |
| `--lookback=Nd`, `--epoch=DATE` | Start this many days before the last import (in Ledgeline, only with [`dedup uid`](#duplicates)); where `all` starts. |
| `--window=Nd`, `--cap=N`, `--total=PATH`, `--newest-first` | For APIs that limit how many results one query returns, or that list newest first. |
| `--detail-url=URL` or `--detail-op=ID` | One more call per record. Its response is under `detail.`, and is cached. |
| `--explode=LIST`, `--group=PATH`, `--slots=LIST:KEY:N` | One row per list element (an invoice's lines), joined back by the rules file's merge ladder. |
| `--columns=LIST` | The CSV header and where each column comes from. |
| `--var=NAME=VALUE` | A value for `${NAME}`. |

The crate's README lists every flag with the details.

### Columns and their functions

`--columns` is a comma-separated list of `name=source`, or just `name` when the field has that name. The CSV header always comes from this list, never from the data, because hledger's `fields` line is positional. The source can be a path (`commit.committer.date`, `labels[].name` for each element's name), a template over vars (`repo=${repo}`), or a function:

| Function | Result |
| --- | --- |
| `minor(PATH, PLACES)` or `minor(PATH, CURRENCY_PATH)` | An integer amount in cents (minor units) as a decimal. Add `stripe` as a third argument for Stripe's own currency list. |
| `upper(ARG)`, `lower(ARG)` | Change case: Stripe's `usd` becomes the commodity `USD`. |
| `date(PATH)` | A timestamp's calendar date in `--tz`. |
| `day(PATH)` | The `YYYY-MM-DD` a value starts with, as written. |
| `tag(ARG)` | A text made safe as an hledger tag value. |
| `replace(ARG, FROM, TO)` | Replace text. The bundled recipes turn `;` into `,`, since `;` would end an hledger description. |
| `join(ARG, SEP)` | Join a list's items. |
| `first_line(PATH)`, `ext(PATH)`, `sub(A, B)`, `trailers(PATH, KEY)` | First line of a text, a file's extension, a difference, commit-message trailers. |

A function argument may be double-quoted to keep commas and spaces: `join(tag(labels[].name), ", label:")`.

## Logins

An API's credential is kept in the OS keychain as a **profile**, bound to one host. A recipe that uses a profile may only contact that host, so a hostile recipe can't send your data elsewhere. The secret is read from a hidden prompt, or from stdin, never from the command line. Add a profile in a terminal:

```sh
ledgeline-fetcher auth add stripe --kind bearer --host api.stripe.com
ledgeline-fetcher auth add github --kind command --host api.github.com --command 'gh auth token'
ledgeline-fetcher auth add ramp --kind client-credentials --host api.ramp.com \
  --client-id YOUR_CLIENT_ID --token-url https://api.ramp.com/developer/v1/token \
  --scope 'transactions:read bills:read'
ledgeline-fetcher auth list
ledgeline-fetcher auth remove stripe
```

The kinds are `bearer`, `header` (with `--header-name`), `basic` (with `--username`), `command` (runs a program that prints the token) and `client-credentials` (OAuth). Use read-only keys where the service offers them, such as a Stripe restricted key with Read on just what the recipes read.

## Bundled recipes

The Ledgeline repository has these in [`crates/ledgeline-sync/recipes/`](https://github.com/zmre/ledgeline/tree/main/crates/ledgeline-sync/recipes), each a `.largs` with its `.rules`. Copy the pair (and any shared file it includes) into your books folder and edit the rules file's account names. Only `ramp-transactions` has been run against the real service; the others are written from each API's public documentation, so compare a first run with the service's own export.

| Recipe | What it imports |
| --- | --- |
| `stripe-invoices`, `stripe-payments`, `stripe-payouts` (share `stripe.largs`) | Stripe by invoice, payment and payout: accrual, with customers and products. |
| `stripe-balance` | Every Stripe balance transaction (charges, refunds, fees, disputes, payouts), revenue booked when the money arrives. Use this one or the three above, never both. |
| `mercury-transactions` | Mercury bank transactions from every account the token can see. |
| `ramp-transactions` | Ramp card transactions. |
| `ramp-bills`, `ramp-bill-payments` | Ramp bill pay: bills as accounts payable, then their payments. |
| `bill-bills` | BILL accounts-payable bills. |
| `trinet-payruns` | A starting point for TriNet payroll; its columns still need the real field names. |
| `github-commits`, `github-repo-opened`, `github-repo-events`, `github-repo-stars`, `github-repo-forks`, `github-repo-views`, `github-repo-clones` (share `github.largs`, `github-repo.largs`) | GitHub activity as counted, unbalanced virtual postings, for project metrics. |

## Rules files for a fetcher

The rules file is ordinary hledger CSV rules, with a few things that matter more here:

- **The CSV carries only API data. The rules make every bookkeeping decision.** Account names, which date an entry takes, signs, what to skip, accrual or cash basis: all of it belongs in the rules file. `--var` only shapes the request (whose commits, which repository), never the bookkeeping.
- **Write every posting's amount and commodity out.** Give each `accountN` its own `amountN` with a commodity (`amount1 %amt %cur`), and leave nothing for hledger to fill in. Ledgeline's import screen only offers rules files that do.
- **Guard optional postings.** A posting whose column is sometimes empty goes inside `if %fee .` (the column has any text), so empty rows don't get an empty posting.
- **Match the `fields` line to `--columns`**, in the same order, and start with `skip 1` for the header row.
- **No `source … |` line** when the file is used in Ledgeline (see [above](#using-a-fetcher-in-ledgeline)).

### Duplicates

Rows imported before are dropped, exactly as with `hledger import` in a terminal:

- **By date**, always: hledger's `.latest` file remembers the newest date imported for that rules file, and `--since=latest` starts the next fetch from it.
- **By id**, with `dedup uid %id` in the rules file: hledger remembers each row's id and skips one it has seen, whatever its date. The hledger that Ledgeline bundles reads this line; hledger 2.0 releases don't yet, which is why the bundled rules files have it commented out.

A row the service adds late, dated before the newest one you have, is imported only **by id**. In Ledgeline, a fetch starts where the last one ended, and reaches back by the recipe's `--lookback` only when the rules file has a `dedup uid` line. By date, a late row fetched again would make hledger import a row it already has a second time. The date check also can't go past a row dated in the future, such as a scheduled payment: the source stops until that date, and says so. A new source that starts out with `dedup uid` has neither problem.

When a fetcher's rules go by date and have the line commented out, as the bundled ones do, its row in Imports → Accounts offers to turn it on. **Go by id** removes the comment mark from that one line in your rules file, and the rows you already have stay known. Nothing changes unless you press it. Leave it if you also import with a released hledger 2.0, which refuses the whole rules file once the line is on. To stop the offer, delete the commented-out line.

Two things to check after changing a source that has run before. Rows dated before the newest one you have that were missed before the change stay missed, so add them by hand. And if another device did the earlier syncs, or the last one was over 30 days ago, look for a repeated or missing row on the last date you had imported.

On the command line, `--since=latest` reads hledger's progress for `x.rules` beside `x.largs` (`.latest.x.rules`). The fetcher reads those files but never writes them; `hledger import` does.

## Using it from a terminal

The same recipe works with hledger alone, through the rules file's source line:

```
source | ledgeline-fetcher @stripe-payouts.largs
```

```sh
hledger -f stripe-payouts.rules print            # preview
hledger import --dry-run stripe-payouts.rules
hledger import stripe-payouts.rules
ledgeline-fetcher columns @stripe-payouts.largs  # which fields a recipe could use, with samples
```

On a command line, single-quote a flag that has a `${...}` placeholder so the shell leaves it alone.

## Asking the assistant to write one

If the [assistant](../assistant/index.md) is set up with permission to propose changes, it can write a new recipe and its rules file for you: "Set up an import of my Stripe payouts", or "Write a fetcher recipe for this API" with the API's documentation attached. It reads this page and the bundled recipes, then shows a proposal with each new file in full.

Nothing is written until you approve it, and **Undo** removes the files again while they still hold what was written. Before showing the proposal, Ledgeline checks it:

- the files are new `.largs` or `.rules` files inside the books folder; it never overwrites a file;
- the recipe loads, without calling the API;
- hledger reads the rules file, and on a few sample rows, every posting gets an amount and a commodity;
- the rules file has no `source … |`, `archive` or `include` line.

After you approve, add the login the recipe names, then **Add a fetcher** in Imports → Accounts.

## Personal data

Only the columns a recipe lists are written to the CSV, but whatever they hold is written: names, emails, descriptions. Fields named like secrets or account numbers (`token`, `password`, `account_number` and so on) are only written when a column names them. If your books folder is in git, treat the CSV and hledger's `.latest` and `.seen` files as you would the journal. Detail responses are cached in the OS cache folder, never beside your books. When Ledgeline fetches for books in a protected file, they are cached inside that file instead.
