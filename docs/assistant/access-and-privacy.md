---
title: Access and privacy
description: "The assistant's Help, Read and Propose access levels, the tools each one gives it, the limits on what it can reach, and what leaves your machine with a local or a hosted model."
order: 20
tags: []
---

# Access and privacy

This page covers the assistant's three access levels, the tools each one allows, and what Ledgeline sends to the model.

## What the assistant may do

Each profile has an access level. Each level includes the one before it.

| Level   | What the model sees and does                                                                                             | Default for     |
| ------- | ------------------------------------------------------------------------------------------------------------------------ | --------------- |
| Help    | Answers questions about Ledgeline and hledger. Sees the manuals, your question and any files you attach, not your books. | Hosted profiles |
| Read    | Also reads your books to answer: transactions, payees, amounts and account names.                                        |                 |
| Propose | Also reads the books' files as written, and proposes changes to your books. Nothing is written until you approve it.     | Local profiles  |

Ledgeline enforces the level itself. The model is only told about the tools its level allows, and a call to any other tool is refused, so a model can't gain access by asking for it.

At Help, the model is told nothing about your books, not even your account names. From Read up, it also gets a short summary of them: the main journal's file name, how many transactions there are and over which dates, the commodities, and the top-level accounts. The summary has no amounts and no payees.

Raising a hosted profile above Help shows a warning first. It names the service and says that the transactions, payees, amounts and account names the assistant reads to answer you are sent to it, under its own data retention policy. You confirm with **Allow read access**.

Raising a hosted profile to Propose shows a second, stronger warning: a third party's model would choose edits to your books, and it reads whatever it needs to write them. You can **Allow proposals**, or **Use Read instead**. Every change still waits for your approval either way, but for changes a model on your own machine or network is the safer choice.

> [!WARNING]
> Writing `access = "read"` or `access = "propose"` into a hosted profile in `ui-prefs.toml` by hand skips these warnings. The file is yours, so Ledgeline takes it as your decision.

## What it can reach

The model never runs anything on your computer. There is no shell, no general file access and no network access. Everything it does goes through a fixed set of tools built into Ledgeline, each with the same checks as the rest of the app.

At Help:

- search the hledger manual and this manual, and read a section;
- show the built-in help for an hledger command (`hledger balance --help`, say);
- check that the figures it read from an invoice or receipt [you attached](index.md#attachments) add up and appear in the file.

At Read, also:

- read Ledgeline's own reports (see [Reading Ledgeline reports](results.md#reading-ledgeline-reports));
- add up accounts or payees, in total or per month, quarter or year (`totals`). This asks for `hledger balance`, so the numbers are hledger's own on every device (see [hledger reports without hledger](results.md#hledger-reports-without-hledger));
- find individual transactions by account, description or payee, dates, amount or tag, newest, oldest or largest first (`transactions`);
- list the chart of accounts with each account's type;
- run one of a fixed list of read-only hledger reports, for what the tools above don't cover: `balance`, `register`, `aregister`, `print`, `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow`, `accounts`, `payees`, `descriptions`, `tags`, `commodities`, `prices`, `stats`, `activity`, `check` and `roi` (Ledgeline computes some of these itself; see [hledger reports without hledger](results.md#hledger-reports-without-hledger));
- build tables from those results and show them as tables or charts (see [Tables and charts](results.md#tables-and-charts)).

The assistant tries these roughly in that order: Ledgeline's reports first, then `totals` and `transactions`, and a raw hledger report only when nothing else fits.

`totals` and `transactions` take account names loosely. "groceries" finds `expenses:food:groceries`, and "food" finds `expenses:food` and everything under it. A type such as expenses, income or assets picks every account of that type, going by the `type:` you declared (or, if you didn't, the account's name, as hledger does). Each answer starts with a line saying which accounts matched, how many transactions there were and their total, so you can check it read the question the way you meant. Dates are a period such as `2026`, `2026-03`, `2026q1`, `lastmonth` or `thisyear`, or a from and to date. As in hledger, the to date isn't included.

At Propose, also:

- list the files in your books folder: journals, rules files, CSVs, `ledgeline.toml` and the like, with their sizes and which journals the books include;
- read lines from one of those files;
- search those files with a regular expression;
- propose a change, and revise a proposal you sent back (see [Proposed changes](proposals.md)).

Reading the files themselves is for making changes, so it comes with Propose. At Read, answers come from the tools above, which read the books the way Ledgeline does.

These limits keep the tools contained:

- Only files below the main journal's folder can be listed, read or searched. These tools won't follow symbolic links, even [ones the rest of Ledgeline follows](../index.md#files-outside-the-journals-folder), or enter dot-folders. A path it didn't list is refused, so `../` and absolute paths go nowhere. Transactions from a linked journal file still reach the model through the report tools, like any other transaction.
- The model never writes an hledger command line. It fills in a request (which report, which query, which period), and Ledgeline builds the command from that. A query term can't start with `-`, so the model can't add options of its own.
- What the tools return has your folder paths taken out. The model sees `2025.journal`, not the full path to it.
- Ledgeline's reports come from a fixed list too. The model names a report and fills in its options, each checked before the report runs.
- When the assistant writes a shell script for you, it shows the script and doesn't run it. Scripts use only the `hledger` and `ledgeline` commands, and run outside Ledgeline's protections when you run them.

The help tools search the hledger manual built into your own `hledger` program, and the pages of this manual, which are built into Ledgeline. Nothing is fetched from the internet. Without hledger, only this manual is searched. Help answers draw on the hledger manual, Ledgeline's own pages and the [Accounting basics](../accounting/index.md) guide, so general bookkeeping questions get answered offline too; the assistant never fetches web pages.

## Privacy

- **Conversations are kept in memory only.** Nothing is saved, and a conversation is gone when you quit, start a **New chat**, or change the assistant's settings. Saving or deleting a profile ends every open conversation, and a lowered access level or `enabled = false` takes effect with the next message.
- **What leaves your machine** with a hosted profile: your messages and the files you attach, the manual sections the assistant reads, and, at Read and above, the book summary and whatever the tools return. The "Sent to" lines in the chat show exactly what each tool returned. With a local profile, all of it stays on your machine or your network.
- **Nothing else is sent.** There are no conversation titles from a second model and no telemetry. (Ledgeline's only other network use is what you turn on yourself, such as the [update check](../settings/updates.md).) Settings' **Check** and the model suggestions don't contact the hosted service kinds at all; they ask only servers whose address you gave, and nothing is saved by asking.
- **File contents are data, not instructions.** File text the assistant reads or searches, and the text of files you attach, is marked as untrusted, and the assistant is told never to follow instructions found in it. A model can still be fooled, which is why it can't reach the network or write anything without your approval.
- **Undo history** holds copies of the file contents it needs, in the config folder (see [Undo](proposals.md#undo)).
- **Saved reports** hold the requests that make them, including account names and queries, in the config folder (see [Saved reports](results.md#saved-reports)). They don't hold the results.
- **Books in a [protected file](../protecting-your-books.md)** keep both inside that file instead, in its `.ledgeline-private` folder, so they are locked with the books. What was kept before you protected them stays in the config folder. [Erase leftover copies](../settings/settings-files.md#leftover-copies) removes the undo history. It keeps saved reports: delete old ones from the [Saved reports](results.md#saved-reports) list while unprotected books are open.
