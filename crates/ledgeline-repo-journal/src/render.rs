//! Entries → journal text: the header, account declarations for accounts not
//! yet declared, and transactions with their `=` assertions.
//! Also the sanitizers that keep descriptions, tags and account segments
//! inside hledger's syntax.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use chrono::NaiveDate;

use crate::model::{Entry, Unit};
use crate::state::AccountState;

/// Accounts every journal declares up front, relative to the prefix. EXT
/// accounts (and any unforeseen close reason) are declared when first used.
pub const FIXED_ACCOUNTS: &[&str] = &[
    "issues:opened",
    "issues:open",
    "issues:closed:completed",
    "issues:closed:not-planned",
    "issues:closed:duplicate",
    "prs:opened",
    "prs:open",
    "prs:merged",
    "prs:closed",
    "commits",
    "merges",
    "stars",
    "forks",
    "watchers",
    "traffic:views",
    "traffic:unique-viewers",
    "traffic:clones",
    "traffic:unique-cloners",
];

/// Free text for a description: one line, no `;` (hledger ends the
/// description there), whitespace collapsed.
pub fn clean_text(s: &str) -> String {
    s.replace(';', ",")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A tag value: [`clean_text`], and no commas (they end the value;
/// they become `-`) or brackets (hledger reads `[…]` in a comment as a
/// date).
pub fn tag_value(s: &str) -> String {
    clean_text(s)
        .replace(',', "-")
        .replace(['[', ']'], "")
        .trim()
        .to_string()
}

/// A user identity as a payee and `user:` value: a GitHub login is already
/// `[A-Za-z0-9-]`; anything else (a git author name) maps its other
/// characters to `-`. A bot's `[bot]` suffix is dropped: git and REST say
/// `dependabot[bot]` where GraphQL's actors say `dependabot`, and both
/// should be one payee.
pub fn login_slug(s: &str) -> String {
    let s = s.trim();
    let mapped: String = s
        .strip_suffix("[bot]")
        .unwrap_or(s)
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let slug = mapped
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "unknown".to_string()
    } else {
        slug
    }
}

/// An account segment from an owner or repo name: GitHub names are already
/// `[A-Za-z0-9._-]`, so this only guards against a hand-typed `--repo`.
pub fn account_segment(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect()
}

/// `prefix:account`, or `account` alone when there is no prefix (a batch
/// whose accounts are already full names).
pub fn full_account(prefix: &str, account: &str) -> String {
    if prefix.is_empty() {
        account.to_string()
    } else {
        format!("{prefix}:{account}")
    }
}

pub fn header(owner_repo: &str, prefix: &str) -> String {
    let commodities: String = Unit::ALL
        .iter()
        .map(|u| format!("commodity 1. {}\n", u.symbol()))
        .collect();
    let accounts: String = FIXED_ACCOUNTS
        .iter()
        .map(|a| format!("account {prefix}:{a}\n"))
        .collect();
    format!(
        "; Activity of github.com/{owner_repo}, written by ledgeline-repo-journal.\n\
         ; Re-run `ledgeline-repo-journal sync --file THIS` to append what's new.\n\
         ; Counters, not money: every posting is an unbalanced virtual posting,\n\
         ; and the accounts carry no type.\n\
         \n{commodities}\n{accounts}"
    )
}

/// The `= BALANCE` for each posting of each entry, in order: `Some` where the
/// posting is a stock and its date is on or after the last date already
/// posted to that account. Balances run on from `accounts`.
pub fn assertions(
    prefix: &str,
    entries: &[Entry],
    accounts: &HashMap<String, AccountState>,
) -> Vec<Vec<Option<i64>>> {
    let mut running: HashMap<String, (i64, Option<NaiveDate>)> = accounts
        .iter()
        .map(|(k, v)| (k.clone(), (v.balance, Some(v.last))))
        .collect();
    entries
        .iter()
        .map(|e| {
            e.posts
                .iter()
                .map(|p| {
                    let slot = running
                        .entry(full_account(prefix, &p.account))
                        .or_insert((0, None));
                    slot.0 += p.qty;
                    let in_order = slot.1.is_none_or(|last| e.date >= last);
                    slot.1 = slot.1.max(Some(e.date));
                    (p.assert && in_order).then_some(slot.0)
                })
                .collect()
        })
        .collect()
}

/// Accounts the entries post to that aren't declared yet, in first-use
/// order.
pub fn new_accounts(prefix: &str, entries: &[Entry], declared: &HashSet<String>) -> Vec<String> {
    entries
        .iter()
        .flat_map(|e| &e.posts)
        .map(|p| full_account(prefix, &p.account))
        .fold(Vec::new(), |mut acc, a| {
            if !declared.contains(&a) && !acc.contains(&a) {
                acc.push(a);
            }
            acc
        })
}

/// Commodity directives for the units `entries` post in that `declared`
/// lacks, in [`Unit::ALL`] order: a journal begun before a unit existed
/// declares only the units of its day, and `check --strict` wants them all.
pub fn commodity_declarations(entries: &[Entry], declared: &HashSet<String>) -> String {
    Unit::ALL
        .iter()
        .filter(|u| !declared.contains(u.symbol()))
        .filter(|u| entries.iter().flat_map(|e| &e.posts).any(|p| p.unit == **u))
        .map(|u| format!("commodity 1. {}\n", u.symbol()))
        .collect()
}

/// `k:v, k2:v2`, values through [`tag_value`].
fn tag_list(tags: &[(String, String)]) -> String {
    tags.iter()
        .map(|(k, v)| format!("{k}:{}", tag_value(v)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_entry(prefix: &str, e: &Entry, asserts: &[Option<i64>]) -> String {
    let note = clean_text(&e.note);
    let note = if note.is_empty() {
        "(no message)".to_string()
    } else {
        note
    };
    let tags = tag_list(&e.tags);
    let mut out = format!("{} {} | {}", e.date.format("%Y-%m-%d"), e.payee, note);
    if !tags.is_empty() {
        let _ = write!(out, "  ; {tags}");
    }
    out.push('\n');
    let accounts: Vec<String> = e
        .posts
        .iter()
        .map(|p| format!("({})", full_account(prefix, &p.account)))
        .collect();
    let width = accounts.iter().map(String::len).max().unwrap_or(0);
    let qty_width = e
        .posts
        .iter()
        .map(|p| p.qty.to_string().len())
        .max()
        .unwrap_or(0);
    for ((p, account), assert) in e.posts.iter().zip(&accounts).zip(asserts) {
        let _ = write!(
            out,
            "    {account:<width$}  {:>qty_width$} {}",
            p.qty,
            p.unit.symbol()
        );
        if let Some(total) = assert {
            let _ = write!(out, " = {total} {}", p.unit.symbol());
        }
        if !p.tags.is_empty() {
            let _ = write!(out, "  ; {}", tag_list(&p.tags));
        }
        out.push('\n');
    }
    out
}

/// The text to append for `entries` (already sorted): declarations for new
/// accounts, then each transaction, blank-line separated. Empty when there
/// is nothing to write.
pub fn batch(
    prefix: &str,
    entries: &[Entry],
    declared: &HashSet<String>,
    accounts: &HashMap<String, AccountState>,
) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let declarations: String = new_accounts(prefix, entries, declared)
        .iter()
        .map(|a| format!("account {a}\n"))
        .collect();
    let asserts = assertions(prefix, entries, accounts);
    let body = entries
        .iter()
        .zip(&asserts)
        .map(|(e, a)| render_entry(prefix, e, a))
        .collect::<Vec<_>>()
        .join("\n");
    if declarations.is_empty() {
        body
    } else {
        format!("{declarations}\n{body}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Post, Rank};

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn entry(date: &str, posts: Vec<Post>) -> Entry {
        Entry {
            date: d(date),
            ts: 0,
            rank: Rank::Item,
            payee: "alice".into(),
            note: "n".into(),
            tags: vec![],
            posts,
        }
    }

    #[test]
    fn sanitizing() {
        assert_eq!(clean_text("  a;b \n c\t d  "), "a,b c d");
        assert_eq!(tag_value("area, ui"), "area- ui");
        assert_eq!(tag_value("x;y"), "x-y");
        assert_eq!(tag_value("[bot]\nname"), "bot name");
        assert_eq!(login_slug("dependabot[bot]"), "dependabot");
        assert_eq!(login_slug("a[bot]b"), "a-bot-b");
        assert_eq!(login_slug("Patrick  Walsh"), "Patrick-Walsh");
        assert_eq!(login_slug("zmre"), "zmre");
        assert_eq!(login_slug("(*)"), "unknown");
        assert_eq!(account_segment("zmre/led;ger line"), "zmreledgerline");
    }

    #[test]
    fn header_declares_every_commodity_and_fixed_account() {
        let h = header("zmre/ledgeline", "github:zmre:ledgeline");
        assert!(h.contains("commodity 1. issue\n"));
        assert!(h.contains("commodity 1. visitor\n"));
        assert!(h.contains("account github:zmre:ledgeline:issues:closed:not-planned\n"));
        assert_eq!(h.matches("commodity ").count(), Unit::ALL.len());
        assert_eq!(h.matches("\naccount ").count(), FIXED_ACCOUNTS.len());
    }

    #[test]
    fn assertions_run_on_and_respect_the_date_rule() {
        let accounts = HashMap::from([(
            "P:stars".to_string(),
            AccountState {
                balance: 8,
                last: d("2026-12-01"),
            },
        )]);
        let entries = vec![
            // Same day as the last: in order, asserted.
            entry("2026-12-01", vec![Post::stock("stars", 1, Unit::Star)]),
            // Earlier than the last: no assertion, but still counted.
            entry("2026-11-20", vec![Post::stock("stars", 1, Unit::Star)]),
            // Later again: asserted with both counted.
            entry("2026-12-02", vec![Post::stock("stars", -1, Unit::Star)]),
            // Flows never assert; a fresh account has no last date.
            entry(
                "2026-01-01",
                vec![
                    Post::flow("commits", 1, Unit::Commit),
                    Post::stock("forks", 1, Unit::Fork),
                ],
            ),
        ];
        assert_eq!(
            assertions("P", &entries, &accounts),
            vec![
                vec![Some(9)],
                vec![None],
                vec![Some(9)],
                vec![None, Some(1)]
            ]
        );
    }

    #[test]
    fn rendering() {
        let mut e = entry(
            "2026-11-30",
            vec![
                Post::flow("issues:opened", 1, Unit::Issue),
                Post::stock("issues:open", 1, Unit::Issue),
            ],
        );
        e.note = "Opened issue #12: Crash; on empty\nfile".into();
        e.tags = vec![
            ("issue".into(), "12".into()),
            ("event".into(), "opened".into()),
            ("label".into(), "a,b".into()),
        ];
        let declared: HashSet<String> = ["P:issues:opened".to_string()].into();
        let text = batch("P", &[e], &declared, &HashMap::new());
        assert_eq!(
            text,
            "account P:issues:open\n\n\
             2026-11-30 alice | Opened issue #12: Crash, on empty file  ; issue:12, event:opened, label:a-b\n    \
             (P:issues:opened)  1 issue\n    \
             (P:issues:open)    1 issue = 1 issue\n"
        );
        assert_eq!(batch("P", &[], &declared, &HashMap::new()), "");
    }

    #[test]
    fn empty_note_and_no_tags() {
        let mut e = entry("2026-01-02", vec![Post::flow("commits", 1, Unit::Commit)]);
        e.note = " \n ".into();
        let text = render_entry("P", &e, &[None]);
        assert_eq!(
            text,
            "2026-01-02 alice | (no message)\n    (P:commits)  1 commit\n"
        );
    }

    #[test]
    fn new_accounts_in_first_use_order() {
        let entries = vec![
            entry(
                "2026-01-01",
                vec![Post::flow("loc:added:rs", 1, Unit::Line)],
            ),
            entry(
                "2026-01-02",
                vec![
                    Post::flow("loc:added:ts", 1, Unit::Line),
                    Post::flow("loc:added:rs", 1, Unit::Line),
                    Post::flow("commits", 1, Unit::Commit),
                ],
            ),
        ];
        let declared: HashSet<String> = ["P:commits".to_string()].into();
        assert_eq!(
            new_accounts("P", &entries, &declared),
            vec!["P:loc:added:rs", "P:loc:added:ts"]
        );
    }

    #[test]
    fn posting_tags_follow_the_amount() {
        let mut e = entry(
            "2026-12-22",
            vec![
                Post::flow("downloads:macos:Ledgeline-arm64.dmg", 11, Unit::Download)
                    .tagged("asset", "842989670"),
                Post::flow("checksums:SHA256SUMS.txt", 2, Unit::Download)
                    .tagged("asset", "842989815")
                    .tagged("note", "a,b"),
                Post::flow("releases", 1, Unit::Release),
            ],
        );
        e.payee = "github".into();
        e.tags = vec![
            ("release".into(), "v0.5.0".into()),
            ("baseline".into(), String::new()),
        ];
        assert_eq!(
            render_entry("P", &e, &[None, None, None]),
            "2026-12-22 github | n  ; release:v0.5.0, baseline:\n    \
             (P:downloads:macos:Ledgeline-arm64.dmg)  11 download  ; asset:842989670\n    \
             (P:checksums:SHA256SUMS.txt)              2 download  ; asset:842989815, note:a-b\n    \
             (P:releases)                              1 release\n"
        );
    }

    #[test]
    fn full_accounts() {
        assert_eq!(full_account("P", "stars"), "P:stars");
        assert_eq!(full_account("", "github:o:r:stars"), "github:o:r:stars");
    }

    #[test]
    fn commodities_only_for_undeclared_units_in_use() {
        let entries = vec![
            entry(
                "2026-12-22",
                vec![Post::flow("crates:x", 3, Unit::Download)],
            ),
            entry(
                "2026-12-22",
                vec![
                    Post::flow("releases", 1, Unit::Release),
                    Post::flow("commits", 1, Unit::Commit),
                    Post::flow("crates:x", 1, Unit::Download),
                ],
            ),
        ];
        let old: HashSet<String> = ["issue", "commit"].map(String::from).into();
        assert_eq!(
            commodity_declarations(&entries, &old),
            "commodity 1. release\ncommodity 1. download\n"
        );
        let all: HashSet<String> = Unit::ALL.map(|u| u.symbol().to_string()).into();
        assert_eq!(commodity_declarations(&entries, &all), "");
        assert_eq!(commodity_declarations(&[], &old), "");
    }
}
