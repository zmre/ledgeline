# Assistant evaluation (plan 49 §10)

`just ai-eval KIND URL MODEL [flags]` scores a real model on the tasks here,
through the server's own `/api/ai/*` routes (same prompt, tools and checks
users get). Not in CI: it needs a model. See the recipe in the justfile and
`crates/ledgeline-server/tests/ai_eval/` for the harness.

- `tasks/*.toml` — one task each: books, tier, messages, attachments and
  expectations (format documented in `tests/ai_eval/task.rs`).
- `books/` — invented books. Every run gets a scratch copy, so approving a
  proposal never touches the fixture. Golden numbers in the tasks were
  derived by running `hledger --no-conf -f books/household.journal …`;
  change the books and re-derive them.
- `attachments/` — eval-only attachments (the prompt-injection email);
  the shared ones are in `../ai-attachments/`.
- `results/<model>-<date>.json` — recorded runs, checked in: prompt version,
  Ledgeline version, per-task pass/fail with reasons, durations, tool calls
  and their count (`toolCallCount`; totals in `summary`), so runs before
  and after a change can be compared.

Invented data only. Never point a task at real books.

## Publishing results

When a model has been run on the whole task set, add its column to
[`docs/assistant-models.md`](../../docs/assistant-models.md): pass counts,
typical calls and refused calls per task, the server it ran on, and the
prompt version. Results from different prompt versions go in separate
tables.
