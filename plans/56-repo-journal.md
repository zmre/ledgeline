# Plan 56 — `ledgeline-repo-journal`: a git + GitHub activity journal

Status: design 2026-12-06. A side tool, not a Ledgeline feature: it writes an
hledger journal of a repository's activity, so we can (a) track Ledgeline's own
repo and (b) see how Ledgeline copes with a journal that holds no money at all.

Starting point: hledger's
[version-control stats recipe](https://hledger.org/reporting-version-control-stats.html)
(one `(project) 1` posting per commit, header written by hand). This goes
further: issues, PRs, commits with lines by file type, stars, forks, watchers
and traffic. No header to write by hand, and every run appends only what's new.

## Decisions

- **D1 — Rust, in the workspace, `publish = false`.** Crate at
  `crates/ledgeline-repo-journal/` (D11). A bash + jq script can't diff against the journal's
  existing state cleanly. No Python. It shells out to `git` and to `gh api
  graphql`, because `gh` already does auth, paging and rate-limit errors, so
  the tool adds no HTTP client and handles no tokens. Its deps are
  `ledgeline-core` (to read the existing journal), `clap`, `serde_json` and
  `chrono`, and all are already in Cargo.lock.
- **D2 — The journal is the state.** No sidecar file and no config. Each run
  parses the target file with `ledgeline_core::parse::parse_journal`, works
  out what is already recorded from tags, and appends only what's missing.
  If the file doesn't exist, the run writes the header and backfills
  everything it can reach. Re-running with nothing new appends nothing.
- **D3 — Accounts mirror the remote**, so per-repo files never clash when they
  are `include`d together: `github:OWNER:REPO:…` (a later `gitlab:` host fits
  the same scheme). The prefix `P` below is `github:zmre:ledgeline`.
- **D4 — Unbalanced virtual postings `(acct)`.** These are counters, not
  transfers, so there is no meaningful other side. This is hledger's own idiom
  for VCS stats and what timedot produces. It keeps every number positive
  ("closed last week" is `bal closed`, no `--invert`). Accounts are declared
  with **no type**, so the journal never leaks into balance-sheet or income
  reports if it is included in money books. Typing them is a deliberate
  future experiment (see Discussion).
- **D5 — One commodity per unit**: `issue`, `pr`, `commit`, `line`, `star`,
  `fork`, `watcher`, `view`, `clone`, `visitor`. A depth-1 total can't add
  stars to lines. Declared `commodity 1. issue` and so on; hledger 2 requires
  the decimal mark in the declaration. Repeating the same directive in
  sibling included files is fine (verified on hledger 2.0).
- **D6 — Stocks carry `=` assertions.** These are `issues:open`, `prs:open`,
  `stars`, `forks` and `watchers`, plus `loc:total:*` on a true-up. The
  asserted value is the running balance in hledger's order (date, then file
  order). The tool writes an assertion only when the new posting's date is on
  or after the last date already posted to that account. Otherwise an
  out-of-order append could break a later assertion.
- **D7 — Users are GitHub logins** in tag `user:` and as the payee. The
  description is `LOGIN | Note`, so hledger's `payees` report and Ledgeline's
  payee features show who did what. Commit logins come from GitHub's commit
  history, matched by oid. The fallback chain is: a
  `NNN+login@users.noreply.github.com` email, then an email→login map learned
  from other commits, then the git author name with spaces turned into `-`.
- **D8 — Dates are local dates** of the event timestamp. For git that is
  `%ct`, the committer time, which is closest to when the commit landed.
  Traffic is the exception: GitHub buckets it by UTC day, so the date is
  written as given.
- **D9 — Commits come from the default branch**, `origin/<default>`, or
  `--ref`. They don't come from HEAD, because a pre-push run on a feature
  branch would otherwise record commits that later get rebased or squashed
  away. `--fetch` runs `git fetch origin <branch>` first.
- **D10 — `git.journal` lives at the repo root and is committed; it is
  refreshed at release time, not on pre-push.** (Superseded the first draft,
  "never in the repo", 2026-12-06.) The pre-push hook fails if a push modifies
  the tree, so `just git-journal` is a release-checklist step:
  `scripts/release.sh set` and the `/release-notes` skill both remind you.
  The tool leaves its own journal's lines out of `loc:`.
- **D11 — Shipped by Nix as `ledgeline-repo-journal`.** Renamed from
  `repo-journal` so tab completion finds it beside `ledgeline`, and moved
  from `scripts/` to `crates/`. `.#ledgeline-repo-journal` builds it alone
  (also a `nix run` app), and the default installs (`macDist`, `linuxDist`)
  put it on PATH. Its wrapper appends `git` and `gh` to PATH. Not in the
  DMG or MSI, and not on crates.io (`publish = false`, excluded from
  `just package-crates`).

## Journal shape

```journal
; Activity of github.com/zmre/ledgeline, written by ledgeline-repo-journal.
; Re-run `ledgeline-repo-journal sync --file THIS` to append what's new.
commodity 1. issue
…
account github:zmre:ledgeline:issues:opened
…

2026-11-30 alice | Opened issue #12: Crash on empty file  ; issue:12, event:opened, user:alice, label:bug
    (github:zmre:ledgeline:issues:opened)      1 issue
    (github:zmre:ledgeline:issues:open)        1 issue = 3 issue

2026-12-01 zmre | Closed issue #12: Crash on empty file  ; issue:12, event:closed, user:zmre
    (github:zmre:ledgeline:issues:closed:completed)  1 issue
    (github:zmre:ledgeline:issues:open)             -1 issue = 2 issue

2026-12-02 zmre | Windows: a canonical path is a local disk  ; hash:8f2315…(full), user:zmre, coauthor:Claude
    (github:zmre:ledgeline:commits)            1 commit
    (github:zmre:ledgeline:loc:added:rs)     12 line
    (github:zmre:ledgeline:loc:removed:rs)    3 line
    (github:zmre:ledgeline:loc:total:rs)      9 line

2026-12-02 colindean | Starred  ; event:starred, user:colindean
    (github:zmre:ledgeline:stars)              1 star = 9 star
```

Accounts (under P):

| Account                                         | Unit    | Meaning                                                                |
| ----------------------------------------------- | ------- | ---------------------------------------------------------------------- |
| `issues:opened`                                 | issue   | flow: issues opened (and reopened)                                     |
| `issues:open`                                   | issue   | stock: currently open, asserted                                        |
| `issues:closed:{completed,not-planned,duplicate}` | issue | flow: closed, by reason (a null reason counts as completed)            |
| `prs:opened` / `prs:open`                       | pr      | as for issues                                                          |
| `prs:merged` / `prs:closed`                     | pr      | flow: merged, or closed without merging                                |
| `commits` / `merges`                            | commit  | non-merge and merge commits, kept apart                                |
| `loc:added:EXT` / `loc:removed:EXT`           | line    | flow, from `--numstat` (binary `-` rows skipped)                       |
| `loc:total:EXT`                                | line    | stock: added − removed, trued-up to the ref's tree (see below)         |
| `stars` / `forks` / `watchers`                  | star…   | stock, ±1 per user, asserted                                           |
| `traffic:views` / `traffic:unique-viewers`      | view / visitor | per complete UTC day (GitHub keeps only 14 days); uniques don't add across days |
| `traffic:clones` / `traffic:unique-cloners`     | clone / visitor | same                                                           |

- **Events:** an issue or PR is a timeline: opened (createdAt, author), then
  `ClosedEvent`, `ReopenedEvent` and `MergedEvent` in order, each with its
  actor. A reopen is `opened +1` and `open +1`, tag `event:reopened`. The tool
  takes the N events already recorded for `issue:N` (counted by
  `event:`-tagged transactions) and appends `events[N..]`. A deleted or
  transferred issue simply stops changing.
- **Tags:** issues and PRs carry labels as repeated `label:` tags; commas
  become `-`. A merge commit gets `merge:` and posts to `merges` with no line
  postings. Co-authors come from `Co-authored-by:` trailers as `coauthor:NAME`.
- **Description safety:** hledger ends the description at `;`, so `;` becomes
  `,`. Newlines are collapsed and the text is trimmed. Tag values lose commas.
- **EXT:** the lowercased extension of the file's final name; for a rename,
  `dir/{a.js => b.ts}` resolves to the new path. Files with no extension use
  `noext`. A name that is all dot-file, like `.gitignore`, uses `gitignore`.
  Account-unsafe characters are dropped.
- **LOC true-up:** after appending commits, the tool compares each EXT's
  `loc:total` total with `git diff --numstat <empty-tree> <ref>`. Conflict
  resolutions in merges and extension-changing renames make the two drift; on
  this repo the drift is 9 lines in 932 k. Only for EXTs that differ, it writes
  one `Lines of code at <short hash>` transaction (tag `event:loc`) with
  `(P:loc:total:EXT)  Δ line = TOTAL line`.
- **New accounts:** an EXT seen for the first time has its `account`
  declarations appended just before the transactions that use it, so
  `hledger check --strict` keeps passing.
- **Star/fork/watcher diff:** GitHub's current set is compared with the
  journal's per-user net. A new user gets +1, dated `starredAt` or the fork's
  `createdAt`. A user who left gets −1, dated today, `event:unstarred` and so
  on. Watchers have no timestamp, so they are dated today. If the repo's count
  matches the journal's, the list isn't fetched.
- **Traffic:** only days before today (UTC) that aren't already recorded.
  Without push access, which gives a 403, the section is skipped with a
  notice.
- **Incremental GitHub reads:** GraphQL, paged by hand so a run can stop early.
  Issues use `filterBy:{since}`; PRs are ordered by `UPDATED_AT DESC` and the
  run stops before the cutoff. The cutoff is the latest issue/PR date already
  in the journal minus 2 days; correctness still comes from the event diff.
- **Order:** the whole batch is sorted by timestamp before it is written, so
  the file stays chronological.

## CLI

```
ledgeline-repo-journal sync --file PATH [--repo OWNER/REPO] [--git-dir DIR] [--ref REF]
                  [--fetch] [--no-git] [--no-github] [--dry-run]
```

`--repo` defaults to the `origin` remote's GitHub owner/repo. `--dry-run`
prints what would be appended. Several repos form one journal through a
top-level file:

```journal
include github-zmre-ledgeline.journal
include github-zmre-other.journal
```

## Wiring into Ledgeline

- `just git-journal` runs `cargo run -q -p ledgeline-repo-journal -- sync
  --fetch --file git.journal` at the repo root. Run it before tagging a
  release (D10).
- Reports → Accounts gained a commodity filter, a line chart with a running
  total toggle, and Daily/Weekly intervals; Holdings, Problems and price
  fetching skip "counting units" (commodities only ever in virtual
  postings).

## Questions this journal should answer

```sh
hledger -f git.journal bal -M closed tag:user=zmre        # what I closed, monthly
hledger -f git.journal bal -W -p lastweek 'closed$|merged$' # closed+merged last week, all repos
hledger -f git.journal bal -H -M 'issues:open$' stars     # open issues and stars over time
hledger -f git.journal bal -H loc:total --depth 6        # LOC by file type
hledger -f git.journal bal -M loc:added --pivot user     # lines added per person per month
hledger -f git.journal bal commits -Y --pivot coauthor    # AI co-authored commit share
```

## Discussion (not built)

How Ledgeline shows non-money journals, and whether it should do more, is
recorded after the first real run. See the conversation summary in the PR.

## Build log (2026-12-06)

- Lines of code are under `loc:` (`loc:added`, `loc:removed`, `loc:total`)
  rather than the planned `code:`. `code:` is hledger's transaction-code query
  prefix, so `bal code:lines` matched nothing and printed no error.
- GitHub records a merge as a `MergedEvent` plus a `ClosedEvent` at the same
  instant. The tool drops the close that sits next to a merge, so a merged PR
  counts once.
- Git history says `dependabot[bot]` and GitHub's events say `dependabot`. The
  tool drops the `[bot]` suffix so both are one login.
- A global gitignore rule, `*-journal`, hid `crates/ledgeline-repo-journal/`. The repo's
  `.gitignore` un-ignores it.
- Labels go on every event of an issue or PR, so `tag:label=bug` matches
  closes too.
- Traffic is one transaction per day per kind, with payee `github`. Days with
  no traffic are skipped.
- The LOC true-up has payee `git` and tag `rev:`, and is dated at the tip
  commit.
