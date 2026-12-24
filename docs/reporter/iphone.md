---
title: Reporter on iPhone and iPad
description: "Ledgeline Reporter on iPhone and iPad: dashboards that fill the screen, the log sheet, quick actions on the app's icon, links that open the log, locking your books, and what the app leaves to a computer."
order: 155
tags: [reporter]
---

# Reporter on iPhone and iPad

Reporter for iPhone and iPad opens the same folder of journals and reports as the desktop app, and reads and writes the files where they are. Add a folder with **+**: iCloud Drive, On My iPhone, or any other place the Files app shows. The list of books is shared with Ledgeline for iOS. iOS asks once per app for access to a folder.

To look around first, open **Sample reports**. Each open writes a fresh copy, dated to today.

The app isn't in the App Store yet. [The iOS app](../development/ios.md) explains how to build it from a checkout.

## Dashboards fill the screen

A report shown as a dashboard or as slides fills the screen, with no bars and no buttons. Tap an empty part of the page to bring them back. They hide again after a few seconds, or when you tap once more. Documents and the Metrics tab keep the bar.

The **☰** menu goes to Reports, Metrics and Settings, and holds what the desktop app's bars do for the open report: show it as a document, a dashboard or slides, edit it, add a block, and export it as PDF or Excel to the share sheet.

While a dashboard fills the screen and the device is charging, the screen stays on, so a phone or an iPad on a stand can show one all day. **Keep Screen On** in the menu turns this on or off until you close the books.

Reporter opens the books and the report you had open last. A report updates when its files change, and at midnight.

## Logging

Tap **+**, or **Log…** in the menu. The sheet opens with the keyboard up:

- Your [favourites](trackers.md#quick-log) are buttons. A check is logged by the tap. Any other tracker gets an input that suits it: a number, hours and minutes, a start and an end, or a row of scores. A level starts from its last reading.
- Or type a quick log line, such as `3.1 run ; easy` or `$5 coffee`. The sheet shows what it will write before you tap **Log**.
- **Day** logs to an earlier day.
- **Full Entry…** under **⋯** opens the [full entry](trackers.md#full-entry) form, for several postings or a template.

After you log something, **Undo** stays on screen for a few seconds.

## From the Home Screen

Touch and hold Reporter's icon to log, to log one of your first two favourites, or to open the last dashboard.

These links do the same from a shortcut or another app. A link only opens the sheet or a page. It never writes an entry.

| Link                                                    | What it opens                                 |
| ------------------------------------------------------- | --------------------------------------------- |
| `ledgeline-reporter-app://log`                          | The log sheet                                 |
| `ledgeline-reporter-app://log?account=body:weight`      | The log sheet, on that favourite              |
| `ledgeline-reporter-app://log?slot=1`                   | The log sheet, on the favourite in that slot  |
| `ledgeline-reporter-app://open?report=reports/daily.md` | That report                                   |
| `ledgeline-reporter-app://metrics`                      | The Metrics tab                               |

They use the books on screen, or else the books you opened last.

## Locking your books

Books ask for Face ID, Touch ID or your passcode when you open them, unless you turn that off: touch and hold them in the list. Logging asks too. To log without it, turn on **Log Without Unlocking** in the same menu. The log sheet then opens at once, shows no past values, and the books behind it stay covered.

The icon's menu shows no tracker or report names for books that lock.

## What a computer still does

iOS apps can't run other programs, so there is no hledger on the phone. Reporter [computes most reports itself](commands.md#computed-without-hledger), with hledger's answers. A block it can't compute says so in its place. Bank sync, external editors and the [command line](cli.md) are on the desktop only.
