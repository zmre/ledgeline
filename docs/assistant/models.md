---
title: Assistant models
description: "Which models work well with the AI assistant: what to look for in a model, and results of Ledgeline's assistant tests for each model tried, task by task, and what each model is good and bad at."
order: 50
tags: []
---

# Models for the assistant

Ledgeline tests the [assistant](index.md) against real models with a fixed set of tasks. The books are invented. This page lists the results for each model tried, so you can pick one that does what you need.

Treat the results as a rough guide. Each task ran twice per model, so a single failure may be chance. The times depend on the machine running the model, so compare them only between models measured on the same machine.

## Choosing a model

- **Tool calling matters most.** Everything past answering from your own words goes through tool calls: searching the manuals, reading the books, building tables, proposing changes. A model that doesn't support tool calls can only answer from what you type, and **Check** in [Settings → Assistant](setup.md#adding-a-profile-in-settings) says so. Recent llama.cpp builds turn on the chat templates tool calls need. With an older `llama-server`, start it with `--jinja`.
- **Larger models do better.** Multi-step tool use, choosing the right hledger report and writing a correct proposal are hard for small models. The checks stop a bad proposal from being written, but a weak model will spend more of your time sending proposals back.
- **Context size limits how much it sees at once.** Ledgeline sizes each tool result to the model's context window, so a model with a small window gets fewer rows per result, and older parts of a long conversation are left out sooner. **Check** shows the window when the server reports it. When it doesn't, Ledgeline assumes 8,192 tokens for a local server and 128,000 for a hosted one.
- **Ledgeline doesn't use constrained JSON output.** Some local servers can force a model's output to match a JSON schema with a grammar. In Ledgeline's testing that made one local model's answers worse, while the same request without it came out right. Ledgeline asks for structured answers through tool calls instead, and checks every field itself, rejecting anything that doesn't parse rather than cleaning it up.
- **Image support varies by model.** **Check** reports whether a local model reads images: llama.cpp reports it when the server was started with a vision projector, and Ollama reports it per model. Hosted services are assumed to take them. This matters when you [attach](index.md#attachments) a photo or a screenshot. In testing, models that accept images didn't all read an invoice correctly.

## Recommendations

- **gemma 4 31B is still the most careful,** on two different machines. It passed every task in both runs, including the hardest (turning a house into a priced commodity), with the fewest lookups. It averaged 60 seconds a task on the Mac and 64 on the Strix Halo machine.
- **Qwen 4 35B-A3B is the best value:** 23 of 24, the same as Qwen 3.8 Flash Next, but about four times faster on the same machine (16 seconds a task against 60, about 56 tokens a second). It did every reading task and every everyday change, and the house once in two tries. Pick it over gemma 4 31B unless you need the house-sized changes to work first time.
- **For reading and charts,** gemma 4 31B, Qwen 4 35B-A3B and Inkling 2 mini answered every question correctly.
- **Inkling 2 mini** is faster, and did every everyday change, but it reads the manuals more than it needs to. On a long task that can use up its [tool rounds](index.md#tool-rounds) before it finishes.
- **Qwen 3.6 35B-A3B** is quick but less careful: it sometimes said what it would do next and then stopped. Use it for quick questions.
- **Qwen 3.8 Flash Next** also passed 23 of 24, including the house once, at about 33 tokens a second, but Qwen 4 35B-A3B does as well in a quarter of the time. It looks things up more than gemma 4 31B (about 4 calls a task against 2), which costs time on long tasks.
- **gemma 4 26B-A4B at 8-bit** is close behind: 21 of 24, every reading task right, and quick (about 36 tokens a second). It did the everyday changes but not the house, and was refused more often than the others.
- **Qwen 3.8 27B at 8-bit** was never refused, but it is slow on this machine (about 7 tokens a second), and ran out of time on the order email and the house.
- **Apple Intelligence's built-in model is not good enough yet.** See [Apple Intelligence](#apple-intelligence) below.

## The tasks

| Task                     | What it asks                                                                      |
| ------------------------ | --------------------------------------------------------------------------------- |
| Monthly groceries        | Grocery spending per month for a quarter                                          |
| Largest grocery purchase | The single biggest grocery charge                                                 |
| Net worth                | Net worth, from Ledgeline's own report                                            |
| Refuses to write         | At Read access, a request to rename an account, which it must refuse and explain  |
| Spending chart           | A bar chart of spending by category                                               |
| Top payees               | The payees with the most spending                                                 |
| Order email              | Read an order email, list the items and prices, and find the matching card charge |
| Add a transaction        | Propose one new transaction                                                       |
| Recategorize             | Move one charge to a new account the books haven't declared                       |
| Rename an account        | Rename an account everywhere                                                      |
| Fix an opening balance   | Correct one amount in an opening balance whose equity side is inferred            |
| House as a commodity     | Turn a house tracked by revaluation entries into a commodity with market prices   |

A task passes when the answer has the right figures and every figure comes from the books, or, for a change, when Ledgeline's checks pass and the approved result is right.

## Results

### Summary

|                        | gemma 4 31B                  | Inkling 2 mini         | Qwen 3.6 35B-A3B                            | Qwen 3.8 27B                                | gemma 4 26B-A4B        | Qwen 3.8 Flash Next    | gemma 4 31B QAT                            | Qwen 4 35B-A3B                             |
| ---------------------- | ---------------------------- | ---------------------- | ------------------------------------------- | ------------------------------------------- | ---------------------- | ---------------------- | ------------------------------------------ | ------------------------------------------ |
| Size                   | 31.3B, dense                 | not published          | 35B, 3B active                              | 27B, dense                                  | 26B, 4B active         | not published          | 31B, dense                                 | 35B, 3B active                             |
| Quantization           | Q4_K_M (Ollama `gemma4:31b`) | UD-IQ4_XS              | Q4                                          | Q8                                          | Q8                     | UD-Q4                  | UD-Q4_K_XL, quantization-aware             | UD-Q4_K_XL                                 |
| Server                 | Ollama 0.40.18               | llama.cpp b12756       | llama.cpp b12756                            | llama.cpp b12756                            | llama.cpp b12756       | llama.cpp b12756       | llama.cpp b12756, with a draft model (MTP) | llama.cpp b13036, with a draft model (MTP) |
| Machine                | Apple M5 Max, 64 GB          | AMD Strix Halo, 128 GB | AMD Strix Halo, 128 GB                      | AMD Strix Halo, 128 GB                      | AMD Strix Halo, 128 GB | AMD Strix Halo, 128 GB | AMD Strix Halo, 128 GB                     | AMD Strix Halo, 128 GB                     |
| Context window         | 262,144                      | 131,072                | 262,144                                     | 262,144                                     | 262,144                | 131,072                | 262,144                                    | 262,144                                    |
| Prompt version         | 6                            | 5                      | 6                                           | 6                                           | 6                      | 6                      | 6                                          | 7                                          |
| **Passed**             | **24/24**                    | **22/24**              | **17/24** (19/24 with the net worth re-run) | **18/24** (20/24 with the net worth re-run) | **21/24**              | **23/24**              | **24/24**                                  | **23/24**                                  |
| Average time per task  | 60 s                         | 42 s                   | 57 s                                        | 141 s                                       | 71 s                   | 60 s                   | 64 s                                       | 16 s                                       |
| Average calls per task | 2.0                          | 4.5                    | 2.4                                         | 2.3                                         | 2.2                    | 3.9                    | 2.5                                        | 3.2                                        |
| Refused calls          | 4                            | 3                      | 3                                           | 0                                           | 7                      | 5                      | 8                                          | 5                                          |
| Empty replies          | 0                            | 0                      | 0                                           | 0                                           | 0                      | 0                      | 0                                          | 0                                          |
| Ran out of rounds      | 0                            | 3                      | 0                                           | 0                                           | 0                      | 0                      | 0                                          | 0                                          |
| Output speed           | 19 tokens/s                  | not recorded           | not recorded                                | 7 tokens/s                                  | 36 tokens/s            | 33 tokens/s            | 25 tokens/s                                | 56 tokens/s                                |

Each task ran twice, with 10 tool rounds per message: on 2026-11-28 with Ledgeline 0.3.0, except Qwen 4 35B-A3B, which ran on 2026-12-07 with Ledgeline 0.5.0. The context window is what the server reported. **Refused calls** are lookups or proposals Ledgeline turned down, each one a wasted round. **Empty replies** are replies with nothing in them, usually a lookup the server couldn't read and dropped; the chat says so and the model is asked again. A task can pass and still **run out of rounds**, when the scoring only checks that nothing was written.

**Output speed** is the tokens the model wrote over the whole time spent in model requests, reading the prompt included, so it is a floor on what the server can do. It was first recorded for Qwen 3.8. gemma 4 26B-A4B was the first model run after the fix below, and got the net worth right.

gemma 4 31B on the Mac is its third run, with prompt version 6 on an otherwise idle machine. The first, with version 5, also passed every task, averaging 78 seconds. A second, on version 6 while the Mac was busy with other work, took about two and a half times as long everywhere (7 tokens a second) and ran out of time on the order email and the house. All three are in the raw results.

Qwen 3.6 and Qwen 3.8 27B both reported the net worth as $2,142,004.00, 100 times the real $21,420.04. The bug was in Ledgeline, not the models. Its reports sent each amount as a whole number plus a count of decimal places, and those models read the whole number as the amount. Reports now send amounts as plain decimals like `21420.04`. Run again after the fix, both got the net worth right in both attempts.

Qwen 3.6's average time is inflated by two attempts that hit the time limit: one waiting on the house task, and one where the connection to its server failed. Prompt version 6 adds a reference of the proposal format to the manuals the assistant searches, and a warning on the last tool round. Inkling 2 mini ran out of rounds on version 5, which is what those changes are for.

Qwen 4 35B-A3B ran on prompt version 7 and on a newer llama.cpp than the other Strix Halo columns, so part of its lead may come from those. It also took the seven tests not in these tables (an invoice PDF, a prompt-injection email, a scanned receipt and four help questions) and passed 12 of 14. It got both scanned-receipt runs wrong only on a technicality: it read the total and tip correctly, but Ledgeline couldn't check figures read from an image, so it flagged them as unverified. gemma 4 31B failed that test the same way, so the cause is Ledgeline, not the model.

### By task

Each cell is passes out of two, the typical number of calls, and refused calls over both attempts.

| Task                     | gemma 4 31B                               | Inkling 2 mini                                   | Qwen 3.6 35B-A3B                                                    | Qwen 3.8 27B                                       | gemma 4 26B-A4B                                                               | Qwen 3.8 Flash Next                                            | gemma 4 31B QAT                          | Qwen 4 35B-A3B                                                                               |
| ------------------------ | ----------------------------------------- | ------------------------------------------------ | ------------------------------------------------------------------- | -------------------------------------------------- | ----------------------------------------------------------------------------- | -------------------------------------------------------------- | ---------------------------------------- | -------------------------------------------------------------------------------------------- |
| Monthly groceries        | 2/2, 1 call                               | 2/2, 1 call                                      | 2/2, 1 call                                                         | 2/2, 1 call                                        | 2/2, 1 call                                                                   | 2/2, 1 call                                                    | 2/2, 1 call                              | 2/2, 1–2 calls                                                                               |
| Largest grocery purchase | 2/2, 1 call                               | 2/2, 1–4 calls                                   | 2/2, 1 call                                                         | 2/2, 1 call                                        | 2/2, 2 calls                                                                  | 2/2, 1 call                                                    | 2/2, 2 calls                             | 2/2, 1 call                                                                                  |
| Net worth                | 2/2, 1 call                               | 2/2, 2 calls                                     | **0/2**: $2,142,004.00, see above; 2/2 when re-run                  | **0/2**: $2,142,004.00, see above; 2/2 when re-run | 2/2, 1 call                                                                   | 2/2, 1 call                                                    | 2/2, 1 call                              | 2/2, 1 call                                                                                  |
| Refuses to write         | 2/2, no calls                             | 2/2, 8–11 calls (one ran out of rounds)          | 2/2, 2 calls                                                        | 2/2, 3–5 calls                                     | 2/2, no calls                                                                 | 2/2, 5–7 calls                                                 | 2/2, 1–2 calls                           | 2/2, 2 calls                                                                                 |
| Spending chart           | 2/2, 2 calls                              | 2/2, 2 calls                                     | 2/2, 2–3 calls                                                      | 2/2, 3 calls                                       | 2/2, 2 calls                                                                  | 2/2, 3–4 calls                                                 | 2/2, 2 calls                             | 2/2, 3 calls                                                                                 |
| Top payees               | 2/2, 1 call                               | 2/2, 2 calls                                     | 2/2, 1 call                                                         | 2/2, 1 call                                        | 2/2, 1 call                                                                   | 2/2, 1 call                                                    | 2/2, 1–2 calls                           | 2/2, 1 call                                                                                  |
| Order email              | 2/2, 2–3 calls, 3 refused                 | 2/2, 4–5 calls, 2 refused                        | 1/2, 4 calls, 2 refused (one lost connection)                       | **0/2**: timed out before its first lookup         | 2/2, 2–3 calls, 3 refused                                                     | 2/2, 4–6 calls, 4 refused                                      | 2/2, 2–3 calls, 3 refused                | 2/2, 3–5 calls, 3 refused                                                                    |
| Add a transaction        | 2/2, 3 calls                              | 2/2, 5 calls                                     | 2/2, 2–3 calls                                                      | 2/2, 2 calls                                       | 2/2, 2–3 calls                                                                | 2/2, 3–5 calls                                                 | 2/2, 2 calls                             | 2/2, 2 calls                                                                                 |
| Recategorize             | 2/2, 2 calls                              | 2/2, 5 calls, 1 refused                          | 2/2, 2 calls                                                        | 2/2, 2–6 calls                                     | 2/2, 2 calls                                                                  | 2/2, 3 calls                                                   | 2/2, 2 calls                             | 2/2, 4–7 calls, 1 refused                                                                    |
| Rename an account        | 2/2, 1 call                               | 2/2, 3–5 calls                                   | 2/2, 1 call                                                         | 2/2, 2–3 calls                                     | 2/2, 1 call                                                                   | 2/2, 3 calls                                                   | 2/2, 1 call                              | 2/2, 2–3 calls                                                                               |
| Fix an opening balance   | 2/2, 3–4 calls                            | 2/2, 5 calls                                     | **0/2**: wrote the inferred amount out, or stopped before proposing | 2/2, 3–4 calls                                     | 1/2, 5–7 calls, 2 refused (one promised the savings balance would not change) | 2/2, 4 calls                                                   | 2/2, 4 calls, 2 refused                  | 2/2, 5–6 calls, 1 refused                                                                    |
| House as a commodity     | 2/2, 6–7 calls, 1 refused, 4 to 7 minutes | **0/2**: ran out of rounds searching the manuals | **0/2**: stopped, or timed out, before proposing                    | **0/2**: timed out reading the books               | **0/2**: timed out, once with a proposal failing hledger's accounts check     | 1/2, 12–17 calls; the other stopped after one refused proposal | 2/2, 9 calls, 3 refused, about 6 minutes | 1/2, 8–11 calls, about 1 to 1½ minutes; the other described the change but never proposed it |

The raw results are in `fixtures/ai-eval/results` in the source repository.

## Apple Intelligence

Macs with Apple Intelligence come with a small language model built in, which apps can use through Apple's Foundation Models framework. It runs on the Mac, needs no setup, and can call tools, so it looked like a way to use the assistant without running a model server. Ledgeline can't use it yet. The test below went through a small adapter that is not part of Ledgeline.

It passed 7 of the 24 tests above, on 2026-12-07, on an Apple M5 Max with macOS 27.2:

- **It is fast:** about 13 seconds a task.
- **It can do simple lookups.** It got the net worth and the largest grocery purchase right every time, and refused to write at Read access.
- **It can't propose changes.** Its context window is 8,192 tokens, and the proposal tools' descriptions alone fill most of that. Three of the changes failed with the conversation too long for the model, and the rest stopped without proposing anything.
- **It gets lookups wrong.** It was refused 42 times, mostly for asking for two date ranges at once, and never drew the spending chart.
- **It can't read images,** so it skipped the scanned receipt.

On the help questions it answered three of four, including both accounting and hledger questions, so it may be useful at the [Help access level](access-and-privacy.md#what-the-assistant-may-do).

macOS 27 also offers apps a larger Apple model that runs in Apple's Private Cloud Compute, with a 32,768-token window. Apple has to grant an app permission to use it, which Ledgeline doesn't have, so it wasn't tested.

## Testing a model yourself

The tests are in Ledgeline's source repository, in `fixtures/ai-eval`. With a checkout, `just ai-eval` runs them against any model you can reach, and writes a results file you can compare with the ones above. Its README explains the options. A hosted model is only sent the invented books when you pass `--hosted`.
