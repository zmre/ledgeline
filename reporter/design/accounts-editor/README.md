# Accounts editor: mockups

Design material for the session with Patrick. Nothing here is built. The editor replaces today's `web/src/lib/accounts/ui/AccountsPanel.svelte`. It will live in `packages/ui`, and both Ledgeline and Ledgeline Reporter will use it.

Open `index.html` in a browser. There's no build step; a small script (`editor.js`) renders every case from `data.js`. The dark bar at the top of each mockup switches between:

- **Case:** the seven cases below.
- **Layout:** A or B.
- **App:** Reporter or Ledgeline.
- **Theme:** System, Light or Dark.
- **Width:** Wide, or Narrow (400px, so the container queries kick in).

Some keys work in the mockup: `?` shows the keymap, `1`–`4` open a section, `[` `]` step through the cases, and `Esc` closes things.

The book is invented. No real journal was read.

## Files

| File | What it is |
| --- | --- |
| `index.html` | Links to every case in both layouts |
| `layout-a.html` | Layout A: account tree plus side panel |
| `layout-b.html` | Layout B: account table with a sheet that opens inline |
| `editor.js` | Builds both layouts from the same pieces (summary, suggestions, sections, directive preview, bulk) |
| `data.js` | The invented book, the suggestions and the seven cases |
| `tokens.css` | Colours, radii, fonts and type scale, copied from `packages/ui/src/themes/default.css` and `packages/ui/src/theme.css` (source noted in the file) |
| `mockup.css` | The mockups' styles. Breakpoints are container queries at 40/48/64rem, as in the app |

## The two layouts

**A: list + side panel.**
- The account tree sits on the left: leaf names indented, a type letter, a ring for trackers, a dot for "needs a look", and the balance on the right.
- The editor fills the right. The summary comes first, then suggestions, then four collapsible sections (Basics, Money, Tracking, Advanced) and a sticky footer with the directive preview and Save.
- At a narrow width the list stacks above the editor in a short scroll.
- This is closest to today's screen, so it's the smallest change for Ledgeline's e2e tests.

**B: table + inline sheet.**
- A full-width table shows Account, Type, Tracker, Balance or level, Last used and Tags as chips. You can scan and compare tags across accounts without opening any of them.
- `Enter` opens the row in place as a sheet. The summary and suggestions are on the left, the sections are tabs (`1`–`4`) on the right, and the directive and Save run along the bottom.
- Bulk selection puts a floating action bar at the bottom, and pending changes show in the table's Tags column before you save.
- At a narrow width the rows become two-line cards and the sheet takes the full width.

## The cases

| Case | Account | What to look at |
| --- | --- | --- |
| Money account, type missing | `expenses:software` | The type chip says "guessed from the name". Two suggestions with reasons (S1, S8). The Type control shows the guess dashed. The directive preview says "No changes" |
| Customer receivable | `assets:receivable:alder-co` | Money is open. `type:` and `bsterm:` are inherited from `assets:receivable` and shown as ghosts with their source. Suggestion S4 writes to the **parent**. An unsaved Display name shows in the diff |
| Bank account (cash) | `assets:bank:checking` | Cash is shown as a subtype of Asset. The Balance sheet and Cash flow groups are filled in. The Ledgeline view shows a read-only bank-sync line, because links live in `ledgeline.toml`. An unsaved `bsterm:` is in the diff |
| Tracker | `fitness:run` | Kind, unit, "better when it goes", chips (`tags:`), target file, and the goal as an hledger budget line. Suggestion T4 comes from the tag index. In Reporter, a Track card previews how the tracker will look |
| Inferred tracker | `habits:meditate` | Undeclared, and inferred as `check` from its postings, with the evidence shown. A primary **Save as a tracker** button (`T`) declares the account with `track: check` |
| Advanced | `assets:broker:vti` | The raw tag table has a "Read by" column. `valuation: market` is flagged as an unknown value and kept. `qif:` is marked for removal. The directive text can be edited, and Remove declaration is here |
| Bulk | four `expenses:*` accounts | Sets `issection: opex` on all four. A "What they share" table, a per-line preview (one line is "already set", two are new declarations), and one Save |

Every case works in both layouts, both apps, both themes and both widths.

## Design notes

- **Summary first.**
  - The header says what the account is: its type and where the type comes from (own, inherited, or guessed from the name), the tracker kind (tagged or inferred), the number of postings, first and last use, and the declaring file and line (clicking it opens the Journal).
  - It also shows one figure with a 12-month sparkline. That's the balance for asset, liability and equity accounts; this year's total for revenue and expenses; this month's total or the level for trackers; and the streak for checks.
- **Inherited and guessed values look different from your own.**
  - Ghost text and dashed borders mark inherited or guessed values, and a line says where each one comes from.
  - Nothing inherited or guessed is ever written until you set it yourself. That's today's rule, now visible.
- **Sections show what matters for the type.**
  - Money shows only the groups that apply: Income statement for revenue and expenses; Balance sheet and Cash flow for assets, liabilities and equity; Holdings for non-cash assets.
  - The `kpi:` choices are filtered by type. For example, an expense account only offers sales-marketing, rnd and ga.
  - A tag that doesn't apply still shows in Advanced and is kept when you save.
- **Each section tells you what's in it while collapsed.** For example, "Expense (guessed)", or "issection: opex · clearing".
- **The directive preview is always visible.** The footer shows the exact `account` line the save will write, with added tags in green and removed or changed tags in red. `y` copies it.
- **Subtype lives in Basics, not Money.** Money could hold "type/subtype", but it's the same `type:` tag. Cash/Gain/Conversion is a checkbox under the five main types (`C`/`G`/`V` toggle it). See question 4.

## Field inventory: today → new design

Nothing is dropped. Fields that don't apply to an account's type are hidden from Money but stay in Advanced and are kept on save.

| Today (`AccountsPanel` / `model.ts`) | Tag | New home |
| --- | --- | --- |
| Type (8 options) | `type:` | Basics → Type: five main types plus a subtype checkbox (Cash, Gain, Conversion) |
| Display name | `name:` | Basics → Display name. Placeholder is the leaf name; "not passed down to subaccounts" stays |
| Note | (comment text) | Basics → Note. The check that a note would read back as a tag stays, inline |
| Income statement section / line | `issection:` / `isgroup:` | Money → Income statement (revenue and expense accounts) |
| Balance sheet line / term | `bsgroup:` / `bsterm:` | Money → Balance sheet (asset, liability and equity accounts). The line keeps its suggestion list |
| Cash flow section / line | `cfsection:` / `cfgroup:` | Money → Cash flow (asset, liability and equity accounts). A Cash account shows "Cash (from type: C)" as the default |
| Holdings tab / Valuation role | `holdings:` / `valuation:` | Money → Holdings (non-cash assets) |
| Startup metric role | `kpi:` | Money → Roles, with choices filtered by type |
| Clearing account checkbox, and "inherited from …" | `clearing:` | Money → Roles. Shown ticked and greyed when inherited, as today |
| Other tags (name/value rows, Add a tag) | any | Advanced → tag table, which now lists **every** tag: own, inherited (read-only, with Override) and unknown |
| A closed tag with an unknown value moves to Other tags and is kept | e.g. `valuation: market` | Advanced → flagged row: "Not a valuation value: … Kept as written." |
| Filter box | — | List filter, which also takes tag queries (`type:X`, `track:`, `undeclared`) |
| "undeclared" badge | — | Italic leaf in the list, and a "Not declared" chip in the summary |
| Add account (name box + button) | — | `n` New: opens the editor with a name field, a parent and the target file (not mocked) |
| Remove account / Keep account toggle + warning | — | Advanced → Remove declaration (`⌘⌫`, asks first), with the same wording |
| Save, unsaved / saved badges | — | Footer: Save `⌘S`, Revert `z`, Unsaved badge |
| Client and server error lists | — | Inline under the field at fault, plus a summary line in the footer (not mocked) |
| Read-only banner, "Create accounts.journal", conflict "Reload and discard" | — | Unchanged, above the editor (not mocked) |
| Default target file (the last file listed) | — | Advanced → "Saving adds the line to [file ▾]", now a picker you can change |

New in this design:

- the Track tags (`track:`, `unit:`, `better:`, `target:`, `scale:`, `from:`, `file:`, `tags:`)
- the goal, saved as an hledger budget line
- "Read by" per tag
- editing the directive text
- bulk tagging
- suggestions
- the summary header
- the bank-sync line (read-only, Ledgeline)
- a proposed `closed:` tag (see questions)

Tags the engine reads that today's editor only shows as Other tags: `lots:` (account lot method), `qif:` (QIF export type), and `yahoo:` (on commodities, though users also put it on accounts). They stay in Advanced, now labelled with what reads them. See question 11.

## Suggestion rules

At most three cards are shown, ordered by impact: missing from a report, then wrong role, then consistency, then cosmetic. `a` applies the first card. "Not now" hides a card for that account (see question 8). Every card names the tag and value it writes, and why.

| Rule | When | Suggests | Explanation shown |
| --- | --- | --- | --- |
| S0 | Used in postings, never declared | Declare it | "Undeclared accounts can't carry tags or a declared type." (shown in Needs a look only) |
| S1 | No own or inherited `type:`; the type comes from guessing the root name | `type: <guess>` | "Right now reports guess Expense from the name "expenses". Nothing declares it, so renaming the root, or a non-English chart ("gastos"), would drop this account from the P&L without a word." |
| S2 | No type at all, not even a guess, and it has balanced (money) postings | Open Type, with no value preset | "Without a type this account is left out of the balance sheet, P&L and cash flow. Pick what it is." |
| S3 | Asset whose name has bank/checking/savings/cash, or which is bank-synced, declared `A` not `C` | `type: C` | "The cash flow statement only counts Cash accounts as cash." |
| S4 | Under a parent named receivable, or its postings carry `invoice:`, and no effective `kpi: receivable` | `kpi: receivable` on the nearest parent that covers its siblings | "Aging and customer balances look for kpi: receivable, or a last segment named "receivable". This account ends in "alder-co", so its invoices are missing from Who owes you." |
| S5 | The same for payables (`bill:`, a parent named payable) | `kpi: payable` | "Aging and vendor balances look for kpi: payable…" |
| S6 | Liability named deferred / unearned | `kpi: deferred-revenue` | "Turns on the revenue-recognition helpers for this account." |
| S7 | Asset or liability with mortgage/loan/property/vehicle in the name and no `bsterm:` | `bsterm: noncurrent` | "Long-term items sit below current ones on the balance sheet." |
| S8 | At least half of its declared siblings share a statement tag (`issection`, `bsgroup`, `bsterm`, `cfsection`, `kpi`) that it lacks | That tag and value | "expenses:hosting, your other declared expense, uses issection: opex. Match it so both land in the same box of the income statement." |
| S9 | Named transfers/clearing, and its postings net to zero in pairs | `clearing:` | "Find Matches pairs the two halves of your transfers on a clearing account." |
| S10 | The engine's name hint (a type's word in another language, from GnuCash's translated charts) names a type the account doesn't read, and no `type:` on it or above it declares one; not a tracker or virtual-only. Replaces S1 and S2 on that account | `type: <hint>` on the account the word names (the root, or a bank or cash subaccount) | ""Ingresos" is the Spanish word for revenue. Nothing declares a type, and hledger reads only English names as types, so the balance sheet, P&L and cash flow leave this account out." |
| T1 | No `track:` tag, but the tracker inference gives a kind (Reporter) | `track: <kind>`: **Save as a tracker** (`T`) | "Writes track: check, so Track shows it with streaks and a calendar. Today it's only a guess from 64 postings that are all 1; one entry of 2 would change the guess to sum." |
| T2 | Tracker with no `unit:`, and every posting uses one commodity | `unit: <commodity>` | "Every entry so far uses mi." |
| T3 | sum, level or score tracker with no `better:` | Up / Down (two buttons, no default) | "Colours a change green or red in charts and cards." |
| T4 | A tag on at least 25% of the last 50 entries that `tags:` doesn't list | Add it to `tags:` | "31 of your recent runs carry a shoes: tag. Adding it to tags: puts it beside type and route as a chip in quick log." |

S3 also fires for a declared asset whose name hint is Cash (`Aktiva:Girokonto`). Above the table, one box gathers S10 across the book: every account the hints name that holds postings no type reaches, each with its type, and **Declare these types** writes them all in one save; **Not now** puts S10 aside for each.

Money rules (S) run in both apps. Tracker rules (T) run in Reporter only. A level `target:` isn't a suggestion; the Target field notes that hledger can't express it as a budget.

## Keymap

The editor's bindings register once in `packages/ui/src/keys` with a label and a group, so the same registration feeds `?` help, the command palette, menus and tooltips. They reuse Ledgeline's existing conventions: `j`/`k`, `g g`/`G`, `/`, `n`, `t` add a tag, `space` toggles, `y` copy, `z` revert, `Esc`.

| Where | Keys |
| --- | --- |
| Getting there | Reporter: `g a`. Ledgeline: `mod+,` then the Accounts tab, as today (see question 2) |
| Account list | `j`/`k` or `↓`/`↑` move · `g g`/`G` first/last · `h`/`l` or `←`/`→` collapse/expand · `Enter` or `e` edit (focus moves to the editor) · `/` filter (`type:X`, `track:`, `undeclared`) · `n` new account · `space` select for bulk · `mod+a` select all shown · `v` next view (All, Money, Trackers, Needs a look) |
| Editor | `1`–`4` open and jump to Basics, Money, Tracking, Advanced · `a` apply the first suggestion · `T` save as tracker · `t` add a tag · `E` edit the directive text · `y` copy the directive · `o` open the declaring file in the Journal · `[`/`]` previous/next account with the editor kept open · `mod+s` save · `z` revert · `mod+backspace` remove the declaration (asks first) · `Esc` leave the field, then go back to the list |
| In a field | `Tab`/`shift+Tab` next/previous field · `A L E R X` pick the type when Type has focus · `C G V` toggle the subtype · `←`/`→` move within a segmented control |
| Bulk | `space` toggle a row · `t` set a tag on the selection · `mod+s` save all · `Esc` clear the selection |
| Layout B only | `Enter` opens the row's sheet · `Esc` closes it · `1`–`4` switch tabs |

The single-letter keys work only when no text field has focus. `a`, `T`, `E` and `o` are bound at widget priority, so they shadow nothing outside the editor.

## Ledgeline and Reporter (proposal)

- **One component, same writes.**
  - Both apps write the same `account` lines through the same save path and revision check.
  - Both show Basics, Money and Advanced.
- **Tracking:**
  - Reporter always shows it.
  - Ledgeline shows it only when the account already has Track tags or looks like a tracker. A note says "Ledgeline keeps these tags but doesn't use them. Ledgeline Reporter shows this account in Track." That way Track tags are never invisible in Ledgeline, but money users don't see a section they'll never use. (Toggle App in the mockups to compare.)
- **Suggestions:** S rules in both apps; T rules in Reporter only.
- **Bank-sync line:** Ledgeline only, because Reporter doesn't sync.
- **Where it lives:**
  - Ledgeline: Settings → Accounts, as today.
  - Reporter: a top-level Accounts area beside Reports and Track. Track's "New tracker" flow reuses the Tracking section.

## Decisions (Patrick, 2026-12-07)

- Layout B (table + inline sheet).
- Ledgeline keeps it in Settings → Accounts; Reporter has it as its own area.
- The editor renames accounts: a preview counts the postings and files, then writes them all or nothing, Revision-checked.
- Tracker goals are edited only in Track; the editor shows the goal read-only with a link.
- `closed:` tag: after its date the account is hidden from pickers and autocomplete, and a posting dated later gets a warning.
- Every other question below takes the proposal written in it.

## Open questions for Patrick

1. **Decided (Patrick, 2026-12-07): layout B.** ~~Layout A or B?~~ Or both: A as the editor, and B's table as the "Needs a look" review view?
2. **Where does it live in Ledgeline, and what's its key?** It could stay in Settings → Accounts or become a top-level area. In Ledgeline `g a` is already Go to Assistant, while Reporter gives `g a` to accounts. Options: keep `g a` per app, or use `g A` for accounts in both.
3. **Tracking in Ledgeline:** hidden unless relevant (as proposed), always shown, or never shown?
4. **Subtype:** in Basics with the type (as mocked), or in Money?
5. **A `closed:` tag** (shown dashed as "proposed")? What should it do: hide the account from pickers, warn about postings after the date, or both? hledger ignores it either way.
6. **Rename:** today's editor can't rename an account. Should this editor rename (rewriting every posting and the declaration), or is that a separate tool?
7. **Suggestions that write to a parent** (S4 puts `kpi: receivable` on `assets:receivable`): OK? Before we ship it, check that aging and recognition honour an inherited `kpi:`. The code reads "a declared `kpi: receivable`", and inheritance isn't confirmed.
8. **Where are dismissed suggestions remembered?** Proposal: `ui-prefs.toml` per ledger, never in the journal. Or not at all (they come back next session)?
9. **Editable directive text:** fully two-way as mocked, or a read-only preview with Copy?
10. **Bulk across files:** one save may touch several files. If one file's revision check fails, should nothing be written (proposal), or should the other files still save?
11. **`lots:`, `qif:`, `yahoo:`:** promote any of them to real fields (for example `lots:` under Holdings), or leave them in Advanced with "Read by"?
12. **Write order:** today a save normalises special tags first. Is it OK to put the Track tags after `clearing:` in that order?
13. **Goals:** should the account editor edit the tracker's budget line (`~ weekly (fitness:run) 20 mi`, a different line in the file), or should goals live only in Track?
14. **The summary figure:** balance for asset, liability and equity accounts; this year for revenue and expenses; this month or the level for trackers. Are those the right defaults?
15. **New account (`n`):** should it pre-fill tags from siblings (S8) and the parent's file, or start empty?
16. **Rule thresholds** (S8 "at least half of declared siblings", T4 "25% of the last 50 entries"): fine as starting points, or should some rules be off by default?
