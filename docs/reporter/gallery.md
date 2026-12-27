---
title: Sample reports
description: "A walk through Ledgeline Reporter's sample folders and its report gallery: opening a sample, what the groups cover, and copying a gallery report into your own folder."
order: 140
tags: [reporter]
---

# Sample reports

Reporter comes with sample folders: invented books with reports already written for them. They're the quickest way to see what reports can do, and the reports are meant to be copied.

The folders are:

- **A household and its side business:** a design studio's invoices, bills, sales tax and hours, the household's spending and net worth, and a standup deck.
- **Health:** runs, lifting and weight.
- **Habits:** daily habits in a timedot file, with streaks and a calendar.
- **A GitHub repository:** commits, issues, pull requests, stars and lines of code.
- **Nutrition:** meals in grams of protein, carbohydrate and fat, converted to calories.
- **Reading:** finished books by format and author, toward a yearly goal.

## Opening a sample

**Open sample…** opens one of the sample folders as if it were yours. The numbers are invented and dated relative to today, so streaks and "this month" have something to show. Open a sample to try the app without touching your own books.

Once a sample is open, try a few things:

1. Press <kbd>b</kbd> to browse its reports, or <kbd>/</kbd> to search them.
2. In a report, press <kbd>j</kbd> and <kbd>k</kbd> to move between blocks, then <kbd>f</kbd> to expand one and <kbd>s</kbd> to see the entries behind it.
3. Press <kbd>e</kbd> on a block to see its source and display in the editor. Change the period and watch the preview.
4. Press <kbd>v</kbd> to see the report as a dashboard, a document and slides.
5. Switch to Metrics (<kbd>g</kbd> <kbd>m</kbd>) and log an entry with <kbd>q</kbd>. The reports that use it update as soon as it's written.

## What the gallery covers

The reports fall into groups:

- **Business overview:** profit and loss by month, as a percentage of income and by customer; the balance sheet; the statement of cash flows; budget against actuals; a business snapshot dashboard.
- **Who owes you** and **What you owe:** aging summaries and detail, open invoices and unpaid bills, customer and vendor balances, a 1099 contractor summary.
- **Sales and expenses:** sales by customer, expenses by vendor, deposit detail, sales tax.
- **For your accountant:** trial balance, general ledger, the journal, transaction detail by account.
- **Personal finance:** net worth, spending by category, top payees, subscriptions.
- **Health and habits:** runs, weight, and habit streaks and calendars from a timedot file.
- **Repository statistics:** commits, issues and pull requests from a git history turned into a journal.
- **Time:** hours by project, and unbilled time.
- **Slides:** a weekly stand-up deck.

Each report is ordinary blocks over ordinary hledger queries, so reading one is a good way to learn the [block format](blocks.md).

## Copying a report into your folder

In your own folder, **New report** (<kbd>⌘N</kbd>) lists the gallery beside the presets. Pick a report and Reporter copies it into your folder, points its `journal:` at your books, and opens it in the editor.

A copied report asks your books the same questions the sample asked its own. Where your accounts are named differently, edit the block's source: press <kbd>e</kbd> and pick your accounts in the Data tab. Reports built on tags, such as aging by `customer:` or spending by `--pivot payee`, need those tags in your journal.
