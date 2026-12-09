# Plan 58: Reporter UX rework (after Patrick's first use)

Status: draft, 2026-12-08. Comes before plan 57 phase 9 (samples, logo, packaging, release).

## Context

Patrick ran Reporter on this repo and on the test fixtures. What he liked: the charts, the blocks and the markdown format. What didn't work:

- **The shell.** The sidebar, the dashboard bar and the MBR chrome are ugly, confusing, or say the same thing twice.
- **New report.** It asks for no name, location or journals, then opens to a wall of warnings.
- **Block editing.** It works only through the source editor.
- **Track.** It is hard to move around once there are many trackers.
- **Bugs.** A number of them; see the checklist at the end.

He also set where the app is going:
- It has two halves: a report/dashboard builder and a data-entry/tracker manager.
- Later it may get connectors (GitHub sync as a built-in) and a menubar quick-entry app.
- It may run all day on a big monitor, so chrome should be minimal.

## Decisions (Patrick, 2026-12-08)

| #   | Decision |
| --- | -------- |
| U1  | **Ledgeline's layout.** One top bar. Logo and app name on the left; tabs **Metrics** (today's Track) and **Reports** in the middle; icons on the right: assistant (when set up), problems, settings, and the folder name/indicator. |
| U2  | **Accounts move into Settings → Accounts.** No Accounts tab. |
| U3  | **Each tab gets an options bar** like Ledgeline's Budget tab: New and Edit, view options, filters where they apply. |
| U4  | **No permanent sidebar.** A Browse button opens the folder tree as an overlay drawer. |
| U5  | **Breadcrumbs stay, and we draw them.** Clicking one never navigates inside MBR. |
| U6  | **MBR chrome goes, using our own templates for now** (MBR's `template_folder` plus CSS). That removes the header, footer, search, browse, info box and prev/next. Auto-advancing slides (for an unattended screen) waits for an MBR feature. |
| U7  | **Dashboards use the full window width.** No MBR width cap in the dashboard view. |
| U8  | **The Slides view starts playing** right away, with no extra Play button. |
| U9  | **A floating + button (bottom right) opens quick log.** It has a top 5 (pinned account + commodity) plus 5 recents, the way Invoicer's time tracker does. `⌘⌥1`–`⌘⌥0` picks one, from the logger (which shows the hints) or from anywhere. After picking, you type a number or press space to check it off. The open report re-runs at once. |
| U10 | **Quick log handles money.** "cash $5 coffee" becomes a balanced entry. Money favourites store a from/to account pair. Otherwise each word fuzzy-matches an account leaf. The entry is always shown before it's written, and an ambiguous word asks. |
| U11 | **The date moves into the logger.** The Today/Yesterday chips go. The logger reads "yesterday", "mon", "12-03" and shows the date as a chip you can change. Cards always run to today. |
| U12 | **No "Open in Ledgeline" button for now.** If it comes back, it must say what it opens. |
| U13 | **Navigation in Metrics.** `hjkl` move between cards in screen order, `1`–`9` follow reading order, and quick log moves from `l` to `q`. |
| U14 | **Problems drawer**, as in Ledgeline. Track and report warnings go there, not across the top of the page. |

## Work

### A. Shell and chrome (U1–U8, U12, U14)

- **Top bar and tabs.**
  - Replace the sidebar layout with U1's top bar. The Metrics and Reports tabs keep their own URLs (`?tab=`), and `g m` / `g r` switch between them.
  - With no reports in the folder, Metrics opens first.
- **Options bars.**
  - **Reports:** the breadcrumb (U5), then:
    - Browse;
    - New report;
    - Add block;
    - Edit source;
    - Rename/move;
    - View (Document / Dashboard / Slides);
    - Export (PDF, Excel).
  - **Metrics:** the filter field (see C), New tracker, and sorting.
  - The current dashboard bar goes away.
- **Browse drawer.**
  - The folder tree in an overlay. Deep paths collapse to their last segments, with the full path in a tooltip, and nothing overflows into the page.
  - It holds reports only, filters as you type, and `⌘P` still works without it.
- **Problems drawer.**
  - One icon with a count, opening a list grouped by source (reports, trackers, journals). Each problem has a fix button where there is one.
  - It replaces Track's error wall and the report-level journal warnings.
- **MBR page templates.**
  - Reporter ships its own `index.html` (and the partials it needs) through `template_folder`: the content only, our widget, MBR's components and its slides runtime.
  - A test renders a report and asserts that no MBR header, footer, nav, search or prev/next markup is present, so an MBR template change fails loudly.
  - **Full width:** in the dashboard view, and for any page with `grid-template`.
  - **Slides:** selecting Slides starts the deck at slide 1, and Escape leaves it.
- **Accounts → Settings.**
  - Settings → Accounts with a journal chooser at the top. Its default comes from the folder (`[reporter] journal`, else the root's only standalone journal, else the first), **never from the last report viewed**.

### B. Reports authoring

- **Empty state.** "Find a report" plus a matching **New report** button.
- **New report dialog:**
  1. **Title and file.** The file name comes from the title and can be edited. The folder defaults to the current report's folder, else `reports/`.
  2. **Journals.** A filterable checklist of the root's standalone journals, with the main one ticked. "Main" means, in order: `[reporter] journal`, an `all`/`main` journal, else the only one.
  3. **Layout preset.**
  - It writes `journal:` as a path **relative to the report** (`../all.journal`).
- **Journal paths.**
  - Reporter's writers only ever write relative paths. `/x` still means the root, for anyone who writes it by hand.
  - `check` and the problems drawer warn that `/` depends on the folder opened, with a "Make relative" fix.
  - The fixtures that use `/main.journal` stay as they are, because they test that path.
  - This is why reports opened from the repo root failed.
- **A report without journals** shows one line, "This report has no journal — Choose…", plus the problem entry. The blocks show a quiet "needs a journal" placeholder instead of the same red error over and over.
- **Rename/move a report.** All or nothing, Revision-checked; relative `journal:` paths are rewritten so they still resolve.
- **Guided block builder** (the Source tab's structured half, done properly). Each step previews live:
  1. **What:** accounts from a searchable account tree, or a tracker.
  2. **Measure:** change, balance, count, budget.
  3. **When:** period presets and interval.
  4. **Group by:** pivot by tag, payee or account depth, using the tag index.
  5. **Commodity:**
     - Pick one of the journal's commodities, or "convert to X" (`-X`).
     - The "specify a commodity" warning gets a button that opens this step.
  6. **Display:** the type gallery and its options.
  - Raw source stays one click away and stays in sync both ways.
- **Add block:** the "From a tracker" list gets a filter field.
- **Expand fills the window.**
  - The chart takes the window. The table is sized to its content and centred, up to the full width and height.
  - A **Show entries** toggle runs the same query and period as `print` (or `reg`), both allowlisted, so you can see the transactions behind the numbers.
- **Export folder.** Excel uses the same default folder as PDF: the last export folder, else the books folder.

### C. Metrics (today's Track)

- **Filter field.** Focused when you open Metrics. Typing filters the cards, `Enter` opens the first match, and `Escape` clears the field and focuses the grid.
- **Keyboard.** `hjkl` move by the cards' screen positions, and `1`–`9` number the cards in reading order. Quick log moves to `q`, and `o`/`Enter` opens a card's detail.
- **Detail pages** get the same log and check-off controls as the cards.
- **`⌘P` finds trackers too.** It already finds reports; results are marked as report or tracker.
- **Quick log, the + button** (U9–U11):
  - Favourites live in global ui-prefs (keyed by folder), never in `ledgeline.toml`.
  - Money entries go through the existing money writer, honouring auto-sort.
  - After a write, the server pushes `changed` at once, so the open report updates without waiting on the file watcher.
- **Time.** The `unbilled time` command and a plain `bal` over timedot files already cover "hours tracked last month by project". The gallery and samples (phase 9) get a Time report showing both.

### E. Dashboard layout editor (Patrick, 2026-12-08)

A visual editor for the report's `grid-template` (and `grid-gap`), opened from the Reports bar ("Layout…", dashboard view):

- **Canvas.** A 12 × 12 grid by default. The user can set the number of columns and rows (1–12 each) and each track's size (`fr`, `auto`, or a fixed `px`/`rem`).
- **Drawing areas.**
  - Dragging, or using the keyboard (arrows move, shift+arrows extend), marks out an area.
  - CSS grid areas must be **rectangles**. A drag snaps to the bounding rectangle, and the editor refuses an area that would overlap another.
  - Cells left empty become `.`.
- **Sections into areas.** A side list shows the report's sections (headings, or block titles), each assigned to an area. Assignment follows MBR's rule: named areas go to sections in first-appearance order, and `--- {area=x}` overrides that.
  - Dropping a section on an area writes `{area=x}` only where first-appearance order would put it in the wrong place.
  - Area names come from the section heading (slugged) and can be edited.
- **Live preview.** The report re-lays out as you draw. Below a container width it stacks, as it does now.
- **Output.**
  - It writes the most compact equivalent template: identical adjacent tracks merged with their `fr` summed, e.g. 12 columns drawn as 3 / 6 / 3 become `1fr 2fr 1fr`.
  - The output must pass MD1's grammar (no `;`, `url(`, or braces).
  - Frontmatter is edited minimally and Revision-checked.
  - Opening an existing `grid-template` turns it back into the canvas. When the template can't be drawn (repeat(), minmax(), line names), the editor says so and offers the raw text field.
- **Presets.** The new-report layout presets open in this editor.

### D. Bugs to reproduce first, each with an e2e test

1. A block added through Add block ("stars") or a source edit gets a toast but never appears.
2. Only the newly added block has a primary-colour border. Expected cause: the keyboard-focus ring is shown on mouse focus. Show it only during keyboard navigation, the same way for every block.
3. The Today/Yesterday chips do nothing (removed by U11).
4. Cards `1`–`9` jump around the grid (fixed by U13's reading order).
5. Accounts reads whichever journals the last report used (fixed by A, Accounts → Settings).
6. Excel export opens in Downloads (B, export folder).
7. Long folder paths spill into the page (fixed by A's Browse drawer).
8. The no-journal warning lists every journal in the repo, with full paths (fixed by B's one-line state and the problems drawer).

## Order of work

There are three parallel worktree agents, one per section. Shared files get `MERGE SEAM` markers: the layout, `actions.ts`, the palette and the store. D's bugs go to whichever section owns the code. Then I merge and run the gates (`pre-push`, invoicer-e2e, reporter-e2e), as with plan 57.

New e2e tests cover these walkthroughs, keyboard-only:
- New report → pick journals → add a block with the builder → it shows;
- Expand with entries;
- Quick log a check, a number and "cash $5 coffee";
- The Metrics filter, `hjkl`, and `⌘⌥1`.

## Later (not in this plan)

- **MBR:**
  - an "embedded" page mode to replace our templates;
  - slide auto-advance for a screen nobody is driving.
- **Beyond Reporter itself:**
  - connectors (GitHub sync as a built-in);
  - a menubar quick-entry and report launcher;
  - drill-down from any mark or row.
