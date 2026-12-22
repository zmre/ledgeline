# ledgeline-repo-journal

Writes an hledger journal of a repository's activity: commits with lines
added and removed by file type, issues, pull requests, stars, forks, watchers
and traffic. Each run reads the journal back, works out what is already
recorded, and appends only what's new. There is no state file and no config.

Every posting is an unbalanced virtual posting `(account)`, one commodity per
unit (`issue`, `pr`, `commit`, `line`, `star`, …). Accounts sit under
`github:OWNER:REPO:` and carry no type, so including the file in money books
leaves the balance sheet alone. Stocks (`issues:open`, `prs:open`, `stars`,
`forks`, `watchers`, and `loc:total:*` on a true-up) carry `=` assertions.
The plan's account table covers what each account means.

It shells out to `git` and to `gh api` (`gh` handles auth and paging limits),
so `gh auth login` must have been run for everything except `--no-github`.
crates.io counts come through `curl`.

## Install

The default Nix install (`nix profile install github:zmre/ledgeline`) puts
`ledgeline-repo-journal` on PATH beside `ledgeline`. To install it alone, or
run it once:

```sh
nix profile install github:zmre/ledgeline#ledgeline-repo-journal
nix run github:zmre/ledgeline#ledgeline-repo-journal -- sync --file my.journal
```

The Nix build adds `git`, `gh` and `curl` to the end of its PATH, so it works
on a machine with none of them; your own are used when present. It isn't
in the DMG or MSI, and isn't published to crates.io. From a checkout:
`cargo run -q -p ledgeline-repo-journal -- sync --file PATH`.

## Usage

```sh
ledgeline-repo-journal sync --file ~/journals/github-zmre-ledgeline.journal
```

```
ledgeline-repo-journal sync --file PATH [--repo OWNER/REPO] [--git-dir DIR] [--ref REF]
                            [--fetch] [--no-git] [--no-github] [--dry-run]
                            [--crate NAME]... [--no-crates]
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

## Releases and downloads

Each published release (drafts are skipped) gets one transaction, dated the
day it was published, with whoever published it as payee: `Released v0.5.0`,
tagged `release:v0.5.0`, `event:released` and, for a prerelease,
`prerelease:`. It posts `1 release` to `releases`.

GitHub keeps only a running download total per release asset, with no
history. Each sync posts what every asset gained since the journal last
recorded it, dated on the sync day. That is one transaction per release whose
assets moved (`Downloads of v0.5.0 since 2026-12-13`, payee `github`, tagged
`release:` and `event:downloads`), with one posting per asset tagged
`asset:ID`. The journal's sum per `asset:` is what the next sync compares
against. A re-uploaded asset has a new id, so it starts again from zero. The
sync day is the only date GitHub's numbers can have, so run it nightly for
daily numbers (weekly gives weekly ones).

Installers post to `downloads:OS:NAME`. OS is `macos`, `windows`, `linux` or
`other`, read from the file name (Rust target triples work). NAME is the
asset name without its version (`Ledgeline-0.5.0-arm64.dmg` →
`Ledgeline-arm64.dmg`), so one account follows an asset across versions.
Checksums and signatures (`SHA256SUMS.txt`, `*.sig`, `*.asc`, `*.minisig`, …)
post to `checksums:NAME` instead, so `downloads` counts installers only.

Two tags help tell people from bots. Both are heuristics:

- `baseline:` marks a release's first downloads entry. It lumps everything
  to date into one day, so leave it out of anything per period.
- `superseded:` marks downloads of a release published before the newest
  stable one. People take the latest; crawlers walk old versions.

A journal begun before releases were recorded declares only the original
units in its header. The first batch that posts `release` or `download`
declares them itself, so `check --strict` keeps passing.

## crates.io downloads

Each crate the repo publishes gets its crates.io downloads per day: one
transaction per crate and UTC day (payee `crates.io`, tagged `crate:NAME` and
`event:crate-downloads`), with one posting to `crates:NAME` per version that
day, tagged `version:0.5.0`. crates.io reports the versions outside the five
newest as one series, tagged `version:other`.

The crates come from the `Cargo.toml` files at the recorded ref: every
`[package]` that doesn't say `publish = false` or `publish = []` (directly or
through `publish.workspace = true`). A crate crates.io doesn't have is skipped
quietly. A crate whose crates.io repository is another repo is skipped with a
notice. `--crate NAME` (repeatable) names the crates instead and skips the
repository check; with `--no-git` it is the only way to get crates.
`--no-crates` skips crates.io.

crates.io's count for a day keeps growing for a while, so a day is recorded
once it is two days old (UTC), and only once. The series reaches back 90
days; a day not recorded by then is lost. A crate's first sync also writes a
`baseline:` entry, dated the day before the series starts, holding the
all-time count the series doesn't cover, so the journal's total meets
crates.io's once the last two days are in. A sync more than 90 days after
the last recorded day writes another `baseline:` entry for the days that fell
out of the window in between.

Requests go through `curl`, at most one a second as crates.io's crawler
policy asks, so five published crates add about 20 s to every run. A
crates.io failure prints a notice and skips the crates not yet read; the rest
of the sync still writes.

## User journals

`user` writes one GitHub user's activity for one year, across every repo
they worked in, into a journal of its own. It works against a root journal
and leaves out anything the other journals in its include tree already
record.

```sh
ledgeline-repo-journal user zmre --root ~/journals/github.journal
```

```
ledgeline-repo-journal user [LOGIN] --root ROOT [--year YYYY] [--file PATH]
                            [--skip OWNER/REPO]... [--public-only] [--rebuild] [--dry-run]
```

- `LOGIN` defaults to the login `gh` is authenticated as, `--year` to this
  year (local time), and `--file` to `github-user-LOGIN-YEAR.journal` beside
  ROOT. A missing file is created with its header before ROOT is read, so an
  `include github-user-*.journal` line in ROOT finds it. ROOT is never
  written. If ROOT doesn't include the file, the run prints the `include`
  line to add.
- A repo with its own journal in the tree (a file whose first line is a
  repo journal's header) is left out entirely, with no API calls for it.
  `--skip OWNER/REPO` (repeatable, any case; `OWNER/*` for a whole owner)
  and `--public-only` leave out more.
- Everything else in the tree counts as already recorded: commits by
  `hash:`, issue and PR events by repo, number and how many steps are
  written. Other years' user files, and other users' files, can share the
  tree without anything being written twice.
- A file only ever appends. `--rebuild` writes it again from scratch,
  through a temp file in the same folder and a rename. When a repo gets its
  own journal after a user file already recorded it, the run warns that it
  is counted twice and prints the `--rebuild` command.
- From January 1 to 14, a run for this year with the default file name also
  tops up last year's file, if it exists.

A user file records, under the same `github:OWNER:REPO:` accounts as repo
journals:

- the user's commits on each repo's default branch: `commits` (`merges` for
  a merge) and `loc:added:EXT` / `loc:removed:EXT`, tagged `hash:`, `user:`
  and `coauthor:`;
- the issues and PRs they opened in the year, with every close, reopen and
  merge so far (whoever did it: that actor is the payee and `user:`);
- events of their still-open issues and PRs from earlier years' files.

It records flows only: no `issues:open` or `prs:open` stocks, no
`loc:total`, and no `=` assertions. A user file sees only part of each repo,
and two users' assertions on one account would fail `hledger check`. Reviews,
and the user closing or merging other people's items, aren't recorded.

GitHub's contribution data comes from `contributionsCollection`, which spans
at most a year and lists at most 100 repos. Lines of code take one REST call
per new commit (four at a time, with progress on stderr every 50). The first
run for a year of about 850 commits in 23 repos took a little over two
minutes. A run with nothing new takes about 20 seconds.

```journal
; github.journal
include github-zmre-ledgeline.journal
include github-user-*.journal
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
hledger -f $J bal downloads --depth 5                 # downloads by OS
hledger -f $J bal downloads -W --pivot release        # weekly downloads per version
hledger -f $J bal downloads -W not:tag:baseline       # the same, without the lumps
hledger -f $J bal downloads tag:superseded -M         # old versions: likely crawlers
hledger -f $J bal checksums                           # checksum and signature fetches
hledger -f $J reg releases                            # every release
hledger -f $J bal crates -W --pivot version           # crates.io downloads per version
```
