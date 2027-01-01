//! Reporter's manual for `search_docs` and `read_doc`: the
//! block grammar, every display type and its options (from
//! `reporter_core::blocks`, so it can't drift), the commands, trackers and
//! account setup. Ids start `reporter:`.

use std::fmt::Write as _;

use ledgeline_assistant::docs::{Section, split_markdown_as};
use reporter_core::blocks::{COMMON_OPTIONS, KINDS, OptionDef};

/// What `search_docs` searches of Reporter's own.
pub(crate) fn sections() -> Vec<Section> {
    [
        ("blocks.md", BLOCKS.to_string()),
        ("display-types.md", display_types()),
        ("commands.md", COMMANDS.to_string()),
        ("trackers.md", TRACKERS.to_string()),
        ("account-setup.md", ACCOUNT_SETUP.to_string()),
    ]
    .iter()
    .flat_map(|(path, text)| split_markdown_as("reporter", path, text))
    .collect()
}

fn options(list: &[OptionDef]) -> String {
    list.iter()
        .filter(|o| o.name != "id")
        .map(|o| match reporter_core::blocks::option_help(o.name) {
            Some(help) => format!("- `{}`: {} — {help}", o.name, o.kind.describe()),
            None => format!("- `{}`: {}", o.name, o.kind.describe()),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One section per display type, with its own options.
fn display_types() -> String {
    let mut out = String::from(
        "# Display types\n\nA display block is a type name on its own line, then indented \
         `key=value` options (several per line allowed). Type names are case-insensitive. \
         Several display blocks stack inside one report block.\n\n## Options every chart \
         and tile takes (not Table)\n\n",
    );
    out.push_str(&options(COMMON_OPTIONS));
    out.push_str("\n- `id`: pins the block id (`lr-…`) so edits and snapshots keep it\n");
    for kind in KINDS {
        let _ = write!(out, "\n## {}\n\n{}\n", kind.name, what(kind.name));
        if kind.options.is_empty() {
            out.push_str("\nNo options of its own.\n");
        } else {
            let _ = write!(out, "\nIts own options:\n{}\n", options(kind.options));
        }
    }
    out
}

/// What a type reads.
fn what(name: &str) -> &'static str {
    match name {
        "Table" => "The whole table. The default when a block has no display block.",
        "Value" => "One number: the grand total of the last column (`of=` picks another).",
        "ValueChange" => "The last column against the previous one, or a year ago.",
        "Average" => "The per-period values: a min–max bar filled to the mean.",
        "Top" => {
            "The rows ranked by total, as horizontal bars. On `register` and `aregister`, the transactions ranked by amount."
        }
        "Bar" => "Periods × rows as columns or bars. Needs an interval (-D/-W/-M/-Q/-Y).",
        "Line" => "Periods × rows as lines. Needs an interval.",
        "Pie" => "The row totals as a pie or donut.",
        "ActualVsGoal" => "A `--budget` table: bars toward each goal, with a pace tick.",
        "Streak" => {
            "Consecutive periods (-D/-W/-M) back from now; `of=goal` counts only \
                     periods with a `~` goal above 0, so rest days are fine."
        }
        "Calendar" => "A -D day heatmap, GitHub style.",
        "Template" => "Rendered by a template file (`file=blocks/x.html`) with its own options.",
        _ => "",
    }
}

const BLOCKS: &str = "\
# Report blocks

A report is a markdown file whose frontmatter says `type: report`. It may set \
`title:`, and `journal:` (one path or a list, relative to the report; `/x` is \
from the folder) when it shouldn't read the folder's main journal. Prose works \
anywhere. `---` on its own line separates sections (slides, dashboard cells).

## A block

````markdown
## Miles this month
```ledgeline-report
bal fitness:run -M -b \"this month\"

Value
  goal=60
```
````

- The first non-blank lines, up to a blank line, are the **source**: words \
split shell-style (quote a phrase). A line starting with `#` is a comment.
- `@path.args` inlines an args file (one argument per line), relative to the \
report; `@/path.args` from the folder.
- The first word is an hledger command or a Reporter command (see Commands).
- After a blank line come zero or more display blocks (see Display types). \
None shows a table.
- Unknown types or options are warnings on the block, never errors.

## Block ids

A block's id is `lr-` and 8 hex digits, a hash of its normalised text (plus \
`-2`, `-3` for identical blocks). `id=` in any display block pins it. \
list_reports shows each block's id; propose_block replaces a block by id or \
adds one after it. In a dashboard or slides, or after a block with a `---` \
section to itself, a new block gets its own section.
";

const COMMANDS: &str = "\
# Commands

## hledger commands

Allowed: `balance`/`bal`, `register`/`reg`, `aregister`/`areg`, `print`, \
`balancesheet`/`bs`, `balancesheetequity`/`bse`, `incomestatement`/`is`, \
`cashflow`/`cf`. Everything else is refused (writers, `add`, `import`, `run`, \
add-ons).

## Flags

- Period and interval: `-p -b -e -D -W -M -Q -Y --today`
- Calculation: `-H --cumulative --change --valuechange --gain --budget --count`
- Valuation and cost: `-B -V -X COMM --value --infer-costs --infer-equity`
- Layout and filters: `-l -t --depth N --drop N -S -% --invert -T -A -E --pivot \
TAG --alias --auto --forecast --related --transpose --summary-only --declared -C \
-U -P -R --real --date2 --empty -N --sum --lots`
- Refused: `-f`, `--rules`, `-o`, `--conf`, `-O`, `--pager`, `--color`, help flags.

Query terms are hledger's (`acct:`, `desc:`, `tag:`, `amt:`, `date:`…); they \
may not start with `-` or `@`.

## Reporter commands

Computed by Reporter itself, from the books (no hledger):

- `aging receivable|payable [--by customer|vendor] [--buckets 30,60,90] [--detail]`: \
open invoices or bills by age.
- `balances receivable|payable [--by customer|vendor] [--detail]`: who owes what.
- `statement cashflow`: operating, investing and financing (takes an interval).
- `ledger [ACCOUNTS]`: a general ledger with running balances.
- `trial-balance`: debits and credits at cost.
- `insights`, `saas`, `subscriptions`, `holdings`, `gains`: Ledgeline's \
summaries.
- `unbilled time`: billable time not yet invoiced.

They take query terms, `-b/-e/-p` and `--pivot` where they make sense; \
anything else is refused with the reason.
";

const TRACKERS: &str = "\
# Trackers

A tracker is an account tagged on its `account` directive, or one Reporter \
infers. Tags (space-separate lists; no commas in a value):

- `track:` the kind: `sum` (miles, pages: summed per period), `level` (weight: \
the latest reading, written as a balance assignment `= 181 lb`), `check` (a \
habit: 1 per day), `duration` (hours, timedot or timeclock), `score` (mood 1–5: \
averaged), `money` (a real two-leg transaction; `from:` names the other leg).
- `unit:` its commodity (`mi`, `lb`); declare it with `commodity 1.0 mi`.
- `better: up|down` colours changes; `target:` a level's goal (hledger can't \
express it); `tags:` the tag names quick log offers; `file:` where entries go; \
`scale: 1-5` a score's bounds.

Untagged accounts whose postings are all virtual are inferred: assertions → \
level; a time file → duration (or check when every entry is 1); always 1 → \
check; otherwise sum. Money accounts show only when tagged.

## Entries

Each kind writes its own entry: `(fitness:run)  3.1 mi`, `(body:weight)  = \
179.5 lb`, `(habits:floss)  1`, a timedot line, `(mood)  4 pts`, or a two-leg \
money transaction. The note is the description; tags go on the posting. \
Entries go to the `file:` tag's file, else the file of the latest entry, else \
the declaring file, else the main journal. propose_entries takes values like \
`3.1`, `3.1 mi`, `45m`, `1h30m`, `9:00-10:30` or `done`, and dates `today`, \
`yesterday`, a weekday or YYYY-MM-DD.

## Goals

Goals are hledger budget rules: `~ weekly` then `(fitness:run)  20 mi`. Use \
`--budget` with ActualVsGoal or Streak `of=goal` to show them.
";

const ACCOUNT_SETUP: &str = "\
# Account setup

suggest_account_setup reads every account (or the ones named) and returns what \
is missing, each with a ready edit for propose_changes:

- an account used in postings but never declared: `declare_account`, with its \
type when the name says it;
- a type only guessed from the name (`expenses:…` with no `type:`): \
`set_account_tag` type;
- no type at all: pick one of A, L, E, R, X, C (cash) or V;
- an inferred tracker: `set_account_tag` track (Save as tracker);
- a tracker with one commodity and no unit: `set_account_tag` unit;
- a sum, level or score with no `better:`: ask the user up or down.

## set_account_tag

`{\"kind\": \"set_account_tag\", \"account\": \"routine:stretch\", \"name\": \
\"track\", \"value\": \"check\"}` sets one tag on the account's `account` \
directive, where the tag already is or at the end of the directive's comment. \
With no `value` it removes the tag. An account nothing declares gets a new \
directive with every tag set on it in the proposal.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_display_type_has_a_section_and_words() {
        let sections = sections();
        for kind in KINDS {
            let id = format!("reporter:display-types.md#{}", kind.name.to_lowercase());
            assert!(sections.iter().any(|s| s.id == id), "{id}");
            assert!(!what(kind.name).is_empty(), "{}", kind.name);
        }
        assert!(sections.iter().all(|s| s.id.starts_with("reporter:")));
        assert!(sections.iter().any(|s| s.title.contains("set_account_tag")));
    }
}
