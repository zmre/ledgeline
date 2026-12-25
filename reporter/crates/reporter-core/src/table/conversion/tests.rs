//! Reports at cost or market value whose amounts don't all convert: which
//! commodity the charts show, when they warn, and what they say is left out.

use ledgeline_core::vault::{MemVault, VaultPath};

use super::*;
use crate::blocks::{KINDS, KindId};
use crate::engine::Engine;
use crate::grammar::BlockBody;
use crate::native::NativeEngine;
use crate::render::{RenderContext, Rendered, render_block};
use crate::root::ReportRoot;
use crate::spec::DataSpec;

const TODAY: &str = "2026-12-07";

/// Usage counted in hours. The uncosted machine sorts first and is by far
/// the larger; `credits` were bought in two currencies.
const USAGE: &str = "\
commodity 1,000. HRS
commodity $1,000.00
commodity EUR 1,000.00

2026-10-05 october
    (usage:basil)      40 HRS @@ $20.00
2026-11-05 november
    (usage:alder)   9,000 HRS
    (usage:basil)      60 HRS @@ $30.00
    (usage:cedar)      10 HRS @@ $8.00
    (visits)            3 TRIPS
2026-11-06 credits
    (credits:one)       5 PTS @@ $5.00
    (credits:two)       7 PTS @@ EUR 6.00
    (credits:gift)    100 PTS
2026-11-07 a trip, nothing converted
    expenses:hotel    EUR 90.00
    expenses:taxi     $12.00
    assets:cash
";

/// Shares and foreign cash: one share has no price, one is priced in euros.
const HOLDINGS: &str = "\
commodity $1,000.00
commodity EUR 1,000.00

P 2026-01-01 OAK $10.00
P 2026-01-01 ELM EUR 5.00

2026-02-01 opening
    assets:broker   900 ACME
    assets:broker     3 OAK
    assets:cash     $100.00
    equity:opening
2026-02-02 abroad
    assets:abroad     4 ELM
    equity:opening
";

fn inputs(journal: &str) -> Inputs {
    ReportRoot::new(Box::new(MemVault::new().with_file("a.journal", journal)))
        .preflight(&[VaultPath::new("a.journal").expect("path")])
        .expect("pre-flight")
}

fn table(journal: &str, source: &str) -> DataTable {
    let words = shlex::split(source).expect("splits");
    let spec = DataSpec::from_words(&words).expect("valid");
    NativeEngine::fixed(TODAY)
        .run(&spec, &inputs(journal))
        .unwrap_or_else(|e| panic!("{source}: {e}"))
}

/// `source`'s table drawn as `display`.
fn draw(journal: &str, source: &str, display: &str) -> Rendered {
    let body = BlockBody::parse(&format!("{source}\n\n{display}\n"));
    let ctx = RenderContext {
        today: Some(TODAY.to_string()),
        ..RenderContext::new("lr-test")
    };
    render_block(&body, &table(journal, source), &ctx)
        .parts
        .remove(0)
}

fn warnings(rendered: &Rendered) -> Vec<&str> {
    rendered
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect()
}

fn converted(journal: &str, source: &str) -> Option<Vec<String>> {
    table(journal, source).converted.map(|c| c.into)
}

const AT_COST: &str = "bal ^usage cur:HRS -M -b 2026-10-01 -e 2026-12-01 -B";
const NO_COST: &str = "Not included: amounts in HRS with no cost.";

#[test]
fn a_chart_at_cost_shows_the_cost_without_a_warning() {
    let t = table(USAGE, AT_COST);
    // The hours without a cost come first in the table.
    assert_eq!(t.commodities().first(), Some(&"HRS"));
    assert_eq!(t.default_commodity(), Some("$"));
    assert_eq!(t.unconverted(), ["HRS"]);
    let bar = draw(USAGE, AT_COST, "Bar");
    assert_eq!(warnings(&bar), [""; 0]);
    assert_eq!(bar.note.as_deref(), Some(NO_COST));
    let svg = bar.svg.expect("a chart");
    assert!(svg.contains("$30.00"), "{svg}");
    assert!(!svg.contains("HRS") && !svg.contains("alder"), "{svg}");
}

#[test]
fn every_chart_type_shows_the_converted_commodity() {
    for kind in KINDS {
        if matches!(
            kind.id,
            KindId::Table | KindId::Template | KindId::ActualVsGoal
        ) {
            continue;
        }
        let drawn = draw(USAGE, AT_COST, kind.name);
        assert!(
            warnings(&drawn).iter().all(|w| !w.contains("commodity")),
            "{}: {:?}",
            kind.name,
            drawn.warnings
        );
        assert_eq!(drawn.note.as_deref(), Some(NO_COST), "{}", kind.name);
        let svg = drawn.svg.expect("a chart");
        assert!(!svg.contains("HRS"), "{}: {svg}", kind.name);
    }
    // A table shows everything, so it leaves nothing out.
    let drawn = draw(USAGE, AT_COST, "Table");
    assert_eq!((warnings(&drawn).len(), drawn.note), (0, None));
    let html = drawn.html.expect("a table");
    assert!(
        html.contains("9,000 HRS") && html.contains("$30.00"),
        "{html}"
    );
}

#[test]
fn a_register_reads_its_running_total_in_the_converted_commodity() {
    let line = draw(USAGE, "reg ^usage -B", "Line");
    assert_eq!(warnings(&line), [""; 0]);
    assert_eq!(line.note.as_deref(), Some(NO_COST));
    assert!(line.svg.expect("a chart").contains("$58.00"));
}

#[test]
fn a_goal_at_cost_is_read_in_the_converted_commodity() {
    let books = format!(
        "~ monthly
    (usage)   $50.00

{USAGE}"
    );
    let source = "bal ^usage -M -b 2026-10-01 -e 2026-12-01 --budget -B";
    let drawn = draw(&books, source, "ActualVsGoal");
    assert_eq!(warnings(&drawn), [""; 0]);
    assert_eq!(drawn.note.as_deref(), Some(NO_COST));
    // A goal counted in hours is shown in hours, so none are left out.
    let hours = books.replace("(usage)   $50.00", "(usage)   500 HRS");
    let drawn = draw(&hours, source, "ActualVsGoal");
    assert_eq!(drawn.note, None);
}

#[test]
fn several_leftovers_are_all_named() {
    let drawn = draw(USAGE, "bal ^usage visits -B", "Bar");
    assert_eq!(warnings(&drawn), [""; 0]);
    assert_eq!(
        drawn.note.as_deref(),
        Some("Not included: amounts in HRS and TRIPS with no cost.")
    );
}

#[test]
fn several_converted_commodities_are_a_choice() {
    let drawn = draw(USAGE, "bal ^credits -B", "Bar");
    assert_eq!(
        warnings(&drawn),
        [
            "this shows only $, and the data also has EUR; to choose, add `commodity=$` or \
             `commodity=EUR`"
        ]
    );
    assert_eq!(
        drawn.note.as_deref(),
        Some("Not included: amounts in PTS with no cost.")
    );
}

#[test]
fn a_table_where_nothing_converted_is_a_choice() {
    // Costs elsewhere in the books don't count: no expense has one.
    let source = "bal ^expenses -B";
    assert_eq!(converted(USAGE, source), None);
    let drawn = draw(USAGE, source, "Bar");
    assert_eq!(warnings(&drawn).len(), 1, "{:?}", drawn.warnings);
    assert!(warnings(&drawn)[0].contains("this shows only"));
    assert_eq!(drawn.note, None);
    // One commodity is no choice, converted or not.
    let drawn = draw(USAGE, "bal alder -B", "Bar");
    assert_eq!((warnings(&drawn).len(), drawn.note), (0, None));
}

#[test]
fn commodity_picks_among_everything_in_the_table() {
    // The converted one: as without it.
    let drawn = draw(USAGE, AT_COST, "Bar commodity=$");
    assert_eq!(warnings(&drawn), [""; 0]);
    assert_eq!(drawn.note.as_deref(), Some(NO_COST));
    // The leftover, on purpose: nothing to say.
    let drawn = draw(USAGE, AT_COST, "Bar commodity=HRS");
    assert_eq!((warnings(&drawn).len(), drawn.note), (0, None));
    assert!(drawn.svg.expect("a chart").contains("HRS"));
    // One it doesn't have.
    let drawn = draw(USAGE, AT_COST, "Bar commodity=GBP");
    assert_eq!(
        warnings(&drawn),
        ["`commodity=GBP`: the data has no GBP, so this shows $"]
    );
}

#[test]
fn x_names_what_it_converts_to() {
    let drawn = draw(HOLDINGS, "bal ^assets -X '$'", "Bar");
    assert_eq!(warnings(&drawn), [""; 0]);
    assert_eq!(
        drawn.note.as_deref(),
        Some("Not included: amounts in ELM and ACME with no market price in $.")
    );
    assert!(drawn.svg.expect("a chart").contains("$30.00"));
    assert_eq!(
        converted(HOLDINGS, "bal ^assets --value=then,EUR"),
        Some(vec!["EUR".to_string()])
    );
}

#[test]
fn x_with_no_prices_says_so() {
    let drawn = draw(HOLDINGS, "bal assets:broker -X GBP", "Bar");
    assert_eq!(
        warnings(&drawn),
        [
            "nothing here has a price in GBP; this shows only ACME, and the data also has OAK; \
             to choose, add `commodity=ACME` or `commodity=OAK`"
        ]
    );
    assert_eq!(drawn.note, None);
}

#[test]
fn market_value_shows_what_the_prices_are_in() {
    // Only what the query matches: ELM's euros are elsewhere.
    for flag in ["-V", "--value=now"] {
        let drawn = draw(HOLDINGS, &format!("bal broker cash {flag}"), "Bar");
        assert_eq!(warnings(&drawn), [""; 0], "{flag}");
        assert_eq!(
            drawn.note.as_deref(),
            Some("Not included: amounts in ACME with no market price."),
            "{flag}"
        );
    }
    assert_eq!(
        converted(HOLDINGS, "bal ^assets -V"),
        Some(vec!["EUR".to_string(), "$".to_string()])
    );
    let drawn = draw(HOLDINGS, "bal ^assets -V", "Bar");
    assert_eq!(warnings(&drawn).len(), 1, "{:?}", drawn.warnings);
}

#[test]
fn costs_count_where_hledger_infers_them() {
    let books = "\
2026-03-01 change
    assets:euros   EUR 90
    assets:bank    $-100
2026-03-02 gift
    assets:euros   7 PTS
    equity:gifts
";
    assert_eq!(
        converted(books, "bal euros -B"),
        Some(vec!["$".to_string()])
    );
}

#[test]
fn a_pivot_still_finds_the_costs() {
    assert_eq!(
        converted(USAGE, "bal --pivot desc november -B"),
        Some(vec!["$".to_string()])
    );
}

#[test]
fn a_report_as_recorded_converts_nothing() {
    let source = "bal usage visits";
    assert_eq!(table(USAGE, source).converted, None);
    let drawn = draw(USAGE, source, "Bar");
    assert_eq!(
        warnings(&drawn),
        [
            "this shows only HRS, and the data also has TRIPS; to choose, add `commodity=HRS` \
             or `commodity=TRIPS`"
        ]
    );
}
