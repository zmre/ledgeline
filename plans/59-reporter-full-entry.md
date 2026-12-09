# Plan 59: Reporter full entry and entry templates

Status: approved 2026-12-08. It is built before phase 9 of plan 57.

## Why

The quick logger writes one posting per entry: a tracker, an amount, optional tags and a note. Real entries often have several postings:
- the GitHub stats in `git.journal`, where one commit is a commit count plus lines per language;
- a finished book: `1 book` plus `540 min` (audio) or `304 page`;
- a lifting session: reps, volume and working weight for each exercise.

For example:

```journal
2026-12-08 The Left Hand of Darkness  ; author:Le Guin, format:audio
    (reading:books)        1 book
    (reading:minutes)    540 min

2026-12-08 Lift  ; session:A
    (fitness:lift:squat:reps)        15 rep
    (fitness:lift:squat:volume)    3375 lb
    (fitness:lift:squat:weight)    = 225 lb
```

hledger sums amounts, never tag values. Anything you want to chart (pages, minutes, reps, weight) has to be a posting amount, and the thing it measures (the exercise) belongs in the account name.

## Decisions

| # | Decision |
| --- | --- |
| F1 | **Full entry mode in the quick logger.** A switch (`Tab` from the line field, or a toggle button) turns the one-line logger into a small form with these fields: date (the logger's own date chip), description, tags (`k:v`, the tag index's chips), a note, and **rows** of account, amount, commodity and level. The quick line stays the default. |
| F2 | **Rows.** The account field autocompletes from declared and used accounts. The commodity defaults to the account's `unit:` tag, else its last-used commodity. **Level** writes a balance assignment (`= 225 lb`), as the `level` tracker kind does. Rows are virtual `(account)` postings by default. A row can be made real (no parentheses); if any are real, the real postings must balance, or exactly one real row has no amount, and the logger says why before writing. `alt+↑/↓` reorders rows, `mod+Enter` adds a row, `mod+Backspace` removes one. |
| F3 | **One transaction per entry**, written through the existing journal writers. It goes in date order (`autoSortJournal` honoured) and Revision-checked. The target file comes from the first row's account, by the existing tracker file rules (`file:` tag, latest posting, declaring file, main journal). A template's entries go to the template's own file. Undo works as it does for quick entries. |
| F4 | **A template is an ordinary transaction tagged `template:NAME`**, for example `; template:Lift`. There is no separate file and no config: the golden example is real data, and it is also the shape. Reporter finds templates by scanning the root's journals for transactions with a `template:` tag. If two share a name, the latest by date wins, and the Problems drawer says so. |
| F5 | **Making a template.** <br>• In full entry, a checkbox "Save as template named …" adds `template:NAME` to the entry being written. <br>• On an existing entry, the tracker detail's recent entries list gets **Use as template…**. It asks for a name and adds the tag to that transaction's header comment, with a minimal edit that keeps everything else in place. <br>• Both are explicit user actions. |
| F6 | **Using a template.** Picking one opens full entry prefilled from the template: the description, the tags (all but `template:`), and the rows' accounts, commodities, level flags and real/virtual. Amounts are empty, with the template's own amounts shown as placeholders; `Tab` walks the amounts. The new entry does **not** carry `template:`, so the template itself stays the one golden example. |
| F7 | **Templates in the quick logger and slots.** Templates show in the logger's list beside trackers and money pairs, and the quick-log text finds them by name. They can be pinned to the ⌘⌥1–5 favourites, and they appear in the 6–0 recents once used. A favourite gains a `template` kind, saved by template name. |
| F8 | **No derived rows yet.** Volume = reps × weight is typed in for now. A later plan may add `volume = reps × weight` rows. |
| F9 | **Keyboard first.** Everything above has a key, as all Reporter actions do. Run the keymap contract tests, and every new action shows in `?` help. |
| F10 | **Untrusted input.** Template names and values come from journals. Treat them as untrusted, the same way the tag index does: bounded, no control characters, shown as text and never as HTML. |

## Shape of the work

- **reporter-core `track`**
  - A multi-posting entry model and writer that extend `entry.rs` / `quick.rs`: rows with level and real/virtual flags, a balance check for real rows, and date-ordered insertion.
  - Template discovery: scan transactions for the `template:` tag, giving name, source file, header, tags and rows. Ties are reported.
  - The add-a-tag-to-an-existing-transaction edit, minimal and Revision-checked.
  - Unit tests, including entries round-tripping through `parse_journal_in` and hledger-compatible output.
- **ledgeline-core `ui_prefs`:** the `Favourite` kind gains a `template` variant (name). Older values must still parse.
- **ledgeline-reporter `app/track`:** routes to list templates, write a full entry, mark an entry as a template, and the favourites changes. Update the route table in the module docs.
- **reporter/web `lib/track`**
  - `QuickLog.svelte` gets the full entry mode, as a new component (`FullEntry.svelte`) so the quick logger stays readable.
  - Template rows go into the logger list and the slots.
  - `TrackerDetail.svelte` gets **Use as template…** on recent entries.
  - Store and API types, with unit tests.
- **e2e** (lead only):
  - a book entry with two postings, written, then shown on the card;
  - a lift entry with a level row;
  - save as template, then the template prefills, then pin it to ⌘⌥1;
  - "Use as template…" on an existing entry;
  - an unbalanced real entry refused, with the reason shown.
- **Docs:** `reporter/PLAN.md` build log and `reporter/ARCHITECTURE.md`.

## Modelling notes (for the docs and the samples)

- **Books:** use `reading:books` (`1 book`) plus `reading:minutes` or `reading:pages`. `--pivot format` and `--pivot author` split them.
- **Lifting:** use `fitness:lift:EXERCISE:{reps,volume,weight}`.
  - `reps` and `volume` are sums.
  - `weight` is a level (`=`), so a `-H` line chart shows progression.
  - Keep set detail such as `3×5` in a posting comment.
