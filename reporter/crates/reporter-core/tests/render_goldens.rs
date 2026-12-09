//! Golden SVGs (plan 57 §5: snapshots must not churn): a few displays over
//! the hledger 2 JSON goldens `ledgeline-core` already keeps, rendered as
//! snapshots and compared byte for byte with `tests/fixtures/render/*.svg`.
//! No hledger is needed.
//!
//! After an intended change, rewrite them with
//! `REPORTER_BLESS=1 cargo test -p ledgeline-reporter-core --test render_goldens`
//! and look at the diff (and the gallery) before committing.

use std::path::PathBuf;

use reporter_core::render::{RenderContext, ThemeMode, render_block};
use reporter_core::{BlockBody, DataSpec, DataTable};

fn hledger_json(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/ledgeline-core/tests/fixtures/hledger-json/v2")
        .join(format!("{name}.json"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn golden(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/render")
        .join(format!("{name}.svg"))
}

/// (golden name, hledger JSON golden, its source, display block, today).
const CASES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "bar-stacked",
        "bal_M_pivot",
        "bal -M --pivot color expenses",
        "Bar stacked",
        "2026-12-07",
    ),
    (
        "line-level",
        "bal_H",
        "bal -M -H body",
        "Line points goal-line=180",
        "2026-12-07",
    ),
    (
        "pie-donut",
        "bal",
        "bal",
        "Pie donut others-after=3 commodity=$",
        "2026-12-07",
    ),
    (
        "goal",
        "bal_budget",
        "bal -M --budget -b 2026-10 -e 2027-01",
        "ActualVsGoal",
        "2026-12-10",
    ),
    (
        "goal-all",
        "bal_budget",
        "bal -M --budget -b 2026-10 -e 2027-01",
        "ActualVsGoal span=all",
        "2026-12-10",
    ),
    (
        "streak-calendar",
        "bal_count",
        "bal -D --count habits -b 2026-12-01 -e 2026-12-04",
        "Streak show=both score=yes\n\nCalendar weeks=3",
        "2026-12-03",
    ),
    (
        "value-change",
        "bal_H",
        "bal -M -H body",
        "ValueChange better=down",
        "2026-12-07",
    ),
];

fn render_case(json: &str, source: &str, display: &str, today: &str, id: &str) -> String {
    let words = shlex::split(source).expect("splits");
    let DataSpec::Hledger(spec) = DataSpec::from_words(&words).expect("valid") else {
        panic!("{source} is an hledger command");
    };
    let table = DataTable::from_hledger_json(&spec, &hledger_json(json)).expect("a table");
    let body = BlockBody::parse(&format!("{source}\n\n{display}\n"));
    let ctx = RenderContext {
        theme: ThemeMode::Snapshot,
        today: Some(today.to_string()),
        ..RenderContext::new(id)
    };
    let rendered = render_block(&body, &table, &ctx);
    format!("{}\n", rendered.svg.expect("a chart"))
}

#[test]
fn snapshots_match_their_goldens_byte_for_byte() {
    let bless = std::env::var_os("REPORTER_BLESS").is_some();
    let mut stale = Vec::new();
    for (name, json, source, display, today) in CASES {
        let svg = render_case(json, source, display, today, &format!("lr-{name}"));
        // Twice, to be sure the output depends on nothing but the input.
        assert_eq!(
            svg,
            render_case(json, source, display, today, &format!("lr-{name}"))
        );
        let path = golden(name);
        if bless {
            std::fs::write(&path, &svg).expect("write golden");
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(expected) if expected == svg => {}
            _ => stale.push(name.to_string()),
        }
    }
    assert!(
        stale.is_empty(),
        "these goldens differ (REPORTER_BLESS=1 rewrites them): {stale:?}"
    );
}

#[test]
fn goldens_stay_small() {
    let total: u64 = CASES
        .iter()
        .filter_map(|(name, ..)| std::fs::metadata(golden(name)).ok())
        .map(|m| m.len())
        .sum();
    assert!(total < 120_000, "goldens total {total} bytes");
}
