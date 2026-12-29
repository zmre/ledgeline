---
title: Reporter settings
description: "Ledgeline Reporter's settings: the [reporter] keys in a folder's ledgeline.toml (journal, journals, aging-match, snapshot-images), and its keys in the shared ui-prefs.toml."
order: 130
tags: [reporter]
---

# Settings

Reporter reads the same two settings files as Ledgeline. [Settings files](../settings/settings-files.md) says where they live and how they merge.

- `ledgeline.toml`, at the top of the folder you open, holds settings for that folder. Reporter's are in its `[reporter]` table.
- `ui-prefs.toml`, in the config folder, holds your view settings for every folder. Reporter shares the theme and text size with Ledgeline and the invoicer, and keeps its own keys in a `[reporter]` table.

## `ledgeline.toml`

```toml
[reporter]
journal = "all.journal"            # or a list: ["all.journal", "habits.timedot"]
journals = ["habits.timedot"]      # Metrics reads only these
aging-match = "invoice-tag"        # or "fifo", "links"
snapshot-images = "files"          # or "inline"
```

| Key | Values | Does |
| --- | --- | --- |
| `journal` | a path, or a list | The journals a report reads when it has no `journal:`. Paths are relative to the folder. It is also the default journal for Metrics and Settings → Accounts. Without it, Reporter uses the folder's only standalone journal. |
| `journals` | a path, or a list | Narrows the journals the Metrics tab reads (and Settings → Accounts offers) to these. Paths are relative to the folder and must be inside it. An entry that is missing, isn't a journal, or is outside the folder is left out, and the Problems drawer says so. If none is usable, Metrics reads its usual journals. Reports don't read this key. |
| `aging-match` | `invoice-tag`, `fifo`, `links` | How [aging and balances](commands.md#how-open-items-are-matched) match payments to invoices. Without it, Reporter uses the shared Match payments by setting (`receivableMatching`, under `[ui]` here or in `ui-prefs.toml`), which Ledgeline and the Invoicer use too; its default is `invoice-tag`. The [command line](cli.md) reads the shared setting as well, so the same report can give different numbers for another person or on a CI server. Set `aging-match` here for reports that run there. Any other value is an error on those blocks, never a silent default. |
| `snapshot-images` | `inline` (default), `files` | Where [snapshot](snapshots.md) images go, for reports that don't say. It wins over the same key in `ui-prefs.toml`. |

You write this file by hand. Reporter never writes it.

The file may also hold Ledgeline's and the invoicer's tables. Each app reads only its own, plus the shared `[ui]` table.

## `ui-prefs.toml`

```toml
theme = "catppuccin"
uiScale = 1.1

[reporter]
snapshots = "on-save"
snapshot-images = "files"
```

| Key | Values | Does |
| --- | --- | --- |
| `theme`, `uiScale` | | Shared with Ledgeline and the invoicer, and set in Settings → General. |
| `[reporter] snapshots` | `off` (default), `on-save`, `auto` | When the app writes [snapshots](snapshots.md), for reports with no `snapshots:` in their frontmatter. `on-save`: when you save a block. `auto`: that, and on its own when the data changes, at most every 10 minutes per report. |
| `[reporter] snapshot-images` | `inline` (default), `files` | Where snapshot images go, for reports whose frontmatter and folder `ledgeline.toml` don't say. |
| `externalEditor`, `externalEditorCommand` | | Shared with Ledgeline and the invoicer, and set in Settings → General: **Edit markdown** opens your own editor. `ui-prefs.toml` only. See [Editing in your own editor](../settings/external-editor.md). |
| `checkForUpdates`, `skippedUpdateVersion` | | Shared with Ledgeline and the invoicer, and set in Settings → General: whether to check for a newer version on startup, and the version you skipped. `ui-prefs.toml` only. See [Checking for updates](../settings/updates.md). |
| `autoSortJournal` | `true`, `false` | Ledgeline's **Keep in date order**. Reporter reads it and sorts a file after writing an entry. |
| `autoSync` | `true`, `false` (default) | Ledgeline's automatic sync, which Reporter calls **Keep dashboards updated** in Settings → General. One setting for both apps. A ledger's `ledgeline.toml` can pin it under `[ui]`, and then the toggle says so and doesn't change it. See [Keeping dashboards up to date](index.md#keeping-dashboards-up-to-date). |

Reporter also keeps the quick logger's pinned favourites (`reporter.favourites`) per folder, under `[ledgers."<folder path>"]`, and writes them as you use the app. It never writes them into the folder.

## The last report you viewed

When you open a folder you've used before, or start the app on it, Reporter reopens the report or dashboard you last viewed there, if it still exists. A link that names a report opens that one instead. This is kept per computer, in `reporter-last-reports.toml` in the app's local data folder (`~/Library/Application Support/ledgeline` on macOS, `~/.local/share/ledgeline` on Linux, `%LOCALAPPDATA%\ledgeline` on Windows, the app's own storage on iPhone and iPad). It isn't a setting and isn't written into the folder or either settings file.

The assistant's profiles are under `[ai]`, shared with Ledgeline. See the [assistant](../assistant/index.md).
