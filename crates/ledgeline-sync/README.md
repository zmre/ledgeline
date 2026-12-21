<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline-sync

Ledgeline's bank sync and imports engine, and the `ledgeline-fetcher`
command. `cargo install ledgeline-sync` installs `ledgeline-fetcher`.

The library is what Ledgeline and Ledgeline Reporter run bank sync with: the
SimpleFIN client, the keychain, the sync runner and the sync sources
(fetcher recipes, watched CSV folders and Apple receipt emails). An app hosts
it by implementing its `SyncHost` trait. The rest of this page is about the
fetcher.

## ledgeline-fetcher

`ledgeline-fetcher` turns REST API calls into a CSV that an hledger rules file can read. A rules
file runs it as a source command:

```
source | ledgeline-fetcher @github-commits.largs
```

A recipe (a `.largs` file) says which call to make, how to page through it,
where the records are, an optional detail call per record, and which columns
to write. The fetcher works out the date range, fetches, and writes the CSV
to stdout, sorted by date. Warnings go to stderr. On any error it exits 1 and
writes nothing to stdout, so hledger never imports a partial file.

It is also a library, so Ledgeline can run recipes itself: everything the
CLI does (loading a recipe from a file or an editor's text, runs with
progress events and cancellation, `columns`, the date range from hledger's
progress files, adding, listing, checking and removing logins with the
secret passed as a value) is public, and the library never prints, prompts
or exits. See the crate documentation for an example.

The `cli` feature (on by default) builds the binary and brings in what only
it needs: argument parsing and the hidden secret prompt. A GUI embedding
the crate leaves it out and keeps the keychain:

```toml
ledgeline-sync = { version = "0.5", default-features = false, features = ["keychain"] }
```

Without `keychain` too, only the environment tokens work: there is nowhere
to keep a profile.

## Quick start: your GitHub commits

1. Store a credential. A profile is bound to one host: it is never sent
   anywhere else, and a recipe that uses it may only contact that host (see
   [One host per login](#one-host-per-login)). Using the GitHub CLI's token:

   ```sh
   ledgeline-fetcher auth add github --kind command --host api.github.com --command 'gh auth token'
   ```

   The command runs once per process (no shell), and its output is the
   token. If the API answers 401, it runs again and the request is retried
   once with the new token; a second 401 is final.

   Or store a token. It is read from a hidden prompt, or from stdin when
   piped, and never from the command line:

   ```sh
   gh auth token | ledgeline-fetcher auth add github --kind bearer --host api.github.com
   ```

2. Copy `recipes/github/` (`github.largs`, `github-commits.largs`,
   `github-commits.rules`) next to your journal. Set your GitHub login:
   change `CHANGE_ME` in `github-commits.largs`, or add it to the rules
   file's source line, which wins:

   ```
   source | ledgeline-fetcher @github-commits.largs --var=user=octocat
   ```

3. Preview, then import:

   ```sh
   hledger -f github-commits.rules print
   hledger import --dry-run github-commits.rules
   hledger import github-commits.rules
   ```

Each commit becomes one entry with the same accounts as
`ledgeline-repo-journal`:

```
2026-12-01 zmre | Bump flake inputs  ; hash:c4d…, user:zmre
    (github:zmre:ledgeline:commits)               1 commit
    (github:zmre:ledgeline:loc:added:lock)        9 line
    (github:zmre:ledgeline:loc:removed:lock)      9 line
    (github:zmre:ledgeline:loc:added:nix)         3 line
    (github:zmre:ledgeline:loc:removed:nix)       2 line
    (github:zmre:ledgeline:loc:total:nix)         1 line
```

The first run fetches everything from `--epoch`. After that, `--since=latest`
(the default) starts from the last date hledger imported. It reads
`.latest.github-commits.rules` and steps back by `--lookback`. The fetcher
reads hledger's state files but never writes them.

To see which fields a recipe could use, with sample values from one live
page:

```sh
ledgeline-fetcher columns @github-commits.largs
```

## GitHub recipes

All in `recipes/github/`, each a `.largs` recipe with a matching `.rules`
file. They share `github.largs` (spec, login, paging, pace), and the
per-repository ones also share `github-repo.largs`, where `owner` and
`repo` are set once (or per rules file, with `--var=owner=…
--var=repo=…` on its source line).

| Recipe | One entry per | Posts to `github:OWNER:REPO:` |
| --- | --- | --- |
| `github-commits` (per person) | commit | `commits` or `merges`, `loc:added/removed/total:EXT` |
| `github-repo-opened` | issue or PR opened | `issues:opened` + `issues:open`, or `prs:opened` + `prs:open` |
| `github-repo-events` | close, reopen or merge | `issues:closed:REASON`, `prs:closed`, `prs:merged` (each −1 on `…:open`); a reopen as an opening |
| `github-repo-stars` | current stargazer | `stars` |
| `github-repo-forks` | existing fork | `forks` |
| `github-repo-views` | UTC day with views | `traffic:views`, `traffic:unique-viewers` |
| `github-repo-clones` | UTC day with clones | `traffic:clones`, `traffic:unique-cloners` |

```
2026-12-06 zmre | Closed issue #157: Including journals outside the enclosing folder breaks  ; issue:157, event:closed, user:zmre
    (github:zmre:ledgeline:issues:closed:completed)   1 issue
    (github:zmre:ledgeline:issues:open)              -1 issue

2026-12-02 colindean | Starred  ; event:starred, user:colindean
    (github:zmre:ledgeline:stars)  1 star

2026-12-07 github | Traffic: 72 views, 36 unique  ; event:views
    (github:zmre:ledgeline:traffic:views)           72 view
    (github:zmre:ledgeline:traffic:unique-viewers)  36 visitor
```

Traffic needs push access to the repository (otherwise GitHub answers 403
and the run fails), and GitHub keeps only the last 14 days, so import it at
least every two weeks. The traffic recipes stop at yesterday in UTC, since
today's count is still growing and hledger would never re-read that day.

## Replacing repo-journal

The recipes together write the same accounts, commodities, payees,
descriptions and tags (`label:` and `coauthor:` included) as
`ledgeline-repo-journal`, as unbalanced virtual postings that leave money
reports alone. Checked live against this repo's `git.journal`, tags and
all:

| What | Compared | Identical entries | The rest |
| --- | --- | --- | --- |
| Issues and PRs opened, closed, merged | 2026-07-08 to 12-07 | 309 of 331 | 22 titles containing `;` (now written with `,` as repo-journal does, not rechecked live); postings and tags all match, the 24 with `label:` tags too (label and co-author values now cleaned with `tag(…)`, not rechecked live) |
| Stars | to 12-07 | 11 of 11 | |
| Forks | to 12-07 | 0 of 0 | none yet |
| Views and clones | 11-26 to 12-07 (GitHub's 14 days) | 24 of 24 | |
| Commits by `zmre` | 2026-11-07 to 12-06 | 740 of 881 | 87 subjects containing `;` (now written with `,`, not rechecked live), and 58 with other postings (4 are both): 47 where GitHub's diff pairs lines differently (same net), 10 with more than 8 file types, 1 PDF GitHub treats as binary. Tags all match, the 98 `coauthor:` tags too. A dependabot commit isn't in a per-person search. |

What differs, and why:

- **No balance assertions.** repo-journal writes `= N` on `issues:open`,
  `prs:open`, `stars`, `forks` and `watchers`, counted from the journal it
  appends to. A rules file only sees the CSV, and hledger computes a
  `balanceN` assignment against the CSV alone (checked: importing one
  fails the journal's own totals), so a true-up can't be expressed. A
  `0`-amount posting with `balanceN` would assert the count, but fail on
  the first unstar. The flows are the same, so the running totals are too.
- **No departures.** GitHub lists only current stargazers and forks, and
  the fetcher keeps no state to diff against, so an unstar or a deleted
  fork is never subtracted. repo-journal records them as −1 entries.
- **No watchers.** GitHub's watcher list has no dates, so there's nothing
  to date an entry by without remembering earlier runs.
- **No line-count true-ups** (`event:loc`): those compare the journal with
  a checkout, and the fetcher has neither.
- **Labels and co-authors are cleaned as repo-journal cleans them.** Each
  name goes through `tag(…)` before `join` puts them into one cell as
  `a, label:b`: `;` becomes `,`, whitespace runs one space, then `,`
  becomes `-` (so a name with a comma stays one tag) and `[`/`]` are
  dropped, exactly as repo-journal's tag values. The other tag values
  (`hash:`, `issue:`, `pr:`, `user:`) are shas, numbers and logins, which
  need no cleaning; a bot login's `[bot]` is stripped by the rules files,
  as repo-journal does. Labels are the item's current ones on every entry,
  as in repo-journal. Co-authors are the names of the `Co-authored-by` trailers
  that git would find (last paragraph, trailing `#` comment lines left
  out), in order and not deduplicated, as repo-journal reads them; neither
  resolves them to GitHub logins.
- **Titles and subjects with `;`.** hledger replaces `;` in a description
  with `.,` (it warns), so the recipes write `,` as repo-journal does, with
  `replace(…, ";", ",")`. repo-journal also collapses runs of whitespace;
  the recipes don't.
- **Close reasons are the issue's current one.** GitHub's event list gives
  the issue as it is now, so an issue closed twice for different reasons
  gets the later reason on both, and a close followed by a reopen counts
  as `completed`.
- **A merged PR's earlier close is skipped too.** The rules skip every
  `closed` event of a merged PR, since GitHub writes one beside the merge.
  A PR closed, reopened and then merged loses that first close (and its
  −1); repo-journal pairs events by time.
- **Commits:** only each repository's default branch, as repo-journal
  does, and only repositories the token can see, without any error for the
  rest. GitHub's diff sometimes pairs lines differently from git's, so a
  file's added and removed counts can both be a few lines off; the net is
  the same. Files without line counts (binary files, pure renames) are
  dropped (`--drop-empty`), as git's numstat drops binary files, but git
  and GitHub can disagree on what is binary (a small PDF, say).
  repo-journal leaves its own journal file out of the counts. More than 8
  file types in one commit fold the smallest into `loc:*:other`, because
  the merge ladder has a fixed length, and postings are ordered largest
  file type first.
- **Timing.** repo-journal dates watcher and departure entries by when it
  ran; everything here is dated by GitHub's own timestamps, in `--tz`
  (traffic in UTC, as GitHub buckets it).

## Commands

```
ledgeline-fetcher @RECIPE.largs [RECIPE FLAGS...]       CSV to stdout
ledgeline-fetcher columns @RECIPE.largs [RECIPE FLAGS...]
ledgeline-fetcher auth add NAME --kind bearer|header|basic|command --host HOST
                  [--header-name H] [--username U] [--command 'PROGRAM ARGS']
ledgeline-fetcher auth add NAME --kind client-credentials --host HOST
                  --client-id ID --token-url URL [--scope 'S1 S2']
                  [--token-auth basic|body] [--token-method post|get]
                  [--token-host HOST]
ledgeline-fetcher auth list
ledgeline-fetcher auth remove NAME
```

`auth list` shows each profile's name, kind and host, never a secret. A
keychain item it can't read is listed as `damaged`, with none of its
contents; a run that uses it fails until you `auth remove` the profile and
add it again.

The first argument is a subcommand only if it is exactly `columns` or
`auth`. Anything else is a recipe. Flags after `@x.largs` add to the recipe
or override it, as in `@x.largs --since=2026-01-01`. `--since=latest` reads
progress for `x.rules` beside `x.largs`. Any other extension works the same
way (`x.args` pairs with `x.rules`), but `.largs` keeps recipes apart from
hledger's own args files.

On a command line, single-quote any flag with a `${...}` placeholder, so the
shell leaves it alone:

```sh
ledgeline-fetcher @github.largs --op=search/commits --var=user=octocat \
  '--param=q=author:${user} committer-date:${since}..${until}' --records=items \
  --date=commit.committer.date --id=sha --columns=date,id,repo=repository.name
```

Inside a `.largs` file no quoting is needed (or allowed).

## Variables

`--var=NAME=VALUE` names a value that any template can use as `${NAME}`:
the list call, detail calls, `--id`, `--group`, and template columns. A
later `--var` of the same name replaces an earlier one, so a recipe can set
defaults and a command line (or a rules file's source line) can override
them without editing the recipe:

```sh
ledgeline-fetcher @github-commits.largs --var=user=octocat --var=extra=org:acme
```

The shipped commit recipe searches `author:${user} ${extra} committer-date:…`.
A placeholder that comes out empty takes one neighbouring space with it, so
the default empty `extra` leaves a clean query.

- `since`, `until`, `date` and `id` are the engine's own and can't be vars.
- A var name is a plain name (letters, digits, `_`, `-`), never a path.
- A template that names a var which is also a field of the record is an
  error rather than a guess about which was meant. Rename the var.
- Values are used as given: no placeholders inside them are expanded.

A column whose source holds a placeholder is a template column over vars
only, the same in every row: `--columns=repo=${repo},url=https://github.com/${owner}/${repo}`.
That is how a per-repository recipe writes its owner and repo into every
row when the records themselves don't carry them. Record fields are columns
of their own, so a template column can't be confused with one (a fork's
record has its own `owner`). On a command line, quote it:
`'--columns=repo=${repo}'`.

Vars are for shaping the request (whose commits, which repository), not
for bookkeeping. The shipped recipes write only what the API sent; account
names, which date an entry takes, signs, what to skip and accrual or cash
basis are all the rules file's, so that is the file to edit.

For CI, `LEDGELINE_FETCHER_TOKEN_<PROFILE>` and
`LEDGELINE_FETCHER_HOST_<PROFILE>` together supply a bearer token for a
profile. The token is ignored unless the host is also set.

## Recipes

Recipes follow hledger's args-file rules: one argument per line, `#`
comments, `--flag=value`, no quotes. `@other.largs` includes another file.
Relative paths resolve against the file that wrote them. Placeholders are
`${...}`:

- The list call can use `${since}` and `${until}`, optionally with a format:
  `${since:%Y-%m-%d}`, `${since:unix}`, `${since:unix_ms}` or `${since:iso}`.
  `unix` and `iso` are midnight UTC. The fetch range is already widened by
  a day at each end (and records outside it dropped), so a filter such as
  Stripe's `created[gte]=${since:unix}` is right in any `--tz`.
- Every template can use `--var` names (see [Variables](#variables)).
- Detail calls, `--id` and `--group` can use fields of the record, such as
  `${sha}` or `${repository.name}`.

| Flag | Meaning |
| --- | --- |
| `--url=URL` | The list call's URL. Use either this or `--op`. |
| `--op=ID` | An operationId in `--spec`. |
| `--spec=PATH\|URL` | OpenAPI 3.x JSON. URLs are downloaded once and cached. |
| `--server=URL` | Replaces the spec's server, for GitHub Enterprise for example. |
| `--method=M` | HTTP method. The default is the operation's method, or GET. |
| `--param=NAME=VALUE` | Repeatable. Spec path parameters are filled from these; anything else goes in the query. |
| `--header=Name: value` | Repeatable. A later header of the same name replaces an earlier one, so a recipe can change what an included file set. |
| `--body=@file.json` | A request body, with placeholders. |
| `--auth=PROFILE` | The credential profile. A recipe names a profile; it never holds a secret. |
| `--paginate=KIND` | `none`, `link-header`, `next-url:PATH`, `cursor:PATH:PARAM[:MORE]`, `page:PARAM[:START]` or `offset:PARAM`. A cursor is the value at PATH, sent back as PARAM; with MORE, paging goes on only while the boolean at MORE is `true`. Stripe's is `cursor:data[-1].id:starting_after:has_more` (a negative index counts from the end). |
| `--rate=N/PERIOD` | Request pacing, for example `30/min` or `200/10s`. With `--detail-rate`, it only paces the list call and its pages. |
| `--detail-rate=N/PERIOD` | Paces detail calls on their own. Without it they share `--rate`. |
| `--records=PATH` | Where the records are in the response, for example `items`. |
| `--date=PATH` | The record's date. Timestamps (RFC 3339, or unix seconds or milliseconds as numbers) are converted to `--tz`. |
| `--tz=ZONE` | `local` (the default), `utc` or an offset such as `-07:00`. |
| `--id=PATH\|TEMPLATE` | The stable `id` column, also used to drop repeats. |
| `--since=WHEN` | `latest` (the default), `latest:RULESFILE`, `all` or a date. |
| `--until=WHEN` | A date, `today` (the default), `yesterday` or `-Nd` (N days before today, in `--tz`). For APIs whose current day is still filling up. |
| `--lookback=Nd` | Start this many days before the `latest` date. |
| `--epoch=DATE` | Where `all` starts. The default is 1970-01-01. |
| `--window=Nd` | Fetch the range in windows of this many days. |
| `--newest-first` | The list comes newest first by `--date` and can't be filtered by date. Paging stops after the first page that reaches back before the range. |
| `--cap=N` | The most results the API returns per query. Windows over it are halved. |
| `--total=PATH` | Where the first page reports the match count. Needed by `--cap`. |
| `--incomplete=PATH` | A boolean meaning "partial results". The window is halved as for `--cap`. |
| `--detail-op=ID`, `--detail-url=URL` | One more call per record. Its response is under `detail.`. |
| `--detail-param`, `--detail-header`, `--detail-method` | As for the list call, with record placeholders. |
| `--detail-records=PATH` | The part of the detail response to keep. |
| `--detail-ttl=TTL` | How long a cached detail stays fresh: `forever` (the default), `1d`, `12h`, `30m` or `90s`. |
| `--detail-paginate=KIND` | Follow the detail response's own pages, with the `--paginate` kinds. |
| `--detail-concat=PATH` | The list each detail page holds, in the raw response. Later pages' items are appended to the first page's list. Without it, each page must itself be a list. |
| `--columns=LIST` | The CSV header and its sources: `name=path` or `name`, with functions `ext(PATH)`, `sub(A,B)`, `first_line(PATH)`, `day(PATH)`, `date(PATH)`, `join(ARG,SEP)`, `trailers(PATH,KEY)`, `replace(ARG,FROM,TO)`, `tag(ARG)`, `upper(ARG)`, `lower(ARG)` and `minor(PATH,PLACES)`, or `name=TEMPLATE` with `${...}` placeholders. `LIST[].FIELD` is each element's FIELD (an `--explode`d element's own list too: `line_items.codes[].name`). See below. |
| `--explode=LIST` | One row per element of a list. |
| `--slots=LIST:KEY:N` | Sums elements by `KEY` into up to N groups of columns in one row. |
| `--group=PATH` | With `--explode` or `--slots`: one row per element or key, with `nrows` and `group` columns first, for hledger's `merge`. |
| `--group-max=K` | At most K rows per group. The rest fold into an `other` row. |
| `--drop-empty` | Drop list elements whose numeric columns are all zero. |
| `--json=PATH` | Repeatable. The raw JSON of PATH in one cell. |
| `--zip=NAMES:VALUES` | Pairs two parallel lists into named columns. |
| `--cache-dir=PATH`, `--no-cache` | Detail cache location, or no cache. |
| `--var=NAME=VALUE` | Repeatable. A value for `${NAME}` in any template; the last one of a name wins. |

The header always comes from `--columns`, never from the data, because
hledger's `fields` line is positional.

A list of scalars is one cell, joined with `;`. `labels[].name` makes one
from a list of objects: each element's `name`. Two functions turn lists into
repeated tags:

- `join(ARG, SEP)` joins a list's non-empty items with SEP. ARG is a path or
  another function.
- `trailers(PATH, KEY)` is the list of `KEY:` trailer values in a commit
  message (key case ignored), found where git finds them. A
  `Name <email>` value gives the name.

`replace(ARG, FROM, TO)` replaces every FROM in a text with TO. Like
`join`, ARG is a path or another function, so they nest. hledger ends a
description at `;` (and rewrites it as `.,`), so the shipped recipes turn
it into `,`:

```
--columns=…,subject=replace(first_line(commit.message), ";", ",")
```

A missing value stays empty, and numbers and booleans are read as text,
as for `first_line`. On a list, each item is replaced and the result is
still a list, so `join(replace(labels[].name, "-", "_"), ", label:")`
works. FROM can't be empty; TO can (`""` deletes FROM).

`tag(ARG)` makes a text safe as an hledger tag value, the way
`ledgeline-repo-journal` cleans its tag values: `;` becomes `,`, runs of
whitespace (line breaks included) become one space, then `,` becomes `-`
(a comma would end the tag and start another) and `[` and `]` are dropped
(hledger reads `[…]` in a comment as a date), and the ends are trimmed. ARG
is a path or another function; on a list each item is cleaned, so it goes
inside `join`:

```
--columns=…,labels=join(tag(labels[].name), ", label:")
```

A label `area, ui [beta]` becomes the one tag `label:area- ui beta`.

`upper(ARG)` and `lower(ARG)` change a text's case (all of Unicode, not
just ASCII: `ß` becomes `SS`). ARG, missing values, numbers, booleans and
lists work as for `replace`, so they nest and go inside `join`. Stripe
writes currency codes in lower case, which hledger would take as the
commodities `usd` and `jpy`:

```
--columns=…,cur=upper(currency)
```

`minor(PATH, N)` turns an integer amount in minor units (cents) into a
decimal with N places, since a rules file can't divide: `-1234` with 2
places is `-12.34`. `minor(PATH, CURRENCY_PATH)` takes the places from the
record's ISO 4217 currency code (any case): none for JPY or KRW, three for
KWD or BHD, two for anything it doesn't list. `minor(PATH, CURRENCY_PATH,
stripe)` uses Stripe's list instead, which differs from ISO for ISK and
UGX (sent as two-decimal values) and MGA (zero-decimal). A value that
isn't a whole number, or a missing currency, gives an empty cell. On a list
(`inventory_line_items[].amount.amount`) it sums the whole numbers, an empty
list being zero; one item that isn't whole leaves the cell empty.

```
--columns=…,amount=minor(amount, currency, stripe),currency
--columns=…,amount=minor(entity_amount.value, entity_amount.currency)
```

When `--group-max` or `--slots` folds list elements together, a `minor()`
column sums exactly, at the most places any of its values has, as a
numeric field does.

`day(PATH)` is the `YYYY-MM-DD` a date or timestamp starts with, as
written: no time zone is applied, unlike `--date`. Ramp sends an invoice's
issue and due dates as midnight UTC, which `--tz` would move a day back
in the Americas. A value that doesn't start with a date gives an empty
cell.

`date(PATH)` is a timestamp's calendar date in `--tz`, read as `--date`
reads one: unix seconds (or milliseconds) and RFC 3339 timestamps are
converted, plain dates kept. `null`, or anything that isn't a date, gives
an empty cell. Stripe sends its dates as unix seconds:

```
--columns=…,due=date(due_date),finalized=date(status_transitions.finalized_at)
```

A function argument can be double-quoted, to keep its commas, parentheses
and edge spaces. Inside the quotes, `\"` is a quote and `\\` a backslash.
With SEP set to `", label:"`, one cell holds every tag after the first, and
the rules file writes the rest:

```
--columns=…,labels=join(tag(labels[].name), ", label:")
```

```
if %labels .
 comment issue:%id, event:opened, user:%user, label:%labels
```

The `if %labels .` guard leaves an unlabelled entry without an empty
`label:` tag. On a command line, single-quote the whole flag.

## The detail cache

Detail responses are cached per profile and host in the OS cache folder,
never beside the rules file. That folder is often a git repository or
synced, and these are full API responses:

- macOS: `~/Library/Caches/ledgeline-fetcher/`
- Linux: `$XDG_CACHE_HOME/ledgeline-fetcher/` (else `~/.cache/ledgeline-fetcher/`)
- Windows: `%LOCALAPPDATA%\ledgeline-fetcher\`

A detail with several pages (`--detail-paginate`) is cached as one entry,
the pages merged, under the first page's request. A stale entry is checked
with the first page's ETag; any change refetches every page.

Folders are user-only. Deleting the cache is always safe. Stale entries are
checked with their ETag, and an unchanged answer (304) doesn't count against
GitHub's rate limit. `auth remove` deletes the profile's folder too.
Downloaded specs are kept under `specs/` in the same place.

## One host per login

A recipe with `--auth=PROFILE` may only contact the host that profile is
bound to: the list call, every page (including `next` URLs from a `Link`
header or the response body) and every detail call. Otherwise a hostile
recipe could fetch your private data with your login and put fields of it
into a request to another server. A URL known from the recipe alone (the
list call, a spec operation's server, the start of `--detail-url`) is
checked before anything is sent; a URL built from a response is checked
before its request goes out. Either way the run fails, naming the host it
refused.

The `--spec` download is the one exception: it may come from anywhere, and
it is never sent with credentials. A recipe without `--auth` can contact any
host.

## OAuth client credentials

Some APIs (Ramp, BILL) give a program a client id and secret, which it
trades for a short-lived access token (OAuth 2.0 client credentials). A
`client-credentials` profile keeps the id, the secret and the token URL
in the keychain; the secret is read from a hidden prompt, or from stdin
when piped, never from the command line:

```sh
ledgeline-fetcher auth add ramp --kind client-credentials --host api.ramp.com \
  --client-id YOUR_CLIENT_ID --token-url https://api.ramp.com/developer/v1/token \
  --scope 'transactions:read bills:read'
```

- The token request is a form POST of `grant_type=client_credentials`,
  plus `scope` when `--scope` is set. The client id and secret go in an
  HTTP Basic header (`--token-auth basic`, the default, as RFC 6749
  §2.3.1 asks every server to accept), or in the form body
  (`--token-auth body`) for servers that want them there.
- `--token-method get` sends the token request as a GET instead, with
  `grant_type` and `scope` in the query string and the client in the Basic
  header, for servers that document it that way (TriNet). The secret
  never goes in a URL, so `get` refuses `--token-auth body`. The method is
  part of the profile, and of what its stored token is tied to.
- The token response's `token_type` may be `Bearer` in any case,
  `BearerToken`, or missing, and its `expires_in` a number or a numeric
  string; anything else is refused.
- The token URL must use https (plain http only to a loopback address)
  and be on `--host`. A token endpoint on another host, as BILL's is,
  needs that host named with `--token-host`: the secret is sent there and
  nowhere else. Both are checked before the secret is asked for, and again
  before every token request.
- The access token is sent as `Authorization: Bearer`, under the same
  [one-host rule](#one-host-per-login) as every other credential. It is
  shared by the list and detail calls, and kept in the keychain as its
  own item beside the profile's (account `.token.NAME`), never in a
  file, so later runs reuse it. It is replaced 60 s before its
  `expires_in` runs out (or at half its life, if that is shorter). A 401
  from the API drops it, and the request is retried once with a new one;
  a token refused twice isn't kept. The stored token is tied to the
  profile it was bought with: `auth add` over the profile and `auth
  remove` delete it, and one stored for other credentials is ignored. If
  the keychain won't keep it, the run goes on with a warning.
- When the token endpoint refuses, the error shows its status and the
  `error` and `error_description` it sent back, and nothing else: not the
  request, and not the rest of the response.
- `auth list` shows the kind (`client-credentials`) and host, never the
  secret or a token.

The Ramp, BILL and TriNet recipes use it (Stripe's and Mercury's use a plain key;
see [Stripe](#stripe) and [Mercury](#mercury)). **Only `ramp-transactions`
has been run against the real service**: the rest are written from the
public docs and checked only against fakes that answer the way those docs
describe. Try them on a sandbox first.

- `recipes/ramp/`: Ramp, following `page.next`, paced under Ramp's 200
  requests per 10 seconds, amounts in minor units through `minor()`. Ramp
  gives a token no scopes unless asked, and a profile's scopes are fixed
  when it's added, so the profile needs
  `--scope 'transactions:read bills:read'` (run `auth add ramp` again to
  widen an existing one; the app in Ramp needs the same scopes enabled).
  Its tokens last 10 days, so one token serves runs for 10 days.
  - `ramp-transactions`: card transactions, from `from_date`, by
    `entity_amount` (what settled to your business), not the deprecated
    dollar `amount`. This one has been run against a real account.
  - `ramp-bills` (untested): bill pay, accrual. One entry per bill, dated
    by when it was entered in Ramp (`from_created_at`), crediting accounts
    payable with the total. The CSV has the invoice date (`issued`) and
    Ramp's accounting date (`accounting`) as columns too; the rules make
    the invoice date the secondary date, and a commented-out block there
    makes either one the primary date. Each line item posts to the
    GL account it's coded with, as `expenses:NAME` (the coding of type
    `GL_ACCOUNT` among its first three), or to `expenses:unknown`; a bill
    without line items posts its total there. Line items come from
    `--explode` with `--group` and the rules file's merge ladder, up to 10
    (the smallest of more fold into one `other` posting). Rejected bills
    are skipped; ones waiting for approval come in, tagged, because one
    skipped now would later be dated before what hledger import has seen.
  - `ramp-bill-payments` (untested): one entry per fully paid bill
    (`payment_status=PAID`, `from_paid_at`), dated when Ramp marked it
    paid (the payment's own date is a column, and the secondary date),
    debiting accounts payable and crediting the bank, or the Ramp card
    liability for card payments, with the total. An early payment discount
    goes to income and back to the bank as a second bank posting, so every
    posting has its amount written out. Ramp's payments endpoint has no
    date filter and doesn't name the bills it paid, so this reads bills.
    Cash basis: import only this one, and change its `account1` in the
    rules file from accounts payable to an expense.
  - The account names are in the rules files; edit them there.
  - Unhandled: inventory line items (one posting takes their summed
    amounts, `inventory_total`, to `expenses:unknown`; the field name is
    unchecked),
    vendor credits (tagged only), bills paid in parts (the bank posting is
    the whole total) and payments in another currency (a commented-out
    rule posts what left the bank instead).
- `recipes/bill/` (`bill-bills`): BILL accounts-payable bills. Create the
  developer app with the read-only "Accounting data access" scope; BILL
  takes the scope from the app, so the profile sends none. The token
  endpoint is on `auth.bill.com`, so the profile needs
  `--token-host auth.bill.com --token-auth body`. Unchecked: BILL says to
  send the next-page cursor without the `filters` the first page had, and
  the recipe sends both.

## Stripe

`recipes/stripe/` has two ways to import Stripe. **Use one or the other,
never both**: together they count every charge and payout twice. **None
of them has been run against a live Stripe account**: they are written
from Stripe's API reference and OpenAPI description (API version
`2026-11-18.endive`) and checked only against fakes that answer the way
those describe. Try them with a sandbox key first.

- **By invoice, payment and payout** (accrual, with customers and
  products): `stripe-invoices`, `stripe-payments` and `stripe-payouts`,
  sharing `stripe.largs`.
- **By balance transaction** (`stripe-balance`): every charge, refund,
  Stripe fee, dispute and payout that moved the Stripe balance, revenue
  booked when the money arrives.

Stripe takes an API key as a bearer token, so the profile is a plain
`bearer` one. Use a restricted key (`rk_live_…`) with Read on what the
recipes read and None on everything else, not your secret key
(`sk_live_…`), which can do anything to the account. The key is read from
a hidden prompt or stdin:

```sh
ledgeline-fetcher auth add stripe --kind bearer --host api.stripe.com
```

| Permission (Stripe's name) | Needed by |
| --- | --- |
| Invoices (`invoice_read`) | `stripe-invoices` |
| Charges (`charge_read`) | `stripe-payments` |
| Customers (`customer_read`) | `stripe-payments` (the expanded customer; assumed, not checked) |
| Balance (`balance_read`) | `stripe-payments` (the expanded balance transaction), `stripe-balance` |
| Payouts (`payout_read`) | `stripe-payouts` |

The permission names are from Stripe's permissions reference; the key
editor's search finds them. A restricted key's permissions can be edited
in place (API keys, the key's ⋯ menu, Edit key), so widening an existing
key needs no new `auth add`.

What they share (`stripe.largs`, and the same in `stripe-balance.largs`):

- 100 to a page, following `starting_after` with the last item's id while
  `has_more` is true, at 20 requests a second (Stripe allows 100 in live
  mode and 25 in a sandbox).
- A fixed `Stripe-Version`, so the response keeps its shape whatever the
  account's default version is.
- Amounts come in the currency's smallest unit; `minor(…, stripe)` writes
  them as decimals. Currency codes are upper-cased with `upper(currency)`,
  so amounts are `USD`, `EUR` and so on.
- The CSV holds only what Stripe sent. The account names, which date an
  entry takes and what is skipped are in the rules files; edit them there.
  Every posting has its amount written out, none left for hledger to fill
  in.

### stripe-invoices

One entry per invoice, dated when it was finalized (opened), with the
customer's receivable against revenue:

```
2026-01-05 Acme: Inc. | Stripe Invoice  ; stripe:in_1, invoice:A1B2-0001, customer:cus_A, status:open, due:2026-02-04
    assets:receivable:Acme- Inc.   972.00 USD
    revenue:sales                 -800.00 USD  ; Consulting- January, product:prod_C
    revenue:sales                 -200.00 USD  ; Support plan, product:prod_S
    liabilities:sales-tax          -72.00 USD
    revenue:sales:discounts        100.00 USD
```

- It lists `/v1/invoices` by `created[gte]` (the list can't filter by
  finalization), looking back 60 days, since an invoice is created as a
  draft before it is finalized. The CSV's `date` is the creation date; the
  rules date the entry by `finalized` and skip drafts (no finalized date).
  Dating by `--date=status_transitions.finalized_at` would skip each draft
  with a warning on every run instead. An invoice finalized more than 60
  days after it was created is missed.
- **Product → revenue account:** the invoice's line items
  (`lines.data`) are exploded, one row each, and joined back by the rules
  file's merge ladder (up to 10), so each line is its own posting, to
  `revenue:sales` by default. Each carries the line's description
  (usually the product's name) and its product id
  (`pricing.price_details.product`, a plain id in this API version) in
  its comment. The end of the rules file shows how to send a product id or
  a description pattern to its own `revenue:sales:…` account. Product
  names themselves would need
  `expand[]=data.lines.data.pricing.price_details.price.product`, deeper
  than Stripe's four levels.
- **Tax:** every tax on the invoice (`total_taxes`, summed) is one
  `liabilities:sales-tax` posting. Exclusive tax (on top of the prices)
  needs nothing more; inclusive tax (inside them) is in the line amounts,
  so as much again comes back out of `revenue:sales`.
- **Discounts:** Stripe's line amounts are before discounts (as far as
  the reference says), so every discount on the invoice
  (`total_discount_amounts`, summed) is one `revenue:sales:discounts`
  posting.
- **Many lines:** the list embeds only the first lines of an invoice;
  when `lines.has_more` is true, the rules post the invoice's total before
  tax (`total_excluding_tax`) to `revenue:sales` as one posting instead of
  by line.
- **Customers:** the name on the invoice (`customer_name`, frozen when it
  was finalized), cleaned with `tag()` and `:` turned into `-`, so it is
  one account level; the email when there is no name. The fetcher has no
  fallback function, so both are columns and the rules choose.
- Void and uncollectible invoices are imported, tagged with their status
  (and `voided:` date); the rules file shows the entry that reverses a
  void one, and how to skip those already void at import.
- Unhandled: credit grants and customer credit balance applied to an
  invoice, invoices mixing inclusive and exclusive tax (hledger rejects
  the entry as unbalanced, which shows it), credit notes.

### stripe-payments

One entry per payment: the net to the Stripe balance, Stripe's fee, and
the gross out of the customer's receivable:

```
2026-01-08 Acme: Inc. | Stripe Paid  ; stripe:ch_1, customer:cus_A, status:succeeded, txn:txn_1, paid:972.00 USD
    assets:stripe                  943.51 USD
    expenses:fees:stripe            28.49 USD
    assets:receivable:Acme- Inc.  -972.00 USD
```

- It lists `/v1/charges` (`created[gte]`, a 7-day lookback) with
  `expand[]=data.customer` and `expand[]=data.balance_transaction`, one
  level each. Charges rather than `/v1/balance_transactions`: Stripe
  writes a card payment as a balance transaction of type `charge` and a
  bank debit or other local method as type `payment`, the list filters by
  one type per call, and unfiltered it mixes in payouts, refunds and fees,
  whose `source` has no customer to expand. Every payment is a charge.
- Gross, fee and net come from the charge's balance transaction, in the
  Stripe balance's currency. The customer's name is the expanded
  customer's, else the payment method's billing name, else an email.
- A payment with no customer (a Payment Link or Checkout without one)
  has no invoice to clear: its gross goes to `revenue:sales`.
- Failed and uncaptured charges are skipped; pending ones (bank debits)
  are imported, tagged `status:pending`.
- No `invoice:` tag: a charge has no `invoice` field in this API
  version, and finding it takes another call per charge (the invoice
  payments list).
- Unhandled: refunds and disputes (not charges), payments by a customer
  for something other than an invoice (they reduce a receivable nothing
  put there), and a charge in another currency than the balance.

### stripe-payouts

One entry per payout, dated by `arrival_date` (listed by
`arrival_date[gte]`, a 7-day lookback): the Stripe balance to
`assets:bank:checking`. Failed and canceled payouts are skipped; pending
and in-transit ones are imported, tagged with their status. Nothing
arriving after `--until` (today) is written: a later run takes it.

### stripe-balance

`stripe-balance` lists `/v1/balance_transactions` from
`created[gte]=${since:unix}`. The rules post the net to the Stripe
balance, the fee to a fee account, and minus the gross by Stripe's
`reporting_category`: charges to `revenue:sales`, refunds to
`revenue:sales:refunds`, disputes to disputes, Stripe's own fees to fees,
payouts to the bank, and anything else to `expenses:unknown` to sort out.
So a payout moves money from the Stripe balance to the bank. `source` (the
charge, refund or payout id) is a tag, not expanded: no customer names or
emails reach the CSV. It needs only Balance (`balance_read`).

## Mercury

`recipes/mercury/` (`mercury-transactions`) imports Mercury bank
transactions, from every account the token can see, in one call. **It
hasn't been run against a live Mercury account**: it is written from
Mercury's API reference and checked only against a fake that answers the
way those docs describe. Compare its first run with Mercury's CSV export.

Mercury takes its API token as a bearer token, `secret-token:` prefix and
all, so the profile is a plain `bearer` one. Use a Read Only token: it can
move no money, and needs no IP whitelist. The token is read from a hidden
prompt or stdin:

```sh
ledgeline-fetcher auth add mercury --kind bearer --host api.mercury.com
```

- It lists `/api/v1/transactions` by posted date (`postedStart` and
  `postedEnd`), 1000 to a page, following `start_after` with
  `page.nextPage` until it is null. Mercury has no updated-since filter, so
  it looks back 7 days and leaves the repeats to hledger.
- Entries are dated by `postedAt`. Pending, failed, cancelled and blocked
  transactions are skipped.
- Amounts are decimal dollars, negative for money out (Mercury's docs don't
  say so; check it). The other side, the same amount the other way, is
  `expenses:unknown` for money out and `income:unknown` for money in.
- The CSV holds only what Mercury sent. The account names
  (`assets:bank:mercury` and the two above) are in
  `mercury-transactions.rules`; edit them there. Each row's `account`
  column holds Mercury's account id, so with several accounts the rules
  can tell them apart. The card id, the bank's description and the
  Mercury category come through as columns too; the cardholder's name
  isn't in the transaction.

## TriNet

`recipes/trinet/` (`trinet-payruns`) is a **starting point**, not a
working recipe. TriNet (a PEO) publishes its payroll endpoints
(`/v1/payroll/{companyId}/payruns`) but not their response schemas, which
need a developer login. So the recipe only gets as far as `columns`:
`--records=data` is a guess, and `--date`, `--id` and `--columns` wait for
the real field names. The rules file already writes the payroll entry
(accounts payable against salaries, employer tax, benefits, fees, workers'
comp and commission), from placeholder CSV columns.

Credentials come from TriNet's Marketplace (TriNet API), which shows the
Company ID, Client ID and Client Secret once. A company seems to get one set:
if another admin already created it, get the three values from them rather
than regenerating the secret, which would break whatever already uses it. TriNet's token call is a GET, and TriNet assigns the scopes itself:

```sh
ledgeline-fetcher auth add trinet --kind client-credentials --host api.trinet.com \
  --client-id ID --token-url https://api.trinet.com/oauth/accesstoken --token-method get
ledgeline-fetcher columns @trinet-payruns.largs --var=company=COMPANY_ID
```

Every API call also carries a `grant_type: client_credentials` header,
which TriNet asks for; the recipe sets it with `--header`. TriNet publishes
no date filter or paging for pay runs, so each run reads them all.

## Personal data

Only the columns you list are written, and the columns you list are written
whatever they hold, full account numbers included.

Some names look like secrets or account numbers (`token`, `secret`,
`password`, `access_token`, `refresh_token`, `api_key`, `account_number`,
`routing_number`, `ssn`, `card_number`, `pan`, `cvv`; case, `_` and `-`
ignored). They are only written when you name them. Where you didn't:

- such keys are removed from inside `--json` cells;
- `--zip` names like that are dropped unless a column asks for them;
- `columns` lists such fields with the sample `[hidden]`, so you can find
  them and name them yourself.

The CSV still holds whatever you do list: names, emails, commit messages. If
your import folder is in git, treat the CSV and hledger's `.latest`/`.seen`
files as you would the journal.

## Not done yet

- Other login methods: browser sign-in, session login.
- `--zip` where the names sit outside each record, as in GA4's response
  headers.
- `dedup uid %id` in the rules files: hledger 2.0 doesn't parse it yet.
  The line is in each shipped rules file, commented out.

## Links

- Project: https://github.com/zmre/ledgeline
- Fetcher docs: https://zmre.github.io/ledgeline/imports/fetcher/
- Releases: https://github.com/zmre/ledgeline/releases
- Bank sync docs: https://zmre.github.io/ledgeline/imports/bank-sync/
- Used by: [`ledgeline`](https://crates.io/crates/ledgeline), [`ledgeline-reporter`](https://crates.io/crates/ledgeline-reporter)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
