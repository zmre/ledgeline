//! Ready-made blocks: what people most often ask of their spending, each a
//! plain hledger command with its display already chosen, for "Add a block".
//!
//! They count every expense account by its type (`type:X`), so a name like
//! `liabilities:expenses-due` stays out. Only spending by tag asks a
//! question: which tag. It offers the tags the books' spending has
//! ([`tags_to_group_by`]) and leaves out the money without the one chosen.
//!
//! A ranking has one money. Spending in several is shown in the books' main
//! money ([`main_money`], what Ledgeline's own reports open in), each amount
//! at its date's price.

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::commands::load::join;
use ledgeline_core::model::Journal;
use ledgeline_core::reports::{AccountType, AccountTypes, ReportPrices, account_decls, main_money};
use ledgeline_core::suggest::tags_to_group_by;
use serde::Serialize;

use crate::text::shell_quote;

/// What the ready-made blocks need to know of the books' spending.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spending {
    /// How deep the categories are: a segment past the shallowest expense
    /// account (`expenses` → 2). `None` when nothing is posted to one.
    depth: Option<usize>,
    /// The tags on it, with how many postings have each.
    tags: BTreeMap<String, usize>,
    /// The commodities it is in.
    commodities: BTreeSet<String>,
    /// The books' main money, when it is in several.
    main: Option<String>,
}

impl Spending {
    /// Read what a report over `journals` reads: all of them together.
    #[must_use]
    pub fn read(journals: &[&Journal]) -> Self {
        let mut all = journals.iter().map(|journal| Self::of(journal)).fold(
            Self::default(),
            |mut all, one| {
                all.depth = all.depth.into_iter().chain(one.depth).min();
                for (name, uses) in one.tags {
                    *all.tags.entry(name).or_default() += uses;
                }
                all.commodities.extend(one.commodities);
                all
            },
        );
        // Reading every price is slow in some books, so only when it matters.
        if all.commodities.len() > 1 {
            all.main = main_of(journals);
        }
        all
    }

    /// One journal's, but for the main money.
    fn of(journal: &Journal) -> Self {
        let types = AccountTypes::new(&account_decls(journal));
        let is_expense = |name: &str| types.resolve(name) == Some(AccountType::Expense);
        let spent = || {
            let postings = journal.transactions.iter().flat_map(|txn| &txn.postings);
            postings.filter(|posting| is_expense(&posting.account.0))
        };
        let depth = spent()
            .map(|posting| {
                let name = posting.account.0.as_str();
                let top = name
                    .match_indices(':')
                    .map(|(end, _)| &name[..end])
                    .find(|ancestor| is_expense(ancestor))
                    .unwrap_or(name);
                top.split(':').count() + 1
            })
            .min();
        let commodities = spent()
            .flat_map(|posting| &posting.amounts)
            .map(|amount| amount.commodity.0.clone())
            .collect();
        Self {
            depth,
            commodities,
            main: None,
            tags: tags_to_group_by(journal, is_expense).into_iter().collect(),
        }
    }
}

/// The main money of `journals` together.
fn main_of(journals: &[&Journal]) -> Option<String> {
    let joined;
    let books = match journals {
        [only] => only,
        _ => {
            let each = journals.iter().map(|journal| (*journal).clone());
            joined = each.reduce(join)?;
            &joined
        }
    };
    let main = main_money(books, &ReportPrices::of(books).ok()?).ok()??;
    Some(main.0)
}

/// A block to add in one go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadyBlock {
    /// Its id (`top-payees`).
    pub id: &'static str,
    /// Its name in the menu.
    pub label: &'static str,
    /// What it shows.
    pub note: &'static str,
    /// The block body; `None` for the one that needs a tag first
    /// ([`Ready::tags`] has its bodies).
    pub body: Option<String>,
}

/// Spending by one tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagBlock {
    /// The tag.
    pub name: String,
    /// The block body.
    pub body: String,
}

/// The ready-made blocks the books support.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Ready {
    /// In menu order; none when the books have no spending.
    pub blocks: Vec<ReadyBlock>,
    /// What "Spending by tag" can group by, the most used first.
    pub tags: Vec<TagBlock>,
}

/// The ready-made blocks for books with this spending.
#[must_use]
pub fn ready_blocks(spending: &Spending) -> Ready {
    let Some(depth) = spending.depth else {
        return Ready::default();
    };
    let block = |id, label, note, body| ReadyBlock {
        id,
        label,
        note,
        body,
    };
    let value = spending
        .main
        .as_ref()
        .map(|main| format!(" {}", shell_quote(&format!("--value=then,{main}"), true)))
        .unwrap_or_default();
    let top =
        |source: &str, flags: &str, title: &str| top(source, &format!("{value}{flags}"), title);
    let mut tags: Vec<(&String, &usize)> = spending.tags.iter().collect();
    tags.sort_by(|a, b| b.1.cmp(a.1));
    Ready {
        blocks: vec![
            block(
                "top-payees",
                "Top payees",
                "who the money went to",
                Some(top("bal type:X", " --pivot payee", "Top payees")),
            ),
            block(
                "top-categories",
                "Top categories",
                "what it went on",
                Some(top(
                    "bal type:X",
                    &format!(" --depth={depth}"),
                    "Top categories",
                )),
            ),
            block(
                "biggest-transactions",
                "Biggest transactions",
                "the ten largest expenses",
                Some(top("reg type:X", "", "Biggest transactions")),
            ),
            block(
                "spending-by-tag",
                "Spending by tag…",
                "asks which tag",
                None,
            ),
        ],
        tags: tags
            .into_iter()
            .map(|(name, _)| TagBlock {
                name: name.clone(),
                body: by_tag(name, &value),
            })
            .collect(),
    }
}

/// This year's spending by the tag `name`, of the money that has it.
fn by_tag(name: &str, value: &str) -> String {
    let term = format!("tag:^{}$", regex_escaped(name));
    top(
        &format!("bal type:X {}", shell_quote(&term, true)),
        &format!("{value} --pivot {}", shell_quote(name, true)),
        &format!("Spending by {name}"),
    )
}

/// `source`'s ten largest rows this year.
fn top(source: &str, flags: &str, title: &str) -> String {
    let title = format!("{title} this year");
    format!(
        "{source} -b \"this year\"{flags}\n\nTop\n  title={} count=10\n",
        shell_quote(&title, false)
    )
}

/// `text` as a regular expression that matches it as it is.
fn regex_escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::{BlockBody, NoArgsFiles};

    fn spending(journal: &str) -> Spending {
        spending_of(&[journal])
    }

    fn spending_of(journals: &[&str]) -> Spending {
        let parsed: Vec<Journal> = journals
            .iter()
            .map(|text| ledgeline_core::parse_journal(text, "x.journal").expect("parses"))
            .collect();
        Spending::read(&parsed.iter().collect::<Vec<_>>())
    }

    fn body<'a>(ready: &'a Ready, id: &str) -> &'a str {
        let block = ready.blocks.iter().find(|b| b.id == id).expect("a block");
        block.body.as_deref().expect("a body")
    }

    #[test]
    fn each_block_is_a_plain_command_with_its_display() {
        let ready = ready_blocks(&spending(
            "2026-01-01 Inn  ; trip: coast\n    expenses:fun  $5\n    assets:cash\n",
        ));
        assert_eq!(
            body(&ready, "top-payees"),
            "bal type:X -b \"this year\" --pivot payee\n\nTop\n  title=\"Top payees this year\" count=10\n"
        );
        assert_eq!(
            body(&ready, "top-categories"),
            "bal type:X -b \"this year\" --depth=2\n\nTop\n  title=\"Top categories this year\" count=10\n"
        );
        assert_eq!(
            body(&ready, "biggest-transactions"),
            "reg type:X -b \"this year\"\n\nTop\n  title=\"Biggest transactions this year\" count=10\n"
        );
        assert_eq!(ready.blocks[3].body, None);
        assert_eq!(
            ready.tags,
            [TagBlock {
                name: "trip".into(),
                body: "bal type:X tag:^trip$ -b \"this year\" --pivot trip\n\nTop\n  title=\"Spending by trip this year\" count=10\n".into(),
            }]
        );
    }

    #[test]
    fn a_tags_name_is_written_so_that_it_reads_back() {
        for name in ["c++", "o'brien", "say\"so\"", "a|b", "$x", "#1", "=x", "é"] {
            let body = BlockBody::parse(&by_tag(name, ""));
            assert!(body.warnings.is_empty(), "{name}: {:?}", body.warnings);
            body.data_spec(&NoArgsFiles)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn spending_in_several_moneys_is_shown_in_the_main_one() {
        let ready = |journal: &str| ready_blocks(&spending(journal));
        let both = "P 2026-01-01 EUR $1.10\n\n\
                    2026-01-01 Shop\n    expenses:food  $5\n    assets:bank\n\n\
                    2026-01-02 Shop\n    expenses:fun  $5\n    assets:bank\n\n\
                    2026-01-03 Café  ; trip: rome\n    expenses:food  9 EUR\n    assets:bank\n";
        let blocks = ready(both);
        let bodies = blocks.blocks.iter().filter_map(|b| b.body.as_deref());
        for body in bodies.chain([blocks.tags[0].body.as_str()]) {
            assert!(
                body.contains(" --value=then,$ ") || body.contains(" --value=then,$\n"),
                "{body}"
            );
            let read = BlockBody::parse(body);
            read.data_spec(&NoArgsFiles)
                .unwrap_or_else(|e| panic!("{body}: {e}"));
        }
        // A stock elsewhere in the books changes nothing.
        let one = "2026-01-01 Shop\n    expenses:food  $5\n    assets:bank\n\n\
                   2026-01-02 Broker\n    assets:shares  2 XYZ @ $10\n    assets:bank\n";
        assert!(!body(&ready(one), "top-payees").contains("--value"));
    }

    /// One journal in dollars and one in euros: neither has two moneys, and the
    /// report, which reads both, does.
    #[test]
    fn journals_each_in_their_own_money_are_shown_in_the_main_one_of_all() {
        let us = "P 2026-01-01 EUR $1.10\n\n\
                  2026-01-01 Shop\n    expenses:food  $5\n    assets:bank\n\n\
                  2026-01-02 Shop\n    expenses:fun  $5\n    assets:bank\n";
        let eu = "2026-01-03 Café\n    expenses:food  9 EUR\n    assets:eu\n";
        for journals in [[us, eu], [eu, us]] {
            let both = spending_of(&journals);
            let body = body(&ready_blocks(&both), "top-payees").to_string();
            assert!(body.contains(" --value=then,$ "), "{body}");
        }
        // Two in one money need nothing converted.
        let both = spending_of(&[us, us]);
        assert!(!body(&ready_blocks(&both), "top-payees").contains("--value"));
    }

    #[test]
    fn categories_start_below_where_the_expenses_do() {
        let depth = |journal: &str| spending(journal).depth;
        let nested = "account home:costs  ; type: X\n\n\
                      2026-01-01 a\n    home:costs:food:snacks  $5\n    home:bank\n";
        assert_eq!(depth(nested), Some(3));
        assert_eq!(
            depth("2026-01-01 a\n    expenses:food:snacks  $5\n    assets:bank\n"),
            Some(2)
        );
        assert_eq!(
            depth("2026-01-01 a\n    income:pay  $-5\n    assets:bank\n"),
            None
        );
    }

    #[test]
    fn books_with_no_spending_offer_none_and_two_journals_add_up() {
        let money = "2026-01-01 a  ; trip:x\n    expenses:food  $5\n    assets:bank\n";
        let runs = "2026-01-01 run  ; route:hill\n    (fit:run)  3 mi\n";
        assert_eq!(ready_blocks(&spending(runs)), Ready::default());
        for journals in [[money, runs], [runs, money]] {
            assert_eq!(spending_of(&journals), spending(money));
        }
        assert_eq!(spending_of(&[money, money]).tags["trip"], 2);
    }
}
