---
title: Tracking time
description: "The Track page in Ledgeline Invoicer: ten slots with one key each, the running light in the sidebar and what its running time counts, the timer button and the New menu's time choices, adjusting and noting time, today's card, the long-running check, keys on macOS, Linux and Windows, and the time command line for Raycast, Alfred, Hammerspoon, Stream Deck and global keys on Windows and Linux."
order: 10
tags: [invoicer, time]
---

# Tracking time

Track is a row of ten numbered slots, one per account you work on. Press a slot's number and its clock starts. Press another and the first one stops as the second starts, so only one clock ever runs. Press the running one again and it stops.

The design follows an old accountant's job timer, which had a card with a client written next to each button, a lamp on the running button, and a printed slip of the day's totals. Starting a clock takes one key press, and correcting a mistake takes one more.

Open it from the sidebar (**Time → Track**) or with <kbd>g</kbd> <kbd>r</kbd>.

## The slots

| Slot          | What's in it                                                                                     |
|---------------|--------------------------------------------------------------------------------------------------|
| <kbd>1</kbd>–<kbd>5</kbd> | Your pins: the accounts you choose.                                                  |
| <kbd>6</kbd>–<kbd>9</kbd> | The accounts you used most recently that aren't pinned, under a **recent** divider. They include the one in slot 0, and a running account with no time yet comes first. |
| <kbd>0</kbd>  | **Other…**: a search over every time account, with **Create account…** at the bottom. The account you choose there stays in slot 0 until you choose another. The slot always reads **Other…**, with that account beside it, its time today, and ▶ while it runs. |

Each slot shows its account, its time today, and either when it started (if it's running), its latest note, or the day you last used it.

The account's name in a slot is the customer's name, if the account has one, then the last part of the account: `Acme Corp · tax return` for `clients:acme:tax-return`.

To pin an account, select slot 1–5 and press <kbd>e</kbd> (or **Change pin**), then choose the account. The same picker clears a pin. An empty pin is filled from your recent accounts, so all ten keys always do something.

> [!TIP]
> Pin the accounts you use every week. Until you do, slots 1–5 fill from your recent accounts too, and the recent accounts shift every time you switch, so a number doesn't always mean the same account.

Recent accounts come from your own time files, so there's nothing extra to keep. Your pins and slot 0 are saved for these books only.

## Starting, switching and stopping

| Key                         | Does                                                                                                                        |
|-----------------------------|-----------------------------------------------------------------------------------------------------------------------------|
| <kbd>1</kbd>–<kbd>9</kbd>   | Start that slot, stopping whatever runs. On the running slot, stop it.                                                      |
| <kbd>0</kbd>                | Open the account search. The account slot 0 holds comes first, so <kbd>Enter</kbd> starts it, or stops it if it's running.  |
| <kbd>.</kbd>                | Stop the clock.                                                                                                             |
| <kbd>j</kbd> / <kbd>k</kbd> | Select the slot below or above. <kbd>↓</kbd> and <kbd>↑</kbd> do the same. <kbd>Enter</kbd> or <kbd>Space</kbd> presses it. |

Clicking a slot does the same as its key.

When a clock stops, the time goes into today's line for that account in your tracker file, rounded to the nearest minute, half up: 42 min 30 s is `43m`, 42 min 29 s is `42m`. A press that lasted less than 30 seconds records nothing, since it was most likely a slip.

Time adds to the account's **open line** for today: the first line for that account today that isn't on an invoice or bill. A line that's been billed is never changed. New time goes on a new line under it.

While a clock runs, the tracker file holds a comment line under today's date that says so:

```timedot
2026-11-26 Thu  ; person: pat
    clients:acme:advisory             1h  ; call with Fred about the K-1
    internal:admin                   15m
    ; ● running clients:acme:tax-return  since 15:00:00
```

hledger ignores the comment. Because the running state is in the file, the clock keeps running if the app quits or crashes, or the computer restarts. A second computer reading the same folder shows the clock running too. Stopping replaces the comment with the minutes.

On one computer, the Invoicer, the [menu bar Timer](menu-bar-timer.md) and the `time` command take turns at saving. If one is still saving after 5 seconds, the others say "another app is still saving time on this computer; try again in a moment" and change nothing.

A clock running past midnight is split at 00:00 when it stops: the minutes before midnight go to the first day, the rest to the next, in next month's file if the month changed.

## Adjusting and noting

| Key                       | Does                                                                                                     |
|---------------------------|----------------------------------------------------------------------------------------------------------|
| <kbd>+</kbd> (or <kbd>=</kbd>) | Add a step (5 minutes) to the selected slot's time today. On the running slot, start it a step earlier instead. |
| <kbd>-</kbd>              | Take a step off. On the running slot, start it a step later, but never later than now.                     |
| <kbd>_</kbd> (<kbd>Shift</kbd>+<kbd>-</kbd>) | Start the running clock where your previous entry ended, for "I started on this 20 minutes ago". |
| <kbd>n</kbd>              | Write a note on the selected slot's line today.                                                           |

The buttons under the slots do the same: **− 5m**, **+ 5m**, **Note** and **Stop**. A slot's time never goes below zero. The step is a setting (`step` in [Settings](formats.md#settings)).

<kbd>_</kbd> needs to know when you last stopped. In a timedot file that's the last stop this computer saw today, since timedot lines have no times of day. In timeclock mode it's the later of that stop and the latest clock-out in the time files. A timer you discard isn't a stop, so <kbd>_</kbd> never goes back to it.

A note becomes the line's comment, and later the *Work* column of the invoice's timesheet. The note field warns as you type when hledger would misread the text:

- a `word:` is read as a tag, so `re: K-1` would become a tag named `re`;
- a `;` or a line break ends the comment early.

It offers a rewording that reads back the same (`re K-1`, `10.30` for `10:30`), and you choose. Enter saves, Escape cancels.

## Today's card and the week

Above the slots, a strip shows each day of this week, Monday to Sunday, with its total. With a weekly target set (`weekly-target` in [Settings](formats.md#settings)), it shows the week against the target too.

<kbd>c</kbd> (**Today's card**) shows today's totals per account, with their notes, as a compact card. **Copy** puts it on the clipboard as text, and **Print** prints the card on its own.

## The menu bar timer

On a Mac, <kbd>m</kbd> (**Menu bar timer**, beside **Today's card**) opens [Ledgeline Timer](menu-bar-timer.md). It keeps these slots in the menu bar, where they open from any app. If the Timer isn't running, this starts it. The button shows only in the Invoicer's macOS app.

## The light in the sidebar

At the top of the sidebar, on every screen:

| State   | Shows                                                                                           |
|---------|-------------------------------------------------------------------------------------------------|
| Running | A green ▶, the account, the running time, and its key (<kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>2</kbd>) |
| Stopped | A grey ■, the last account, and the key that resumes it                                         |

The last account is the one you last stopped. If that account has no time recorded at all, because its only stop lasted under 30 seconds, the light names the account of your latest line instead.

The running time is in hours and minutes, never seconds: `0m` in the first minute, then `12m`, then `1h 05m`. It moves on as each minute is reached, and today's totals move with it. The same goes for the tracker beside the light and Track. The timer button shows no time itself: its tooltip and the name a screen reader reads carry it.

By default the running time is the account's time today, this stretch included. Stop or switch away, come back later, and it carries on from where it was rather than starting again at `0m`. **Settings → Appearance → Time tracker → The running time counts** changes that, for this computer:

| Choice                                  | Counts                                                    |
|-----------------------------------------|-----------------------------------------------------------|
| **That account's time today** (default) | All of the running account's time today                   |
| **All of today's time**                 | Everything tracked today, on every account                |
| **This stretch only**                   | The time since the clock last started                     |

Time already recorded counts in whole minutes, rounded as the slots round it. With **That account's time today**, the running time matches the running slot's total. With **All of today's time**, the day's total is rounded once, so it can be a minute or two off the slots added up: three accounts with 10m 40s each show 11m on their slots, but the day counts 32m, not 33m.

The choice applies wherever the running time shows: the light, the tracker's running line, the timer button's tooltip, the window title (`▶ 23m · …`) and [Ledgeline Timer](menu-bar-timer.md) in the macOS menu bar. A change made in the Timer's settings shows in an open Invoicer at once.

Colour is never the only sign. The shape (▶ or ■) and the time show it too, and a screen reader reads "running" or "stopped". Before setup, the light reads **Set up time tracking**, and with nothing tracked yet it reads **No active timer**.

### The tracker beside the light

Click the light, or press <kbd>T</kbd> (<kbd>Shift</kbd>+<kbd>T</kbd>) on any screen, and a small tracker opens beside it. You can start, switch and correct the clock from there without leaving the invoice you're on. In a narrow window, where the sidebar is a bar across the top, it opens under the bar.

- At the top is the running line: the account, when it started, the running time, and **− 5m**, **+ 5m**, **Note** and **Stop**.
- Below that are the ten slots, as on Track: each one's digit, its name and today's total. Slot 0 reads **Other…**, with the account it holds beside it.
- At the foot, **Open Track** goes to the full page. On a Mac, **Menu bar timer** beside it opens [Ledgeline Timer](menu-bar-timer.md), and the tracker closes as the Timer's panel opens.

While it's open, these keys work in it, on top of whatever the page uses them for:

| Key                            | Does                                                                                      |
|--------------------------------|-------------------------------------------------------------------------------------------|
| <kbd>1</kbd> … <kbd>9</kbd>    | Start that slot, or stop it if it's running                                               |
| <kbd>0</kbd>                   | Choose another account (or create one) and start it. The account slot 0 holds comes first |
| <kbd>j</kbd> / <kbd>k</kbd>    | Move to the slot below or above. <kbd>↓</kbd> and <kbd>↑</kbd> do the same                |
| <kbd>+</kbd> (or <kbd>=</kbd>) | Start the running clock a step earlier                                                    |
| <kbd>-</kbd>                   | Start it a step later                                                                     |
| <kbd>n</kbd>                   | Write a note on the running line                                                          |
| <kbd>.</kbd>                   | Stop the clock                                                                            |
| <kbd>m</kbd>                   | Open the [menu bar timer](menu-bar-timer.md), on a Mac. The tracker closes                |
| <kbd>T</kbd> or <kbd>Esc</kbd> | Close the tracker. The focus goes back to the light (or the timer button)                 |

A click on a slot does what its digit does. An empty slot opens Track with the account search, so you can fill it there. A click anywhere outside the tracker closes it too.

Before time tracking is set up, the tracker has one button, **Set up time tracking**, which opens Track's setup.

### The timer button

A round button with a stopwatch sits at the bottom right of every screen, in the iOS app too. Click it to open the same tracker, just above the button. It works as the tracker beside the light does: the same keys, and <kbd>Esc</kbd> or a click outside closes it.

Only one tracker is open at a time. Opening it from the button closes the one beside the light, and the other way round. <kbd>T</kbd> still opens the one beside the light, and closes either. The iOS app has no light, so there <kbd>T</kbd> only closes the tracker.

While a clock runs, the button turns green and shows a dot, and a screen reader reads "running" with the account.

Pages leave room at the bottom for the button, so it never sits on the last line of a page.

To hide the button, turn off **Show the timer button** in **Settings → Appearance**. It's on until you turn it off, and the choice is for this computer only. See [Invoicer settings](../invoicer/settings.md#appearance).

### From the New menu

Once time tracking is set up, the sidebar's **New** menu has three time choices:

| Choice            | Does                                                                                     |
|-------------------|------------------------------------------------------------------------------------------|
| **Start timer…**  | Opens the tracker on the account search, as <kbd>0</kbd> does. Choose an account to start it. |
| **Log time…**     | Opens [Entries](entries-and-accounts.md) with its **Add time** form open.                |
| **Bill time…**    | Opens To bill and starts **Bill all…**. See [Billing time](billing.md).                  |

In the iOS app, **Start timer…** opens the tracker above the timer button, or Track's account search when the button is turned off.

## Keys on every screen

These work anywhere in the invoicer, except while you're typing in a field:

| macOS                                                        | Linux and Windows                                            | Does                                                       |
|--------------------------------------------------------------|--------------------------------------------------------------|------------------------------------------------------------|
| <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>1</kbd> … <kbd>9</kbd> | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd> … <kbd>9</kbd> | Start or stop that slot                                    |
| <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>0</kbd>                | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>0</kbd>                | Open Track's account search, as <kbd>0</kbd> does there    |
| <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>.</kbd>                | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd>                | Stop the clock                                             |
| <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>↑</kbd>                | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>↑</kbd>                | Start the running clock a step earlier                     |
| <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>↓</kbd>                | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>↓</kbd>                | Start it a step later                                      |
| <kbd>T</kbd>                                                 | <kbd>T</kbd>                                                 | Open or close the [tracker](#the-tracker-beside-the-light) |

A slot key on an empty slot opens Track with the account search, so you can fill it.

The keys match the physical digit keys, so they work on any keyboard layout. They aren't the obvious <kbd>Cmd</kbd>+<kbd>Shift</kbd>+digit on macOS because macOS keeps <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>3</kbd> to <kbd>6</kbd> for screenshots. On Linux and Windows, <kbd>Ctrl</kbd>+<kbd>Alt</kbd> is AltGr on many European layouts and types characters such as `{` and `@`, so the invoicer leaves it alone.

> [!NOTE]
> These keys work while the invoicer's window has focus. On a Mac, [Ledgeline Timer](menu-bar-timer.md) opens the tracker from any app with <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd>, or the key you set in its settings. On Windows and Linux, bind the [command line](#global-keys-on-windows-and-linux) to keys of your own.

Press <kbd>?</kbd> for the full list. Track's own keys are under **Track**, and the ones that work everywhere under **Time**.

## A clock left running

When you open the app, or come back to its window, a clock that has run longer than four hours, or since an earlier day, asks **Still working on …?**

| Choice                   | Does                                                                                    |
|--------------------------|-----------------------------------------------------------------------------------------|
| **Keep all**             | Leaves it running, and doesn't ask again for this start.                                 |
| **Stop at last activity** | Stops it when your last session ended. Shown only when that's known (timeclock mode). |
| **Stop at…**             | Stops it at a date and time you pick.                                                    |
| **Discard**              | Throws the session away. Nothing is recorded.                                            |

The four hours are a setting (`long-running`, in minutes, in [Settings](formats.md#settings)); `0` turns the check off.

## The command line

`ledgeline-invoicer time` drives the same tracker from a terminal or a script. It uses the same pins, slot 0 and name as the app, so `time toggle 2` toggles the slot 2 the app shows. Every command takes `--json`. See [Command line](../invoicer/cli.md) for how it finds your books.

| Command                         | Does                                                                                 |
|---------------------------------|--------------------------------------------------------------------------------------|
| `time status`                   | What's running, the ten slots and today's totals                                      |
| `time toggle SLOT`              | Start or stop a slot (`1`–`9`, `0`) or an account                                     |
| `time start ACCOUNT`            | Start timing an account, stopping whatever runs                                       |
| `time stop`                     | Stop. `--at YYYY-MM-DDTHH:MM:SS` stops at that moment; `--discard` records nothing     |
| `time adjust SLOT [MINUTES]`    | Add minutes (negative to take them off); default the step                              |
| `time note SLOT NOTE`           | Set the note on a slot's (or an account's) line today                                  |
| `time log`                      | List time lines: `--from`, `--to`, `--customer`, `--account`, `--billed`, `--all` for everyone's |
| `time setup`                    | Set up time tracking; `--adopt FILE` uses an existing file, `--dry-run` shows what it would create |
| `time unbilled`, `time unpaid`, `time bill`, `time pay`, `time release` | Billing: see [Billing time](billing.md#from-the-command-line) |

Two options work with every `time` command. `--person NAME` acts as someone else (default: your name from the app's settings), and `--now YYYY-MM-DDTHH:MM:SS` treats that moment as now.

```console
$ ledgeline-invoicer time toggle 3
Started clients:acme:tax-return
▶ running  Acme Corp · tax return  0m  since 2026-11-26T15:00:00
Today 2026-11-26: 1h 15m
  1 ○ Internal · admin                     15m
  2 ○ Acme Corp · advisory                 1h
  3 ▶ Acme Corp · tax return               —
  ...
$ ledgeline-invoicer time stop
Stopped clients:acme:tax-return (43m)
```

The app shows the change at once, including the light in the sidebar.

### Driving it from Raycast, Alfred or a Stream Deck

Each command runs once, quickly, with no window, so you can bind it to a key or a button anywhere on your computer:

- **Raycast**: make a script command per slot that runs `ledgeline-invoicer time toggle 1`, and give it a hotkey.
- **Alfred**: a workflow with a hotkey trigger and a **Run Script** action running the same command.
- **Hammerspoon**: bind a key per slot in `~/.hammerspoon/init.lua` (below).
- **Stream Deck**: a button per slot, each running the command through a shell-script action, plus one for `time stop`. On a Mac, [Ledgeline Timer's](menu-bar-timer.md#settings) **Direct keys** let a plain **Hotkey** action do it instead.
- **macOS Shortcuts**: a **Run Shell Script** action.

On a Mac, the command is inside the app: `/Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer`, unless you installed it with Nix or Cargo, which put `ledgeline-invoicer` on your PATH. For Hammerspoon:

```lua
local invoicer = "/Applications/Ledgeline Invoicer.app/Contents/MacOS/ledgeline-invoicer"
local books = os.getenv("HOME") .. "/books/books.journal"

-- Control+Option+Command+1 … 0 start or stop a slot; Control+Option+Command+. stops.
for slot = 0, 9 do
  hs.hotkey.bind({"ctrl", "alt", "cmd"}, tostring(slot), function()
    hs.task.new(invoicer, nil, {"time", "toggle", tostring(slot), "-f", books}):start()
  end)
end
hs.hotkey.bind({"ctrl", "alt", "cmd"}, ".", function()
  hs.task.new(invoicer, nil, {"time", "stop", "-f", books}):start()
end)
```

These are the same keys as Ledgeline Timer's **Direct keys**, so use one or the other: with both on, each key press toggles twice.

Give the command your books' journal (`-f ~/books/books.journal`), since a launcher doesn't start in your books folder. For a status line or a menu-bar widget, `time status --json` has the running clock under `running`, or `null` when nothing runs:

```sh
ledgeline-invoicer time status --json -f ~/books/books.journal \
  | jq -r 'if .running then "▶ \(.running.label) \(.running.elapsed.text)" else "■" end'
```

### Global keys on Windows and Linux

The invoicer's own [keys](#keys-on-every-screen) work only while its window has focus, and Ledgeline Timer is for macOS only. On Windows and Linux, bind `time toggle N` and `time stop` to keys of your own, and they work in every app. Each key press runs the command once; the invoicer's window, if it's open, shows the change at once.

The examples use <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd> … <kbd>0</kbd> and <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd>, the keys the invoicer uses in its own window, so the same keys work everywhere. If another app you use needs them, pick others, but keep away from two families:

- <kbd>Ctrl</kbd>+<kbd>Alt</kbd>: on Windows it's the same as AltGr, which types characters such as `{`, `@` and `€` on many European layouts. A global key on <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>7</kbd> would stop you typing `{` on a German keyboard.
- <kbd>Win</kbd>+digit (with or without <kbd>Shift</kbd>, <kbd>Ctrl</kbd> or <kbd>Alt</kbd>): Windows uses all of these to open the apps pinned to the taskbar, and GNOME uses <kbd>Super</kbd>+digit the same way for the dash.

**Windows, with AutoHotkey.** Install [AutoHotkey](https://www.autohotkey.com/) v2, save this as `time-keys.ahk`, and double-click it. To have it start with Windows, put a shortcut to it in your Startup folder (<kbd>Win</kbd>+<kbd>R</kbd>, `shell:startup`).

```autohotkey
#Requires AutoHotkey v2.0
; Ctrl+Shift+1 … 0 start or stop a slot; Ctrl+Shift+. stops.
Invoicer := EnvGet("LOCALAPPDATA") "\Programs\Ledgeline Invoicer\ledgeline-invoicer.exe"
Books := EnvGet("USERPROFILE") "\books\books.journal"

Time(args) {
    Run('"' Invoicer '" time ' args ' -f "' Books '"', , "Hide")
}

^+1::Time("toggle 1")
^+2::Time("toggle 2")
^+3::Time("toggle 3")
^+4::Time("toggle 4")
^+5::Time("toggle 5")
^+6::Time("toggle 6")
^+7::Time("toggle 7")
^+8::Time("toggle 8")
^+9::Time("toggle 9")
^+0::Time("toggle 0")
^+.::Time("stop")
```

`Invoicer` is where the installer puts the app, for your user only. Change `Books` to your books' main journal.

**Windows, with a Stream Deck.** Give each button a **System → Hotkey** action that sends one of the keys above, with the AutoHotkey script running. Or point a **System → Open** action at a one-line `.cmd` file per slot, such as `slot-1.cmd`:

```bat
@"%LOCALAPPDATA%\Programs\Ledgeline Invoicer\ledgeline-invoicer.exe" time toggle 1 -f "%USERPROFILE%\books\books.journal"
```

A `.cmd` file flashes a console window as it runs; the Hotkey action doesn't.

**Linux, GNOME.** Open **Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts**, and add one shortcut per slot, plus one for stop:

| Name         | Command                                                                                     | Shortcut                                     |
|--------------|---------------------------------------------------------------------------------------------|----------------------------------------------|
| Time slot 1  | `sh -c 'ledgeline-invoicer time toggle 1 -f "$HOME/books/books.journal"'`                    | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd> |
| …            | …                                                                                           | …                                            |
| Time stop    | `sh -c 'ledgeline-invoicer time stop -f "$HOME/books/books.journal"'`                        | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd> |

GNOME runs the command without a shell, so `~` and `$HOME` work only inside `sh -c '…'`. It also doesn't read your shell's PATH: if `ledgeline-invoicer` came from Nix or Cargo, give its full path, such as `$HOME/.nix-profile/bin/ledgeline-invoicer` or `$HOME/.cargo/bin/ledgeline-invoicer`.

**Linux, KDE Plasma.** In Plasma 6, open **System Settings → Keyboard → Shortcuts**, choose **Add New → Command or Script…**, enter the same command, and set its shortcut. In Plasma 5 it's **System Settings → Shortcuts → Custom Shortcuts → Edit → New → Global Shortcut → Command/URL**. The same notes on `sh -c` and the full path apply.
