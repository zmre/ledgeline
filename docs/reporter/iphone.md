---
title: Reporter on iPhone and iPad
description: "Ledgeline Reporter on iPhone and iPad: dashboards that fill the screen, the log sheet, quick actions on the app's icon, widgets, Siri and Shortcuts, Apple Health, links that open the log, locking your books, and what the app leaves to a computer."
order: 155
tags: [reporter]
---

# Reporter on iPhone and iPad

Reporter for iPhone and iPad opens the same folder of journals and reports as the desktop app, and reads and writes the files where they are. Add a folder with **+**: iCloud Drive, On My iPhone, or any other place the Files app shows. The list of books is shared with Ledgeline for iOS. iOS asks once per app for access to a folder.

To look around first, open **Sample reports**. Each open writes a fresh copy, dated to today.

The app isn't in the App Store yet. [Mobile apps](../mobile/index.md#building-and-installing) explains how to build and install it.

## Dashboards fill the screen

A report shown as a dashboard or as slides fills the screen, with no bars and no buttons. Tap an empty part of the page to bring them back. They hide again after a few seconds, or when you tap once more. Documents and the Metrics tab keep the bar.

The **☰** menu goes to Reports, Metrics and Settings, and holds what the desktop app's bars do for the open report: show it as a document, a dashboard or slides, edit it, add a block, and export it as PDF or Excel to the share sheet.

While a dashboard fills the screen and the device is charging, the screen stays on, so a phone or an iPad on a stand can show one all day. **Keep Screen On** in the menu turns this on or off until you close the books.

Reporter opens the books and the report you had open last, or Metrics if there is no report to reopen. A report updates when its files change, and at midnight.

## Logging

Tap **+**, or **Log…** in the menu. The sheet opens with the keyboard up:

- Your [favourites](trackers.md#quick-log) are buttons. A check is logged by the tap; one already done that day opens first, and **Log** adds another. Any other tracker gets an input that suits it: a number, hours and minutes, a start and an end, or a row of scores. A level starts from its last reading.
- Or type a quick log line, such as `3.1 run ; easy` or `$5 coffee`. The sheet shows what it will write before you tap **Log**. If your folder has several journals and the line fits more than one, it asks [which journal](trackers.md#several-journals).
- **Day** logs to an earlier day.
- **Full Entry…** under **⋯** opens the [full entry](trackers.md#full-entry) form, for several postings or a template.

After you log something, **Undo** stays on screen for a few seconds.

## From the Home Screen

Touch and hold Reporter's icon to log, to log one of your first two favourites, or to open the last dashboard.

These links do the same from a shortcut or another app. A link only opens the sheet or a page. It never writes an entry.

| Link                                                                  | What it opens                                |
| --------------------------------------------------------------------- | -------------------------------------------- |
| `ledgeline-reporter-app://log`                                        | The log sheet                                |
| `ledgeline-reporter-app://log?account=body:weight`                    | The log sheet, on that tracker               |
| `ledgeline-reporter-app://log?account=admin&journal=business.journal` | The log sheet, on that journal's tracker     |
| `ledgeline-reporter-app://log?slot=1`                                 | The log sheet, on the favourite in that slot |
| `ledgeline-reporter-app://open?report=reports/daily.md`               | That report                                  |
| `ledgeline-reporter-app://metrics`                                    | The Metrics tab                              |

They use the books on screen, or else the books you opened last.

## Widgets

Add them as any other widget: touch and hold the Home Screen, tap **Edit**, then **Add Widget**, and find Reporter. Touch and hold a widget to choose what it shows.

| Widget        | Sizes                                                   | What it shows                                                      |
| ------------- | ------------------------------------------------------- | ------------------------------------------------------------------ |
| **Graph**     | Small, medium, large                                    | One block of a dashboard: a number, bars, lines, goals, a streak or a calendar |
| **Dashboard** | Large, and extra large on iPad                          | The first graphs of a dashboard                                    |
| **Tracker**   | Small, and the Lock Screen's circle, rectangle and line | Today's value, your goal and your streak                           |
| **Trackers**  | Medium, large                                           | A row for each tracker you choose, or for your favourites          |

The small ones also work in StandBy. Tables, pies and template blocks can't be shown in a widget, so they aren't offered. A tap on a graph opens its dashboard.

A check has a button to log it, and shows a checkmark once today is done. With a weekly goal it also says how far the week is, such as `2 of 5 this week`. On iOS 27 the tap logs it and the app stays closed. On iOS 26, and for every other tracker, the button opens the log sheet on that tracker.

**How current they are.** The app renews its widgets when you log, when it finds a change in your files, and when you leave it. Daily values start over at midnight without the app. iOS also lets it look for changes in the background now and then, but decides when. An entry you make on your Mac can take hours to show if you don't open the app. A widget whose numbers are from an earlier day says so.

**What they reveal.** Anyone who can see your phone can read a widget. Books that ask for Face ID stay out of widgets until you touch and hold them in the list and turn on **Allow in Widgets**. The same switch covers the names on the icon's menu, in Siri and in Shortcuts. Turning it off, or removing the books, deletes what the widgets had. This works from Ledgeline and Invoicer too, which share the list. There, a widget already on screen can take about an hour to go blank, and the names on the icon's menu stay until you next use Reporter. Books that don't ask for Face ID are allowed from the start, and have the same switch.

## Apple Health

Reporter can keep your steps, sleep, workouts and more in your books, for trackers, dashboards and widgets that count today. It's off until you set it up in **Settings → Apple Health…**. See [Apple Health](apple-health.md).

## Siri, Shortcuts and controls

- "Log in Reporter" opens the log sheet.
- "Log Run in Reporter" asks for the value and writes the entry. The app doesn't open. Use the tracker's own name. If two journals have a tracker of that name, say the journal's first: "Log Business Admin in Reporter".
- "Open Fitness in Reporter" opens that dashboard.

The same three are actions in the Shortcuts app: **Log in Reporter**, **Log a Value** and **Open Dashboard**. **Log a Value** can be part of an automation, for example when a workout ends. It needs an unlocked phone, and says so when it can't write. Books that ask for Face ID also need **Log Without Unlocking**.

With [Apple Health](apple-health.md) set up, **Update Health Data** reads it into your books.

The **Log** control opens the log sheet from Control Center, the Lock Screen or the Action button. Choose a tracker in its settings to open the sheet on that one.

## Locking your books

Books ask for Face ID, Touch ID or your passcode when you open them, unless you turn that off: touch and hold them in the list. Logging asks too. To log without it, turn on **Log Without Unlocking** in the same menu. The log sheet then opens at once, shows no past values, and the books behind it stay covered.

The icon's menu, widgets and Siri show nothing from books that lock, unless you turn on **Allow in Widgets**.

## What a computer still does

iOS apps can't run other programs, so there is no hledger on the phone. Reporter [computes most reports itself](commands.md#computed-without-hledger), with hledger's answers. A block it can't compute says so in its place. Bank sync, external editors and the [command line](cli.md) are on the desktop only.
