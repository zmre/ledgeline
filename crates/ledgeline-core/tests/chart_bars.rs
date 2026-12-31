//! The Activity chart by payee and by tag.
//!
//! The bars and what is folded under them add up to the total beside the
//! chart. The text a bar adds to the search, read as a report's filter, comes
//! to what the bar says. With `LEDGELINE_HLEDGER_SCOPE_CHECK=1` the hledger
//! binary reads it too, and the bars are those of its `bal --pivot`.

mod common;

use std::collections::BTreeMap;

use ledgeline_core::hledger::json::{BalanceReport, RegisterRow};
use ledgeline_core::reports::{Interval, Money, RootCategory};
use ledgeline_core::scope::Filter;
use ledgeline_core::suggest::{Bar, Vocabulary};
use ledgeline_core::view::Classes;
use ledgeline_core::view::filter::{JournalFilter, display_order, filter_positions};
use ledgeline_core::view::rows::haystack;
use ledgeline_core::view::series::{
    ChartMode, ChartSpec, GroupBy, Grouping, JournalView, chart, grouped_chart, sign_table, summary,
};
use ledgeline_core::view::wire::DeclaredStyles;
use ledgeline_core::{Dec, Journal, parse_journal};
use proptest::prelude::*;
use serde_json::Value;

const FIXTURE: &str = "scope/spending.journal";
const TODAY: &str = "2026-07-01";

fn spending() -> Journal {
    let path = common::fixtures_dir().join(FIXTURE);
    let text = std::fs::read_to_string(&path).expect("the fixture reads");
    parse_journal(&text, &path.to_string_lossy()).expect("the fixture parses")
}

fn written(text: &str) -> Journal {
    parse_journal(text, "test.journal").expect("the journal parses")
}

/// What to draw: the defaults are the page's, of expenses in dollars.
struct Asked<'a> {
    search: &'a str,
    within: &'a str,
    accounts: &'a [&'a str],
    commodity: &'a str,
    category: Option<RootCategory>,
    mode: ChartMode,
    max: usize,
    similar: bool,
}

impl Default for Asked<'_> {
    fn default() -> Self {
        Self {
            search: "",
            within: "",
            accounts: &[],
            commodity: "$",
            category: Some(RootCategory::Expense),
            mode: ChartMode::Pie,
            max: 6,
            similar: false,
        }
    }
}

/// The chart grouped by `by` (`None`: not asked to group), and the summary
/// beside it.
fn drawn(journal: &Journal, by: Option<&str>, asked: &Asked<'_>) -> (Value, Value) {
    let classes = Classes::of(journal);
    let signs = sign_table(journal, &classes);
    let declared = DeclaredStyles::of(journal);
    let money = Money::with_rates(journal);
    let view = JournalView {
        journal,
        classes: &classes,
        signs: &signs,
        declared: &declared,
        money: &money,
        shown: None,
    };
    let filter = JournalFilter::new(
        None,
        None,
        asked.accounts.iter().map(|name| (*name).to_string()),
        asked.search,
        TODAY,
    )
    .expect("a search the filter reads")
    .within(Filter::parse(asked.within, TODAY).expect("a filter the engine reads"));
    let haystacks: Vec<Box<str>> = journal
        .transactions
        .iter()
        .map(|txn| haystack(txn, &declared).into_boxed_str())
        .collect();
    let rows = filter_positions(journal, &display_order(journal), Some(&haystacks), &filter);
    let spec = ChartSpec {
        depth: 2,
        commodity: asked.commodity.to_string(),
        category: asked.category,
        max: asked.max,
    };
    let answer = match by {
        None => chart(view, &rows, &filter, &spec, asked.mode),
        Some(by) => grouped_chart(
            view,
            &rows,
            &filter,
            &spec,
            asked.mode,
            &Grouping {
                by: GroupBy::parse(by).expect("something to group by"),
                similar: asked.similar,
            },
        ),
    };
    let json = |value| serde_json::to_value(value).expect("serializes");
    (
        json(answer),
        serde_json::to_value(summary(view, &rows, &filter)).expect("serializes"),
    )
}

/// Every bar, the folded ones too: name, or `None`, and value.
fn all_bars(bars: &Value) -> Vec<(Option<String>, f64)> {
    let of = |key: &str| bars[key].as_array().cloned().unwrap_or_default();
    [of("rows"), of("rest")]
        .concat()
        .iter()
        .map(|bar| {
            (
                bar["name"].as_str().map(str::to_string),
                bar["value"].as_f64().expect("a number"),
            )
        })
        .collect()
}

/// The expenses the summary has in `commodity`.
fn spent(summary: &Value, commodity: &str) -> i64 {
    summary["perCommodity"]
        .as_array()
        .expect("commodities")
        .iter()
        .find(|entry| entry["commodity"] == commodity)
        .map_or(0, |entry| {
            let expenses = &entry["expenses"];
            let places = expenses["p"].as_i64().expect("places");
            let mantissa: i64 = expenses["m"].as_str().expect("m").parse().expect("digits");
            mantissa * 10_i64.pow(u32::try_from(2 - places).expect("cents"))
        })
}

fn cents(value: f64) -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    let cents = (value * 100.0).round() as i64;
    cents
}

fn value_of(bars: &Value, name: &str) -> i64 {
    all_bars(bars)
        .into_iter()
        .find(|(own, _)| {
            own.as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(name))
        })
        .map(|(_, value)| cents(value))
        .unwrap_or_else(|| panic!("no bar {name:?} in {bars}"))
}

fn offered(chart: &Value) -> Vec<&str> {
    chart["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .map(|tag| tag.as_str().expect("a name"))
        .collect()
}

/// The bars, and those under the last, come to the total beside the chart:
/// for payees and tags, with refunds, and in either currency.
#[test]
fn the_bars_come_to_the_total_beside_them() {
    let journal = spending();
    for by in ["payee", "tag:trip", "tag:tax-line", "tag:nothing"] {
        for search in ["", "payee:skylark", "tag:trip", "cafe", "acct:giving"] {
            for commodity in ["$", "EUR"] {
                for max in [1, 2, 6, 50] {
                    let label = format!("{by} of {search:?} in {commodity}, {max} at most");
                    let asked = Asked {
                        search,
                        commodity,
                        max,
                        ..Asked::default()
                    };
                    let (chart, summary) = drawn(&journal, Some(by), &asked);
                    let bars = &chart["bars"];
                    let beside = spent(&summary, commodity);
                    assert_eq!(
                        cents(bars["total"]["value"].as_f64().expect("total")),
                        beside,
                        "{label}"
                    );
                    let all = all_bars(bars);
                    assert_eq!(
                        all.iter().map(|(_, v)| cents(*v)).sum::<i64>(),
                        beside,
                        "{label}"
                    );
                    let shown = bars["rows"].as_array().expect("rows").len();
                    assert!(
                        shown + usize::from(!bars["other"].is_null()) <= max,
                        "{label}"
                    );
                    let folded = bars["rest"].as_array().map_or(0, Vec::len);
                    assert_eq!(bars["other"]["count"].as_u64().unwrap_or(0), folded as u64);
                    // Longest first, whichever way they go.
                    assert!(
                        all.is_sorted_by(|a, b| a.1.abs() >= b.1.abs()),
                        "{label}: {all:?}"
                    );
                }
            }
        }
    }
}

/// A refund takes from its payee, and one that is all refund goes below zero.
#[test]
fn a_refund_takes_from_its_payee() {
    let journal = spending();
    let (chart, _) = drawn(&journal, Some("payee"), &Asked::default());
    let bars = &chart["bars"];
    // $135.03 spent and $60.00 back.
    assert_eq!(value_of(bars, "Larch Outfitters"), 7503);
    assert_eq!(value_of(bars, "Skylark Air"), -51_240);
}

/// The entry that closes a statement moves no money, so it is in no bar of a
/// chart of every account, by payee or by tag, and its tags aren't offered.
#[test]
fn a_statement_s_record_is_in_no_bar() {
    let journal = written(
        "account assets  ; type:C\n\n\
         2026-01-01 Shop  ; trip:coast\n    expenses:food  $5.00\n    assets:bank\n\n\
         2026-01-05 Inn  ; trip:hills\n    expenses:stay  $9.00\n    assets:bank\n\n\
         2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:-14.00\n    \
             assets:bank  $0.00 = $-14.00\n\n\
         2026-02-28 * Statement balance  ; assert:, reconciled:2026-02-28, statement:-14.00\n    \
             assets:bank  $0.00 = $-14.00\n",
    );
    let asked = || Asked {
        category: Some(RootCategory::Asset),
        ..Asked::default()
    };
    let names = |by| {
        let (chart, _) = drawn(&journal, Some(by), &asked());
        let mut names: Vec<_> = all_bars(&chart["bars"])
            .into_iter()
            .map(|(name, _)| name.expect("a name"))
            .collect();
        names.sort();
        names
    };
    assert_eq!(names("payee"), ["Inn", "Shop"]);
    assert_eq!(names("tag:trip"), ["coast", "hills"]);
    assert_eq!(
        offered(&drawn(&journal, Some("auto"), &asked()).0),
        ["trip"]
    );
}

/// Letter case and spaces never tell two payees apart. Numbers do, until
/// similar names are combined.
#[test]
fn spellings_are_one_payee_and_similar_names_only_when_asked() {
    let journal = spending();
    let bars = |similar| {
        let asked = Asked {
            similar,
            ..Asked::default()
        };
        drawn(&journal, Some("payee"), &asked).0["bars"].clone()
    };
    let apart = bars(false);
    assert_eq!(value_of(&apart, "Corner Cafe"), 1850 + 2100 + 3425 + 975);
    assert_eq!(value_of(&apart, "Harbor Fuel #12"), 4100 + 4410);
    assert_eq!(value_of(&apart, "Harbor Fuel #47"), 3820);

    let together = bars(true);
    assert_eq!(value_of(&together, "Corner Cafe"), 1850 + 2100 + 3425 + 975);
    let fuel = all_bars(&together)
        .into_iter()
        .filter(|(name, _)| {
            name.as_deref()
                .is_some_and(|name| name.to_lowercase().contains("fuel"))
        })
        .map(|(_, value)| cents(value))
        .collect::<Vec<_>>();
    assert_eq!(fuel, [4100 + 4410 + 3820]);
    assert_eq!(
        cents(together["total"]["value"].as_f64().expect("total")),
        cents(apart["total"]["value"].as_f64().expect("total"))
    );
}

/// The nearest tag counts: the posting's own, then its transaction's, then its
/// account's, then that of the account above.
#[test]
fn a_posting_has_the_tag_nearest_to_it() {
    let journal = written(
        "account expenses:car            ; use:own\n\
         account expenses:car:fuel       ; use:work\n\n\
         2026-01-01 A\n    expenses:car  $1.00\n    assets:cash\n\n\
         2026-01-02 B\n    expenses:car:fuel  $2.00\n    assets:cash\n\n\
         2026-01-03 C  ; use:trip\n    expenses:car:fuel  $4.00\n    assets:cash\n\n\
         2026-01-04 D  ; use:trip\n    expenses:car  $8.00  ; use:lent\n    \
         expenses:food  $16.00\n    assets:cash\n\n\
         2026-01-05 E\n    expenses:food  $32.00\n    assets:cash\n\n\
         2026-01-06 F  ; use:\n    expenses:food  $64.00\n    assets:cash\n",
    );
    let (chart, _) = drawn(&journal, Some("tag:use"), &Asked::default());
    let bars: BTreeMap<Option<String>, i64> = all_bars(&chart["bars"])
        .into_iter()
        .map(|(name, value)| (name, cents(value) / 100))
        .collect();
    let named = |name: &str| Some(name.to_string());
    assert_eq!(
        bars,
        BTreeMap::from([
            (None, 32),
            (named(""), 64),
            (named("lent"), 8),
            (named("own"), 1),
            (named("trip"), 4 + 16),
            (named("work"), 2),
        ])
    );
    assert_eq!(chart["bars"]["by"], "tag:use");
}

/// Payees, once a filter leaves one group of accounts: a pie of it would be a
/// circle. Never without one, never for a line, and never for two groups.
#[test]
fn auto_turns_to_payees_when_a_filter_leaves_one_account() {
    let journal = spending();
    let by = |asked: &Asked<'_>| {
        let (chart, _) = drawn(&journal, Some("auto"), asked);
        match &chart["bars"]["by"] {
            Value::String(by) => by.clone(),
            _ => {
                assert!(chart["pie"].is_array() || chart["line"].is_array());
                "account".to_string()
            }
        }
    };
    let giving = Asked {
        search: "acct:giving",
        ..Asked::default()
    };
    assert_eq!(by(&giving), "payee");
    assert_eq!(
        by(&Asked {
            accounts: &["expenses:giving"],
            ..Asked::default()
        }),
        "payee"
    );
    assert_eq!(
        by(&Asked {
            search: "shelter",
            ..Asked::default()
        }),
        "payee"
    );
    assert_eq!(by(&Asked::default()), "account");
    assert_eq!(
        by(&Asked {
            search: "tag:trip",
            ..Asked::default()
        }),
        "account"
    );
    assert_eq!(
        by(&Asked {
            mode: ChartMode::Line(Interval::Monthly),
            ..giving
        }),
        "account"
    );
    // One account in the whole books is no reason to change.
    let small = written("2026-01-01 A\n    expenses:food  $1.00\n    assets:cash\n");
    assert!(drawn(&small, Some("auto"), &Asked::default()).0["bars"].is_null());
}

/// By account it is the chart it always was, and nobody who doesn't ask to
/// group sees anything new.
#[test]
fn an_answer_by_account_is_the_chart_as_it_was() {
    let journal = spending();
    for mode in [ChartMode::Pie, ChartMode::Line(Interval::Weekly)] {
        let asked = Asked {
            mode,
            ..Asked::default()
        };
        let (plain, _) = drawn(&journal, None, &asked);
        assert!(plain.get("tags").is_none() && plain.get("bars").is_none());
        let (mut grouped, _) = drawn(&journal, Some("account"), &asked);
        assert!(grouped["tags"].is_array());
        grouped.as_object_mut().expect("a chart").remove("tags");
        assert_eq!(grouped, plain);
    }
}

/// A tag is offered when it has two values and at least half of the money, and
/// is a person's: `tax-line` is, and what the app keeps notes in isn't.
#[test]
fn tags_are_offered_that_divide_most_of_the_money() {
    let journal = spending();
    let tags = |search| {
        let asked = Asked {
            search,
            ..Asked::default()
        };
        drawn(&journal, Some("auto"), &asked).0
    };
    assert_eq!(offered(&tags("acct:giving")), ["tax-line"]);
    assert_eq!(offered(&tags("tag:trip")), ["trip"]);
    // One value divides nothing.
    assert!(offered(&tags("acct:church")).is_empty());

    let half = |worth: &str| {
        written(&format!(
            "2026-01-01 A  ; class:x, reviewed:2026-01-02, id:1, _own:1, assert:1, tax:a\n    \
             expenses:food  $5.00\n    assets:cash\n\n\
             2026-01-02 B  ; class:y, reviewed:2026-01-03, id:2, _own:2, assert:2, tax:b\n    \
             expenses:food  $5.00\n    assets:cash\n\n\
             2026-01-03 C  ; tax:c\n    expenses:food  ${worth}\n    assets:cash\n"
        ))
    };
    let of = |journal: &Journal| {
        offered(&drawn(journal, Some("auto"), &Asked::default()).0)
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(of(&half("10.00")), ["tax", "class"]);
    assert_eq!(of(&half("10.01")), ["tax"]);

    let many = written(
        &["one", "two"]
            .map(|value| {
                let tags: Vec<String> = ('a'..='g').map(|name| format!("{name}:{value}")).collect();
                format!(
                    "2026-01-01 A  ; {}\n    expenses:food  $1.00\n    assets:cash\n",
                    tags.join(", ")
                )
            })
            .join("\n"),
    );
    assert_eq!(of(&many), ["a", "b", "c", "d", "e"]);
}

/// `hledger COMMAND` on the fixture, its words split as a shell would.
fn real<T: serde::de::DeserializeOwned>(hledger: &std::ffi::OsStr, command: &str) -> T {
    let output = std::process::Command::new("sh")
        .args([
            "-c",
            &format!("\"$0\" --no-conf -f \"$1\" {command} -O json"),
        ])
        .arg(hledger)
        .arg(common::fixtures_dir().join(FIXTURE))
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("hledger runs");
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("a report")
}

fn hledger() -> Option<std::ffi::OsString> {
    (std::env::var("LEDGELINE_HLEDGER_SCOPE_CHECK").as_deref() == Ok("1"))
        .then(|| std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into()))
}

fn dollars(rows: &[RegisterRow]) -> i64 {
    let sum = rows
        .iter()
        .flat_map(|row| &row.posting.amount)
        .filter(|amount| amount.commodity == "$")
        .fold(Dec::zero(), |sum, amount| {
            sum.add(amount.quantity).expect("adds")
        });
    cents(sum.floating_point())
}

/// The text a bar adds to the search picks that bar's money and no other.
#[test]
fn a_bar_adds_the_query_that_comes_to_it() {
    let journal = spending();
    let vocabulary = Vocabulary::of(&journal);
    let hledger = hledger();
    for (tag, similar) in [
        (None, false),
        (None, true),
        (Some("trip"), false),
        (Some("tax-line"), false),
    ] {
        let by = tag.map_or("payee".to_string(), |tag| format!("tag:{tag}"));
        let asked = Asked {
            similar,
            ..Asked::default()
        };
        let (chart, _) = drawn(&journal, Some(&by), &asked);
        for (name, value) in all_bars(&chart["bars"]) {
            let bar = Bar {
                tag,
                name: name.as_deref(),
                similar,
                category: Some(RootCategory::Expense),
            };
            let query = vocabulary.narrowed("type:x", bar);
            if tag.is_some() && name.is_none() {
                // Of transactions, some with the tag on another posting: a
                // search finds them all, and the bar in them is the same.
                let search = Asked {
                    search: &query,
                    ..Asked::default()
                };
                let was = bar_of(&chart["bars"], None);
                let (found, listed) = drawn(&journal, Some(&by), &search);
                assert_eq!(bar_of(&found["bars"], None), was, "{query}");
                if let Some(hledger) = &hledger {
                    let theirs: Vec<Value> = real(hledger, &format!("print {query}"));
                    assert_eq!(listed["total"], theirs.len(), "print {query}");
                }
                continue;
            }
            let (_, picked) = drawn(
                &journal,
                None,
                &Asked {
                    within: &query,
                    ..Asked::default()
                },
            );
            assert_eq!(spent(&picked, "$"), cents(value), "{by} {name:?}: {query}");
            if let Some(hledger) = &hledger {
                let rows: Vec<RegisterRow> = real(hledger, &format!("reg {query}"));
                assert_eq!(dollars(&rows), cents(value), "hledger reg {query}");
            }
        }
    }
}

/// The bars are what `hledger bal --pivot` has, once spellings are joined.
#[test]
fn the_bars_are_hledgers_pivot() {
    let Some(hledger) = hledger() else {
        return;
    };
    let journal = spending();
    for (by, pivot) in [
        ("payee", "payee"),
        ("tag:trip", "trip"),
        ("tag:tax-line", "tax-line"),
    ] {
        let report: BalanceReport = real(&hledger, &format!("bal type:x --pivot {pivot} --flat"));
        let folded = |name: &str| {
            name.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        let mut theirs: BTreeMap<String, i64> = BTreeMap::new();
        for row in &report.rows {
            for amount in row.amounts.iter().filter(|a| a.commodity == "$") {
                *theirs.entry(folded(&row.name)).or_default() +=
                    cents(amount.quantity.floating_point());
            }
        }
        let (chart, _) = drawn(&journal, Some(by), &Asked::default());
        let mut ours: BTreeMap<String, i64> = BTreeMap::new();
        for (name, value) in all_bars(&chart["bars"]) {
            // hledger writes `-` for no tag, and for one with no value.
            let name = name.filter(|name| !name.is_empty());
            let name = name.map_or("-".to_string(), |name| folded(&name));
            *ours.entry(name).or_default() += cents(value);
        }
        assert_eq!(ours, theirs, "{by}");
    }
}

/// A bar joins what is searched already: text stays text, another payee is a
/// further condition, and one that is there is not added again.
#[test]
fn a_bar_narrows_the_search_there_is() {
    let journal = spending();
    let vocabulary = Vocabulary::of(&journal);
    let payee = |name| Bar {
        tag: None,
        name: Some(name),
        similar: false,
        category: None,
    };
    let narrowed = |text: &str, bar| vocabulary.narrowed(text, bar);
    assert_eq!(
        narrowed("", payee("Quill Stationers")),
        "payee:'quill stationers'"
    );
    assert_eq!(
        narrowed("weekly shop", payee("Alder Market")),
        "find:'weekly shop' payee:'alder market'"
    );
    let one = narrowed("acct:giving", payee("Open Door Shelter"));
    assert_eq!(one, "acct:giving payee:'open door shelter'");
    assert_eq!(narrowed(&one, payee("Open Door Shelter")), one);
    let trip = |name| Bar {
        tag: Some("trip"),
        name,
        similar: false,
        category: Some(RootCategory::Expense),
    };
    assert_eq!(
        narrowed("type:x", trip(Some("Lisbon"))),
        "type:x tag:trip=Lisbon"
    );
    assert_eq!(
        narrowed("type:x", trip(None)),
        "type:x any:'type:X and not tag:trip'"
    );
    // Of every account: any posting without it.
    assert_eq!(
        narrowed(
            "",
            Bar {
                category: None,
                ..trip(None)
            }
        ),
        "any:'not tag:trip'"
    );
    assert_eq!(narrowed("", trip(Some(""))), "tag:'trip=^$'");
    assert_eq!(
        narrowed(
            "",
            Bar {
                name: None,
                ..payee("")
            }
        ),
        "payee:'^$'"
    );
}

/// The text of the money without a tag is a query inside a query, whatever is
/// in the tag's name.
#[test]
fn the_money_without_a_tag_is_found_whatever_the_tag_is_called() {
    for tag in ["mum's", "o'b'c", "c++", "a.b", "due?", "x|y", "(z)"] {
        let journal = written(&format!(
            "2026-01-01 A  ; {tag}: one\n    expenses:food  $5.00\n    assets:cash\n\n\
             2026-01-02 B\n    expenses:food  $7.00\n    assets:cash\n"
        ));
        let bar = Bar {
            tag: Some(tag),
            name: None,
            similar: false,
            category: Some(RootCategory::Expense),
        };
        let search = Vocabulary::of(&journal).narrowed("", bar);
        let asked = Asked {
            search: &search,
            ..Asked::default()
        };
        let (chart, listed) = drawn(&journal, Some(&format!("tag:{tag}")), &asked);
        assert_eq!(listed["total"], 1, "{search}");
        assert_eq!(bar_of(&chart["bars"], None), Some((700, 1)), "{search}");
    }
}

/// The accounts invented books use. The cash one has a tag of its own.
const ACCOUNTS: [&str; 5] = [
    "expenses:food",
    "expenses:travel",
    "assets:cash",
    "income:salary",
    "liabilities:card",
];

/// Invented books whose tags are on transactions, on single postings and on an
/// account: each transaction's tag, and its postings' account, cents and tag.
type Entry = (
    Option<&'static str>,
    Vec<(usize, i64, Option<&'static str>)>,
);

fn entries() -> impl Strategy<Value = Vec<Entry>> {
    let tag =
        || prop::option::weighted(0.4, prop::sample::select(vec!["Rome", "rome", "Oslo", ""]));
    let posting = (0..ACCOUNTS.len(), -9_000..9_000i64, tag());
    let entry = (tag(), prop::collection::vec(posting, 1..5));
    prop::collection::vec(entry, 1..10)
}

fn invented(entries: &[Entry]) -> Journal {
    let tag =
        |value: &Option<&str>| value.map_or(String::new(), |value| format!("  ; trip: {value}"));
    let mut text = "account liabilities:card  ; trip: Bergen\n\n".to_string();
    for (day, (on_all, postings)) in entries.iter().enumerate() {
        text += &format!("2026-01-{:02} Shop{}\n", day + 1, tag(on_all));
        for (account, cents, own) in postings {
            let sign = if *cents < 0 { "-" } else { "" };
            let (whole, part) = (cents.abs() / 100, cents.abs() % 100);
            text += &format!(
                "    {}  {sign}${whole}.{part:02}{}\n",
                ACCOUNTS[*account],
                tag(own)
            );
        }
        text += "    equity:rest\n\n";
    }
    written(&text)
}

/// The bar of `name`: its value in cents and how many transactions it is of.
fn bar_of(bars: &Value, name: Option<&str>) -> Option<(i64, u64)> {
    ["rows", "rest"]
        .iter()
        .flat_map(|key| bars[key].as_array().into_iter().flatten())
        .find(|bar| bar["name"].as_str().map(str::to_lowercase) == name.map(str::to_lowercase))
        .map(|bar| {
            let value = bar["value"].as_f64().expect("a number");
            (cents(value), bar["transactions"].as_u64().expect("a count"))
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Clicking a bar puts text in the journal's search. Every entry of the bar
    /// is found, so the bar is the same after it; and for the money without the
    /// tag nothing else is.
    #[test]
    fn a_bar_is_the_same_once_the_search_is_narrowed_to_it(
        entries in entries(),
        category in prop::sample::select(vec![
            Some(RootCategory::Expense),
            Some(RootCategory::Asset),
            Some(RootCategory::Liability),
            Some(RootCategory::Revenue),
            Some(RootCategory::Equity),
            None,
        ]),
    ) {
        let journal = invented(&entries);
        let vocabulary = Vocabulary::of(&journal);
        let asked = Asked { category, ..Asked::default() };
        let (before, _) = drawn(&journal, Some("tag:trip"), &asked);
        for (name, _) in all_bars(&before["bars"]) {
            let bar = Bar { tag: Some("trip"), name: name.as_deref(), similar: false, category };
            let search = vocabulary.narrowed("", bar);
            let (after, listed) = drawn(
                &journal,
                Some("tag:trip"),
                &Asked { search: &search, category, ..Asked::default() },
            );
            let was = bar_of(&before["bars"], name.as_deref());
            prop_assert_eq!(bar_of(&after["bars"], name.as_deref()), was, "{:?}: {}", name, search);
            if name.is_none() {
                prop_assert_eq!(listed["total"].as_u64(), was.map(|(_, of)| of), "{}", search);
            }
        }
    }
}
