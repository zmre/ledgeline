---
title: Reporter security
description: "What a Ledgeline Reporter report may run and read: the command and flag allowlist, how hledger is run, the pre-flight check of journals, files outside the folder, limits, and what report pages and templates can't do."
order: 120
tags: [reporter]
---

# Security

Reports and journals travel in git repositories and shared folders, so a report you open may have been written by someone else. Reporter treats every report, args file, template and journal as untrusted. Opening one can show you numbers; it can't run programs, write files or read files it shouldn't.

## The allowlist

A block's source runs only if every word in it is allowed. Anything Reporter doesn't name is refused with "not supported in reports" and the reason.

- **Commands.** Only the reporting commands in [Report commands](commands.md): `balance`, `register`, `aregister`, `print`, `balancesheet`, `balancesheetequity`, `incomestatement` and `cashflow`, plus Reporter's own. Commands that write or launch something are refused by name, such as `add`, `import`, `get` (it runs importer scripts), `run`, `repl` (it can run shell commands), `ui` and `web`. Any other word is refused too, because hledger would run an add-on program called `hledger-WORD` from your `PATH`.
- **Flags.** Each allowed flag is listed with the commands it applies to and whether it takes a value. Flags that choose files, config or output, such as `-f`, `--rules`, `-o`, `--conf` and `-O`, are refused with the reason. So are abbreviations hledger would accept, and a flag value that looks like another flag.
- **Query terms** may not start with `-` or `@`, may not hold control characters, and may be at most 300 characters.
- **Args files** (`@x.args`) must be inside the folder, not behind a link that leads out of it, and end in `.args`. Reporter expands them itself and checks the result like any other source; hledger never sees an `@`.

Reporter then writes every flag in its long form, `--long=value`, so hledger can't read a value as a flag.

## How hledger runs

- With `--no-conf --pager=n --color=n -O json` and one `-f` per journal, chosen by Reporter.
- Directly, with a list of arguments, never through a shell.
- With a cleared environment, except `PATH`, `HOME` and the locale variables. Ledgeline runs hledger the same way.
- In the folder you opened, for at most 30 seconds, with at most 8 MB of output, and at most four at a time.
- By its full path, found once: `LEDGELINE_HLEDGER`, the copy shipped beside Reporter (beside the real program when Reporter was started through a link), or the first `hledger` in a `PATH` folder given as a full path. A relative `PATH` entry such as `.` is skipped, so an `hledger` inside the folder you opened never runs.
- With file paths in its error messages shortened, so an error doesn't show where your files live.

A result over 5,000 cells is refused, and the block asks you to narrow the query.

## The pre-flight check

hledger follows every `include`, wherever it points. So before hledger runs, Reporter reads each journal itself, with the same rules Ledgeline's desktop app uses for opening journals. If any include is refused, hledger never runs, and the block says which rule refused it.

A journal may [include CSV data](../hledger-2.md#included-csv-data), and a rules file's `source | COMMAND` line makes hledger run a shell command. Reporter never runs one, and never hands hledger a journal that would. It reads each included CSV file and its rules itself, with the same path rules as any other include, and refuses the journal when:

- a rules file holds a command, even when hledger would ignore it because the CSV is included by name;
- the CSV data or its rules can't be read or converted;
- a wildcard include also matches something these rules refuse (a link into a hidden or system location, a hidden folder), or a name Reporter can't write on every system.

Reporter checks that none of these files has changed right before each hledger run, and reads them all again if one has.

The error names the file and line, never the text of the command.

The same check guards every way Reporter runs hledger: blocks in the app, goals on the Metrics tab, automatic and manual snapshots, the `query`, `render`, `embed` and `check --run` commands, and the assistant. The assistant reaches hledger's reports only through `run_source`; Ledgeline's raw `hledger` and `totals` tools, which run hledger past the allowlist and this check, aren't offered in Reporter. Its proposal checks (`hledger check` on a copy of the books, before and after) don't run hledger for books the check refuses; Ledgeline answers them itself from the books it has read.

## Files outside the folder

A report's `journal:` and a journal's `include` may leave the folder: `../shared/x.journal`, `~/x.journal`, a drive path on Windows, or a symbolic link out. Reporter reads them as Ledgeline does, and refuses:

- hidden files and folders;
- system folders such as `/etc`, `/usr`, `/System`, `/Library` and `C:\Windows`, anywhere along a chain of links (`~/Library` is fine);
- network and device paths;
- anything that isn't a regular file;
- an include, inside a linked file, that lands where the folder can't name it;
- a path that uses `..` to leave a linked folder (`link/../x.journal`), when hledger would read a different file from the one the path seems to name.

Reading outside the folder is never silent. `check` prints a note, `query` and `embed` print the list on stderr, and the app shows it. `embed --inside-only` refuses those files instead of reading them. An outside file's contents never appear in an error message.

Reporter never writes outside the folder on its own: snapshots, snapshot images and new files stay inside it and never go through a link. Nor does it copy outside data in on its own: automatic snapshots (`snapshots: auto`) skip a report that reads a file from outside the folder. **Refresh snapshots**, which you ask for, still writes it. Entries you log yourself, and edits you make, may write through to an outside journal, as in Ledgeline.

## Report pages

The app shows each report as a web page in a frame, with a content security policy that only runs mbr's scripts and Reporter's own. A folder's own `.mbr/` can't add or replace scripts: every script-capable file under `/.mbr/` (`.js`, `.mjs`, `.map`, `.wasm`, `.html` and the like) comes from Reporter or mbr's built-in copy, never from the folder. The folder's `.mbr/user.css`, images and fonts still apply. A folder's `.mbr/config.toml` can't choose mbr's template folder or a static folder for the pages, and report pages never fetch link previews (oEmbed) for bare URLs. The app also takes its access token off the page as soon as it starts, so a report frame can't read it later. A report's raw HTML is cleaned: `<script>`, `on…` attributes and the like are removed. A `grid-template` with `url(`, `;` or braces is refused. A per-note page `template:` in a report's frontmatter is ignored.

## Template blocks

[Template blocks](templates.md) run in a sandbox with no access to files or the environment, under time, size and nesting limits. Their output passes through an HTML allowlist with no scripts, links or images, and keeps only class names that start with `lr-`, so it can't use the app's own classes to cover the screen. The app also draws each block's output inside its own box.

## Names from journals

Account names, tag values, template names and payees come from journals. The app shows them as text, never as HTML. In `query -O csv`, a cell that a spreadsheet would read as a formula (it starts with `=`, `+`, `-`, `@`, a tab or a carriage return, and isn't a plain number) gets a `'` in front. Entry template names and the values the quick logger offers are trimmed, bounded and refused if they hold control characters.
