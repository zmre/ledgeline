# 52 — Journal detail mode: a line per posting

Plan, 2026-12-01. Branch `2026-12-01-journal-detail-mode`, based on
`2026-12-01-sorting-and-misc-ui-fixes` (PR #148) for its Journal settings tab.
Decisions were settled in Patrick's review of the proposal on 2026-12-01.

## Summary

Transactions that really are "from A to B" keep today's one-line row. Every
other transaction is drawn as a header line plus one line per posting, laid out
in the columns the table already has: the posting's note goes under
**Description**, its account under **Accounts** and its amount under
**Amount**. That is **auto** rows, the default. `d` switches the whole list to
**detail**, where every transaction shows its postings. `l` expands or
collapses one transaction, and `L` folds a long entry into one line per
account. A setting, pinnable per ledger, replaces the Amount column with
**Debit** and **Credit** columns, using hledger's signs and the export's cost
rule.

The hard part is the geometry, not the drawing. The table windows 200k rows on
a **fixed 2.5rem pitch** and loads rows from the engine in 200-row blocks.
Variable-height transactions need the engine to say how many lines each
filtered position takes before its block is loaded (WP1). The client then
replaces its fixed-pitch arithmetic with prefix sums (WP2).

## 1. The ask

> For most individual users, the current journal display is great. […] But
> for business users especially, it's common to have more complex
> multi-account transactions and our journal view really doesn't do them
> justice. […] Maybe we have a journal mode? One that's more advanced where
> each transaction has a line per account? Maybe even debit/credit columns for
> that mode? What would be a very readable, understandable, clear way of
> showing transactions with more lines in them for easy scroll scanning?

Business entries run long: many postings, the same accounts repeated, a
per-posting comment that carries the meaning (which customer, which vendor),
and an elided last leg whose inferred amount is often the key figure.

Standing constraints: keyboard-first and fast. Narrow widths matter. No one
bookkeeping practice is hard-coded: a sane default plus a setting. Settings
are TOML ui-prefs keys. Logic that decides what the list contains lives in the
engine (plan 26).

## 2. Example transactions

Invented entries with the shape of business books, plus fixture transactions
for the remaining cases. A long entry like the first one goes in
`fixtures/journal-view/` for tests.

```
2026-01-31 Month-end: revenue recognition  ; ref: JE-0412
    liabilities:unearned-revenue   $12,400.00  ; Northwind annual plan
    revenue:subscriptions         $-12,400.00  ; Northwind annual plan
    liabilities:unearned-revenue    $6,250.00  ; Contoso support
    revenue:support                $-6,250.00  ; Contoso support
    liabilities:unearned-revenue    $3,100.00  ; Tailspin onboarding
    revenue:services               $-3,100.00  ; Tailspin onboarding
    liabilities:unearned-revenue      $875.50  ; Litware add-on
    revenue:subscriptions            $-875.50  ; Litware add-on
    liabilities:unearned-revenue  $-30,000.00  ; New annual billings
    assets:accounts-receivable

2026-02-27 Payroll run  ; ref: PR-0204
    expenses:payroll:salaries          $42,500.00  ; Gross wages
    expenses:payroll:employer-taxes     $3,251.25  ; Employer FICA
    expenses:payroll:benefits           $4,180.00  ; Health and dental
    expenses:payroll:processing-fees      $215.00
    liabilities:payroll:withholding    $-9,862.40  ; Employee taxes withheld
    liabilities:payroll:benefits       $-1,045.00  ; Employee benefit share
    assets:bank:operating

2026-02-28 Prepaid amortization  ; ref: JE-0419
    expenses:insurance:general-liability   $412.50  ; Liability policy
    expenses:insurance:cyber               $288.00  ; Cyber policy
    expenses:software:accounting           $145.00  ; Bookkeeping app
    expenses:software:design                $96.00  ; Design suite
    expenses:rent:storage                  $180.00  ; Storage unit
    assets:prepaid-expenses             $-1,121.50  ; Monthly amortization
```

From fixtures:

```
; fixtures/sample.journal: the plain two-leg case
2025-06-12 * City Power & Light | electricity
    expenses:utilities:electric  $110.28
    assets:bank:checking

; fixtures/import/grouped-csv/roundtrip.journal: code, date2, pending posting,
; posting comment, tags
2026-01-03=2026-01-05 * (1042) Corner Grocer | weekly shop  ; id: chk-1042, trip: none
    expenses:food:groceries         $84.12  ; organic produce
    expenses:household               $15.88
    ! assets:bank:checking

; fixtures/receivables/books.journal Invoice 102, plus a sales-tax line
2026-09-15 Fabrikam | Invoice 102  ; invoice: 102, due: 2026-10-15
    assets:accounts receivable   $3,132.00  ; customer: Fabrikam
    revenue:consulting          $-2,000.00  ; item: Discovery workshop
    revenue:consulting:delivery $-1,200.00  ; item: Implementation
    revenue:discounts              $300.00  ; item: Loyalty discount
    liabilities:tax:sales         $-232.00  ; item: Sales tax 8%

; sample.journal's VTI sale, written the way a business book records it
2026-04-14 * Fidelity | sell VTI (partial)
    assets:broker:taxable:vti      -8 VTI @ $265.40
    assets:broker:taxable:cash     $2,412.40
    income:gains:realized
```

Mockup conventions: about 108 characters is the list at a 1280px window and
100% scale, newest first. `▒` marks the alternate band. `‹…›` is an elided
amount, drawn in italic (D5). `→` is today's flow arrow.

## 3. How the journal works today

### 3.1 The row

- `TransactionTable.svelte` draws a `table-fixed` table with up to five
  switchable columns (`ColumnMenu.svelte`, saved as `columns.*` ui-prefs):
  Date `w-24`, Status `w-16`, Description (flex), Accounts (flex), Amount
  `w-36`. A pinned running balance (plan 36) adds Change `w-32` and Balance
  `w-44`.
- `TransactionRow.svelte` renders one `<tr class="h-10">` per transaction.
- `AccountsCell.svelte` + `rowModel.ts::accountFlow`: exactly one source and
  one destination account gives a flow, drawn `source → dest`. Anything else
  is the **distinct** accounts as wrapping chips. Generated postings are left
  out and summarised as `+N auto`.
- The Amount cell (`txnFlowAmounts`) is the sum of positive written postings
  per commodity.
- Comments appear only in the `CommentIndicator` tooltip. Code, `date2`,
  posting status, posting dates, virtual brackets and assertions are not
  drawn.
- Below the `md` container breakpoint each transaction is an `h-20` card; a
  tap opens `TxnDetailSheet` / `TxnDetailBody`, which lists every posting.

### 3.2 Geometry

- `rowModel.ts::LIST_GEOMETRY_REM` fixes `rowPitch: 2.5` rem and
  `cardPitch: 5.5` rem. `computeWindow`, `centerOffset`, `nearestOffset` and
  `halfPageRows` assume one pitch per row.
- Rows arrive from `/api/journal/rows` in 200-row blocks
  (`journalView.svelte.ts`). An unloaded row is a skeleton of the same
  height, so the scroll height never changes under the user.
- An expanded transfer (plan 35 D11) adds two slots of the same pitch
  (`TRANSFER_HALVES`, `slotAt`/`slotOf`). An expanded recognition month
  (plan 45 D8) is re-served by the engine as ordinary rows.
- So taller rows need the heights of rows not yet loaded. Only the engine
  knows them.
- A wrapping chip list already makes its `<tr>` taller than 2.5rem (a table
  row's `height` is a minimum), so the window drifts on such rows today.
  Expanding those transactions removes the wrapping.

### 3.3 What today shows for the examples

| Example              | Today                                    | Lost                                                                             |
| -------------------- | ---------------------------------------- | -------------------------------------------------------------------------------- |
| Revenue recognition  | Five chips (de-duplicated), `$52,625.50` | Which customer each pair is; the `$-30,000.00` billing; the amount means nothing |
| Payroll run          | Seven chips wrapping, `$50,146.25`       | Net pay `$-39,238.85` (inferred); which line is which                            |
| Prepaid amortization | Six chips, `$1,121.50`                   | Which policy or tool each line is: the comments are the content                  |
| Invoice with tax     | Five chips, `$3,432.00`                  | `$3,432.00` is debits and matches no figure on the invoice                       |
| VTI sale             | A chip list                              | Basis, proceeds and gain                                                         |
| Corner Grocer        | Two chips, `$100.00`                     | `(1042)`, `=2026-01-05`, the pending `!` on checking                             |

### 3.4 The rows wire

`journalViewDecode.ts::decodeRow` already carries what a posting line needs:
account, amounts with cost, `elided` (plan 32 D35), `generated`, posting type
(real / `(virtual)` / `[balanced]`), balance assertion, posting status,
comment, tags and date, and the transaction's code, `date2`, comment and tags.
Missing: the height of each filtered position before it loads (D9, WP1).

The xlsx export (`web/src/lib/export/journalXlsx.ts`) already writes one row
per posting with Debit and Credit: debits are positive amounts, credits
negative ones unsigned, a priced amount at its cost with the original text in
a Quantity column (`rowValue`). The screen follows the same rules.

## 4. Design: the grid

The header line keeps Date, Status and Description. Its Accounts cell carries
the transaction's `date2` and tags, muted. Its Amount cell is empty. Each
posting line puts its note in the Description cell (indented one step), its
account in Accounts (indented one step) and its amount in Amount.

Auto mode, the default:

```
  Date        S  Description                       Accounts                                             Amount
  ────────────────────────────────────────────────────────────────────────────────────────────────────────────
  2026-09-15     Fabrikam | Invoice 102            invoice:102 due:2026-10-15
                   customer:Fabrikam                 assets:accounts receivable                      $3,132.00
                   Discovery workshop                revenue:consulting                             $-2,000.00
                   Implementation                    revenue:consulting:delivery                    $-1,200.00
                   Loyalty discount                  revenue:discounts                                 $300.00
                   Sales tax 8%                      liabilities:tax:sales                            $-232.00
▒ 2026-04-15  *  Chase | visa autopay              assets:bank:checking → liabilities:cc:visa          $300.00
  2026-04-14  *  Fidelity | sell VTI (partial)
                   @ $265.40 = $-2,123.20            assets:broker:taxable:vti                          -8 VTI
                                                     assets:broker:taxable:cash                      $2,412.40
                                                     income:gains:realized                          ‹$-289.20›
▒ 2026-02-28     Prepaid amortization              ref:JE-0419
▒                  Liability policy                  expenses:insurance:general-liability              $412.50
▒                  Cyber policy                      expenses:insurance:cyber                          $288.00
▒                  Bookkeeping app                   expenses:software:accounting                      $145.00
▒                  Design suite                      expenses:software:design                           $96.00
▒                  Storage unit                      expenses:rent:storage                             $180.00
▒                  Monthly amortization              assets:prepaid-expenses                        $-1,121.50
  2026-02-27     Payroll run                       ref:PR-0204
                   Gross wages                       expenses:payroll:salaries                      $42,500.00
                   Employer FICA                     expenses:payroll:employer-taxes                 $3,251.25
                   Health and dental                 expenses:payroll:benefits                       $4,180.00
                                                     expenses:payroll:processing-fees                  $215.00
                   Employee taxes withheld           liabilities:payroll:withholding                $-9,862.40
                   Employee benefit share            liabilities:payroll:benefits                   $-1,045.00
                                                     assets:bank:operating                         ‹$-39,238.85›
▒ 2026-01-31     Month-end: revenue recognition    ref:JE-0412
▒                  Northwind annual plan             liabilities:unearned-revenue                   $12,400.00
▒                  Northwind annual plan             revenue:subscriptions                         $-12,400.00
▒                  Contoso support                   liabilities:unearned-revenue                    $6,250.00
▒                  Contoso support                   revenue:support                                $-6,250.00
▒                  Tailspin onboarding               liabilities:unearned-revenue                    $3,100.00
▒                  Tailspin onboarding               revenue:services                               $-3,100.00
▒                  Litware add-on                    liabilities:unearned-revenue                      $875.50
▒                  Litware add-on                    revenue:subscriptions                            $-875.50
▒                  New annual billings               liabilities:unearned-revenue                  $-30,000.00
▒                                                    assets:accounts-receivable                    ‹$30,000.00›
  2026-01-20  *  Apple | iCloud+ storage           liabilities:cc:visa → expenses:subscriptions          $2.99
▒ 2026-01-03  *  (1042) Corner Grocer | weekly sh… =2026-01-05  id:chk-1042 trip:none
▒                  organic produce                   expenses:food:groceries                            $84.12
▒                                                    expenses:household                                 $15.88
▒             !                                      assets:bank:checking                           ‹$-100.00›
  2025-06-12  *  City Power & Light | electricity  ass:bank:checking → exp:utilities:electric          $110.28
```

Detail mode (`d`) draws the 2-leg rows the same way, header plus two posting
lines.

Debit and Credit (`journalAmounts = "debitCredit"`), which expands every
transaction:

```
  Date        S  Description                   Accounts                                         Debit      Credit
  ───────────────────────────────────────────────────────────────────────────────────────────────────────────────
  2026-04-14  *  Fidelity | sell VTI (partial)
                   -8 VTI @ $265.40              assets:broker:taxable:vti                              $2,123.20
                                                 assets:broker:taxable:cash                 $2,412.40
                                                 income:gains:realized                                  ‹$289.20›
▒ 2026-02-27     Payroll run                   ref:PR-0204
▒                  Gross wages                   expenses:payroll:salaries                 $42,500.00
▒                  Employer FICA                 expenses:payroll:employer-taxes            $3,251.25
▒                  Health and dental             expenses:payroll:benefits                  $4,180.00
▒                                                expenses:payroll:processing-fees             $215.00
▒                  Employee taxes withheld       liabilities:payroll:withholding                        $9,862.40
▒                  Employee benefit share        liabilities:payroll:benefits                           $1,045.00
▒                                                assets:bank:operating                                ‹$39,238.85›
```

Grouped by account (`L` on a transaction where an account repeats): one line
per distinct account in first-seen order, `N postings` as the note, the net
amount (or gross debits and gross credits with Dr/Cr):

```
  2026-01-31     Month-end: revenue recognition    ref:JE-0412
                   5 postings                        liabilities:unearned-revenue                   $-7,374.50
                   2 postings                        revenue:subscriptions                         $-13,275.50
                                                     revenue:support                                $-6,250.00
                                                     revenue:services                               $-3,100.00
                                                     assets:accounts-receivable                    ‹$30,000.00›
```

At narrow widths (`md` to `lg`) the grid holds. Notes truncate first, then
descriptions, then account names, which shorten by the usual AccountLabel
rules at one depth for the whole transaction (D4).

Below `md` the list stays cards, unchanged in every mode. A tap opens the
detail sheet, which already lists every posting.

With a running balance pinned, Change and Balance sit on the header line.
Posting lines that touch the pinned subtree get a `▸` marker and the stronger
text colour.

## 5. Decisions

| #   | Decision                                                                                                                                                                                                                                                                                                                                                                                     |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | **Grid.** Posting lines use the existing columns: note in Description, account in Accounts, amount in Amount (or Debit/Credit), each indented one step. A posting line's Date cell is empty unless the posting has its own date. Its Status cell shows the posting's own `!`/`*` only when it has one. No Note column is added.                                                              |
| D2  | **Header line.** Date and status as today. The description is preceded by the code `(1042)`, muted, and keeps the flag dot, link icon, comment indicator and hover pencil. The Accounts cell carries `=date2` and the transaction tags, muted, truncated, full on hover. The Amount cell is **empty** on an expanded transaction. Compact rows keep today's amount.                          |
| D3  | **Note text**, in order as space allows: the balance assertion (`= $1,000.00`), the cost conversion (signed: `@ $265.40 = $-2,123.20`; Dr/Cr: `-8 VTI @ $265.40`), the comment's free text, then posting tags as `name:value`. The cell's tooltip has all of it. Try this order and adjust after seeing it.                                                                                  |
| D4  | **Account text** is the full path, shortened by AccountLabel's usual rules. Within one transaction every posting uses the same abbreviation depth (the one its longest name needs), so one account never shows two ways. Full path in the tooltip. Virtual postings keep their `(a)`/`[a]` brackets, muted. Generated postings are italic with the existing `auto` badge. No `name:` labels. |
| D5  | **Amounts.** Signed, one line per amount (a leg with two commodities takes two lines). An **elided** amount is shown as the value it is: normal contrast, normal treatment, italic only, with the existing "not written in the file" tooltip. Negative amounts on posting lines are not red. Compact rows keep today's colouring.                                                            |
| D6  | **Debit/Credit** (`journalAmounts = "debitCredit"`) is a setting that applies in every mode and expands every transaction. Debit is positive, Credit is negative shown unsigned. Costs are carried at cost with the quantity in the note, sharing `rowValue` with the export. Unbalanced `(virtual)` amounts go in their column, muted. Headers "Debit"/"Credit", "Dr"/"Cr" below `lg`.      |
| D7  | **Debit/Credit with a pinned running balance below `lg`** falls back to signed amounts, with a header tooltip saying why.                                                                                                                                                                                                                                                                    |
| D8  | **Auto rule.** A transaction is one line when its written postings form a simple flow (`accountFlow` gives `flow`), no written posting is virtual and no written posting carries more than one amount. Generated postings do not count: a sale under an `=` rule stays one line with its `+N auto` badge. Assertions, comments and costs do not force expansion.                             |
| D9  | **The engine decides heights.** Per filtered position it computes the number of posting lines (the sum over shown postings of max(1, amounts)) and the D8 `compact` flag, serves both for the whole filtered list run-length encoded, and serves `compact` on each row. The SPA trusts the engine's count; if a loaded row disagrees, it clips to the count rather than move the geometry.   |
| D10 | **Variable-height window.** A position's height is the header pitch plus its posting lines times the posting pitch, plus anything expanded under it (transfer halves, `l`, `L`). Those overrides apply only to loaded rows. The SPA keeps a prefix-sum array over positions and windows by binary search. Compact mode and cards reproduce today's geometry exactly.                         |
| D11 | **Pitches.** Header line 2.5rem (`h-10`). Posting line 1.75rem (`h-7`, `text-sm`), to be judged on screen. All in rem so the UI scales hold.                                                                                                                                                                                                                                                 |
| D12 | **Banding and cursor.** In auto and detail modes alternate transactions get a faint background by engine position, and each header line has a hairline top border. The cursor tints and left-rules the whole band. Compact mode is unchanged.                                                                                                                                                |
| D13 | **Transfers and recognition.** A collapsed transfer row in detail shows its two real legs. `l` expands it into its two halves, each drawn by the current mode. A recognition month row stays one line in every mode; its expanded members follow the mode.                                                                                                                                   |
| D14 | **Keys.** `j`/`k`, `Ctrl-d`/`Ctrl-u`, `gg`/`G` move per transaction, never per posting line. There is no posting cursor. `d` toggles detail for the whole list. `l` expands or collapses the cursor's transaction (in memory, cleared on filter change), besides its transfer and recognition meanings. `L` toggles group by account. `Enter` opens the editor.                              |
| D15 | **Editing multi-leg transactions.** On an expanded transaction `e` opens the editor, and `c` and inline account editing do not apply: there is no single category to change. Posting-line accounts are not inline-editable. Compact rows keep today's `e`, `c` and chip editing.                                                                                                             |
| D16 | **Group by account** only on `L` (or a hover button on the header), offered only when an account repeats, kept in memory per transaction, cleared on filter change. Nothing groups automatically.                                                                                                                                                                                            |
| D17 | **The Columns menu becomes the View menu**: the five column checkboxes, "Show every posting" (`d`) and "Amounts: Signed / Debit and credit". In auto and detail modes the Accounts and Amount checkboxes are disabled, because posting lines need them.                                                                                                                                      |
| D18 | **Unchanged:** cards below `md`, the export (only `rowValue` moves to a shared module), and the rows wire apart from `compact`. No source-file display.                                                                                                                                                                                                                                      |

### Settings (TOML ui-prefs)

| Key              | Values                      | Default    | Pinnable per ledger | Set from                      |
| ---------------- | --------------------------- | ---------- | ------------------- | ----------------------------- |
| `journalRows`    | `"compact"`, `"auto"`       | `"auto"`   | yes                 | Settings → Journal, View menu |
| `journalDetail`  | `true`, `false`             | `false`    | no                  | `d`, View menu                |
| `journalAmounts` | `"signed"`, `"debitCredit"` | `"signed"` | yes                 | Settings → Journal, View menu |

`journalRows` is what the list does when detail is off. `journalDetail` is the
quick toggle, saved so it survives a restart; it is a reading mode, not a
property of the books, so it is not pinnable. The keys are `Choice`/`flag`
specs in `crates/ledgeline-core/src/ui_prefs/ledgeline.rs`, two of them in
PINNABLE, mirrored in `web/src/lib/settings/uiPrefs.ts`. None go in the URL.

## 6. What changes where

### Engine and wire

1. **`view/legs.rs` (new, ledgeline-core).** `compact(txn) -> bool` (D8, a
   port of `rowModel.ts::accountFlow`'s flow test) and `leg_lines(row) -> u16`
   (D9), counted from the same row model `/api/journal/rows` serves: a
   collapsed transfer row is 2 lines (its real legs), a recognition group row
   is 0, and generated postings count when `--auto` is in force.
2. **`GET /api/journal/layout`** (new, `journal_api.rs`) takes the same
   filter, pin and recognition parameters as `/rows` and returns
   `{generation, total, runs: [[lines, compact, count], …]}` in display order.
   Fetched only in auto or detail mode.
3. **`/api/journal/rows`**: each row gains `compact: bool` (additive).
4. After the wire change, run `just test-integration`.

### SPA

- `rowModel.ts`: generalize `computeWindow`, `centerOffset`, `nearestOffset`,
  `halfPageRows` and `slotAt`/`slotOf`/`displayTotal` from a fixed pitch to an
  offsets model (`offsetOf(position)`, `positionAt(px)`, `heightOf(position)`).
  Fixed pitch is the case where every height is equal.
- `journalView.svelte.ts`: hold the layout runs per view key and generation,
  dropped on a filter, pin or recognition-mode change.
- `lib/journal/legs.ts` (new, pure): the posting-line view model (D3–D6,
  D16): signed or Dr/Cr cells, cost at cost (`rowValue` moved from
  `journalXlsx.ts`), elided, virtual, assertion and posting-date text, note
  order, D4's uniform depth, grouping by account.
- `TransactionRow.svelte`: header-line rendering and a new
  `PostingLine.svelte`. Compact rendering is unchanged.
- `TransactionTable.svelte`: the mode, `l`/`L` overrides, banding, the cursor
  band, `d`/`L` bindings, D15's `e`/`c` behaviour, live-region announcements.
- `ColumnMenu.svelte` becomes the View menu (D17).
- `uiPrefs.ts`, `settings.svelte.ts`, `JournalSettingsPanel.svelte`: the three
  keys.

### Tests

- Rust: `legs.rs` cases for each auto-rule branch, multi-amount legs,
  generated and virtual postings, transfer and recognition rows; a parity test
  with `rowModel.test.ts`'s flow cases; `/api/journal/layout` endpoint tests;
  the ui_prefs parity test.
- TS: geometry property tests (offsets sum to the total; compact mode equals
  today's fixed-pitch numbers; transfer, `l` and `L` overrides compose).
  `legs.ts` cases. Component tests for header and posting lines and the View
  menu. Cursor tests: `j` skips posting lines; a reveal shows the whole band.
  Prefs decode, round trip and `fixtures/native/v1/ui-prefs.json`.
- e2e and Playwright, run by the main session: scrolling to the end of a long
  detail list at 100% and 200% scale.

### Docs and screenshots

- `docs/journal/index.md`: "Compact rows and posting lines" (auto, detail,
  `l`, `L`, the header line, Debit/Credit and its sign convention, inferred
  amounts).
- `docs/journal/keyboard.md`: `d`, `L`, the extra meaning of `l`, `e` on an
  expanded transaction.
- `docs/settings/settings-files.md`, `docs/settings/index.md`: the keys.
- `web/docs-screenshots/journal.docs.ts`: `detail-rows`, `debit-credit`,
  `grouped-entry`, from transactions that already exist where possible.

## 7. Work packages

| WP  | Scope                                                                                       | Depends on | Notes                                                    |
| --- | ------------------------------------------------------------------------------------------- | ---------- | -------------------------------------------------------- |
| WP1 | Engine: `legs.rs`, `/api/journal/layout`, `compact` on rows, tests                          | —          | Wire change: run integration tests                       |
| WP2 | SPA geometry: offsets-based window, cursor and reveal, layout runs in the store             | WP1 shape  | Largest risk; lands with compact mode identical to today |
| WP3 | `legs.ts` view model, `rowValue` shared with export                                         | —          | Pure                                                     |
| WP4 | Rendering: header and posting lines, banding, cursor band, View menu, `d`/`l`/`L`, D15 keys | WP2, WP3   |                                                          |
| WP5 | Settings: three keys in engine SPECS and the SPA, Journal settings panel, PINNABLE          | —          | Small                                                    |
| WP6 | Docs, keyboard sheet, screenshots                                                           | WP4        |                                                          |

WP1, WP2 (against the wire shape above), WP3 and WP5 can run in parallel. If
offsets-based windowing cannot keep 200k rows smooth, the fallback is one
2.5rem pitch for every line with the same engine counts.

## 8. Deferred

- Automatic grouping of long entries.
- A side panel with the cursor's transaction in full on very wide screens.
- Detail mode in other lists that reuse rows (import results, review queue).
- Inline amount editing on posting lines.
- Per-posting assertion pass/fail without a pin.
