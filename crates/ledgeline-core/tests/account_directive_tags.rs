//! Tags on an `account` directive's indented comment lines, read as hledger
//! 2.0 reads them (`parse::directives::account_comment_line` states the rules).
//!
//! Every expectation here was checked against hledger 2.0 on the same text
//! (`tags --values`, `accounts --declared tag:NAME=VALUE`, `accounts
//! --types`), 2026-12-09. With `LEDGELINE_HLEDGER_ACCOUNT_TAGS_CHECK=1`
//! (`just hledger-checks`) the same comparisons also run against the
//! `hledger` on `PATH`, so a change to either side cannot quietly drift.

use ledgeline_core::model::Journal;
use ledgeline_core::parse_journal;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_ACCOUNT_TAGS_CHECK";

/// Every case the rules name, in one journal (invented).
const JOURNAL: &str = "\
account expenses:food  ; type: X
  ; budget: monthly
  ; note line, track: sum
    # hashtag: h1
  ; afterhash: no
account expenses:rent
\t; tabbed: yes
 ; onespace: yes

  ; afterblank: no
account assets:bank
  ; alias: bk
  alias checking
  ; aftersub: no
  note somenote ; innote: no
account assets:cash  ; dup: one
  ; dup: two
  ; dup: three, other: x y z, last:
account liabilities:card
;flush: no
account equity:opening
  ; type: E
  ; type: L
account revenues:misc
  * starred: no
  ; afterstar: no
account expenses:empty
  ;
  ; afterempty: yes

2024-01-01 one
  expenses:food   1
  bk
";

fn journal() -> Journal {
    parse_journal(JOURNAL, "t.journal").expect("parses")
}

/// Every declared account's tags, aliases' `alias` tags included.
fn tags_of(journal: &Journal, account: &str) -> Vec<(String, String)> {
    journal
        .account_tags(account)
        .expect("declared")
        .iter()
        .map(|(n, v)| (n.clone(), v.clone()))
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
        .collect()
}

#[test]
fn indented_semicolon_lines_continue_the_comment() {
    let j = journal();
    assert_eq!(
        tags_of(&j, "expenses:food"),
        pairs(&[("type", "X"), ("budget", "monthly"), ("track", "sum")])
    );
    // A tab or a single space is indentation enough; a blank line ends it.
    assert_eq!(
        tags_of(&j, "expenses:rent"),
        pairs(&[("tabbed", "yes"), ("onespace", "yes")])
    );
    // An empty `;` line is a comment line: what follows it still counts.
    assert_eq!(
        tags_of(&j, "expenses:empty"),
        pairs(&[("afterempty", "yes")])
    );
}

#[test]
fn a_hash_star_subdirective_or_column_zero_line_ends_the_comment() {
    let j = journal();
    assert!(tags_of(&j, "revenues:misc").is_empty());
    assert!(tags_of(&j, "liabilities:card").is_empty());
    // The `alias:` tag and the `alias` subdirective both name it; the `;`
    // line after the subdirective and the `note`'s comment are not its tags.
    assert_eq!(
        tags_of(&j, "assets:bank"),
        pairs(&[("alias", "bk"), ("alias", "checking")])
    );
    let bank = j
        .accounts
        .iter()
        .find(|d| d.name.as_str() == "assets:bank")
        .unwrap();
    assert_eq!(bank.aliases, ["bk", "checking"]);
    assert_eq!(bank.comment_lines, 1);
    assert_eq!(
        bank.subdirectives,
        [
            "alias checking",
            "; aftersub: no",
            "note somenote ; innote: no"
        ]
    );
    // `bk` reaches the account through the indented `alias:` tag.
    assert_eq!(
        j.transactions[0].postings[1].account.as_str(),
        "assets:bank"
    );
}

#[test]
fn a_repeated_tag_is_kept_every_time_and_the_first_type_wins() {
    let j = journal();
    assert_eq!(
        tags_of(&j, "assets:cash"),
        pairs(&[
            ("dup", "one"),
            ("dup", "two"),
            ("dup", "three"),
            ("other", "x y z"),
            ("last", ""),
        ])
    );
    let types =
        ledgeline_core::reports::AccountTypes::new(&ledgeline_core::reports::account_decls(&j));
    assert_eq!(
        types.resolve("equity:opening"),
        Some(ledgeline_core::reports::AccountType::Equity)
    );
}

#[test]
fn the_comment_text_is_hledger_s_followingcomment() {
    // One line per comment line, stripped; an empty first line when the
    // directive's own line has none (hledger's `adicomment`, the same
    // `followingcommentp` its `tcomment`/`pcomment` come from).
    let j = journal();
    let comment = |name: &str| {
        j.accounts
            .iter()
            .find(|d| d.name.as_str() == name)
            .unwrap()
            .comment
            .clone()
    };
    assert_eq!(
        comment("expenses:food"),
        "type: X\nbudget: monthly\nnote line, track: sum\n"
    );
    assert_eq!(comment("expenses:rent"), "\ntabbed: yes\nonespace: yes\n");
    assert_eq!(comment("expenses:empty"), "\n\nafterempty: yes\n");
    assert_eq!(comment("liabilities:card"), "");
}

// ---------------------------------------------------------------------------
// The opt-in hledger cross-check
// ---------------------------------------------------------------------------

fn hledger(file: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("hledger")
        .arg("-f")
        .arg(file)
        .arg("--no-conf")
        .args(args)
        .output()
        .expect("hledger runs");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn lines(text: &str) -> BTreeSet<String> {
    text.lines().map(str::to_string).collect()
}

/// hledger agrees with the parse on every tag of every declared account:
/// which tags exist, which accounts carry each name, which carry each value,
/// and each account's type.
#[test]
fn hledger_agrees_on_every_account_tag() {
    if std::env::var(OPT_IN).is_err() {
        eprintln!("skipped: set {OPT_IN}=1 (see `just hledger-checks`)");
        return;
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("t.journal");
    std::fs::write(&file, JOURNAL).expect("write");
    let j = journal();

    // hledger 1.x (`just hledger-checks hledger1`) reads the indented `;`
    // lines the same way, but not an `alias NAME` subdirective as a tag: that
    // is hledger 2's, and the books are read as hledger 2 reads them.
    let version = Command::new("hledger")
        .arg("--version")
        .output()
        .expect("hledger runs");
    let hledger1 = String::from_utf8_lossy(&version.stdout).starts_with("hledger 1.");
    let mut by_name: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut by_value: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
    for decl in &j.accounts {
        for (name, value) in &decl.tags {
            if hledger1 && name == "alias" {
                continue;
            }
            by_name
                .entry(name)
                .or_default()
                .insert(decl.name.to_string());
            by_value
                .entry((name, value))
                .or_default()
                .insert(decl.name.to_string());
        }
    }
    // The journal's transactions carry no tags, so `tags` lists exactly the
    // accounts' — and none of the lines hledger ignores.
    let names: BTreeSet<String> = by_name.keys().map(|n| (*n).to_string()).collect();
    let mut theirs = lines(&hledger(&file, &["tags"]));
    if hledger1 {
        // `alias: bk` on the comment line is a tag in 1.x too.
        theirs.remove("alias");
    }
    assert_eq!(theirs, names);
    for (name, accounts) in &by_name {
        let query = format!("tag:^{name}$");
        assert_eq!(
            &lines(&hledger(&file, &["accounts", "--declared", &query])),
            accounts,
            "{query}"
        );
    }
    for ((name, value), accounts) in &by_value {
        let query = format!("tag:^{name}$=^{value}$");
        assert_eq!(
            &lines(&hledger(&file, &["accounts", "--declared", &query])),
            accounts,
            "{query}"
        );
    }
    // `accounts --types`: `NAME    ; type: L` for each account.
    let theirs: BTreeMap<String, String> = hledger(&file, &["accounts", "--declared", "--types"])
        .lines()
        .filter_map(|line| {
            let (name, kind) = line.split_once("; type: ")?;
            Some((name.trim().to_string(), kind.trim().to_string()))
        })
        .collect();
    let ours: BTreeMap<String, String> = j
        .accounts
        .iter()
        .filter_map(|d| {
            let (_, kind) = d.tags.iter().find(|(n, _)| n == "type")?;
            Some((d.name.to_string(), kind.clone()))
        })
        .collect();
    // hledger also lists the types it infers from names; compare the
    // declared ones (the first `type:` of each).
    let theirs: BTreeMap<String, String> = theirs
        .into_iter()
        .filter(|(name, _)| ours.contains_key(name))
        .collect();
    assert_eq!(theirs, ours);
}
