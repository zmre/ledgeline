---
title: Reporter settings
description: "Ledgeline Reporter's settings: the [reporter] keys in a folder's ledgeline.toml (journal, aging-match, snapshot-images, remember-last-report), and its keys in the shared ui-prefs.toml."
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
aging-match = "invoice-tag"        # or "fifo"
snapshot-images = "files"          # or "inline"
remember-last-report = true
```

| Key | Values | Does |
| --- | --- | --- |
| `journal` | a path, or a list | The journals a report reads when it has no `journal:`. Paths are relative to the folder. It is also the default journal for Metrics and Settings → Accounts. Without it, Reporter uses the folder's only standalone journal. |
| `aging-match` | `invoice-tag` (default), `fifo` | How [aging and balances](commands.md#how-open-items-are-matched) match payments to invoices. Any other value is an error on those blocks, never a silent default. |
| `snapshot-images` | `inline` (default), `files` | Where [snapshot](snapshots.md) images go, for reports that don't say. |
| `remember-last-report` | `true`, `false` (default) | Reopen the last report you viewed when the folder opens. |

You write this file by hand, with one exception: `remember-last-report` is the checkbox "Reopen the last viewed report when this folder opens", in Settings → General and on the empty Reports page. Ticking it writes the key, and creates `ledgeline.toml` if the folder has none. Clearing it writes `false`, and never creates the file. Reporter changes only that key and keeps the rest of the file as it was.

The file may also hold Ledgeline's and the invoicer's tables. Each app reads only its own, plus the shared `[ui]` table.

## `ui-prefs.toml`

```toml
theme = "catppuccin"
uiScale = 1.1

[reporter]
snapshots = "on-save"
```

| Key | Values | Does |
| --- | --- | --- |
| `theme`, `uiScale` | | Shared with Ledgeline and the invoicer, and set in Settings → General. |
| `[reporter] snapshots` | `off` (default), `on-save`, `auto` | Whether saving a block in the editor also writes its [snapshot](snapshots.md), for reports with no `snapshots:` in their frontmatter. `auto` currently works like `on-save`. |
| `autoSortJournal` | `true`, `false` | Ledgeline's **Keep in date order**. Reporter reads it and sorts a file after writing an entry. |

Reporter also keeps two keys per folder, under `[ledgers."<folder path>"]`, which it writes as you use the app: the quick logger's pinned favourites (`reporter.favourites`) and the last report viewed (`reporter.lastReport`). It never writes them into the folder.

The assistant's profiles are under `[ai]`, shared with Ledgeline. See the [assistant](../assistant.md).
