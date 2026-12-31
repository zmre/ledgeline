---
title: Checking for updates
description: "The optional check for a newer Ledgeline: it is off until you agree, makes one request to GitHub per launch, and only points you to the download page. Nix installs never check."
order: 60
---

# Checking for updates

Ledgeline can tell you when a newer version is out. It never checks until you agree, and it never downloads or installs anything. It only offers to open the download page.

## The first time

The first time you open a ledger in a version with this feature (or a folder, in Ledgeline Reporter), Ledgeline asks:

> **Check for newer versions on startup?**
> Ledgeline asks GitHub for the latest version number. Nothing about you or your books is sent.

Choose **Yes, check** or **No**. Pressing <kbd>Escape</kbd> counts as No. Ledgeline saves your answer and doesn't ask again. Ledgeline Invoicer and Ledgeline Reporter share the answer, so whichever app you answer in, the others won't ask. The three are released together.

## When a newer version is out

With checking on, Ledgeline makes one request each time it starts. If the latest release is newer than yours, a dialog names both versions and offers:

- **Open download page**, which opens the release's page on GitHub in your browser. Download the new DMG or MSI from there and install it the way you installed this one. On a Mac, one DMG holds all three apps, so drag across each one you use.
- **Not now**, which asks again next launch.
- **Skip this version**, which doesn't mention that version again. A later release still gets a dialog.

If you installed with `cargo install`, the dialog also says to run `cargo install ledgeline --locked` (or `ledgeline-invoicer`, or `ledgeline-reporter`) to upgrade.

If the check fails (you're offline, or GitHub is busy), Ledgeline says nothing and tries again next launch.

## Changing your answer

In Ledgeline, open **Settings → General**. Ledgeline Reporter has the same controls in the **Updates** section of its **Settings → General**, and Ledgeline Invoicer in the **Updates** section of **Settings → Appearance**. **Check for newer versions on startup** turns the startup check on or off. **Check now** checks once, right away, even with the startup check off, and shows the result next to the button.

The answer is saved as `checkForUpdates` in `ui-prefs.toml` (see [Settings files](settings-files.md#the-keys)). A ledger's `ledgeline.toml` can't set it, because that file can come from someone else's repository.

## What is sent

One HTTPS request to `api.github.com` for the latest release of Ledgeline. It carries no account, no cookie, no version number and nothing from your books. As with any web request, GitHub sees your IP address and the time. Releases that are drafts or pre-releases are never offered.

## When Ledgeline never checks

- **Installed with Nix.** Nix manages the version, so the question, the dialog and the setting don't appear.
- **The iOS apps.** The App Store handles updates.
- **`LEDGELINE_UPDATE_CHECK=off`.** Set this environment variable to turn the feature off entirely, for example when packaging Ledgeline for a Linux distribution.
- **[View settings kept in the browser](settings-files.md#keeping-view-settings-in-the-browser).** Ledgeline couldn't remember your answer, so it doesn't ask.
