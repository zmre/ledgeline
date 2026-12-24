---
title: Editing in your own editor
description: "Open the file behind a transaction, budget goal, scenario, report, invoice or time entry in your own text editor at the right line with Shift+E. Set the command once per computer; any editor that takes a file and a line works."
order: 65
---

# Editing in your own editor

Your books are plain text, and sometimes the quickest fix is in your own editor. With this setting on, <kbd>Shift</kbd>+<kbd>E</kbd> opens the file behind what you have selected, at its line, in the editor you choose. Save in the editor and the app picks up the change.

| Where                             | What <kbd>Shift</kbd>+<kbd>E</kbd> opens                               |
|-----------------------------------|------------------------------------------------------------------------|
| Ledgeline, Journal                | The file holding the transaction under the cursor, at its first line   |
| Ledgeline, Budget                 | The file holding the selected goal, at the goal's line                 |
| Ledgeline, Projections            | The open scenario's file, once it has been saved                       |
| Reporter                          | The report's markdown, at the focused block's opening fence, or line 1 |
| Invoicer, an invoice or Invoices  | The invoice's markdown                                                 |
| Invoicer, Home                    | The focused recently updated invoice                                   |
| Invoicer, Customers or a customer | The customer's note, or the invoice under a customer's row cursor      |
| Invoicer, Catalog                 | The catalog note                                                       |
| Invoicer, Snippets                | The snippet under the row cursor, else the open one                    |
| Invoicer, Templates or a template | The template's file. A starter not copied into your books has none     |
| Invoicer, a note                  | The note                                                               |
| Invoicer, Time entries            | The entry's time file, at its line                                     |
| Invoicer, Track                   | The time file the tracker writes today                                 |
| Invoicer, Time accounts           | The accounts file                                                      |

For a transaction made from [included CSV data](../hledger-2.md#included-csv-data), the file is the CSV and the line is its row.

In Reporter, **Edit markdown** in the report's menu opens your editor too, in place of the built-in source view. If your editor can't be started, Reporter says why and opens the built-in view instead.

## Turning it on

Open **Settings → General** in Ledgeline or Reporter, or **Settings → Appearance** in Ledgeline Invoicer. Turn on **Edit files in my own editor** and type the command in **Editor command**. The three apps share the setting, so you only set it once on each computer.

Under the field, the app says which program it will run, or why it can't find one.

## The command

The command is a program followed by its arguments. Two placeholders are replaced before it runs:

- `{filename}` is the full path of the file.
- `{linenum}` is the line number. It is 1 when there is no particular line.

A placeholder can sit inside a longer argument, as in `{filename}:{linenum}`. If the command has no `{filename}`, the path is added at the end. Put an argument that has spaces in it in quotes, as you would in a terminal.

Some commands that work:

| Editor                     | Command                                         |
| -------------------------- | ----------------------------------------------- |
| Neovide (Neovim)           | `neovide {filename} +{linenum}`                 |
| Neovim in kitty            | `kitty nvim +{linenum} {filename}`              |
| Neovim in WezTerm          | `wezterm start -- nvim +{linenum} {filename}`   |
| MacVim                     | `mvim +{linenum} {filename}`                    |
| Visual Studio Code         | `code --goto {filename}:{linenum}`              |
| Zed                        | `zed {filename}:{linenum}`                      |
| Sublime Text               | `subl {filename}:{linenum}`                     |
| Emacs (with a running server) | `emacsclient -n +{linenum} {filename}`       |

A terminal editor such as `nvim` or `vim` needs a terminal window to run in, so start it through your terminal program, as in the kitty and WezTerm lines above.

Leave the command empty to use the `$VISUAL` environment variable. The file is added at the end, and no line is passed, because each editor spells that differently. An app started from the Dock or the Start menu often doesn't see the variables your shell sets, so `$VISUAL` works best with `ledgeline --server` started from a terminal. A command of your own works everywhere.

## Finding the program

The program can be a full path such as `/opt/homebrew/bin/neovide`, a path starting with `~/`, or a bare name. A bare name is looked up in the folders on `PATH`. Apps started from the Dock or Finder get a short `PATH` that often leaves out Homebrew and Nix folders, so if the app says it can't find your editor, give its full path. In a terminal, `command -v neovide` prints it.

No shell is involved: the app runs the program directly with the arguments you wrote. Shell features such as `$HOME`, pipes and `&&` don't work in the command.

## Kept on this computer only

The two settings are saved as `externalEditor` and `externalEditorCommand` in `ui-prefs.toml` (see [Settings files](settings-files.md#the-keys)). A books folder's `ledgeline.toml` can't set them, because that file travels with the books and may come from someone else. Ledgeline lists them as ignored if it finds them there.

## When it isn't offered

- **The iOS app**, which can't start other programs.
- **[View settings kept in the browser](settings-files.md#keeping-view-settings-in-the-browser)**, as Ledgeline's automated tests run.

With `ledgeline --server`, the editor opens on the computer running the server.
