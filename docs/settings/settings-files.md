---
title: Settings files
description: "The TOML files Ledgeline keeps its own settings in: prefs.toml for the hledger path, ui-prefs.toml for your view settings and the assistant's profiles, ai-recipes.toml for the assistant's saved reports, and an optional ledgeline.toml you can put beside a journal to give that ledger its own. How they merge, where a change is saved, and what each key does."
order: 40
---

# Settings files

Ledgeline keeps its own settings in TOML files, and so does [Ledgeline Invoicer](../invoicer/settings.md). You can edit any of them by hand.

| File | Where | Written by | Holds |
| --- | --- | --- | --- |
| `prefs.toml` | Ledgeline's config folder | The hledger path field on the Imports screen | `hledgerPath`, the hledger program Ledgeline runs |
| `ui-prefs.toml` | Ledgeline's config folder | Ledgeline, as you use it, and you | Your view settings, for every ledger, and the [assistant's](../assistant/index.md) profiles under `[ai]` |
| `ai-recipes.toml` | Ledgeline's config folder | The assistant's **Save as report**, and you | The assistant's [saved reports](#saved-assistant-reports) |
| `apple-email-import.toml` | Ledgeline's config folder | You | The IMAP accounts `ledgeline-apple-email-import` reads Apple receipts from. Never a password: those are in the system keychain |
| `ledgeline.toml` | The folder of your main journal | You, or Ledgeline when you ask it to [keep a setting for one ledger](#keeping-a-setting-for-one-ledger), [link a bank account](../imports/bank-sync.md) or [close the books through a date](#books), or the invoicer when you [save its settings](#invoicer) | One ledger's own view settings, overriding `ui-prefs.toml`, its bank sync links, its `[books]` settings, the invoicer's `[invoicer]` settings and its `[ai]` choice of assistant profile |

View settings are the choices Ledgeline remembers as you work: the theme and interface scale, which journal columns show, which panels are open, the Review and Find Matches numbers, the benchmark lines on the Stocks chart, and the like.

Ledgeline Invoicer reads and writes the same `ui-prefs.toml` for the settings it shares with Ledgeline: the theme, the interface scale and the three invoice matching settings. It also keeps a few of its own there, which Ledgeline leaves alone, such as `sidebarLibraryOpen`, whether its sidebar's Library is open, and `timerButton`, whether its round timer button shows (on unless set to `false`).

On a Mac, `menuBarTimer` says whether the Invoicer starts [Ledgeline Timer](../time/menu-bar-timer.md) when it opens. With `on`, it starts the Timer unless the Timer is already running. With `off`, it doesn't. It's `ask` until you answer the tracker's **Keep the timer in the menu bar?** or set **Open it when the Invoicer starts** in the Invoicer's settings. `ask` doesn't start the Timer either. Opening the Timer by hand leaves an `on` or `off` as it is. The Timer keeps its own settings under `[timer]`, and shares `running-shows` under `[time]` with the Invoicer:

| Key                    | Default            | Means                                                                                       |
|------------------------|--------------------|---------------------------------------------------------------------------------------------|
| `[timer] books`        | none               | The main journal the Timer tracks, as an absolute path. Set to the Invoicer's books the first time the Invoicer opens the Timer |
| `[timer] hotkey`       | `"ctrl+alt+cmd+t"` | The key that opens the Timer's panel from any app                                           |
| `[timer] direct-keys`  | `false`            | Whether Control+Option+Command+1 … 9, 0 and . act without the panel                         |
| `[timer] toast`        | `true`             | Whether the Timer shows its confirmation for each start and stop                            |
| `[time] running-shows` | `"account"`        | What a running time counts: `account` (that account's time today), `day` (all of today's) or `session` (this stretch) |

```toml
menuBarTimer = "on"

[time]
running-shows = "account"

[timer]
books = "/Users/pat/books/books.journal"
direct-keys = true
```

`timerButton`, `menuBarTimer`, the `[timer]` keys and `[time] running-shows` belong to this computer, so they are only read from `ui-prefs.toml`. Books you share can't choose them for someone else. One of them in a books folder's `ledgeline.toml` is ignored, with a message saying so.

The list of recently opened journals stays in `recent.json`, in the same config folder.

## The config folder

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/ledgeline/` |
| Linux | `~/.config/ledgeline/`, or `$XDG_CONFIG_HOME/ledgeline/` if you set that variable |
| Windows | `%APPDATA%\ledgeline\` |
| Windows, portable zip | `data\config\`, in the folder you unzipped |

The portable zip uses its own folder because it ships with a `data` folder beside `ledgeline.exe`. Delete that folder and the portable copy uses `%APPDATA%` like the installed app. Ledgeline still reads your `hledger.conf` from your Windows profile in portable mode, because it belongs to hledger, not to Ledgeline.

Set `LEDGELINE_CONFIG_DIR` to use a different folder. It moves all of these files at once. The Invoicer passes it on to the [menu bar timer](../time/menu-bar-timer.md) it opens, with `LEDGELINE_DATA_DIR` if you set that too. A Timer that's already running keeps the folders it started with until you quit it.

## Which value wins

Ledgeline looks up each view setting on its own, in this order, and uses the first usable value it finds:

1. the `[ui]` table in `ledgeline.toml`, beside the journal you have open;
2. `ui-prefs.toml` in the config folder;
3. Ledgeline's built-in default.

Opening a different journal (File → Open, or Open Recent) loads that ledger's `ledgeline.toml`, if it has one.

## Where a change is saved

When you change a view setting in the app, Ledgeline saves only that key, and picks the file one key at a time:

- If the open ledger has a `ledgeline.toml` and its `[ui]` table already sets that key, the change is saved there.
- Otherwise it goes to `ui-prefs.toml`, and applies to every ledger that doesn't set the key itself.

So a `ledgeline.toml` only ever holds the keys someone put in it. Changing the theme, for example, saves it to `ui-prefs.toml`, even in a ledger that has a `ledgeline.toml`. Once `theme` is in that file's `[ui]` table, whether you added it by hand or [ticked "Use for this ledger only"](#keeping-a-setting-for-one-ledger), theme changes made in that ledger are saved there instead.

Ledgeline picks the file for the journal columns one column at a time. A change to the Status column is saved in `ledgeline.toml` only if its `[ui.columns]` table already has `status`. The other columns still go to `ui-prefs.toml`.

Opening the app and viewing your books writes nothing. Ledgeline creates `ui-prefs.toml` the first time you change a view setting. It creates `ledgeline.toml` only when you ask it to keep a setting for one ledger, link a bank account, or close the books through a date. Ledgeline Invoicer creates it only when you save its Settings page and confirm that it should.

## Keeping a setting for one ledger

The theme, the interface scale, the automatic price updates and the invoice matching settings can be kept for one ledger from inside the app, so you can tell your business books from your personal ones at a glance, or let only your real books fetch prices. Tick "Use for this ledger only" next to the setting:

- Ledgeline writes the setting's current value into the `[ui]` table of the open ledger's `ledgeline.toml`. If the ledger has no `ledgeline.toml` yet, Ledgeline creates it. This is the only time Ledgeline creates that file, and it only happens because you asked.
- From then on, changing that setting while this ledger is open saves it in `ledgeline.toml`. Other ledgers keep using `ui-prefs.toml`.
- Untick the box to go back to the shared value. Ledgeline removes the key from `[ui]`, along with any comment lines directly above it. The rest of the file stays, and Ledgeline never deletes the file, even if nothing is left in it.

Only `theme`, `uiScale`, `autoPrices`, `autoPricesWeeks`, `exchangeRates`, the five sync keys, `autoRecognize`, the four invoice matching keys, `autoSortJournal`, `importExplicitCosts`, `reconcileMarksCleared`, `journalRows`, `journalAmounts` and `journalAutoRunning` can be kept this way from the app. The Prices tab keeps `autoPrices` and `autoPricesWeeks` together. `exchangeRates` is already kept for each ledger, so its box on the Prices tab, "Keep in this ledger's `ledgeline.toml`", only moves the list into that file. The Sync tab keeps `autoSync`, `autoSyncEveryHours`, `syncSourceDir`, `syncKeepSourceDays` and `manualRemindDays` together. The Books tab keeps `autoRecognize`, and each of `receivableMatching`, `settlementLookbackDays`, `settlementLeadDays` and `settlementToleranceBps` on its own, with a box under each. The Journal tab has a box for each of `journalRows`, `journalAmounts`, `journalAutoRunning`, `autoSortJournal`, `importExplicitCosts` and `reconcileMarksCleared`. For any other key, add it to `ledgeline.toml` by hand.

Ledgeline Invoicer offers the same box, labelled "Use for these books only", for the theme, the text size, `receivableMatching`, `settlementLookbackDays` and `settlementLeadDays`. The two apps share this choice, so a key kept for a ledger in either app is kept for it in both.

Ledgeline won't write to a `ledgeline.toml` that is a symbolic link, is larger than 64 KiB, or isn't valid TOML. In that case the box can't be ticked, and a notice says why. The checkbox isn't offered when [view settings are kept in the browser](#keeping-view-settings-in-the-browser).

## `ui-prefs.toml`

The view settings for all your ledgers: the keys from [the table below](#the-keys) at the top level, with `[columns]` for the journal columns. Ledgeline edits the file in place as you change things. Your comments, the order of the keys, and keys it doesn't know are kept, so you can also edit it by hand:

```toml
# Ledgeline's view settings for every ledger. Ledgeline saves the keys you
# change here. A ledger's own ledgeline.toml overrides any key its [ui] table
# sets. Comments and keys Ledgeline does not know are kept. Docs: "Settings files".

hideZeroBalances = false
reviewMaxDays = 90           # a quarter is plenty
holdingsPieDimension = "assetClass"

[columns]
status = false
```

A symbolic link here is fine for reading, because dotfile managers often install config files that way. Ledgeline won't write through the link or replace it, though, because home-manager, for example, links the file into a read-only folder. With a linked `ui-prefs.toml`, a change you make in the app lasts until Ledgeline quits, and a notice says the file is managed outside Ledgeline. To keep the change, put it in your dotfiles.

If the file isn't valid TOML, is larger than 64 KiB, or isn't a regular file, Ledgeline ignores it and won't save over it. Fix or remove the file to start saving again.

### `[ai]`

The [assistant](../assistant/index.md)'s profiles live in `ui-prefs.toml` only, under `[ai]`. Settings → Assistant writes them, and you can write them by hand. Each profile is a table under `[ai.profiles]`, named by its id:

```toml
[ai]
default = "local"            # the profile to use; optional with only one profile

[ai.profiles.local]
name = "Qwen on this Mac"
kind = "openai-compatible"
url = "http://127.0.0.1:8080/v1"
model = "qwen3-30b"
access = "propose"

[ai.profiles.claude]
name = "Claude"
kind = "anthropic"
model = "claude-sonnet-5-5"
access = "help"
```

| Key | Allowed values |
| --- | --- |
| `default` | The id of the profile to use. Without it, the assistant uses the only profile when there is one, and is off when there are several, unless the open books pick one |
| `[ai.profiles.<id>]` | One profile. The id is 1 to 32 lowercase letters, digits and dashes, and can't start with a dash. At most 16 profiles |
| `name` | Required. What Settings and the chat call the profile, at most 80 bytes |
| `kind` | Required. `"openai-compatible"` (llama.cpp's `llama-server`, LM Studio, vLLM, Ollama's `/v1`), `"ollama"`, `"openai"`, `"anthropic"`, `"gemini"` or `"openrouter"` |
| `url` | Required for `openai-compatible` and `ollama`: the server's `http` or `https` address, with no user name, password, query or fragment. Leave it out for the other kinds, which always use the service's own address. An address that isn't on this machine or your network must be `https` |
| `model` | Required. The model's name on that server |
| `access` | `"help"`, `"read"` or `"propose"`. Default: `"propose"` for a server on this machine or your network, `"help"` for anything else. See [What the assistant may do](../assistant/access-and-privacy.md#what-the-assistant-may-do) |
| `max_tool_rounds` | A whole number from 0 to 50: how many rounds of lookups one answer may make. Default: 10, and Settings leaves the key out when it is 10. `0` turns tools off, so the assistant answers from the model's own knowledge, without the manuals or your books. See [Tool rounds](../assistant/index.md#tool-rounds) |
| `network` | `"local"` marks a server under a public host name as your own, so it is treated as local. It has no effect on an IP address or on the hosted service kinds |

API keys are never in this file. Ledgeline keeps them in your keychain. A profile that has a problem is skipped, and Settings → Assistant lists what was wrong with it. Saving a profile from Settings keeps your comments and the other keys, but it won't write through a symbolic link: with a linked `ui-prefs.toml`, add profiles in your dotfiles.

## `ledgeline.toml`

Give one ledger its own values by creating `ledgeline.toml` in the folder of its main journal. Put the keys under `[ui]`, with `[ui.columns]` for the columns:

```toml
# This ledger's own view settings. Ledgeline keeps saving changes to these
# keys here; everything else comes from ui-prefs.toml.

[ui]
# The business card settles slowly, so look further apart for transfers.
matchWindow = 21
insightsTab = "balances"
benchmarks = ["SPY", "QQQ"]

[ui.columns]
status = false   # nobody here uses ! and *
```

Every key you list there overrides `ui-prefs.toml` in this ledger, and changes you make to those keys in the app are saved back to this file. Ledgeline edits values in place and keeps your comments, the order of the keys, and keys it doesn't know. Besides `[ui]`, it reads and writes two more tables:

- `[sync]` holds [bank sync](../imports/bank-sync.md#where-things-are-kept) connections and account links. Linking an account writes there, and creates the file if the ledger has none.
- `[books]` holds the [revenue and expense recognition](../journal/accrual-recognition.md) settings and the [Problems](../journal/problems.md#everything-before-a-date) cutoff described below.

Ledgeline Invoicer adds a third, `[invoicer]`, described [below](#invoicer). Ledgeline also reads an `[ai]` table, described [below](#choosing-the-assistant-for-one-ledger), but never writes it. Ledgeline reserves the rest of the file for future per-ledger settings.

To stop overriding a key, delete its line. The ledger then follows `ui-prefs.toml` for it again.

### `[books]`

These settings describe the books themselves, so they only ever live in the ledger's `ledgeline.toml`. `ignore-problems-through` works on any ledger; the others are about [revenue and expense recognition](../journal/accrual-recognition.md):

```toml
[books]
# Turn the recognition helpers off (or on before any account is declared).
basis = "accrual"
# Where the schedules live, inside the journal's folder. Default: recognition.journal.
recognition-file = "books/recognition.journal"
# Entries on or before this date are never rewritten.
closed-through = "2026-09-30"
# Problems hides warnings and info on transactions on or before this date.
ignore-problems-through = "2025-12-31"
```

| Key | Allowed values | Written by |
| --- | --- | --- |
| `basis` | `"cash"` turns the [recognition helpers](../journal/accrual-recognition.md#when-the-helpers-appear) off; `"accrual"` turns them on. Absent, they follow the accounts. | You, by hand |
| `recognition-file` | A path inside the journal's folder. It can't be the main journal, the budget file or a file the journal includes. | You, by hand |
| `closed-through` | A date, `YYYY-MM-DD` | **Close books through…** in Settings → Books, which creates the file if needed. Or you, by hand. |
| `ignore-problems-through` | A date, `YYYY-MM-DD`. [Problems](../journal/problems.md#everything-before-a-date) hides every warning and info on a transaction dated on or before it. Separate from `closed-through`. | **Ignore problems through** in the Problems drawer, which creates the file if needed. Or you, by hand. |

Ledgeline checks each value the way it checks `[ui]`. It ignores a date that isn't one, a `basis` that isn't `cash` or `accrual`, or a path outside the folder, and a notice says why. None of these keys runs anything.

Settings → Books shows the closed-through date, **Close books through…** and **Reopen…**, and the recognition and invoice matching preferences listed under [The keys](#the-keys).

#### Leftover copies

While books in a [protected file](../protecting-your-books.md) are open, Ledgeline keeps what it writes about them inside that file. If you used the same books before you protected them, copies of parts of them may still be in Ledgeline's own folders on your Mac. **Erase leftover copies…** in Settings → Books removes them. The button is there while protected books are open.

Ledgeline can't tell which books a copy came from, so it erases them for all your unprotected books:

- the assistant's [undo history](../assistant/proposals.md#undo), so you can't undo older assistant changes;
- bank sync's list of recent results, and its [copies of downloaded files](../imports/bank-sync.md#where-the-downloaded-files-go);
- temporary files left by a crash, and invoice PDFs left by the `ledgeline-invoicer` command.

Your journals, settings and [saved reports](#saved-assistant-reports) stay, and so does everything inside a protected file. Copies in backups, such as Time Machine's, aren't touched.

### `[health]`

Ledgeline Reporter on iPhone and iPad writes this part when you set up [Apple Health](../reporter/apple-health.md), and removes it when you remove Health from the books. Change it in the app rather than by hand.

```toml
[health]
folder = "health"
journal = "main.journal"
data = ["steps", "exercise", "sleep"]
units = "us"
start = 2026-01-01
writer = "iPhone 4F6C"
feed = "include"
```

| Key | Value |
| --- | --- |
| `folder` | Where the CSV files are, inside the journal's folder |
| `journal` | The journal file that includes them |
| `data` | What is read from Health |
| `units` | `"us"` (miles, °F) or `"metric"` (kilometers, °C). Existing rows aren't converted, so don't change it |
| `start` | The first day read |
| `writer` | The one device that writes |
| `feed` | `"include"`: the books include the CSV files. `"import"`: Ledgeline's sync imports them through the `[[sync.source]]` called `health` |

### `[invoicer]`

[Ledgeline Invoicer](../invoicer/index.md) keeps its settings for these books under `[invoicer]`, with its word lists under `[invoicer.words]`. Ledgeline doesn't read them. [Invoicer settings](../invoicer/settings.md#in-the-settings-file) lists every key.

The invoicer writes this table only when you press Save on its Settings page:

- It writes only the keys you changed, and removes a key when you choose "Use the default", with the comment lines directly above it.
- It adds the `[invoicer]` table after the file's other tables when the file has none.
- When the ledger has no `ledgeline.toml`, Save asks before it creates one. The new file starts with a comment saying which app's settings it holds.
- It never writes a file that is a symbolic link, larger than 64 KiB, or not valid TOML, or one whose `[invoicer]` table has a problem. Its Settings page turns read-only and says why.

Your comments, the order of the keys, `[ui]`, `[books]`, `[sync]` and keys it doesn't know stay as they are.

### `[time]`

[Time tracking](../time/index.md) keeps the names and places of its files under `[time]`, with `[time.tags]` and `[time.words]` for tag names and the words it writes. Only you, or **Use existing…** in its setup, write there. [Time file settings](../time/formats.md#book-settings) lists the keys. Your own time choices, such as your name in the time files and what a running time counts, go under `[time]` in `ui-prefs.toml`.

### Choosing the assistant for one ledger

Under `[ai]`, a ledger can pick which of your [assistant](../assistant/index.md) profiles it uses, or turn the assistant off:

```toml
[ai]
profile = "local"   # the id of a profile in ui-prefs.toml
# enabled = false   # never offer the assistant for these books
```

`enabled = false` overrides everything else. Ledgeline ignores a `profile` that names no existing profile, and the books use the default. Ledgeline reads nothing else under `[ai]`, so this file can't add a profile, name a server or model, or set an access level. Ledgeline never writes this table; edit it by hand.

### Sharing the file with the ledger

If your books are in a git repository or a shared folder, `ledgeline.toml` goes wherever the journal goes. Since Ledgeline never writes keys you didn't put there, the file only changes when someone changes one of its own settings. That makes it reasonable to commit, so everyone who opens the ledger gets the same layout.

Ledgeline treats a file somebody else wrote as untrusted:

- It can only hold view settings, bank sync links, the books' own settings (`[books]` and `[invoicer]`) and a choice of assistant profile (`[ai]`). Ledgeline never reads the hledger path, a server address, an access token or the update-check keys from it. Bank sync keeps its access keys in your keychain, and the paths a link names must be inside the journal's folder. If one of those keys is there, Ledgeline ignores it with a message.
- Ledgeline checks every value. It clamps a number outside its range. It ignores a choice that isn't one of the allowed values, or a value of the wrong type, and that key falls back to `ui-prefs.toml` or the default. A change you make to that key in the app replaces the bad value.
- Ledgeline ignores unknown keys, and keeps them when it saves.
- Ledgeline ignores a file larger than 64 KiB, a file that isn't valid TOML, and a symbolic link. It won't save to any of them, so your changes go to `ui-prefs.toml` until you fix or remove the file.

When Ledgeline ignores something in either file, a notice in the bottom corner lists what it skipped and why.

## `prefs.toml`

The hledger path you enter on the Imports screen is saved here. Ledgeline checks the program before saving it: it has to be a runnable hledger that no other user can modify. Leave the field empty, or remove the key, to go back to finding hledger on its own.

```toml
# Ledgeline preferences. Setting the hledger path in the app writes `hledgerPath`
# here; you can also edit this file by hand. Comments and unknown keys are kept.
hledgerPath = "/opt/homebrew/bin/hledger"
```

A path you type into the file by hand isn't checked until Ledgeline runs it. If it doesn't work, Ledgeline tries the other places it looks for hledger.

## Saved assistant reports

The assistant's [saved reports](../assistant/results.md#saved-reports) live in `ai-recipes.toml`, in [the config folder](#the-config-folder), never in a books folder. Ledgeline makes the file the first time you save a report, readable only by your user account. It holds at most 200 reports, and saving one more asks you to delete one first. Each report is a `[[report]]` table:

```toml
[[report]]
id = "r20261127T101500-ab12cd34"
name = "Food by month"
ledger = "/Users/me/books/main.journal"
created = "2026-11-27T10:15:00-05:00"
title = "Food by month"
tool = "hledger"
arguments = { command = "balance", query = ["expenses:food"], period = "thisyear", interval = "monthly" }
transforms = [[{ op = "sort", column = "total", descending = true }]]
view = { kind = "bar", x = "account", y = ["total"] }
```

| Key | What it is |
| --- | --- |
| `id` | Made by Ledgeline. Leave it alone |
| `name` | What the Saved reports list calls it. Safe to edit, one line of at most 120 characters |
| `ledger` | The main journal of the books it was made on. Reports made on other books show an "Other books" badge |
| `created` | When it was saved |
| `title` | The title of the results tab a run opens. Safe to edit, like `name` |
| `tool` | Where the source table comes from: `totals`, `transactions`, `hledger` or `accounts` |
| `arguments` | That tool's request, as the assistant made it. A relative period such as `thisyear` stays relative |
| `transforms` | The steps applied to the table since, in order. Optional |
| `view` | `kind = "table"`, or a chart kind with its `x` column and `y` value columns |

Change `name` and `title` by hand if you like. Ledgeline keeps your comments and edits when it rewrites the file. Leave the other keys as Ledgeline wrote them.

Ledgeline treats the file as untrusted, since anything could have edited it. Before a report runs, Ledgeline checks it the same way it checks the assistant's own requests. It refuses an entry that has a key it doesn't know, uses any tool other than those four, has a step that doesn't parse, or has arguments the tool would refuse, such as an hledger command that isn't a read-only report. A refused entry stays in the list with the reason under it, and its **Run** button is off.

## The keys

| Key | Default | Allowed values |
| --- | --- | --- |
| `columns.date`, `columns.status`, `columns.description`, `columns.accounts`, `columns.amount` | `true` | `true` or `false`: whether the journal table shows that column |
| `insightsOpen` | `true` | Whether the panel above the journal is open |
| `insightsTab` | `"activity"` | `"activity"` or `"balances"` |
| `hideZeroBalances` | `true` | Balances tab: leave out accounts holding nothing |
| `flowsInOpen`, `flowsOutOpen` | `true` | The Money in and Money out panels |
| `netWorthChartOpen`, `cashFlowChartOpen` | `true` | The charts above the Net Worth and Cash Flow tables |
| `budgetGapsOpen` | `false` | The Budget tab's "not budgeted" section |
| `startupMoreOpen` | `false` | The "More metrics" list under the startup figures |
| `holdingsPieDimension` | `"holding"` | `"holding"`, `"assetClass"`, `"sector"`, `"industry"`, `"securityType"`, `"category"` or `"risk"` |
| `holdingsLookups` | `"ask"` | `"ask"`, `"on"` or `"off"`: whether the Holdings pie may send your tickers to Yahoo Finance to look up the classifications your tags leave open. `"ask"` means you haven't answered yet. `ui-prefs.toml` only. See [Asking before looking anything up](../holdings/allocation.md#asking-before-looking-anything-up) |
| `intradayQuotes` | `false` | The Holdings **Intraday values** box: fetch delayed quotes for every stock you hold on the 1 week and 1 month views. `ui-prefs.toml` only |
| `reportCommodities.bs`, `.is`, `.accounts`, `.nw`, `.cf`, `.insights`, `.subs`, `.budget`, `.projections`, `.holdings`, `.home` | not set: the books' main currency for `bs`, `is`, `accounts`, `cf` and `insights`, market value for `nw`, as recorded for the rest | The **Commodities** choice on each view that has one: the Balance Sheet, P&L, Accounts, Net Worth, Cash Flow, Insights and Subscriptions tabs, Budget, Projections, Holdings and the Home charts. Each is an inline table: `showIn`, the commodity to show amounts in (left out for as recorded; `""` is bare numbers), `atCost`, `true` or `false`, `asRecorded = true` where you picked As recorded and nothing else, and either `only` or `except`, a list of at most 64 commodities, where `""` is an amount with no commodity. `bs = { showIn = "₹", atCost = false, except = ["POINTS"] }` shows the Balance Sheet in ₹ without reward points. An entry with nothing in it, as older versions wrote for every view, counts as not set. A view is saved when you pick, and only that view. If `ui-prefs.toml` can't be written, the choice lasts until Ledgeline closes and the page says so. Saved per ledger, under `[ledgers."<path to main journal>".reportCommodities]`. A link's choice wins. See [Commodities and valuation](../reports/index.md#commodities-and-valuation) |
| `lastProjectionId` | none | The scenario file the Projections tab reopens, such as `"plans/series-a.journal"`. `""` means none. The path is relative to the journal's folder, so in `ui-prefs.toml` Ledgeline saves it per ledger, under `[ledgers."<path to main journal>"]`. If it is set at the top level, Ledgeline ignores it |
| `benchmarks` | `[]` | Ticker symbols such as `"SPY"`, at most 32 |
| `reviewRecentLimit` | `50` | 1 to 1000 |
| `reviewMaxDays` | `365` | 0 to 36500. 0 means no limit |
| `reviewMarkers` | `true` | The journal's review stripes |
| `matchWindow` | `10` | 1 to 60 days |
| `matchLookback` | `365` | 0 to 36500 days. 0 means no limit |
| `matchTransitDays` | `10` | 1 to 365 days |
| `theme` | `"default"` | The colour theme. A family name follows your system's light or dark setting: `"default"`, `"github"`, `"catppuccin"`, `"gruvbox"`, `"tokyo-night"` or `"solarized"`. A variant always looks the same: `"default-light"`, `"default-dark"`, `"github-light"`, `"github-dark"`, `"catppuccin-latte"`, `"catppuccin-mocha"`, `"gruvbox-light"`, `"gruvbox-dark"`, `"tokyo-night-day"`, `"tokyo-night-night"`, `"solarized-light"`, `"solarized-dark"`, and the dark-only `"one-dark-pro"`, `"dracula"`, `"monokai"` and `"nord"` |
| `uiScale` | `100` | Interface scale in percent, 50 to 300. The app steps through 70 to 200 |
| `autoPrices` | `false` | Keep stock prices up to date in the background. See [Automatic price updates](../holdings/prices.md#automatic-price-updates) |
| `autoPricesWeeks` | `6` | 0 to 52: how many past weeks get a weekly closing price filled in. 0 means the latest close only |
| `customReport` | none | What the Reports page's [Custom](../reports/custom.md) tab shows: the report file, which of its blocks, and whether its export includes the chart. Ledgeline writes it when you choose there, so change it in the app. Saved per ledger, under `[ledgers."<path to main journal>"]`. `ui-prefs.toml` only, and for [protected books](../protecting-your-books.md#what-stays-outside-the-protected-file) in one inside the protected file |
| `exchangeRates` | `[]` | The currencies whose exchange rates Update prices and the automatic price updates fetch, as your books write them, such as `["€", "£"]`, at most 32. Saved per ledger, under `[ledgers."<path to main journal>"]`. A ledger's `ledgeline.toml` can set it in `[ui]`. See [Exchange rates](../holdings/prices.md#exchange-rates) |
| `autoSync` | `false` | Sync linked bank accounts in the background. See [Sync now and automatic sync](../imports/bank-sync.md#sync-now-and-automatic-sync) |
| `autoSyncEveryHours` | `6` | 3 to 24: the most hours between background syncs |
| `syncSourceDir` | `""` | **Keep fetched files in (optional)**: a folder inside the journal's folder, written relative to it, where bank sync and fetchers also save a copy of each file they fetch. Empty, the default, keeps them only in Ledgeline's cache, for 30 days. Watched file sources skip this folder. An absolute path or one with `..` is ignored. See [Where the downloaded files go](../imports/bank-sync.md#where-the-downloaded-files-go) |
| `syncKeepSourceDays` | `0` | Not used at the moment: Ledgeline never deletes files in the keep folder |
| `syncDismissed` | `[]` | The bank connections and sync sources this computer was told to stop mentioning, such as `["connection:4f6c…", "source:stripe"]`. Saved per ledger, under `[ledgers."<path to main journal>"]`. `ui-prefs.toml` only: a ledger shared between computers often has its logins on one of them |
| `syncApproved` | `[]` | The fetchers this computer allowed to run, each as `"<source id>:<fingerprint>"`; a fetcher whose recipe changed no longer matches and asks again. Saved per ledger, under `[ledgers."<path to main journal>"]`. `ui-prefs.toml` only, so shared books can't allow their own fetchers. See [Allowing a fetcher on each device](../imports/fetcher.md#allowing-a-fetcher-on-each-device) |
| `manualRemindDays` | `35` | 1 to 3650: days with no new transaction before a manually imported account turns amber on Imports → Accounts |
| `autoRecognize` | `false` | Post due [recognition](../journal/accrual-recognition.md#posting-automatically) entries in the background |
| `recognitionRows` | `"group"` | How the journal shows posted recognition entries: `"group"`, `"hide"` or `"show"` |
| `settlementLookbackDays` | `180` | 0 to 3650: how far back [invoice matching](../journal/invoice-matching.md) looks. 0 means no limit |
| `settlementToleranceBps` | `300` | 0 to 10000: how far a payment may fall short of its invoice and still be proposed, in hundredths of a percent (300 is 3%) |
| `settlementLeadDays` | `4` | 0 to 60: how many days a payment may come before its invoice and still be proposed |
| `receivableMatching` | `"invoice-tag"` | How a payment without a `match:` link is matched to invoices, for books imported without links. `"invoice-tag"`: its link, else the invoice number in its `invoice:` tag, else the customer's oldest open invoice. `"links"`: only links settle invoices, and an unlinked payment is an unapplied credit. `"fifo"`: every payment pays the customer's oldest open invoice. Shared with Ledgeline Invoicer and Reporter |
| `autoSortJournal` | `false` | Re-sort a journal file by date after an import, a bank sync, an assistant change or a date edit writes to it. See [Re-sorting by date](../imports/new-transactions.md#re-sorting-by-date) |
| `importExplicitCosts` | `true` | Write an imported entry that moves one commodity against another with the cost hledger works out for it (`@@` or `@`). `false` writes the two amounts alone, which hledger reads the same way. See [Imported costs](../imports/new-transactions.md#imported-costs) |
| `reconcileMarksCleared` | `true` | Mark the entries ticked in a finished reconciliation cleared (`*`). `false` leaves their marks alone; the statement's date and balance are recorded either way. See [Reconciling an account](../journal/reconciling.md) |
| `checkForUpdates` | `"ask"` | `"ask"`, `"on"` or `"off"`: whether Ledgeline, Ledgeline Invoicer and Reporter check for a newer version when they start. `"ask"` means you haven't answered yet. `ui-prefs.toml` only. See [Checking for updates](updates.md) |
| `engine` | `"native"` | `"hledger"` imports every statement with hledger instead of Ledgeline's own rules reader, and has the assistant's `hledger` tool ask hledger for the reports Ledgeline computes itself, when hledger can be found, for comparing the two. Not shown in Settings. `ui-prefs.toml` only. See [What you need first](../imports/index.md#what-you-need-first) and [hledger reports without hledger](../assistant/results.md#hledger-reports-without-hledger) |
| `skippedUpdateVersion` | none | The version you chose **Skip this version** for, such as `"0.5.0"`. That version and older aren't offered. `ui-prefs.toml` only |
| `externalEditor` | `false` | <kbd>Shift</kbd>+<kbd>E</kbd> opens the selected item's file in your own editor. Shared by Ledgeline, Ledgeline Invoicer and Reporter. `ui-prefs.toml` only. See [Editing in your own editor](external-editor.md) |
| `externalEditorCommand` | none | The editor to run, such as `"neovide {filename} +{linenum}"`. None means `$VISUAL`. `ui-prefs.toml` only |
| `journalRows` | `"auto"` | How the journal lays out a transaction: `"compact"` is one line each; `"auto"` draws every transaction that is not a simple flow from one account to another as a header line plus a line per posting. See [Compact rows and posting lines](../journal/index.md#compact-rows-and-posting-lines) |
| `journalDetail` | `false` | Show every posting of every transaction, whatever `journalRows` says. The journal's <kbd>d</kbd> key switches it. See [Showing every posting](../journal/index.md#showing-every-posting) |
| `journalAmounts` | `"signed"` | `"signed"` shows one Amount column; `"debitCredit"` shows Debit and Credit columns and expands every transaction. Debits are positive amounts, credits negative ones shown without the sign, and an amount with a price is shown at its cost. See [Debit and credit](../journal/index.md#debit-and-credit) |
| `journalAutoRunning` | `false` | Show the journal's running balance whenever exactly one account is selected in the filter, without pinning it. See [Showing it automatically](../journal/running-balances.md#showing-it-automatically) |

## Keeping view settings in the browser

Set `LEDGELINE_UI_PREFS_IN_BROWSER` to any non-empty value when you start `ledgeline --server`, and the server reads and writes no view-settings file at all. It returns the built-in defaults, and the web app keeps its view settings in the browser's storage, as versions before these files did. Ledgeline's own automated tests run this way, so a test never changes your `ui-prefs.toml` and each browser session starts clean. It is also useful when you embed the server somewhere that should leave no files behind.

## Upgrading from an earlier version

Earlier versions kept the hledger path in `prefs.json`. The first time Ledgeline starts and finds `prefs.json` but no `prefs.toml`, it writes `prefs.toml` with the same path and renames the old file to `prefs.json.migrated`. Nothing is deleted.

Earlier versions also kept view settings in the browser's storage, which the desktop app lost every time it restarted. The first time Ledgeline finds view settings still in the browser's storage, it saves them the usual way, which normally means `ui-prefs.toml`, then removes them from the browser. A key the open ledger's `ledgeline.toml` sets is left out, because that ledger's own value wins anyway. If the save fails, the settings stay in the browser and Ledgeline tries again next time. The address and access token of a separate Ledgeline server stay in the browser, because they describe your browser, not your books.
