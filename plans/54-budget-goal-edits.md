# 54 — Budget goal edits: remove and change period from the goal modal

Plan, 2026-12-02. Branch `2026-12-02-budget-edits`, based on `main` (aac46e0a).
Decisions were settled in Patrick's review of the proposal on 2026-12-02.

## Summary

The goal modal gains a **Remove** button and, for goals Ledgeline wrote itself,
an editable **period**. Removing already works end to end; it was just not
reachable from the modal. A period change is a new server change kind, `move`,
that removes the goal from its rule and adds it to a rule of the new period in
**one** planned, verified, pinned write.

## 1. The ask

> i didn't see a way to delete a budget line item. nor did i see a way to
> convert it from monthly to annual. i created one, had meant to do annual but
> forgot, then couldn't correct the issue in the GUI.

## 2. Why it was missing

- **Remove.** `GoalRequest::Remove`, the wire's `{kind: "remove"}` and the
  page's `removeGoal` all exist. The UI offers Remove only in `GoalsPopover`
  (a table row with *several* goals) and in `BudgetEditor` (goals the table
  cannot show). A row with **one** goal opens `GoalModal`
  (`BudgetTable.svelte`), which has only Cancel and Save.
- **Period.** `GoalModal` sets `periodFixed = editing` on purpose. The period
  belongs to the `~` rule, not the line, so changing it means "leave
  `~ monthly`, join `~ yearly`". Doing that as two client requests is not
  atomic. The first write bumps the file's revision, and if the second one
  fails, the goal is gone.

## 3. Decisions

| #   | Question                                   | Decision                                                                                                                                                                                                                                                                            |
| --- | ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | Which goals can change period?             | Only unbalanced-virtual `(account)` goals (wire `unbalanced: true`), which is everything Ledgeline writes. A goal in a balanced rule keeps its period fixed: moving it would silently shrink the counter-leg and turn a real posting into a virtual one. The server refuses one too. |
| D2  | Does the amount convert on a period change? | No. The amount stays as typed and the user corrects it. The label already reads "Amount per year" etc., so the unit is visible.                                                                                                                                                     |
| D3  | Keyboard shortcut for Remove?              | None. The button is in the modal's tab order.                                                                                                                                                                                                                                       |

## 4. Work packages

### WP1 — Remove in the modal (UI only)

- `GoalModal.svelte`: when `editing` and the goal is editable, show **Remove**
  at the left of `modal-action`. It uses the same inline two-step as
  `GoalsPopover` ("Remove it?" / Remove / Keep) as modal-local state, with no
  `window.confirm`. Disabled while `saving`.
- A new `onRemove` prop. The page passes a handler that calls the existing
  `apply(journalId, {kind: "remove", index})` and closes the modal on success.
  On failure, `writeError` shows in the modal's existing alert.
- Tests: `GoalModal.svelte.test.ts` (new) covers: Remove shows only when
  editing, the two-step arm/Keep/confirm, and that the callback receives the
  goal.

### WP2 — `move`: an atomic period change (core and server)

- **Wire.** `WireChange::Move { index, period, value }`, where `period` is
  `daily|weekly|monthly|quarterly|yearly` and `value` is the entry magnitude,
  negated for income exactly like `set`. The commodity is the line's own.
- **Planning.** `goal_request` (budget_api) resolves the line and refuses
  unless:
  - the line is `PostingType::Virtual` (D1), and
  - the line is not locked, and its block is not locked, and
  - the new period differs from the block's. If it is the same, the client
    should have sent `set`, and this returns `400`.

  Then add `periodic::plan_move(doc, rules, index, period, amount)` in core. It
  plans `Remove{index}` and `AddBlock{period, description: <source rule's
  description>, account, amount}` separately against the **same** unedited doc
  and concatenates the edits into one `PeriodicPlan`. Their spans cannot
  overlap, because they are different blocks of different periods. A Delete
  that removes the source block's last posting removes the whole block; an
  AppendBlock writes at EOF or appends into the joinable block. Reusing the
  source description means the goal joins an existing `~ yearly <same
  description>` rule if there is one (`joinable_block`).
- **Refusals.** `DuplicateGoal` if the target rule already budgets the account,
  which already comes from planning `AddBlock`.
- **Verification.** `confirm_written_goal` gets a `Move` arm. In the reparsed
  journal, the goal's account reads back as the requested quantity under a
  rule of the new period, and no rule of the old period in this file still
  carries that line. Everything else (fingerprint check, `apply`, `verify`,
  whole-journal reparse, one `Vault::replace`) is the existing pipeline,
  unchanged.
- **Tests.**
  - Core: a merged plan from a monthly block of two goals into an existing
    yearly block; moving the only goal (source block deleted, new block at EOF);
    a duplicate target is refused; a real posting is refused.
  - Server (`budget_endpoints.rs`): a move round-trips; a duplicate is `400`;
    a stale revision is `409`; the route stays behind the token (it is the
    existing `PUT`).

### WP3 — Period picker when editing (UI)

- `GoalModal.svelte`: `periodFixed` becomes
  `editing && !(draft.goal.unbalanced && rule.period.simple !== null)`. When
  the period is editable, the existing `<select>` shows, seeded from the rule.
  Otherwise the badge stays, with a short reason in its `title`.
- `duplicate` also applies while editing once the period differs from the
  rule's. It uses the same `isBudgeted(account, period)` check, so Save is held
  instead of refused.
- `goalChange` (`target.ts`) returns `move` when editing and the period
  changed, and `set` otherwise. Covered in `target.test.ts`.
- `BudgetChange` type in `types.ts` gets the `move` variant.
- Docs: one paragraph on the Budget docs page saying Remove and period
  changes are in the goal dialog.
- e2e (budget spec): open the single-goal `expenses:travel` row and check
  that the period picker and the Remove two-step are offered, then cancel.
  **Deviation:** no save. `budget.e2e.ts` never writes, by design, because the
  engine runs over the committed `sample.journal`. The writes are covered by
  `budget_endpoints.rs`, as they are for every other budget change.

## 4a. Build notes (2026-12-02)

- The core change is `GoalRequest::Move` and `plan_move` in `periodic.rs`:
  `Remove` and `AddBlock` planned against the same doc and concatenated. No
  changes were needed to `apply`/`verify`.
- Moving a rule's last goal leaves the blank line that came before that rule.
  This is the same as a plain Remove today.
- Results: core 42 periodic tests (5 new), server 35 budget endpoint tests, web 4636
  unit/component tests, 7/7 budget e2e, plus `check`, `lint` and clippy, all
  green.

## 5. Out of scope

- Moving a goal between files, or into a rule with a different description.
- Converting the amount between periods (D2).
- Changing the period of goals in balanced rules (D1). The user edits the
  journal for those.

## 6. Follow-up: say which file is being edited (2026-12-02)

Patrick asked how a user knows which file a goal lives in, for example with
more than one `budget.journal` or a budget per year. The tab only sees `~`
rules in the open journal and the files it `include`s, and the UI showed
nothing but a bare file name in one tooltip. Built, UI only:

- `goalDestination` (`target.ts`) gives the goal dialog a line that follows the
  period field: "Saved in 2026/budget.journal · line 12 · “household budget”",
  "Moves to … in …", "Joins … in …", or "Starts a new ~ yearly rule … at the end
  of …". It resolves the target the same way `goalChange` does.
- `BudgetEditor` shows **Goals from** with each rule-holding file's path,
  relative to the main journal (`journalId`), not the bare name.
- The goals-list tooltip uses that path too.
- Docs paragraph in `docs/budget.md`. Unit, component and e2e coverage.
