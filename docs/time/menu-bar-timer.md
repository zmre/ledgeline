---
title: Ledgeline Timer (macOS)
description: "Ledgeline Timer, the Invoicer's menu bar timer on macOS: how it starts and where the Invoicer opens it, quitting it and getting it back, the running time in the menu bar, a panel of the ten slots that Control+Option+Command+T opens from any app, a confirmation for every start and stop, its settings, and how it shares the clock with the Invoicer."
order: 15
tags: [invoicer, time]
---

# Ledgeline Timer (macOS)

Ledgeline Timer puts the time tracker in the macOS menu bar. The running time sits there all day, and one key opens the ten slots from whatever app you're in, so you can start, switch and stop the clock without going to the Invoicer. It keeps running when the Invoicer is closed.

It comes inside the Invoicer's macOS app, so there's nothing else to install. It's for macOS only. On Windows and Linux, bind the `time` command line to keys instead: see [Global keys on Windows and Linux](tracking.md#global-keys-on-windows-and-linux).

The Timer is the same tracker as [Track](tracking.md), over the same time files: the same slots, the same pins and the same running clock. A clock you start in one shows in the other.

## Starting it

The Timer starts in either of two ways:

- **With the Invoicer.** While **Open it when the Invoicer starts** is ticked in the Invoicer's settings, opening the Invoicer starts the Timer too, unless it's already running. It starts in the menu bar without opening its panel. See [Invoicer settings](../invoicer/settings.md#appearance).
- **At login.** Tick **Start at login** in the Timer's own [settings](#settings), and it starts with your Mac, whether you open the Invoicer or not.

Once started, it stays in the menu bar until you quit it. Closing the Invoicer doesn't quit it.

## Opening it

On a Mac, the Invoicer opens the Timer from four places:

| Where                                                      | How                                                                 |
|------------------------------------------------------------|---------------------------------------------------------------------|
| The [tracker](tracking.md#the-tracker-beside-the-light) beside the light, or above the timer button | **Menu bar timer** at its foot, or <kbd>m</kbd> while it's open |
| [Track](tracking.md#the-menu-bar-timer)                     | **Menu bar timer**, beside **Today's card**, or <kbd>m</kbd>        |
| Settings                                                   | **Settings → Appearance → Time tracker → Open the menu bar timer**  |
| The app menu                                               | **Open Menu Bar Timer**, after **Settings…**                        |

Each of them opens the Timer's panel. A Timer that's running opens it at once. One that isn't starts first, and its panel opens about a second later. The Invoicer's tracker closes as the Timer's panel opens.

Until you've answered the tracker's question, opening the Timer any of these ways answers it: **Open it when the Invoicer starts** gets ticked. Once you've ticked or cleared that box, opening the Timer leaves it as it is. With the box cleared, the Timer opens whenever you ask for it, but the Invoicer still doesn't start it.

The first time it opens, the Timer takes the books the Invoicer has open. After that it keeps its own [books setting](#settings). The very first time, its panel opens with a short welcome and a **Start at login** box.

### When it asks

The first time you open the tracker (the light in the sidebar or the timer button) after setting up time tracking, it asks **Keep the timer in the menu bar?**

| Button                  | Key          | Does                                                                                   |
|-------------------------|--------------|----------------------------------------------------------------------------------------|
| **Open menu bar timer** | <kbd>m</kbd> | Opens the Timer, ticks **Open it when the Invoicer starts**, and doesn't ask again     |
| **Not now**             | <kbd>l</kbd> | Hides the question until the next time you start the Invoicer                          |
| **No thanks**           | <kbd>x</kbd> | Never asks again. The Invoicer doesn't start the Timer, though you can still open it   |

<kbd>l</kbd> and <kbd>x</kbd> work while the question shows, and the digits still start slots. <kbd>Shift</kbd>+<kbd>Tab</kbd> from the slots reaches the buttons. The question names the Timer's [activation key](#settings) as you set it.

Until you answer, the Invoicer doesn't start the Timer. You can also answer in Settings: tick or clear **Open it when the Invoicer starts**.

## Quitting it and getting it back

To quit the Timer, choose **Quit Ledgeline Timer** at the foot of its panel, or right-click (or Control-click) the stopwatch in the menu bar and choose it there. There's no <kbd>Command</kbd>+<kbd>Q</kbd>: the panel takes keys while you're in another app, so that key could quit the Timer when you meant that app.

If one of your timers is running, the Timer asks **Stop the timer before quitting?** first, showing what's running and its time:

| Button                       | Does                                                                                     |
|------------------------------|------------------------------------------------------------------------------------------|
| **Stop and Quit** (Return)   | Stops the timer, then quits. If the stop fails, it says why and stays open.              |
| **Quit and Keep It Running** | Quits. The timer keeps counting in the time file, and the Invoicer still shows it.       |
| **Cancel** (Esc)             | Stays open.                                                                              |

It doesn't ask when you log out, restart or shut down. The timer keeps running then, as with **Quit and Keep It Running**.

While it isn't running, <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd> does nothing, because the Timer is what listens for it.

To get it back, open it from any of the [places above](#opening-it). It also comes back the next time you start the Invoicer, if **Open it when the Invoicer starts** is ticked, and the next time you log in, if **Start at login** is.

## In the menu bar

| State                           | Shows                                                                                         |
|---------------------------------|-----------------------------------------------------------------------------------------------|
| Running                         | A stopwatch and the running time: `0m` in the first minute, then `12m`, then `1h 05m`         |
| Stopped                         | The stopwatch alone, dimmed                                                                   |
| No books, or books it can't use | The stopwatch, dimmed. The panel offers **Choose books…**, with **Open Invoicer** at its foot |
| Time tracking not set up        | The stopwatch, dimmed. The panel says to set up time tracking in the Invoicer                 |

The time moves on as each minute is reached, never in seconds. What it counts is one choice shared with the Invoicer's light, timer button and window title, set in **Settings → Appearance → Time tracker → The running time counts**, or in the Timer's own settings:

| Choice                                  | Counts                                                                                       |
|-----------------------------------------|----------------------------------------------------------------------------------------------|
| **That account's time today** (default) | All of the running account's time today, this stretch included. Stop or switch away, come back, and it carries on from where it was |
| **All of today's time**                 | Everything tracked today, on every account                                                   |
| **This stretch only**                   | The time since the clock last started                                                        |

The menu bar and the Invoicer's light always show the same time. Time already recorded counts in whole minutes, rounded as the slots round it. With **That account's time today**, the time matches the running slot's total. With **All of today's time**, the day's total is rounded once, so it can be a minute or two off the slots added up: three accounts with 10m 40s each show 11m on their slots, but the day counts 32m, not 33m.

## The panel

Click the stopwatch, or press <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd> in any app. A panel opens under it with:

- the books' name and today's total;
- the running line: the account, when it started and the running time, with **−5m**, **+5m** and **Stop** under it (your step, if it isn't 5 minutes), and a field for its note;
- the ten slots, each with its digit, its name and today's total. Slot 0 reads **Other…**, for any other account. Once you've chosen one there, it shows beside **Other…** with its time today, and ▶ while it runs;
- **Open Invoicer**, **Settings…** (<kbd>Command</kbd>+<kbd>,</kbd>) and **Quit Ledgeline Timer** as menu lines at the foot.

The panel takes your keys without pulling you out of the app you're in. <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd> then <kbd>2</kbd> starts slot 2: two key presses from anywhere.

| Key                             | Does                                                                                      |
|---------------------------------|-------------------------------------------------------------------------------------------|
| <kbd>1</kbd> … <kbd>9</kbd>     | Start that slot, or stop it if it's running. The panel closes                             |
| <kbd>0</kbd> or <kbd>/</kbd>    | Open the account search. The account slot 0 holds comes first                             |
| <kbd>.</kbd>                    | Stop the clock                                                                            |
| <kbd>+</kbd>                    | Start the running clock a step earlier                                                    |
| <kbd>−</kbd>                    | Start it a step later                                                                     |
| <kbd>n</kbd>                    | Write a note on the running line. <kbd>Return</kbd> saves it, <kbd>Esc</kbd> puts it back |
| <kbd>_</kbd>                    | Start the running clock where your previous entry ended                                   |
| <kbd>Esc</kbd>                  | Close the panel                                                                           |
| <kbd>Command</kbd>+<kbd>,</kbd> | Open the Timer's settings                                                                 |

The panel closes after a start, a switch or a stop. <kbd>+</kbd>, <kbd>−</kbd> and <kbd>_</kbd> leave it open, so you can press them again. It also closes on a click outside it, or when another app or window takes the keyboard, as <kbd>Command</kbd>+<kbd>Tab</kbd> and <kbd>Command</kbd>+<kbd>Space</kbd> do.

In the account search, type to narrow the list, choose with <kbd>↑</kbd> and <kbd>↓</kbd>, and press <kbd>Return</kbd> to start the account (or stop it, if it's the one running). <kbd>Esc</kbd> goes back to the slots. The account you start there stays in slot 0 (unless one of slots 1–9 already holds it), as on Track.

A click on a line does what its digit does: a click on the running line stops the clock, and a click on another line switches to it. A click on **Other…** opens the search, as <kbd>0</kbd> and <kbd>/</kbd> do. The account slot 0 holds comes first there, so <kbd>Return</kbd> starts it, or stops it if it's running.

Right-click (or Control-click) the stopwatch for a menu with what's running, **Stop**, **Open Invoicer**, **Settings…** and **Quit Ledgeline Timer**.

## The confirmation

Each time the clock starts, switches or stops, a small dark box shows under the menu bar for about a second and a half, then fades:

```text
▶ Started Beta · support (2)
■ Stopped Acme · website · 1h 23m
⇄ Beta · support (Acme · website 1h 23m)
```

A stop after midnight shows the whole stretch, the time before midnight included, though the time files put each part on its own day.

Moving the running clock's start shows one too: `Acme · website +5m` for <kbd>+</kbd>, `Acme · website since 14:20` for <kbd>_</kbd>. It shows the minutes the start really moved. That can be less than your step, because <kbd>−</kbd> never moves the start past now: on a clock started 3 minutes ago, <kbd>−</kbd> shows `−3m`.

It shows for a change made anywhere: in the Timer, in the Invoicer, from the [command line](tracking.md#the-command-line), from a Stream Deck, or on another computer whose time files sync to this one. A change made somewhere else shows within about a second and a half of reaching the file, even while a sync app keeps writing to the folder.

Clicks pass through the box, and it shows over full-screen apps. It needs no notification permission and leaves nothing in Notification Center. To turn it off, clear **Show a confirmation** in the Timer's settings. Something that went wrong, such as a slot with nothing in it, still shows in the box. That box stays for about 5 seconds, and a long message wraps onto more lines. If the Invoicer or the `time` command is saving time at that moment, the Timer waits for it, up to 5 seconds, then says "another app is still saving time on this computer; try again in a moment". The Invoicer shows no confirmation of its own.

## Settings

Open them with **Settings…** in the panel or the right-click menu, or <kbd>Command</kbd>+<kbd>,</kbd> while the panel is open.

| Setting                 | Does                                                                                         |
|-------------------------|----------------------------------------------------------------------------------------------|
| **Books**               | The journal the Timer tracks. **Choose…** picks another. It's set to the Invoicer's books the first time the Invoicer opens the Timer, and doesn't follow when you switch books in the Invoicer later, so you can keep the Timer on one set of books (your personal ones, say) while the Invoicer has another open |
| **Slots**               | Pins 1 to 5, each an account. Slots 6 to 9 fill with your recent accounts. Pins are kept for each set of books and shared with the Invoicer, so a pin changed here changes on Track too |
| **Activation key**      | The key that opens the panel from any app. <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd> unless you record another: click the key shown, then press the new one (it needs <kbd>Control</kbd>, <kbd>Option</kbd> or <kbd>Command</kbd>). **Use ⌃⌥⌘T** puts the default back. macOS doesn't report a clash with another app's key (both just fire), so the recorder can only warn about the system's own shortcuts |
| **Direct keys**         | Off unless you turn it on. Then <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>1</kbd> … <kbd>9</kbd> start or stop a slot, <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>0</kbd> opens the account search, and <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>.</kbd> stops, without opening the panel. Handy for a Stream Deck: give each button a **Hotkey** action that sends one of these |
| **Show a confirmation** | The [confirmation](#the-confirmation) box. On unless you turn it off                         |
| **Running time**        | What the time in the menu bar counts. The same choice as in the Invoicer's settings: a change in either changes both |
| **Start at login**      | Off until you tick it. Offered only when the Invoicer is installed in `/Applications` or `/Applications/Nix Apps`, because a copy anywhere else (a download folder, a build) can't be registered with macOS. Once ticked, Ledgeline Timer shows in System Settings, under **Login Items**. If macOS asks you to allow it there, **Open Login Items…** takes you to it |

The Timer keeps its settings in `ui-prefs.toml`, beside your other view settings, never in your books' `ledgeline.toml`. See [Settings files](../settings/settings-files.md) for the keys. The Invoicer's desktop app watches that file, so a setting it shares with the Timer, such as the running time or the activation key it names, changes in an open Invoicer as soon as the Timer saves it.

## Sharing the clock with the Invoicer

The Timer and the Invoicer read and write the same time files. While both have the same books, they share one running clock: start a slot in either and the other shows it running, with the same time. Stopping it in one stops it in both.

When the Timer's books differ from the books open in the Invoicer, each has its own clock, in its own books' time files.

The Timer watches your books' time files, including a time folder that's a link to a folder elsewhere. Books on a drive that isn't there yet, such as an external disk or a network share, are found within about 30 seconds of it mounting.

The same goes for other computers. If your books sync between machines (iCloud Drive, Dropbox, git), a clock started on one shows on the others once the file arrives, and the Timer flashes the confirmation for it.
