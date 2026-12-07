# ledgeline-repo-journal

Writes an hledger journal of a repository's activity: commits with lines
added and removed by file type, issues, pull requests, stars, forks, watchers
and traffic. Each run reads the journal back, works out what is already
recorded, and appends only what's new. There is no state file and no config.
The design is in [plans/56-repo-journal.md](../../plans/56-repo-journal.md).

Every posting is an unbalanced virtual posting `(account)`, one commodity per
unit (`issue`, `pr`, `commit`, `line`, `star`, …). Accounts sit under
`github:OWNER:REPO:` and carry no type, so including the file in money books
leaves the balance sheet alone. Stocks (`issues:open`, `prs:open`, `stars`,
`forks`, `watchers`, and `loc:total:*` on a true-up) carry `=` assertions.
The plan's account table covers what each account means.

It shells out to `git` and to `gh api` (`gh` handles auth and paging limits),
so `gh auth login` must have been run for everything except `--no-github`.

## Install

The default Nix install (`nix profile install github:zmre/ledgeline`) puts
`ledgeline-repo-journal` on PATH beside `ledgeline`. To install it alone, or
run it once:

```sh
nix profile install github:zmre/ledgeline#ledgeline-repo-journal
nix run github:zmre/ledgeline#ledgeline-repo-journal -- sync --file my.journal
```

The Nix build adds `git` and `gh` to the end of its PATH, so it works on a
machine with neither; your own `git` and `gh` are used when present. It isn't
in the DMG or MSI, and isn't published to crates.io. From a checkout:
`cargo run -q -p ledgeline-repo-journal -- sync --file PATH`.

## Usage

```sh
ledgeline-repo-journal sync --file ~/journals/github-zmre-ledgeline.journal
```

```
ledgeline-repo-journal sync --file PATH [--repo OWNER/REPO] [--git-dir DIR] [--ref REF]
                            [--fetch] [--no-git] [--no-github] [--dry-run]
```

- `--repo` defaults to the `origin` remote's GitHub owner/repo.
- Commits come from `origin/<default branch>` (or `--ref`), never HEAD, so
  a feature branch's commits aren't recorded before they're rebased or
  squashed. `--fetch` fetches that branch first.
- `--dry-run` prints what would be appended.
- Traffic needs push access. Without it, a notice is printed and traffic is
  skipped.

The first run on this repo (about 1,600 commits and 160 issues and PRs) takes
about 20 s. A run with nothing new takes a few seconds.

Ledgeline's own journal is `git.journal` at the repo root. `just git-journal`
refreshes it, and the release checklist runs it before each tag. It is not
part of `just pre-push`, because a hook that edits a tracked file fails the
push.

Several repos form one journal through a top-level file:

```journal
include github-zmre-ledgeline.journal
include github-zmre-other.journal
```

## Queries

Lines of code live under `loc:`, not `code:`. `code:` is an hledger query
prefix (it matches transaction codes), so `bal code:lines` would silently match
nothing. Don't name an account segment after a query prefix (`code`, `desc`,
`tag`, …).

```sh
J=~/journals/github-zmre-ledgeline.journal
hledger -f $J check --strict
hledger -f $J bal -M closed tag:user=zmre             # what I closed, monthly
hledger -f $J bal -W -p lastweek 'closed$|merged$'    # closed + merged last week
hledger -f $J bal -H -M 'issues:open$' stars          # open issues and stars over time
hledger -f $J bal -H loc:total --depth 6              # lines of code by file type
hledger -f $J bal -M loc:added --pivot user           # lines added per person per month
hledger -f $J bal commits -Y --pivot coauthor         # AI co-authored commit share
hledger -f $J payees                                  # everyone who did anything
```
