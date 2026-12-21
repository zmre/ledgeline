---
title: Report commands
description: "The hledger commands and flags a Ledgeline Reporter block may use, and Reporter's own commands: aging, customer and vendor balances, the statement of cash flows, the general ledger, trial balance, insights, subscriptions, holdings, gains and unbilled time."
order: 30
tags: [reporter]
---

# Report commands

The first word of a block's source is its command. It is either an hledger command from the list below or one of Reporter's own. Anything else is refused with "not supported in reports", and the block says why. [Security](security.md) explains the reasons.

## hledger commands

| Command | Short | What you get |
| --- | --- | --- |
| `balance` | `bal` | Account balances or changes, with or without periods. `--budget` adds goals. |
| `register` | `reg` | Postings with a running total. Charts draw the running total by date. |
| `aregister` | `areg` | One account's transactions and running balance. |
| `print` | | Whole transactions. Charts sum the amounts by date. |
| `balancesheet` | `bs` | Assets and liabilities. |
| `balancesheetequity` | `bse` | The same, with equity. |
| `incomestatement` | `is` | Revenues and expenses. |
| `cashflow` | `cf` | Changes in cash accounts. |

Query terms work as in hledger: account names and patterns, `desc:`, `payee:`, `tag:`, `amt:`, `cur:`, `date:`, `not:` and the rest. A query term may not start with `-` or `@`, may not hold control characters, and may be at most 300 characters long.

### Computed without hledger

Reporter computes some hledger commands itself, giving hledger's answer, so they work where hledger can't run. On a computer it still runs hledger for everything else, and whenever its own reading of the books stops with an error, so you see hledger's message. Its answers are checked against hledger's for the same commands over hundreds of test journals.

| Command | Computed by Reporter | Still needs hledger |
| --- | --- | --- |
| `print` | Queries, periods, `-C`/`-P`/`-U`/`-R`, `-B`, `-V`, `-X`, `--value`, `--auto`, `--forecast`, `--alias`, `--pivot` on fields and tags, `--invert`, several journals, timedot and timeclock files | `--infer-costs`, `--infer-equity`, `--lots`, `--date2`, `--pivot` on `amt`, `comm` or `cost`, the `expr:`, `any:`, `all:`, `find:` (`::`), `change:` and `balance:` queries, and journals that include a CSV file |
| `balance` | With or without an interval (`-D`, `-W`, `-M`, `-Q`, `-Y`), periods, queries (including `type:`, `cur:` and `amt:`), `-C`/`-P`/`-U`/`-R`, `-B`, `-V`, `-X`, `--value`, list and tree (`-l`, `-t`), `--depth` and `depth:`, `--drop`, `-H`, `--cumulative`, `--change`, `-T`, `-A`, `-N`, `-E`, `--declared`, `-S`, `-%`, `--invert`, `--count`, `--transpose`, `--summary-only`, `--budget` and `--budget=DESCPAT`, `--auto`, `--forecast`, `--alias`, `--pivot` on fields and tags, `--date2`, several journals, timedot and timeclock files | `--valuechange`, `--gain`, `--infer-costs`, `--infer-equity`, `--lots`, `-r`, `--pivot` on `amt`, `cost` or the `type` tag, a `date2:` query, the `expr:`, `any:`, `all:`, `find:` (`::`), `change:` and `balance:` queries, journals that include a CSV file, and with `--budget`: `--pivot`, or a `~` rule with an `every 2nd monday`-style or several-weekday period, a posting date or a balance assertion |
| `register` | With or without an interval (`-D`, `-W`, `-M`, `-Q`, `-Y`), periods, queries (including `type:`, `cur:` and `amt:`), `-C`/`-P`/`-U`/`-R`, `-B`, `-V`, `-X`, `--value`, `--depth` and `depth:`, `--drop`, `-H`, `--cumulative`, `-A`, `-E`, `-r`, `--invert`, `--auto`, `--forecast`, `--alias`, `--pivot` on fields and tags, `--date2`, several journals, timedot and timeclock files | `--infer-costs`, `--infer-equity`, `--lots`, `--pivot` on `amt`, `cost` or the `type` tag, a `date2:` query, the `expr:`, `any:`, `all:`, `find:` (`::`), `change:` and `balance:` queries, and journals that include a CSV file |
| `aregister` | The account and a query after it (including `type:`, `cur:` and `amt:`), periods, `-C`/`-P`/`-U`/`-R`, `-B`, `-V`, `-X`, `--value`, `-H`, `--cumulative`, `-A`, `-E`, `--invert`, `--auto`, `--forecast`, `--alias`, `--pivot` on fields and tags, `--date2` without a period, several journals, timedot and timeclock files | `--infer-costs`, `--infer-equity`, `--lots`, `--date2` with a period, `--pivot` on `amt`, `cost` or the `type` tag, the `status:` and `real:` queries, a `date2:` query, the `expr:`, `any:`, `all:`, `find:` (`::`), `change:` and `balance:` queries, and journals that include a CSV file |
| `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow` | Each section as `balance` computes it: intervals, periods, queries (including `type:`, `cur:` and `amt:`), `-C`/`-P`/`-U`/`-R`, `-B`, `-V`, `-X`, `--value`, list and tree (`-l`, `-t`), `--depth` and `depth:`, `--drop`, `-H`, `--cumulative`, `--change`, `-T`, `-A`, `-N`, `-E`, `--declared`, `-S`, `-%`, `--count`, `--summary-only`, `--auto`, `--forecast`, `--alias`, `--pivot` on fields and tags, `--date2`, several journals, timedot and timeclock files. Also the sections, their signs, the net row, the title, and `balancesheetequity`'s retained earnings | `--valuechange`, `--gain`, `--infer-costs`, `--infer-equity`, `--lots`, `--pivot` on `amt`, `cost` or the `type` tag, `--pivot` with `balancesheetequity`, `balancesheetequity` with `-V`, `-X` or `--value` other than `then`, a `tag:` query with `balancesheetequity` when `equity` or `equity:retained earnings` declares tags, a `date2:` query, the `expr:`, `any:`, `all:`, `find:` (`::`), `change:` and `balance:` queries, and journals that include a CSV file |
| Every other hledger command | | All of it, for now |

In every command, `--value=cost,COMM` and `-B` with `--value=transacted` still need hledger.

Where hledger can't run, a block that needs it says what it needs.

### Flags

| Group | Flags |
| --- | --- |
| Period and interval | `-p/--period`, `-b/--begin`, `-e/--end`, `-D`, `-W`, `-M`, `-Q`, `-Y`, `--today` |
| What to compute | `-H/--historical`, `--cumulative`, `--change`, `--valuechange`, `--gain`, `--budget[=DESC]`, `--count`, `--sum` |
| Valuation and cost | `-B/--cost`, `-V/--market`, `-X/--exchange`, `--value`, `--infer-costs`, `--infer-equity` |
| Layout | `-l/--flat`, `-t/--tree`, `--depth` (or `-NUM`), `--drop`, `-S/--sort-amount`, `-%/--percent`, `--invert`, `-T/--row-total`, `-A/--average`, `-N/--no-total`, `-E/--empty`, `--transpose`, `--summary-only`, `--declared` |
| Grouping and data | `--pivot`, `--alias`, `--auto`, `--forecast[=PERIOD]`, `-r/--related`, `--lots` |
| Status and dates | `-C/--cleared`, `-U/--unmarked`, `-P/--pending`, `-R/--real`, `--date2` |

Some flags apply only to some commands, as in hledger. `--budget` and `--transpose` are for `balance`, and `register` doesn't take `-T` or `--count`, for example. Reporter refuses a flag the command doesn't take before running hledger, and says so.

A few spellings differ from what hledger lets you get away with:

- Write long flags in full. hledger accepts `--forec` for `--forecast`; Reporter refuses it and names the full flag.
- `--budget` and `--forecast` take a value only after `=`: `--budget=weekly`. In `--budget food`, `food` is a query term, in hledger and here.
- A flag that takes a value can't be followed by another flag. Write `--period=-M`, not `-p -M`.
- Short flags combine as in hledger: `-MH`, `-MTA`, `-b2026-10`.

### Flags you can't use

Reporter chooses the journal, the output format and the config, so these are refused with a reason: `-f/--file`, `--rules`, `-o/--output-file`, `--view`, `--conf`, `-n/--no-conf`, `-O/--output-format`, `--pager`, `--color`, `--debug`, `-w/--width`, `--chart`, `--layout`, `--write-lang`, `--test`, `--base-url`, and the help flags (`-h`, `--help`, `--man`, `--info`, `--version` and the like).

## Commands Reporter computes

These cover reports hledger can't produce, mostly ones that need open items: which invoices are still unpaid, and since when. Reporter computes them from the journal itself, without hledger. A block using one shows "computed by Reporter" where an hledger block offers its command line to copy.

| Command | Gives | Like QuickBooks' |
| --- | --- | --- |
| `aging receivable` | Who owes you, by customer, in age buckets | A/R aging summary |
| `aging receivable --detail` | Each open invoice, by bucket | A/R aging detail, open invoices |
| `aging payable` | What you owe, by vendor, in age buckets | A/P aging summary, unpaid bills |
| `balances receivable` | Each customer's open balance | Customer balance summary |
| `balances payable` | Each vendor's open balance | Vendor balance summary |
| `statement cashflow` | Operating, investing and financing cash flows | Statement of cash flows |
| `ledger [ACCOUNTS]` | Each account's postings with a running balance | General ledger, transaction detail by account |
| `trial-balance` | Every account's debit or credit balance | Trial balance |
| `insights` | Ledgeline's Insights metrics, previous against current | Business snapshot |
| `saas` | Startup metrics by month | |
| `subscriptions` | Recurring charges by payee, with typical amount and next date | |
| `holdings` | Securities with basis, value and gains | |
| `gains` | Realized and unrealized gains by security | Realized and unrealized gains |
| `unbilled time` | Billable hours not yet invoiced, by customer | Unbilled time |

### Options

- `aging` and `balances` take `--by customer` or `--by vendor` (default: customer for receivables, vendor for payables) and `--detail`.
- `aging` takes `--buckets 30,60,90`, the bucket edges in days, increasing. That's also the default.
- Query terms, the status flags (`-C`, `-U`, `-P`, `-R`) and `--pivot` filter and group `aging`, `balances`, `ledger` and `trial-balance`.
- `-b`, `-e`, `-p` and `--today` set the window for every command. Only `statement cashflow` takes an interval such as `-M`.
- Anything else is refused, with the reason.

```text
aging receivable --buckets 30,60,90,120

Bar
  stacked
```

### How open items are matched

Aging and balances work out which payment settled which invoice. By default (`aging-match = "invoice-tag"`):

1. a payment's valid `match:` link to an invoice, as Ledgeline Invoicer writes it;
2. else the payment's own `invoice:` tag naming the invoice number (for payables, `bill:` first, then `invoice:`);
3. else first in, first out, per account, commodity and party.

The party is the `customer:` or `vendor:` tag on the posting or the transaction, else the payee. Set `aging-match = "fifo"` in `ledgeline.toml` to ignore links and numbers and match first in, first out. See [Settings](settings.md).

A few rules follow QuickBooks:

- Overpaying a named invoice leaves the extra as that customer's credit. It isn't applied to the next invoice.
- Unapplied credits show as negative amounts in Current, never as past due.
- Payables show as positive amounts owed.
- A payment dated before its invoice, such as a deposit, settles it on the invoice's date.
- Query terms choose which items show. Matching always sees the whole book, so a payment still settles its invoice when the filter leaves the payment out.
- Postings the open-item engine can't itemise, such as several commodities in one posting, costs or virtual postings, show as one "(not itemised)" item. Aging therefore always adds up to the accounts' balance.

### Trial balance

`trial-balance` shows every account at cost, so debits always equal credits, even in books that buy securities. With `-b`, balance-sheet accounts show their full balance, revenue and expenses show the window only, and earlier profit is one "Retained earnings (before DATE)" row. Without `-b` it matches `hledger bal -B -e`.

## Reports hledger already covers

Most of QuickBooks' report list is plain hledger. A few starting points:

| Report | Source |
| --- | --- |
| Profit and loss by month | `is -M` |
| P&L as % of income | `is -%` |
| P&L by customer or class | `is --pivot customer` |
| Balance sheet, quarterly comparison | `bs -Q` |
| Budget against actuals | `bal expenses -M --budget` |
| Sales by customer | `bal revenue --pivot customer` |
| Expenses by vendor | `bal expenses --pivot payee` |
| Deposit detail | `reg assets:bank amt:>0` |
| 1099 contractor summary | `bal expenses tag:1099 --pivot payee` |
| Sales tax liability | `bal liabilities:sales-tax -M` |

The [sample reports](gallery.md) include most of these, ready to copy.
