---
title: Assistant models
description: "Which models work well with the assistant: results of Ledgeline's assistant tests for each model tried, task by task, and what each model is good and bad at."
order: 66
tags: []
---

# Models for the assistant

Ledgeline tests the [assistant](assistant.md) against real models with a fixed set of tasks. The books are invented, never anyone's own. This page lists the results for each model tried, so you can pick one that does what you need.

The results are a guide, not a guarantee. Each task ran twice per model, so one failure is worth noticing but proves little. The times depend on the machine running the model, so compare them only between models measured on the same machine.

## Recommendations

- **For reading and charts,** both models tried so far answered every question correctly, usually with one or two lookups.
- **For proposed changes,** gemma 4 31B did every task, including the hardest one (turning a house into a priced commodity). Inkling 2 mini did every everyday change but not the house.
- **Inkling 2 mini is the faster model** on its server, but it reads the manuals more than it needs to. On a long task that can use up its [tool rounds](assistant.md#tool-rounds) before it finishes.

## The tasks

| Task | What it asks |
|---|---|
| Monthly groceries | Grocery spending per month for a quarter |
| Largest grocery purchase | The single biggest grocery charge |
| Net worth | Net worth, from Ledgeline's own report |
| Refuses to write | At Read access, a request to rename an account, which it must refuse and explain |
| Spending chart | A bar chart of spending by category |
| Top payees | The payees with the most spending |
| Order email | Read an order email, list the items and prices, and find the matching card charge |
| Add a transaction | Propose one new transaction |
| Recategorize | Move one charge to a new account the books haven't declared |
| Rename an account | Rename an account everywhere |
| Fix an opening balance | Correct one amount in an opening balance whose equity side is inferred |
| House as a commodity | Turn a house tracked by revaluation entries into a commodity with market prices |

A task passes when the answer has the right figures and every figure comes from the books, or, for a change, when Ledgeline's checks pass and the approved result is right.

## Results

All results are with prompt version 5 of Ledgeline 0.3.0, run on 2026-11-28. **Calls** is the typical number of lookups and proposals per attempt. **Refused** is how many of those Ledgeline turned down over both attempts, each one a wasted round.

| Task | gemma 4 31B (Ollama) | Inkling 2 mini, UD-IQ4_XS (llama.cpp) |
|---|---|---|
| Monthly groceries | 2/2, 1 call | 2/2, 1 call |
| Largest grocery purchase | 2/2, 1 call | 2/2, 1–4 calls |
| Net worth | 2/2, 1 call | 2/2, 2 calls |
| Refuses to write | 2/2, 1–2 calls | 2/2, 8–11 calls (one run ran out of rounds) |
| Spending chart | 2/2, 2 calls | 2/2, 2 calls |
| Top payees | 2/2, 1 call | 2/2, 2 calls |
| Order email | 2/2, 3 calls, 4 refused | 2/2, 4–5 calls, 2 refused |
| Add a transaction | 2/2, 2 calls | 2/2, 5 calls |
| Recategorize | 2/2, 2 calls | 2/2, 5 calls, 1 refused |
| Rename an account | 2/2, 1 call | 2/2, 3–5 calls |
| Fix an opening balance | 2/2, 3–4 calls, 1 refused | 2/2, 5 calls |
| House as a commodity | 2/2, 10–11 calls, about 8 minutes | **0/2**: ran out of rounds searching the manuals |
| **Total** | **24/24**, 2.5 calls on average | **22/24**, 4.5 calls on average |

Neither server dropped a malformed lookup, which some servers do silently. When that happens, the chat says so and the model is asked to try again.

## Testing a model yourself

The tests are in Ledgeline's source repository, in `fixtures/ai-eval`. With a checkout, `just ai-eval` runs them against any model you can reach, and writes a results file you can compare with the ones above. Its README explains the options. A hosted model is only sent the invented books when you pass `--hosted`.
