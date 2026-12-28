---
title: Apple Health
description: "Steps, sleep, workouts, heart rate and other Apple Health data in your books with Reporter on iPhone and iPad: setting it up, the CSV and rules it writes, how today stays current, which device writes, what is stored where, and turning it off."
order: 157
tags: [reporter, health, csv]
---

# Apple Health

Reporter on [iPhone and iPad](iphone.md) can write your daily figures from Apple Health into your books. They become trackers with goals and streaks, and you can chart them like anything else you log. Today counts too, and moves as the day goes on.

It's off until you set it up. Until then Reporter never touches Health, and iOS never asks about it.

## Setting it up

Open your books, then go to **Settings → Apple Health…**. Nothing is written until you tap **Turn On**.

1. **Tick what you want.** Steps, exercise minutes, active energy, workouts, sleep and resting heart rate start ticked.
2. **Pick the first day and the units.** Units can't be changed later, because miles and kilometers would end up in one total.
3. **Set daily goals** for steps and exercise, or leave them empty.
4. **Choose the method**, the folder, and the journal that includes it. The sheet lists the files it will create and the line it will add.

iOS then asks for access, only to what you ticked. If you tick something else later, iOS asks for that one. iOS 27 also asks how much data to share. **Past 30 Days** works, but then your books start there. Choose **All Recorded Data** to go back to your first day.

iOS doesn't tell an app when you refuse. If Health returns nothing at all, Reporter writes nothing and says so. If one kind has no data, its row says "Nothing found". Check access in the Health app: tap your picture, then **Apps → Reporter**.

One iPhone or iPad writes to one set of books. The sample can't be used, because it's written anew each time it opens.

## What you get

A `health` folder in your books:

```
health/
  health.journal          accounts, trackers and goals; includes the CSV files
  health-2026.csv         one row per figure per day, one file per year
  health-2026.csv.rules   one line: include health.rules
  health.rules            how a row becomes an entry
  health.md               a dashboard
```

One line is added to your journal, `include health/health.journal`. The journal, the rules and the dashboard are yours to edit. Reporter only rewrites the CSV files, and when you tick something new it adds the missing accounts to `health.journal`.

The dashboard has today's steps, your average sleep, the days in a row you exercised, the last seven days of steps, your nights by stage, workout minutes a week and your resting heart rate. Any of its blocks can be a [widget](iphone.md#widgets).

### Accounts and units

| Data                                              | Account                                                                | Kind                      |
| ------------------------------------------------- | ---------------------------------------------------------------------- | ------------------------- |
| Steps, flights, distance                          | `health:steps`, `health:flights`, `health:distance`                    | Added up                  |
| Exercise and daylight, in minutes                 | `health:exercise`, `health:daylight`                                   | Added up                  |
| Active and resting energy, in kcal                | `health:active_energy`, `health:resting_energy`                        | Added up                  |
| Sleep, in hours                                   | `health:sleep:core`, `:deep`, `:rem`, `:unspecified`                   | Added up                  |
| Time awake at night, and how often                | `health:awake`, `health:wakeups`                                       | Added up                  |
| Workouts                                          | `health:workout:running:time`, `:energy`, `:distance`                  | Added up                  |
| A workout's heart rate                            | `health:workout:running:hr_avg`, `:hr_max`                             | A reading                 |
| Heart rate and other readings                     | `health:resting_hr`, `health:heart_rate`, `health:hrv`, `health:vo2max`, … | A reading, the day's average |

Entries have one side only, `(health:steps)  8421 steps`, so they never touch a balance sheet. A reading replaces the one before it (`= 56 bpm`), so a balance shows the latest one rather than a sum.

- A night counts for the day you wake up. A gap of more than three hours starts another night or a nap, and naps add to the day.
- When the iPhone and the Watch both saw something, it counts once.
- Workouts and sleep stages have no cards of their own in Metrics. Remove `track: none` from an account in `health.journal`, or give it another kind, to change that. See [Trackers](trackers.md#trackers-are-account-tags).

Some reports to try:

```sh
hledger -f main.journal bal health:steps -D -b "last week"
hledger -f main.journal bal health:exercise -D --budget
hledger -f main.journal bal health:workout -M --depth 3
```

## Two methods

**Include the CSV** is the default. The books read the file itself each time, so today's row counts and changes through the day, and nothing has to be imported. The entries are read-only in Ledgeline. hledger 2 reads such books as well. hledger 1 can't open them. See [Included CSV data](../hledger-2.md#included-csv-data).

**Import settled days** turns the rows into ordinary entries. Setup adds a [watched source](../imports/watched-files.md) to `ledgeline.toml`, and Ledgeline's sync on your computer imports each day once. An imported day isn't corrected later, so Reporter holds back the last two, when a Watch may still deliver something. Today doesn't count in reports, although the Tracker widget still shows it.

The two are never used together, because every day would count twice. For the same reason, setup refuses to include days for which the books already have entries in those accounts.

## Keeping today current

| When                                  | How soon                                                                     |
| ------------------------------------- | ---------------------------------------------------------------------------- |
| You open Reporter                     | At once                                                                      |
| Health has something new              | iOS wakes Reporter in the background: for steps, once an hour at most        |
| The **Tracker** and **Trackers** widgets | They read today's total from Health themselves, as often as iOS lets them |
| The **Update Health Data** action in Shortcuts | When you run it, for example from an automation when a workout ends |

- **Updates in the background need Background App Refresh** for Reporter, in iOS Settings → General. Without it, the books are updated when you open the app.
- **A locked phone can't read Health.** iOS encrypts it. Widgets keep the last value they read, and everything catches up once you unlock.
- A Watch has to send its data to the iPhone first.
- An iPad has Health data only when it syncs through iCloud, so let the iPhone write if you can.
- Graph and Dashboard widgets change when Reporter writes the file.
- Each update rewrites the last two weeks, or more when Reporter hasn't run for longer or Health was off. Older days stay as they are, even if you limit how far back Reporter can see. **Read Again** in Settings → Apple Health replaces every day since the start.

Your other devices see new figures when your cloud folder delivers the CSV.

## Which device writes

Only one does, so that two never write the same file. It's named in `ledgeline.toml`. On another iPhone or iPad, Settings → Apple Health says which device writes, and **Write from This Device Instead…** takes over. The first one stops at its next update.

The settings are in the `[health]` part of [`ledgeline.toml`](../settings/settings-files.md#health), beside your journal.

## What is stored where

Health keeps its data encrypted, and apps have to ask. **Once Reporter has written it into your books, it's plain text in your books folder.** Anyone who can read the folder can read it. It goes where the folder goes: iCloud Drive or another cloud, your backups, and git if the books are in a repository. Add `health/*.csv` to `.gitignore` to keep the figures out of a repository, but note that an `include` that matches no file is an error in hledger wherever the files are missing.

| Where                               | What                                                                          |
| ----------------------------------- | ----------------------------------------------------------------------------- |
| Your books folder                   | The CSV files, rules, accounts and dashboard, and the choices in `ledgeline.toml` |
| Reporter's own storage on the device | Which books it writes to, when it last did, the latest day of each kind, and today's totals |
| The storage Reporter shares with its widgets | Today's totals, for books allowed in widgets                         |

Reporter only reads Health and never writes to it. It sends nothing to anyone. If you use the [assistant](../assistant/index.md), it can read these accounts as it can the rest of your books.

## Turning it off

- **Turn Off on This Device** stops the reading. The files stay.
- **Remove from These Books…** also takes the files, the `include` line and the settings out of the books, with any changes you made to them. Imported days stay in your journal.

Apple Health itself isn't touched by either.
