# Frozen sample for the captured TypeScript goldens

`sample-ts-capture.journal` is `fixtures/sample.journal` exactly as it was when
the SPA's TypeScript output was captured into these goldens (before the sample
gained its budget and subscriptions):

- `fixtures/journal-view/{view,rows,charts,checks,cash-balances}.json`
- `fixtures/budget-summary/{budget-summary,budget-listing}.json`
- `fixtures/journal-meta/cases.json`

The TypeScript they were captured from is gone, so those goldens cannot be
regenerated, and they name this copy instead of the live sample. Never edit
it: a change here makes every one of them wrong with no way to recapture.
