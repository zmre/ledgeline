---
title: Mobile apps
description: "Ledgeline, Ledgeline Invoicer and Ledgeline Reporter on mobile: what we support, how to use them, and what's still to come."
order: 83
tags: [ledgeline, invoicer, reporter]
---

# Mobile apps

Ledgeline, [Ledgeline Invoicer](../invoicer/index.md) and [Ledgeline Reporter](../reporter/index.md) all run on iPhone and iPad. They open the same plain-text files as the desktop apps, from iCloud Drive or any other place the Files app shows, and save them where they are. They need no account or server, and keep no other copy of your books.

<video autoplay loop muted playsinline poster="images/demo-poster.png" width="1260" style="max-width:100%;height:auto" aria-label="Three iPhones side by side. Ledgeline scrolls through transactions, swipes one open to edit or delete it, and shows the holdings. The Invoicer lists the invoices and opens one. Reporter logs a run, and the fitness dashboard counts it">
  <source src="images/demo.webm" type="video/webm">
  <source src="images/demo.mp4" type="video/mp4">
  <img src="images/demo-poster.png" alt="Ledgeline, the Invoicer and Reporter on three iPhones">
</video>

| Platform        | Ledgeline       | Invoicer        | Reporter        | How to get it                                                 |
| --------------- | --------------- | --------------- | --------------- | ------------------------------------------------------------- |
| iPhone and iPad | iOS 26 or later | iOS 26 or later | iOS 26 or later | [Build and install](#building-and-installing) them from a Mac |
| Android         | Possible        | Possible        | Possible        | Not yet. [Use the browser](#android) for now.                 |

> [!NOTE]
> The apps aren't in the App Store. See [The App Store](#the-app-store) for what would change that.

## Opening your books

Tap **+** and choose the folder your books are in. A journal usually includes other files, so pick the folder rather than one file. If the books live on a computer, put the folder in iCloud Drive or another service that shows up in Files, and the computer and the phone use the same files.

Books in a [file with a password](../protecting-your-books.md) can only be opened on a Mac. To use the same books on your phone, keep them in an ordinary folder.

The three apps share one list of books. iOS asks once in each app for access to a folder, so a set of books you added in one shows **Allow access** in the others.

Each app also has a sample to try. The app writes a new copy each time you open it, so you can change anything in it.

Books ask for Face ID, Touch ID or your passcode when you open them. To change that, touch and hold them in the list. The apps look for changes to your files when you come back to them.

## Ledgeline

<img src="images/ledgeline.png" alt="The journal as a list of transactions, and the holdings page with market value and a pie chart, on an iPhone" width="600">

The phone has the Journal, Reports, Holdings, Budget, Projections and [AI Assistant](../assistant/setup.md#on-iphone-and-ipad) pages, with the same numbers as the desktop. The **☰** button moves between them, and lists the page's available actions, such as [exporting](../journal/export.md) to the share sheet.

On an iPhone, transactions are cards. Swipe one left to edit or delete it. Swipe right to mark it reviewed, or to edit it if it doesn't need a review. Pinch to change the text size.

These need a computer:

- Importing bank and card statements, and editing rules files
- Bank sync and automatic price updates. **Update prices** on the Holdings page works.
- Anything that runs `hledger` itself, or another program. Ledgeline works out its own reports, so none of the pages above need it.

## Invoicer

<img src="images/invoicer.png" alt="The list of invoices, with overdue ones marked, and unbilled time by customer, on an iPhone" width="600">

Write and send an invoice, record a payment, look up a customer, track time and bill it. **Export PDF** makes the same PDF as the desktop app and hands it to the share sheet, so you can mail it from the phone.

The [menu bar timer](../time/menu-bar-timer.md) and the [`ledgeline-invoicer` command](../invoicer/cli.md) are for computers only.

## Reporter

<img src="images/reporter.png" alt="A fitness dashboard filling the screen, and the Metrics tab with trackers to log, on an iPhone" width="600">

Dashboards and slides fill the screen, and logging something takes a tap or two. Reporter also has Home Screen and Lock Screen [widgets](../reporter/iphone.md#widgets), works with Siri and Shortcuts, and can bring [Apple Health](../reporter/apple-health.md) data into your books. [Reporter on iPhone and iPad](../reporter/iphone.md) covers all of it.

On an iPad, the dashboards fill the wider screen. The screen stays on while the iPad charges, so an iPad on a stand can show a dashboard all day.

<img src="images/ipad.png" alt="A fitness dashboard on an iPad: miles this week, a streak, miles a week, and lifting volume" width="600">

## Building and installing

You need:

- A Mac with Xcode 26 or later. Open it once so it can install its iOS parts.
- [Nix](https://nixos.org/download/), which brings every other tool, at the versions the project uses.
- For a real iPhone or iPad, an Apple Developer account.

Get the source, and enter its shell:

```sh
git clone https://github.com/zmre/ledgeline
cd ledgeline
nix develop
```

The first build compiles everything, so it takes much longer than later ones.

### In the simulator

The simulator doesn't need an Apple account, so it's the quickest way to try the apps. Each command builds one app, starts the "iPhone 17" simulator and opens the app there:

```sh
./apple/ios/build.sh --app ledgeline run
./apple/ios/build.sh --app invoicer run
./apple/ios/build.sh --app reporter run
```

Set `LEDGELINE_SIM_DEVICE` to use another one, such as `LEDGELINE_SIM_DEVICE="iPad Pro 11-inch (M5)"`.

### On your iPhone or iPad

1. On the device, turn on **Settings → Privacy & Security → Developer Mode**. It restarts. The setting appears once the device has been connected to a Mac with Xcode.
2. In Xcode, sign in to your account under **Settings → Accounts**.
3. Change the apps to your own team and identifiers. The checkout names the maintainer's team and app identifiers, and Apple ties an identifier to one team. In the repository folder, put your own prefix and [team ID](https://developer.apple.com/help/account/manage-your-team/locate-your-team-id/) in these two commands:

   ```sh
   grep -rl 'com\.zmre\.ledgeline' apple/ios --include='*.swift' --include='*.yml' --include='*.entitlements' --include=build.sh \
     | xargs perl -pi -e 's/com\.zmre\.ledgeline/com.example.ledgeline/g'
   perl -pi -e 's/DEVELOPMENT_TEAM: .*/DEVELOPMENT_TEAM: ABCDE12345/' apple/ios/project.yml
   ```

   Use the same prefix for all three apps, or they can't share the list of books.
4. Connect the device, and find its identifier (UDID):

   ```sh
   DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer /usr/bin/xcrun devicectl list devices
   ```

5. Build each app you want, then install it. The build registers the device with your team.

   ```sh
   export LEDGELINE_IOS_DEVICE=<udid>
   ./apple/ios/build.sh --app ledgeline device
   ./apple/ios/build.sh --app ledgeline install
   ```

   Use `--app invoicer` or `--app reporter` for the other two.

To update later, run `git pull` and step 5 again. Your list of books and settings stay. An app signed this way stops opening when its signing profile runs out: after a year with a paid developer account, after seven days with a free one. Run step 5 again to renew it.

[The iOS app](../development/ios.md) has the rest: how the build fits together, tests, and known problems.

## The Apple App Store

The effort required to list and maintain an app in the Apple App Store is high. We could absolutely put it there, but won't bother unless quite a few people are asking for it.  There's a [GitHub issue](https://github.com/zmre/ledgeline/issues/250) tracking this. If you'd like to see it, please react to the issue and/or comment on it.

## Android

Android versions of the apps are possible: most of the logic is in Rust and could be wrapped in a native Android shell. A hindrance here is that I don't have an Android device so I'd likely need some volunteers who can test on real devices (vs. simulators).

If you'd like to see an Android app or if you're willing to volunteer, please react to the [GitHub issue](https://github.com/zmre/ledgeline/issues/249) and/or comment on it.

Until a native option exists, Ledgeline works in an Android phone's browser while it runs on a computer you can reach. The safe way is an SSH tunnel, from an SSH app on the phone or using something like [Tailscale](https://tailscale.com). See [Running without a window](../headless.md#staying-on-this-computer).
