//! Renderer tests over hand-made tables: every kind against empty, single
//! point, negative, multi-commodity and long-label tables; options; the
//! output rules (well-formed, deterministic, no script / `url(` / event
//! attributes) over random tables.

use ledgeline_core::Dec;
use ledgeline_core::model::{AmountStyle, CommoditySide};
use proptest::prelude::*;

use super::*;
use crate::blocks::{KINDS, lookup};
use crate::table::{
    Cell, Column, DataTable, Mixed, Period, Quantity, Row, Show, Styles, TableKind,
};

// ---------------------------------------------------------------- builders

fn style(side: CommoditySide, spaced: bool, precision: u32) -> AmountStyle {
    AmountStyle {
        side,
        spaced,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision,
    }
}

pub(super) fn styles() -> Styles {
    let mut s = Styles::default();
    s.learn("$", &style(CommoditySide::Left, false, 2));
    s.learn("mi", &style(CommoditySide::Right, true, 1));
    s.learn("", &style(CommoditySide::Left, false, 0));
    s
}

pub(super) fn mixed(parts: &[(&str, i128, u32)]) -> Mixed {
    Mixed::new(parts.iter().map(|&(c, v, p)| Quantity {
        commodity: c.to_string(),
        value: Dec::new(v, p),
    }))
}

pub(crate) fn cell(parts: &[(&str, i128, u32)]) -> Cell {
    Cell::amount(mixed(parts))
}

pub(crate) fn row(name: &str, cells: Vec<Cell>) -> Row {
    Row {
        name: name.to_string(),
        label: name.to_string(),
        depth: None,
        section: None,
        fields: Vec::new(),
        detail: None,
        cells,
        total: None,
        average: None,
    }
}

/// Monthly columns from 2026-01.
pub(super) fn months(n: usize) -> Vec<Column> {
    (0..n)
        .map(|i| {
            let start = dates::Day::from_ymd(2026, u32::try_from(i % 12).unwrap() + 1, 1);
            Column {
                label: start.iso()[..7].to_string(),
                period: Some(Period {
                    start: Some(start.iso()),
                    end: Some(start.next_month().iso()),
                }),
                unsummed: false,
            }
        })
        .collect()
}

/// Daily columns from `first`.
pub(super) fn days(first: &str, n: usize) -> Vec<Column> {
    let d0 = dates::Day::parse(first).unwrap();
    (0..n)
        .map(|i| {
            let d = d0.plus(i64::try_from(i).unwrap());
            Column {
                label: d.iso(),
                period: Some(Period {
                    start: Some(d.iso()),
                    end: Some(d.plus(1).iso()),
                }),
                unsummed: false,
            }
        })
        .collect()
}

pub(super) fn table(kind: TableKind, columns: Vec<Column>, rows: Vec<Row>) -> DataTable {
    DataTable {
        kind,
        title: None,
        row_header: "Account".to_string(),
        fields: Vec::new(),
        columns,
        rows,
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: styles(),
        converted: None,
    }
}

/// Dollars per month for each named row.
pub(crate) fn money(rows: &[(&str, &[i128])]) -> DataTable {
    let n = rows.first().map_or(0, |r| r.1.len());
    table(
        TableKind::Periodic,
        months(n),
        rows.iter()
            .map(|(name, values)| row(name, values.iter().map(|v| cell(&[("$", *v, 2)])).collect()))
            .collect(),
    )
}

pub(super) fn display(text: &str) -> crate::grammar::BlockBody {
    crate::grammar::BlockBody::parse(&format!("bal x\n\n{text}\n"))
}

pub(super) fn ctx() -> RenderContext {
    RenderContext {
        today: Some("2026-12-07".to_string()),
        ..RenderContext::new("lr-test")
    }
}

fn render_text(text: &str, t: &DataTable) -> Rendered {
    let body = display(text);
    render(body.displays.first(), t, &ctx())
}

/// Every kind's name with a typical option set.
const EVERY: &[&str] = &[
    "Table",
    "Value goal=10",
    "ValueChange",
    "Average",
    "Top count=3 others=yes",
    "Bar",
    "Bar stacked",
    "Bar horizontal goal-line=5",
    "Line area points",
    "Line cumulative goal-line=5",
    "Pie donut others-after=2",
    "ActualVsGoal",
    "Streak show=both score=yes",
    "Calendar weeks=4",
    "Template file=blocks/x.html",
];

// ------------------------------------------------------------ well-formed

/// A tag-balance check (no XML crate): every element opened is closed in
/// order, attributes are quoted, and nothing unsafe appears.
pub(crate) fn check_markup(svg: &str) -> Result<(), String> {
    // (`javascript:` in text is harmless: no attribute here takes a URL, and
    // `href=` can't appear because `=` in text is always encoded.)
    for bad in ["<script", "url(", "<foreignObject", "href="] {
        if svg.to_ascii_lowercase().contains(&bad.to_ascii_lowercase()) {
            return Err(format!("contains {bad}"));
        }
    }
    let mut stack: Vec<&str> = Vec::new();
    let mut rest = svg;
    while let Some(open) = rest.find('<') {
        let close = rest[open..].find('>').ok_or("unclosed tag")? + open;
        let tag = &rest[open + 1..close];
        if let Some(name) = tag.strip_prefix('/') {
            let top = stack.pop().ok_or("a close with nothing open")?;
            if top != name {
                return Err(format!("</{name}> closes <{top}>"));
            }
        } else {
            let name = tag.split_whitespace().next().unwrap_or("");
            // Attributes: ` name="value"` only, none an event handler.
            let mut attrs = tag[name.len()..].trim_end_matches('/').trim();
            while !attrs.is_empty() {
                let eq = attrs
                    .find("=\"")
                    .ok_or_else(|| format!("unquoted attribute in <{tag}>"))?;
                let key = attrs[..eq].trim();
                if key.to_ascii_lowercase().starts_with("on") {
                    return Err(format!("event attribute {key}"));
                }
                let end = attrs[eq + 2..].find('"').ok_or("unterminated attribute")? + eq + 2;
                attrs = attrs[end + 1..].trim_start();
            }
            if !tag.ends_with('/') {
                stack.push(name);
            }
        }
        rest = &rest[close + 1..];
    }
    if stack.is_empty() {
        Ok(())
    } else {
        Err(format!("unclosed {stack:?}"))
    }
}

fn assert_ok(r: &Rendered, what: &str) {
    for markup in r.svg.iter().chain(&r.html) {
        if let Err(e) = check_markup(markup) {
            panic!("{what}: {e}\n{markup}");
        }
    }
    assert!(!r.alt_text.is_empty(), "{what}: no alt text");
}

#[test]
fn the_checker_catches_what_it_should() {
    assert!(check_markup(r#"<svg a="1"><g><rect x="0"/></g></svg>"#).is_ok());
    assert!(check_markup("<svg><g></svg>").is_err());
    assert!(check_markup(r#"<svg onload="x"></svg>"#).is_err());
    assert!(check_markup(r#"<svg x=1></svg>"#).is_err());
    assert!(check_markup("<svg><style>a{b:url(x)}</style></svg>").is_err());
}

// ------------------------------------------------------------------ kinds

#[test]
fn every_kind_has_a_renderer_and_typed_options() {
    for kind in KINDS {
        let mut w = Vec::new();
        let options = Options::parse(kind, None, &mut w);
        assert!(w.is_empty(), "{}: {w:?}", kind.name);
        let r = render_text(kind.name, &money(&[("expenses:food", &[100, 200, 300])]));
        assert_eq!(r.kind, kind.id);
        assert_ok(&r, kind.name);
        let _ = options;
    }
}

#[test]
fn options_are_typed_and_misfits_keep_defaults() {
    use options::*;
    let parse = |text: &str| {
        let body = display(text);
        let d = body.displays.first().unwrap();
        let mut w = body.warnings.clone();
        (Options::parse(d.kind.unwrap(), Some(d), &mut w), w)
    };
    let (o, w) = parse(
        "Bar stacked horizontal goal-line=-12.5 legend=right labels=no limit=3 colors=\"3 other\"",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(o.common.legend, Legend::Right);
    assert_eq!(o.common.labels, Labels::Off);
    assert_eq!(o.common.limit, Some(3));
    assert_eq!(
        o.common.colors,
        vec![ColorChoice::Slot(2), ColorChoice::Named("ot")]
    );
    assert_eq!(
        o.kind,
        KindOptions::Bar(BarOptions {
            stacked: true,
            horizontal: true,
            goal_line: Some(Dec::new(-125, 1)),
        })
    );
    let (o, w) = parse("Value of=average goal=60 better=down");
    assert!(w.is_empty());
    assert_eq!(
        o.kind,
        KindOptions::Value(ValueOptions {
            of: ValueOf::Average,
            goal: Some(Dec::new(60, 0)),
            better: Some(Better::Down),
        })
    );
    let (o, _) = parse("Streak of=goal show=best score");
    assert_eq!(
        o.kind,
        KindOptions::Streak(StreakOptions {
            of: StreakOf::Goal,
            show: StreakShow::Best,
            score: true,
        })
    );
    let (o, _) = parse("Calendar weeks=60 week-start=Sunday goal=1");
    let KindOptions::Calendar(c) = o.kind else {
        panic!()
    };
    assert_eq!(
        (c.weeks, c.sunday_first, c.goal),
        (53, true, Some(Dec::new(1, 0)))
    );
    // Misfits: the grammar warns, the typed reading keeps the default.
    let (o, w) = parse("Pie donut=maybe others-after=0 height=tall colors=\"3 #ff0000\"");
    assert_eq!(
        o.kind,
        KindOptions::Pie(PieOptions {
            donut: false,
            others_after: 7
        })
    );
    assert_eq!(o.common.height, None);
    assert_eq!(o.common.colors, vec![ColorChoice::Slot(2)]);
    let text = w
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for expected in ["donut=maybe", "others-after=0", "height=tall", "#ff0000"] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
    let (o, w) = parse("Top count=0 by=last");
    assert_eq!(
        o.kind,
        KindOptions::Top(TopOptions {
            count: 5,
            by_last: true,
            others: false
        })
    );
    assert_eq!(w.len(), 1);
    let (o, w) = parse("Table group=payee");
    assert!(w.is_empty(), "{w:?}");
    assert!(
        matches!(o.kind, KindOptions::Table(TableOptions { group: Some(ref g), .. }) if g == "payee")
    );
    // A block with no display block is the table.
    let mut w = Vec::new();
    let o = Options::parse(crate::blocks::TABLE, None, &mut w);
    assert!(matches!(
        o.kind,
        KindOptions::Table(TableOptions {
            totals: true,
            transpose: false,
            group: None
        })
    ));
    assert!(lookup("calendar").unwrap().option("week-start").is_some());
}

#[test]
fn empty_tables_render_an_empty_state() {
    let empty = table(TableKind::Periodic, Vec::new(), Vec::new());
    for text in EVERY {
        let r = render_text(text, &empty);
        assert_ok(&r, text);
    }
    let r = render_text("Bar", &empty);
    assert!(r.svg.as_deref().unwrap().contains("No data"));
    // Columns but no rows.
    let no_rows = table(TableKind::Periodic, months(3), Vec::new());
    for text in EVERY {
        assert_ok(&render_text(text, &no_rows), text);
    }
}

#[test]
fn a_single_point_draws_a_mark() {
    let one = money(&[("expenses:food", &[4_250])]);
    for text in EVERY {
        let r = render_text(text, &one);
        assert_ok(&r, text);
        // (ActualVsGoal needs goals, Calendar daily data, Line two periods:
        // each says so.)
        if let Some(svg) = &r.svg
            && !text.starts_with("ActualVsGoal")
            && !text.starts_with("Calendar")
            && !text.starts_with("Line")
        {
            assert!(svg.contains(r#"class="mark""#), "{text} has no mark");
        }
    }
    let line = render_text("Line points", &one);
    let svg = line.svg.unwrap();
    assert!(
        svg.contains("Needs two or more periods &#40;add -M, -W or -D)")
            && !svg.contains("class=\"mark\""),
        "a lone period is a message, not a dot: {svg}"
    );
    assert!(
        line.warnings
            .iter()
            .any(|w| w.to_string().contains("-M, -W or -D"))
    );
    // Two periods draw.
    let two = money(&[("expenses:food", &[4_250, 3_900])]);
    assert!(
        render_text("Line", &two)
            .svg
            .unwrap()
            .contains("class=\"mark\"")
    );
}

#[test]
fn negative_values_go_below_the_baseline() {
    let t = money(&[
        ("income:salary", &[-300_000, -310_000]),
        ("expenses:rent", &[120_000, 120_000]),
    ]);
    for text in EVERY {
        assert_ok(&render_text(text, &t), text);
    }
    let bar = render_text("Bar", &t).svg.unwrap();
    assert!(bar.contains(r#"data-value="-3000""#));
    assert!(bar.contains(">$-"), "a negative tick: {bar}");
    let pie = render_text("Pie", &t);
    assert!(
        pie.warnings
            .iter()
            .any(|w| w.message.contains("income:salary"))
    );
    let inverted = render_text("Pie invert", &t);
    assert!(
        inverted
            .warnings
            .iter()
            .any(|w| w.message.contains("expenses:rent"))
    );
    let top = render_text("Top", &t).svg.unwrap();
    // Ranked by size: the salary (3,000+) first.
    assert!(top.find("income:salary").unwrap() < top.find("expenses:rent").unwrap());
}

#[test]
fn other_commodities_are_named_in_a_warning() {
    let t = table(
        TableKind::Periodic,
        months(2),
        vec![
            row(
                "fitness:run",
                vec![cell(&[("mi", 31, 1)]), cell(&[("mi", 50, 1)])],
            ),
            row("expenses:shoes", vec![cell(&[("$", 12_000, 2)]), cell(&[])]),
        ],
    );
    let r = render_text("Bar", &t);
    let w = r
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect::<String>();
    assert_eq!(
        w,
        "line 3: this shows only mi, and the data also has $; to choose, add `commodity=mi` or \
         `commodity=$`"
    );
    let r = render_text("Bar commodity=$", &t);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.svg.unwrap().contains("$120.00"));
    let r = render_text("Bar commodity=kcal", &t);
    let said: Vec<&str> = r.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        said,
        ["`commodity=kcal`: the data has no kcal, so this shows mi; it also has $"]
    );
}

#[test]
fn long_labels_are_cut_and_kept_whole_in_data() {
    let long = "expenses:household:subscriptions and memberships for the whole extended family";
    let t = money(&[(long, &[100, 200]), ("expenses:food", &[300, 400])]);
    for text in ["Bar", "Line", "Pie", "Top"] {
        let r = render_text(text, &t);
        assert_ok(&r, text);
        let svg = r.svg.unwrap();
        assert!(svg.contains('…'), "{text}: no truncation");
        assert!(
            svg.contains(&svg::escape(long)),
            "{text}: full name kept in data-series"
        );
    }
    let narrow = RenderContext {
        width: 240,
        ..ctx()
    };
    let one = money(&[(long, &[100, 200])]);
    for text in ["Streak", "Value", "ValueChange", "Average"] {
        let body = display(text);
        let r = render(body.displays.first(), &one, &narrow);
        assert_ok(&r, text);
        assert!(
            r.svg.unwrap().contains('…'),
            "{text}: no truncation at 240px"
        );
    }
}

#[test]
fn pie_folds_past_others_after() {
    let t = table(
        TableKind::Balance,
        vec![Column {
            label: "Amount".into(),
            period: None,
            unsummed: false,
        }],
        ["a", "b", "c", "d", "e"]
            .iter()
            .zip([500, 400, 300, 200, 100])
            .map(|(n, v)| row(n, vec![cell(&[("$", v, 0)])]))
            .collect(),
    );
    let svg = render_text("Pie others-after=2", &t).svg.unwrap();
    assert_eq!(svg.matches(r#"class="mark""#).count(), 3);
    assert!(
        svg.contains(r#"data-series="&#40;other)" data-x="total" data-value="600""#),
        "{svg}"
    );
    assert!(svg.contains("(other) 40%") || svg.contains("&#40;other) 40%"));
}

#[test]
fn calendars_align_weeks() {
    let t = table(
        TableKind::Periodic,
        days("2026-11-23", 14),
        vec![row(
            "habits:x",
            (0..14).map(|i| cell(&[("", i % 2, 0)])).collect(),
        )],
    );
    // Today, 2026-12-07, is a Monday: with Monday weeks it is the first day
    // of the last column; two weeks back starts on Monday 2026-11-23.
    let monday = render_text("Calendar weeks=3", &t).svg.unwrap();
    let first = |svg: &str| {
        let at = svg.find("data-x=\"").unwrap() + 8;
        svg[at..at + 10].to_string()
    };
    assert_eq!(first(&monday), "2026-11-23");
    let sunday = render_text("Calendar weeks=3 week-start=sunday", &t)
        .svg
        .unwrap();
    assert_eq!(first(&sunday), "2026-11-22");
    // Days after today are not drawn: the last cell is today.
    let last = monday.rfind("data-x=\"").unwrap() + 8;
    assert_eq!(&monday[last..last + 10], "2026-12-07");
    // Weekly data is refused with a warning.
    let weekly = money(&[("x", &[1, 2])]);
    let r = render_text("Calendar", &weekly);
    assert!(r.warnings.iter().any(|w| w.message.contains("-D")));
}

#[test]
fn streak_today_not_logged_and_rest_days() {
    let t = table(
        TableKind::Periodic,
        days("2026-12-01", 7),
        vec![row(
            "habits:x",
            [1, 1, 1, 1, 1, 1, 0]
                .iter()
                .map(|v| cell(&[("", *v, 0)]))
                .collect(),
        )],
    );
    let r = render_text("Streak show=both", &t);
    assert!(
        r.alt_text.contains("current streak 6 days"),
        "{}",
        r.alt_text
    );
    assert!(r.svg.unwrap().contains("not yet"));
    // Rest days (zero goals) neither break nor count.
    let goals = [1, 1, 0, 0, 1, 1, 1];
    let done = [1, 1, 0, 0, 1, 1, 0];
    let mut budget = table(
        TableKind::Budget,
        days("2026-12-01", 7),
        vec![row(
            "habits:x",
            goals
                .iter()
                .zip(done)
                .map(|(g, v)| Cell {
                    value: mixed(&[("", v, 0)]),
                    goal: Some(mixed(&[("", *g, 0)])),
                })
                .collect(),
        )],
    );
    let r = render_text("Streak of=goal show=both", &budget);
    assert!(
        r.alt_text.contains("current streak 4 days"),
        "{}",
        r.alt_text
    );
    budget.kind = TableKind::Periodic;
    let r = render_text("Streak of=goal", &budget);
    assert!(r.warnings.iter().any(|w| w.message.contains("--budget")));
}

#[test]
fn a_streak_ends_at_today_whatever_the_table_holds_after_it() {
    // `-p "this month"` has a column for every day of the month.
    let done = |n: usize| (0..n).map(|_| 1).chain(std::iter::repeat_n(0, 31 - n));
    let month = |n: usize| {
        table(
            TableKind::Periodic,
            days("2026-12-01", 31),
            vec![row(
                "habits:x",
                done(n).map(|v| cell(&[("", v, 0)])).collect(),
            )],
        )
    };
    // Done through today, the 7th.
    let r = render_text("Streak show=both score=yes", &month(7));
    assert!(
        r.alt_text.contains("current streak 7 days, best 7 days"),
        "{}",
        r.alt_text
    );
    let exact = table(
        TableKind::Periodic,
        days("2026-12-01", 7),
        vec![row("habits:x", vec![cell(&[("", 1, 0)]); 7])],
    );
    assert_eq!(
        r.alt_text,
        render_text("Streak show=both score=yes", &exact).alt_text,
        "the days to come don't lower the strength either"
    );
    assert!(!r.svg.unwrap().contains("2026-12-08"), "no dot after today");
    // Not done yet today: the streak stands.
    let r = render_text("Streak", &month(6));
    assert!(
        r.alt_text.contains("current streak 6 days"),
        "{}",
        r.alt_text
    );
    // A table that starts after today has nothing to count.
    let later = table(
        TableKind::Periodic,
        days("2026-12-20", 3),
        vec![row("habits:x", vec![cell(&[("", 1, 0)]); 3])],
    );
    let r = render_text("Streak", &later);
    assert!(
        r.alt_text.contains("current streak 0 days"),
        "{}",
        r.alt_text
    );
}

/// `text` over `t` as of `today`.
fn render_on(text: &str, t: &DataTable, today: &str) -> Rendered {
    let ctx = RenderContext {
        today: Some(today.to_string()),
        ..ctx()
    };
    render(display(text).displays.first(), t, &ctx)
}

/// `bal … -M -p "this year"`: a column for each month of 2026.
fn year(account: &str, values: [i128; 12]) -> DataTable {
    money(&[(account, &values)])
}

#[test]
fn the_latest_period_is_not_one_still_to_come() {
    let food = year(
        "expenses:food",
        [10_000, 20_000, 30_000, 20_000, 4_000, 0, 0, 0, 0, 0, 0, 0],
    );
    let on = |text: &str| render_on(text, &food, "2026-05-03");
    let alt = |text: &str| on(text).alt_text;

    let value = alt("Value");
    assert!(value.contains("$40.00 (May 2026 so far)"), "{value}");
    let change = alt("ValueChange show=abs");
    assert!(change.contains("$40.00, $-160.00 vs Apr"), "{change}");
    // The mean of five months, over the year that was asked for.
    let mean = on("Value of=average");
    assert!(
        mean.alt_text.contains("$168.00 (2026 so far)"),
        "{}",
        mean.alt_text
    );
    let average = alt("Average");
    assert!(
        average.contains("$168.00 over 5 months; lowest $40.00"),
        "{average}"
    );
    let line = on("Line").svg.unwrap();
    assert!(line.contains("2026-05-01"), "{line}");
    assert!(!line.contains("2026-06-01"), "{line}");
    // A bar chart is of the whole year, and a total of all of it.
    assert!(on("Bar").svg.unwrap().contains("data-x=\"2026-12-01\""));
    let total = alt("Value of=total");
    assert!(total.contains("$840.00 (2026 so far)"), "{total}");

    let two = money(&[
        ("a", &[100, 100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        ("b", &[900, 0, 700, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ]);
    let top = render_on("Top by=last", &two, "2026-02-10").alt_text;
    assert!(top.contains("largest b at $7.00"), "forecasts count: {top}");
    let top = render_on("Top by=last count=1", &two, "2026-04-10").alt_text;
    assert!(top.contains("at $0.00"), "April has begun: {top}");
}

#[test]
fn what_is_forecast_still_shows() {
    let rent = year("expenses:rent", [90_000; 12]);
    let r = render_on("Value", &rent, "2026-05-03");
    assert!(r.alt_text.contains("Dec 2026"), "{}", r.alt_text);
    let until_october = year(
        "expenses:rent",
        [
            90_000, 90_000, 90_000, 90_000, 90_000, 0, 0, 0, 0, 80_000, 0, 0,
        ],
    );
    let r = render_on("Value", &until_october, "2026-05-03");
    assert!(r.alt_text.contains("$800.00 (Oct 2026)"), "{}", r.alt_text);
    // Two forecasts that cancel out are still something.
    let cancel = money(&[("assets:a", &[500, 0, -300]), ("assets:b", &[-200, 0, 300])]);
    let r = render_on("Line", &cancel, "2026-01-15");
    assert!(r.svg.unwrap().contains("2026-03-01"));
}

#[test]
fn a_balance_of_nothing_is_an_amount() {
    // `bal liabilities:loan -H -M --forecast`, paid off in November.
    let mut loan = year(
        "liabilities:loan",
        [
            -30_000, -30_000, -30_000, -30_000, -30_000, -30_000, -30_000, -30_000, -30_000,
            -30_000, 0, 0,
        ],
    );
    loan.show.balances = true;
    let r = render_on("Value", &loan, "2026-05-03");
    assert!(r.alt_text.contains("$0.00 (Dec 2026)"), "{}", r.alt_text);
}

#[test]
fn a_year_that_has_only_begun_still_draws() {
    let january = year("expenses:food", [5_000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    // One point is no line, so the line keeps the year.
    let line = render_on("Line", &january, "2026-01-20");
    assert!(line.warnings.is_empty(), "{:?}", line.warnings);
    assert!(line.svg.unwrap().contains("2026-12-01"));
    let average = render_on("Average", &january, "2026-01-20");
    assert!(average.warnings.is_empty(), "{:?}", average.warnings);
    assert!(average.alt_text.contains("$50.00"), "{}", average.alt_text);
    // Nothing has begun yet: next year's report is drawn as it is.
    let r = render_on("Value", &january, "2025-12-20");
    assert!(r.alt_text.contains("$50.00 (Jan 2026)"), "{}", r.alt_text);
    let mut nothing = january;
    nothing.rows[0].cells = vec![cell(&[("$", 0, 2)]); 12];
    let r = render_on("Value", &nothing, "2025-12-20");
    assert!(r.alt_text.contains("$0.00 (Dec 2026)"), "{}", r.alt_text);
}

#[test]
fn a_calendar_ends_this_week_whatever_the_table_holds_after_it() {
    // `bal habits -D -p "this year"`, with something done until today.
    let year = |extra: Option<usize>| {
        let cells = (0..365)
            .map(|i| cell(&[("", i128::from(i < 66 || Some(i) == extra), 0)]))
            .collect();
        table(
            TableKind::Periodic,
            days("2026-01-01", 365),
            vec![row("habits:read", cells)],
        )
    };
    let svg = render_on("Calendar weeks=5", &year(None), "2026-03-07")
        .svg
        .unwrap();
    assert!(svg.contains("data-x=\"2026-03-07\""), "{svg}");
    assert!(!svg.contains("data-x=\"2026-03-08\""), "{svg}");
    // Something planned for 10 April: the calendar reaches it.
    let svg = render_on("Calendar weeks=5", &year(Some(99)), "2026-03-07")
        .svg
        .unwrap();
    assert!(svg.contains("data-x=\"2026-04-10\""), "{svg}");
}

#[test]
fn actual_vs_goal_reads_each_row_in_its_commodity() {
    let t = table(
        TableKind::Budget,
        months(12),
        vec![
            row(
                "expenses:food",
                (0..12)
                    .map(|_| Cell {
                        value: mixed(&[("$", 21_040, 2)]),
                        goal: Some(mixed(&[("$", 400, 0)])),
                    })
                    .collect(),
            ),
            row(
                "fitness:run",
                (0..12)
                    .map(|_| Cell {
                        value: mixed(&[("mi", 60, 1)]),
                        goal: Some(mixed(&[("mi", 40, 0)])),
                    })
                    .collect(),
            ),
        ],
    );
    let r = render_text("ActualVsGoal", &t);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // December holds today (the 7th of 31): food is ahead of pace,
    // running behind it.
    assert!(r.alt_text.contains("$210.40 of $400"), "{}", r.alt_text);
    assert!(r.alt_text.contains("ahead of pace"), "{}", r.alt_text);
    assert!(r.alt_text.contains("6.0 mi of 40"), "{}", r.alt_text);
    assert!(r.alt_text.contains("behind pace"), "{}", r.alt_text);
    let svg = r.svg.unwrap();
    assert!(svg.contains(r#"class="warn""#) && svg.contains(r#"class="info""#));
    assert!(svg.contains(r#"fill-opacity="0.55""#), "a pace tick");
    let r = render_text("ActualVsGoal pace=no", &t);
    assert!(!r.svg.unwrap().contains(r#"fill-opacity="0.55""#));
    let r = render_text("ActualVsGoal", &money(&[("x", &[1])]));
    assert!(r.warnings.iter().any(|w| w.message.contains("--budget")));
}

/// One December budget row per (account, actual, goal), in cents.
pub(crate) fn budget_of(rows: &[(&str, i128, i128)]) -> DataTable {
    let mut columns = months(12);
    table(
        TableKind::Budget,
        columns.split_off(11),
        rows.iter()
            .map(|(name, actual, goal)| {
                row(
                    name,
                    vec![Cell {
                        goal: Some(mixed(&[("$", *goal, 2)])),
                        ..cell(&[("$", *actual, 2)])
                    }],
                )
            })
            .collect(),
    )
}

#[test]
fn a_value_on_the_wrong_side_of_zero_never_meets_its_goal() {
    let year = |v: i128| money(&[("net", &[v])]);
    let says = |text: &str, t: &DataTable| {
        let svg = render_text(text, t).svg.unwrap();
        (svg.contains("goal met"), svg.contains("over goal"))
    };
    // A loss against a profit goal.
    assert_eq!(says("Value goal=1000", &year(-150_000)), (false, false));
    assert_eq!(says("Value goal=1000", &year(150_000)), (true, false));
    // Income as hledger writes it, with its goal written the same way.
    assert_eq!(says("Value goal=-1000", &year(-150_000)), (true, false));
    assert_eq!(says("Value goal=-1000", &year(-50_000)), (false, false));
    assert_eq!(says("Value goal=-1000", &year(150_000)), (false, false));
    // Money back isn't money over a limit.
    let limit = "Value goal=400 better=down";
    assert_eq!(says(limit, &year(-50_000)), (false, false));
    assert_eq!(says(limit, &year(50_000)), (false, true));
}

#[test]
fn actual_vs_goal_keeps_the_side_of_zero() {
    // A net refund leaves the whole goal and more.
    let r = render_text(
        "ActualVsGoal",
        &budget_of(&[("expenses:travel", -50_000, 40_000)]),
    );
    assert!(
        r.alt_text.contains("$-500.00 of $400.00, $900.00 left"),
        "{}",
        r.alt_text
    );
    // Income's goals are negative, as its entries are: both read as amounts.
    let r = render_text(
        "ActualVsGoal",
        &budget_of(&[
            ("income:pay", -450_000, -400_000),
            ("income:side", -30_000, -40_000),
            ("income:tips", 5_000, -40_000),
        ]),
    );
    for want in [
        "$4500.00 of $4000.00, $500.00 above target",
        "$300.00 of $400.00, $100.00 to go",
        "$50.00 of $-400.00, $140.32 behind pace",
    ] {
        assert!(r.alt_text.contains(want), "{want}: {}", r.alt_text);
    }
    // A month with no goal of its own reads the way the row's others do.
    let mut t = budget_of(&[("income:pay", -450_000, 0)]);
    t.columns = months(12).split_off(10);
    let earlier = Cell {
        goal: Some(mixed(&[("$", -400_000, 2)])),
        ..cell(&[("$", -400_000, 2)])
    };
    t.rows[0].cells.insert(0, earlier);
    let r = render_text("ActualVsGoal", &t);
    assert!(r.alt_text.contains("above target"), "{}", r.alt_text);
}

#[test]
fn streaks_and_calendars_keep_the_side_of_zero() {
    let daily = |values: [i128; 7], goal: i128| {
        table(
            TableKind::Budget,
            days("2026-12-01", 7),
            vec![row(
                "x",
                values
                    .iter()
                    .map(|v| Cell {
                        value: mixed(&[("", *v, 0)]),
                        goal: Some(mixed(&[("", goal, 0)])),
                    })
                    .collect(),
            )],
        )
    };
    let says = |t: &DataTable| {
        (
            render_text("Streak of=goal", t).alt_text,
            render_text("Calendar weeks=2", t).alt_text,
        )
    };
    let (streak, calendar) = says(&daily([5, 5, 5, 5, -5, 5, 5], 5));
    assert!(streak.contains("current streak 2 days"), "{streak}");
    assert!(calendar.contains("goal met on 6"), "{calendar}");
    let (streak, calendar) = says(&daily([-5, -5, -5, 5, -5, -5, -6], -5));
    assert!(streak.contains("current streak 3 days"), "{streak}");
    assert!(calendar.contains("goal met on 6"), "{calendar}");
}

#[test]
fn actual_vs_goal_span_all_sums_every_column() {
    // A goal only from October; actuals every month; one row never budgeted.
    let t = table(
        TableKind::Budget,
        months(12),
        vec![
            row(
                "expenses:food",
                (0..12)
                    .map(|i| Cell {
                        value: mixed(&[("$", 10_000, 2)]),
                        goal: (i >= 9).then(|| mixed(&[("$", 500, 0)])),
                    })
                    .collect(),
            ),
            row(
                "expenses:misc",
                (0..12).map(|_| cell(&[("$", 100, 2)])).collect(),
            ),
        ],
    );
    let r = render_text("ActualVsGoal", &t);
    assert!(r.alt_text.contains("$100.00 of $500"), "{}", r.alt_text);
    assert!(r.alt_text.contains("day 7 of 31"), "{}", r.alt_text);

    let r = render_text("ActualVsGoal span=all", &t);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // Every actual, the three goals there are; misc has none and is left out.
    assert!(
        r.alt_text.contains("$1200.00 of $1500.00"),
        "{}",
        r.alt_text
    );
    assert!(!r.alt_text.contains("misc"), "{}", r.alt_text);
    // Pace over the whole year: 2026-12-07 is day 341 of 365, so the pace
    // is $1,401.37 and $1,200 spent is under it.
    assert!(r.alt_text.contains("day 341 of 365"), "{}", r.alt_text);
    assert!(r.alt_text.contains("$300.00 left"), "{}", r.alt_text);
    let svg = r.svg.unwrap();
    assert!(svg.contains(r#"fill-opacity="0.55""#), "a pace tick");
    assert!(svg.contains(r#"data-x="total""#), "{svg}");

    // Once the range is past there is no tick.
    let body = display("ActualVsGoal span=all");
    let past = RenderContext {
        today: Some("2027-01-01".to_string()),
        ..ctx()
    };
    let r = render(body.displays.first(), &t, &past);
    assert!(!r.alt_text.contains("day "), "{}", r.alt_text);
    assert!(!r.svg.unwrap().contains(r#"fill-opacity="0.55""#));

    // No goal anywhere: the same warning as with one column.
    let mut budget = money(&[("x", &[1, 2])]);
    budget.kind = TableKind::Budget;
    let r = render_text("ActualVsGoal span=all", &budget);
    assert!(r.warnings.iter().any(|w| w.message.contains("--budget")));
    let r = render_text("ActualVsGoal span=bogus", &t);
    assert!(
        r.alt_text.contains("$100.00 of $500"),
        "a misfit keeps current"
    );
}

#[test]
fn themes_live_and_snapshot() {
    let t = money(&[("a", &[1, 2]), ("b", &[3, 4])]);
    let body = display("Bar");
    let live = render(body.displays.first(), &t, &ctx()).svg.unwrap();
    assert!(live.contains("var(--chart-1,#422ad5)"));
    assert!(!live.contains("@media"));
    let snap_ctx = RenderContext {
        theme: ThemeMode::Snapshot,
        ..ctx()
    };
    let snap = render(body.displays.first(), &t, &snap_ctx).svg.unwrap();
    assert!(!snap.contains("var("));
    assert!(snap.contains("@media (prefers-color-scheme:dark)"));
    assert!(
        snap.contains(r#"<rect class="sf""#),
        "a snapshot brings its surface"
    );
}

#[test]
fn svg_has_title_desc_and_accessible_marks() {
    let r = render_text(
        "Bar title=\"Food <spend>\"",
        &money(&[("expenses:food", &[100, 200])]),
    );
    let svg = r.svg.unwrap();
    assert!(svg.contains(r#"<title id="lr-test-t">Food &lt;spend&gt;</title>"#));
    assert!(svg.contains(r#"<desc id="lr-test-d">"#));
    assert!(
        svg.contains(r#"role="img" tabindex="-1" aria-label="2026-01: $1.00""#)
            || svg.contains(r#"aria-label="Jan 2026: $1.00""#),
        "{svg}"
    );
    // The tooltip says what the bar is, as the legend would, not just its value.
    assert!(
        svg.contains(r#"data-label="Feb 2026, expenses:food: $2.00""#),
        "{svg}"
    );
    assert!(svg.contains(r#"tabindex="0""#));
}

#[test]
fn stacked_displays_make_one_svg() {
    let body = display("Value goal=3\n\nBar");
    let r = render_block(&body, &money(&[("a", &[1, 2])]), &ctx());
    assert_eq!(r.parts.len(), 2);
    let svg = r.svg.unwrap();
    assert_eq!(svg.matches("<svg").count(), 1);
    assert!(svg.contains("translate(0 "));
    check_markup(&svg).unwrap();
    // No display block: a table, no SVG.
    let r = render_block(
        &crate::grammar::BlockBody::parse("bal x\n"),
        &money(&[("a", &[1])]),
        &ctx(),
    );
    assert!(r.svg.is_none());
    assert!(
        r.parts[0]
            .html
            .as_deref()
            .unwrap()
            .starts_with("<table class=\"lr-table\">")
    );
}

#[test]
fn table_html_escapes_and_transposes() {
    let t = money(&[("<b onclick=x>", &[100, 200])]);
    let html = render_text("Table", &t).html.unwrap();
    check_markup(&html).unwrap();
    assert!(html.contains("&lt;b onclick&#61;x&gt;"));
    let flipped = render_text("Table transpose", &t).html.unwrap();
    assert!(
        flipped.contains("<th>Account</th><th class=\"num\">&lt;b"),
        "{flipped}"
    );
    let r = render_text("Template file=blocks/kpi.html", &t);
    assert!(
        r.warnings[0].message.contains("wasn't loaded"),
        "{:?}",
        r.warnings
    );
    assert!(r.html.unwrap().contains("lr-table"));
}

#[test]
fn template_blocks_render_their_sanitised_html() {
    let t = money(&[
        ("expenses:food", &[100, 250]),
        ("expenses:<rent>", &[900, 900]),
    ]);
    let body = display("Template file=blocks/kpi.html accent=c2");
    let mut c = ctx();
    c.templates.insert(
        "blocks/kpi.html".to_string(),
        Ok("<p onclick=\"x()\" style=\"color:{{ theme.chart[1] }}\">{% for r in rows %}<b>{{ r.label }}</b> {{ r.total.value | format_amount }}{% endfor %}</p><script>bad()</script>".to_string()),
    );
    let r = render(body.displays.first(), &t, &c);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(r.kind, KindId::Template);
    let html = r.html.unwrap();
    assert!(html.starts_with("<div class=\"lr-template\">"), "{html}");
    assert!(html.contains("<b>expenses:&lt;rent&gt;</b>"), "{html}");
    assert!(
        html.contains("style=\"color:var(--chart-2, #16a773)\"")
            || html.contains("color:var(--chart-2,#16a773)"),
        "{html}"
    );
    assert!(
        !html.contains("onclick") && !html.contains("script") && !html.contains("bad()"),
        "{html}"
    );
    // A broken template shows the table and says why.
    c.templates.insert(
        "blocks/kpi.html".to_string(),
        Ok("{% include \"../../etc/passwd\" %}".to_string()),
    );
    let r = render(body.displays.first(), &t, &c);
    assert!(r.html.unwrap().contains("lr-table"));
    assert!(
        r.warnings[0].message.contains("doesn't compile"),
        "{:?}",
        r.warnings
    );
    c.templates
        .insert("blocks/kpi.html".to_string(), Err("not found".to_string()));
    let r = render(body.displays.first(), &t, &c);
    assert!(
        r.warnings[0].message.starts_with("not found"),
        "{:?}",
        r.warnings
    );
}

#[test]
fn formats_and_units() {
    let hours = table(
        TableKind::Periodic,
        months(2),
        vec![row(
            "time:writing",
            vec![cell(&[("", 15, 1)]), cell(&[("", 225, 2)])],
        )],
    );
    let svg = render_text("Value format=duration", &hours).svg.unwrap();
    assert!(svg.contains("2h 15m"), "{svg}");
    let svg = render_text("Value unit=pages", &hours).svg.unwrap();
    assert!(
        svg.contains("2.25 pages") || svg.contains("2 pages"),
        "{svg}"
    );
    let svg = render_text(
        "Value precision=0 commodity=$",
        &money(&[("a", &[12_345, 67_891])]),
    )
    .svg
    .unwrap();
    assert!(svg.contains("$679"), "{svg}");
}

#[test]
fn hints_set_direction_and_target() {
    let t = table(
        TableKind::Periodic,
        months(2),
        vec![row(
            "body:weight",
            vec![cell(&[("mi", 1820, 1)]), cell(&[("mi", 1800, 1)])],
        )],
    );
    let mut c = ctx();
    c.hints.push(AccountHint {
        account: "body".to_string(),
        better: Some(Better::Down),
        target: Some(Dec::new(175, 0)),
        kind: None,
    });
    assert_eq!(
        c.hint("body:weight").map(|h| h.account.as_str()),
        Some("body")
    );
    assert!(c.hint("bodyweight").is_none());
    let body = display("ValueChange");
    let r = render(body.displays.first(), &t, &c);
    assert!(r.alt_text.ends_with("better."), "{}", r.alt_text);
    let body = display("Value");
    let r = render(body.displays.first(), &t, &c);
    assert!(
        r.alt_text.contains("175 mi goal") || r.alt_text.contains("175.0 mi goal"),
        "{}",
        r.alt_text
    );
}

#[test]
fn a_spending_account_is_one_by_its_type_not_its_name() {
    let t = budget_of(&[
        ("ausgaben:essen", 45_000, 40_000),
        ("expenses:food", 45_000, 40_000),
        ("lohn", 45_000, 40_000),
    ]);
    let mut c = ctx();
    c.hints.push(AccountHint {
        account: "ausgaben".to_string(),
        better: None,
        target: None,
        kind: Some(AccountType::Expense),
    });
    let body = display("ActualVsGoal");
    let alt = render(body.displays.first(), &t, &c).alt_text;
    assert!(
        alt.contains("ausgaben:essen $450.00 of $400.00, $50.00 over"),
        "{alt}"
    );
    // Books that declare no types are read by hledger's own names.
    assert!(
        alt.contains("expenses:food $450.00 of $400.00, $50.00 over"),
        "{alt}"
    );
    assert!(
        alt.contains("lohn $450.00 of $400.00, $50.00 above"),
        "{alt}"
    );
}

#[test]
fn a_limit_is_kept_by_staying_under_it() {
    // Two cups a day at most; nothing logged on the 4th; five on the 6th.
    let t = table(
        TableKind::Budget,
        days("2026-12-01", 7),
        vec![row(
            "caffeine",
            [2, 1, 5, 0, 2, 5, 1]
                .iter()
                .map(|v| Cell {
                    value: mixed(&[("", *v, 0)]),
                    goal: Some(mixed(&[("", 2, 0)])),
                })
                .collect(),
        )],
    );
    let mut c = ctx();
    c.hints.push(AccountHint {
        account: "caffeine".to_string(),
        better: Some(Better::Down),
        target: None,
        kind: None,
    });
    let says = |text: &str, c: &RenderContext| {
        let body = display(text);
        render(body.displays.first(), &t, c)
    };
    let streak = says("Streak of=goal show=both", &c);
    assert!(
        streak
            .alt_text
            .contains("current streak 1 day, best 2 days"),
        "{}",
        streak.alt_text
    );
    let svg = streak.svg.unwrap();
    assert!(svg.contains("2026-12-04: rest "), "nothing logged: {svg}");
    assert!(svg.contains("2026-12-06: missed "), "over it: {svg}");
    let calendar = says("Calendar weeks=2", &c);
    assert!(
        calendar.alt_text.contains("goal met on 4"),
        "{}",
        calendar.alt_text
    );
    // With no tag, the goal is one to reach.
    let calendar = says("Calendar weeks=2", &ctx());
    assert!(
        calendar.alt_text.contains("goal met on 4"),
        "2, 5, 2 and 5: {}",
        calendar.alt_text
    );
    let streak = says("Streak of=goal", &ctx());
    assert!(
        streak.alt_text.contains("current streak 2 days"),
        "{}",
        streak.alt_text
    );
}

#[test]
fn a_target_with_no_direction_gives_no_verdict() {
    let t = table(
        TableKind::Periodic,
        months(1),
        vec![row("health:weight", vec![cell(&[("", 179, 0)])])],
    );
    let with = |better: Option<Better>, text: &str| {
        let mut c = ctx();
        c.hints.push(AccountHint {
            account: "health:weight".to_string(),
            better,
            target: Some(Dec::new(170, 0)),
            kind: None,
        });
        let body = display(text);
        render(body.displays.first(), &t, &c).svg.unwrap()
    };
    let plain = with(None, "Value");
    assert!(plain.contains("105% of 170 goal"), "{plain}");
    assert!(!plain.contains("goal met"), "{plain}");
    assert!(with(Some(Better::Down), "Value").contains("over goal"));
    assert!(with(Some(Better::Up), "Value").contains("goal met"));
    // A goal typed on the block is one to reach, unless it says otherwise.
    assert!(with(None, "Value goal=170").contains("goal met"));
}

#[test]
fn a_values_total_is_the_tables_own() {
    // Month-end balances (`-H`): hledger's row total is the last of them.
    let mut t = money(&[("assets:bank", &[100_000, 200_000, 50_000])]);
    t.rows[0].total = Some(cell(&[("$", 50_000, 2)]));
    let says = |text: &str, t: &DataTable| render_text(text, t).alt_text;
    let alt = says("Value of=total", &t);
    assert!(alt.contains("$500.00"), "no totals row: {alt}");
    let mut totals = t.rows[0].clone();
    totals.name = "Total".to_string();
    t.rows
        .push(row("assets:cash", vec![cell(&[("$", 0, 2)]); 3]));
    t.totals = Some(totals);
    let alt = says("Value of=total", &t);
    assert!(alt.contains("$500.00"), "the totals row's: {alt}");
    let alt = says("Value of=total invert", &t);
    assert!(alt.contains("$-500.00"), "{alt}");
    // A register's amounts are running totals.
    let r = register(&[
        ("2026-01-05", "pay", "assets:bank", 1000, 1000),
        ("2026-02-05", "pay", "assets:bank", 500, 1500),
    ]);
    let last = says("Value", &r);
    let total = says("Value of=total", &r);
    let amount = |alt: &str| {
        alt.split_once(": ")
            .unwrap()
            .1
            .split(' ')
            .next()
            .unwrap()
            .trim_end_matches('.')
            .to_string()
    };
    assert_eq!(amount(&last), amount(&total), "{last} / {total}");
    // Changes still add up.
    let sums = money(&[("expenses:food", &[1_000, 2_000, 500])]);
    let alt = says("Value of=total", &sums);
    assert!(alt.contains("$35.00"), "{alt}");
}

#[test]
fn a_week_is_compared_with_the_one_52_weeks_before() {
    let first = dates::Day::parse("2025-11-24").unwrap();
    let weeks: Vec<Column> = (0..54)
        .map(|i| {
            let d = first.plus(7 * i);
            Column {
                label: d.iso(),
                period: Some(Period {
                    start: Some(d.iso()),
                    end: Some(d.plus(7).iso()),
                }),
                unsummed: false,
            }
        })
        .collect();
    let cells = (0..54).map(|i| cell(&[("", 100 + i, 0)])).collect();
    let t = table(TableKind::Periodic, weeks, vec![row("fitness:run", cells)]);
    let r = render_text("ValueChange compare=year-ago show=abs", &t);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.alt_text.contains("153, +52 vs"), "{}", r.alt_text);
}

#[test]
fn streaks_left_out_are_said() {
    let rows = |n: usize| {
        table(
            TableKind::Periodic,
            days("2026-12-01", 2),
            (0..n)
                .map(|i| row(&format!("habits:h{i}"), vec![cell(&[("", 1, 0)]); 2]))
                .collect(),
        )
    };
    let warned = |text: &str, n: usize| {
        render_text(text, &rows(n))
            .warnings
            .iter()
            .map(|w| w.message.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warned("Streak", 8),
        ["showing the first 6 of 8 rows; `limit=8` shows them all"]
    );
    assert!(warned("Streak", 6).is_empty());
    assert!(warned("Streak limit=3", 8).is_empty(), "asked for");
}

#[test]
fn output_is_deterministic() {
    let t = money(&[
        ("a", &[100, -250, 300]),
        ("b", &[50, 60, 70]),
        ("c", &[1, 2, 3]),
    ]);
    for text in EVERY {
        assert_eq!(render_text(text, &t), render_text(text, &t), "{text}");
    }
}

// ------------------------------------------------------------- properties

fn any_name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z]{1,8}(:[a-z]{1,8}){0,2}",
        // Hostile and odd names: markup, CSS, handlers, quotes, controls.
        Just("<script>alert(1)</script>".to_string()),
        Just("x\" onload=\"alert(1)".to_string()),
        Just("url(javascript:alert(1))".to_string()),
        Just("a'b&c<d>e=f".to_string()),
        Just("tab\there\u{7}".to_string()),
        "\\PC{0,40}",
    ]
}

fn any_table() -> impl Strategy<Value = DataTable> {
    let commodity = prop_oneof![Just("$"), Just("mi"), Just(""), Just("<x>")];
    (
        1usize..8,
        0usize..6,
        proptest::collection::vec(commodity, 1..3),
        any::<bool>(),
    )
        .prop_flat_map(|(n_cols, n_rows, commodities, daily)| {
            let rows = proptest::collection::vec(
                (
                    any_name(),
                    proptest::collection::vec(
                        (
                            0..commodities.len(),
                            -1_000_000_i128..1_000_000,
                            0u32..3,
                            proptest::option::of(0i128..5000),
                        ),
                        n_cols,
                    ),
                ),
                n_rows,
            );
            (Just(n_cols), Just(commodities), Just(daily), rows)
        })
        .prop_map(|(n_cols, commodities, daily, rows)| {
            let columns = if daily {
                days("2026-11-20", n_cols)
            } else {
                months(n_cols)
            };
            let any_goal = rows
                .iter()
                .any(|(_, cells)| cells.iter().any(|c| c.3.is_some()));
            let rows = rows
                .into_iter()
                .map(|(name, cells)| {
                    row(
                        &name,
                        cells
                            .into_iter()
                            .map(|(c, v, p, g)| Cell {
                                value: mixed(&[(commodities[c], v, p)]),
                                goal: g.map(|g| mixed(&[(commodities[c], g, 0)])),
                            })
                            .collect(),
                    )
                })
                .collect();
            let kind = if any_goal {
                TableKind::Budget
            } else {
                TableKind::Periodic
            };
            table(kind, columns, rows)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn no_output_ever_carries_script_url_or_handlers(t in any_table(), snapshot in any::<bool>()) {
        let c = RenderContext {
            theme: if snapshot { ThemeMode::Snapshot } else { ThemeMode::Live },
            ..ctx()
        };
        for text in EVERY {
            let body = display(text);
            let r = render(body.displays.first(), &t, &c);
            for markup in r.svg.iter().chain(&r.html) {
                prop_assert!(check_markup(markup).is_ok(), "{text}: {:?}\n{markup}", check_markup(markup));
                let lower = markup.to_ascii_lowercase();
                prop_assert!(!lower.contains("<script"));
                prop_assert!(!lower.contains("url("));
                prop_assert!(!lower.contains(" on") || !regex_like_handler(&lower), "{text}: handler in {markup}");
            }
        }
    }
}

/// Whether `markup` has ` on<letters>=` (an event attribute) outside text.
fn regex_like_handler(markup: &str) -> bool {
    markup.match_indices(" on").any(|(i, _)| {
        let rest = &markup[i + 3..];
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        letters > 0 && rest.as_bytes().get(letters) == Some(&b'=')
    })
}

// ---------------------------------------------------------------- units and periods

/// One row of `commodity` amounts per month.
fn counts(commodity: &str, values: &[i128]) -> DataTable {
    let mut t = table(
        TableKind::Periodic,
        months(values.len()),
        vec![row(
            "visits",
            values.iter().map(|v| cell(&[(commodity, *v, 0)])).collect(),
        )],
    );
    t.styles
        .learn(commodity, &style(CommoditySide::Right, true, 0));
    t
}

#[test]
fn axis_ticks_use_the_unit_word_too() {
    let t = counts("visitor", &[3, 20, 40]);
    let svg = render_text("Bar\n  unit=clone", &t).svg.unwrap();
    assert!(svg.contains(" clones<"), "{svg}");
    assert!(!svg.contains("visitor"), "{svg}");
}

#[test]
fn a_word_commodity_agrees_with_its_number_and_unit_replaces_it() {
    let svg = |text: &str, t: &DataTable| render_text(text, t).svg.unwrap_or_default();
    assert!(svg("Value", &counts("visitor", &[33])).contains("33 visitors"));
    assert!(svg("Value", &counts("visitor", &[1])).contains("1 visitor<"));
    assert!(svg("Value", &counts("person", &[3])).contains("3 people"));
    // Abbreviations and codes stay as written.
    assert!(svg("Value", &counts("kcal", &[1200])).contains("1200 kcal"));
    assert!(svg("Value", &counts("mi", &[3])).contains(">3.0 mi<"));
    // `unit=` relabels: the journal says `visitor`, the tile says cloners.
    let relabelled = svg("Value\n  unit=cloner", &counts("visitor", &[33]));
    assert!(relabelled.contains("33 cloners"), "{relabelled}");
    assert!(!relabelled.contains("visitor"), "{relabelled}");
}

#[test]
fn a_value_says_the_time_it_covers_unless_all_time() {
    let one_month = counts("visitor", &[5]);
    assert!(
        render_text("Value", &one_month)
            .svg
            .unwrap()
            .contains(">Jan 2026<")
    );
    let three = counts("visitor", &[1, 2, 3]);
    assert!(
        render_text("Value\n  of=total", &three)
            .svg
            .unwrap()
            .contains(">2026-01-01 to 2026-03-31<")
    );
    let mut undated = counts("visitor", &[5]);
    for c in &mut undated.columns {
        c.period = None;
    }
    let svg = render_text("Value", &undated).svg.unwrap();
    // Only the label is muted text: no period line.
    assert_eq!(svg.matches("class=\"tm\"").count(), 1, "{svg}");
}

#[test]
fn periods_read_naturally() {
    use super::dates::period_text as text;
    let d = |s: &str| dates::Day::parse(s);
    let period_text = |a, b| text(a, b, d("2026-06-15"));
    assert_eq!(
        period_text(d("2026-11-01"), d("2026-12-01")).as_deref(),
        Some("Nov 2026")
    );
    assert_eq!(
        period_text(d("2025-01-01"), d("2026-01-01")).as_deref(),
        Some("2025")
    );
    assert_eq!(
        period_text(d("2026-11-29"), d("2026-11-30")).as_deref(),
        Some("2026-11-29")
    );
    assert_eq!(
        period_text(d("2026-10-31"), d("2026-11-30")).as_deref(),
        Some("2026-10-31 to 2026-11-29")
    );
    assert_eq!(
        period_text(d("2026-10-31"), None).as_deref(),
        Some("since 2026-10-31")
    );
    assert_eq!(period_text(None, None), None);
    // Under way on 2026-12-08 (a week from Monday the 7th): it stops at today.
    let today = d("2026-12-08");
    assert_eq!(
        text(d("2026-12-07"), d("2026-12-14"), today).as_deref(),
        Some("2026-12-07 to today")
    );
    assert_eq!(
        text(d("2026-12-08"), d("2026-12-15"), today).as_deref(),
        Some("today")
    );
    assert_eq!(
        text(d("2026-12-01"), d("2027-01-01"), today).as_deref(),
        Some("Dec 2026 so far")
    );
    assert_eq!(
        text(d("2026-01-01"), d("2027-01-01"), today).as_deref(),
        Some("2026 so far")
    );
    // Twelve weeks to this one.
    assert_eq!(
        text(d("2026-09-14"), d("2026-12-14"), today).as_deref(),
        Some("2026-09-14 to today")
    );
}

#[test]
fn a_pie_colours_its_largest_slices_and_names_them_on_hover() {
    // Twenty rows, the largest last in the table: it still gets the first colour.
    let rows: Vec<(String, i128)> = (1..=20)
        .map(|i| (format!("r{i}"), i128::from(i) * 100))
        .collect();
    let t = table(
        TableKind::Balance,
        vec![Column {
            label: "Amount".to_string(),
            period: None,
            unsummed: false,
        }],
        rows.iter()
            .map(|(n, v)| row(n, vec![cell(&[("$", *v, 2)])]))
            .collect(),
    );
    let svg = render_text("Pie", &t).svg.unwrap();
    let first = svg.find("data-series=\"r20\"").expect("r20 drawn");
    let path = &svg[first..];
    assert!(
        path[..path.find("</g>").unwrap()].contains("class=\"c1 l-sf\""),
        "{svg}"
    );
    assert!(svg.contains("data-label=\"r20: "), "{svg}");
}

#[test]
fn bars_and_lines_colour_what_they_show_and_only_other_is_grey() {
    // Twenty rows, the largest last in the table: the frame alone gives rows
    // 15–20 the grey tail colour. The eight kept get slots 1–8 in table
    // order; only "(other)" is grey.
    let rows: Vec<(String, Vec<i128>)> = (1..=20)
        .map(|i| {
            (
                format!("r{i}"),
                vec![i128::from(i) * 100, i128::from(i) * 90],
            )
        })
        .collect();
    let refs: Vec<(&str, &[i128])> = rows
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_slice()))
        .collect();
    let t = money(&refs);
    for text in ["Bar", "Bar stacked", "Line points"] {
        let svg = render_text(text, &t).svg.unwrap();
        let mark = |name: &str| {
            let at = svg
                .find(&format!("data-series=\"{name}\""))
                .unwrap_or_else(|| panic!("{text}: {name} drawn\n{svg}"));
            // The mark's group.
            let rest = &svg[at..];
            rest[..rest.find("</g>").unwrap()].to_string()
        };
        assert!(
            mark("r13").contains("class=\"c1"),
            "{text}: {}",
            mark("r13")
        );
        assert!(
            mark("r20").contains("class=\"c8"),
            "{text}: {}",
            mark("r20")
        );
        assert!(
            mark("&#40;other)").contains("class=\"ot"),
            "{text}: {}",
            mark("&#40;other)")
        );
        assert!(!svg.contains("data-series=\"r12\""), "{text}: r12 folded");
    }
    // colors= still wins.
    let svg = render_text("Bar\n  colors=3", &t).svg.unwrap();
    let rest = &svg[svg.find("data-series=\"r13\"").unwrap()..];
    assert!(
        rest[..rest.find("</g>").unwrap()].contains("class=\"c3"),
        "{rest}"
    );
}

/// An invented register: (date, description, account, amount in cents,
/// running total in cents), one posting per transaction.
fn register(lines: &[(&str, &str, &str, i128, i128)]) -> DataTable {
    let named = |label: &str| Column {
        label: label.to_string(),
        period: None,
        unsummed: false,
    };
    let mut t = table(
        TableKind::Register,
        vec![named("Amount"), named("Total")],
        lines
            .iter()
            .enumerate()
            .map(|(i, &(date, description, account, amount, running))| Row {
                detail: Some(crate::table::Detail {
                    date: date.to_string(),
                    description: description.to_string(),
                    code: String::new(),
                    transaction: i,
                }),
                ..row(
                    account,
                    vec![cell(&[("$", amount, 2)]), cell(&[("$", running, 2)])],
                )
            })
            .collect(),
    );
    t.show.grand_total = false;
    t
}

#[test]
fn a_registers_top_ranks_its_transactions() {
    let mut t = register(&[
        ("2026-11-02", "Shop: corner", "expenses:food", 2_000, 2_000),
        ("2026-11-02", "", "expenses:household", 2_500, 4_500),
        ("2026-11-05", "Rent", "expenses:rent", 4_000, 8_500),
        ("2026-11-09", "Refund", "expenses:food", -3_000, 5_500),
        ("2026-12-01", "Bean Bar", "expenses:coffee", 400, 5_900),
    ]);
    // The first two are one transaction, split between two accounts.
    let whole = t.rows[0].detail.clone();
    t.rows[1].detail = whole;
    let r = render_text("Top count=3", &t);
    assert_ok(&r, "Top");
    assert_eq!(
        r.alt_text,
        "Top 3 by total: Nov 2 Shop: corner, Nov 5 Rent and Nov 9 Refund; largest Nov 2 Shop: corner at $45.00."
    );
    let rest = render_text("Top count=3 others=yes", &t).svg.unwrap();
    assert!(
        rest.contains(&svg::escape("(other)")) && rest.contains("$4.00"),
        "{rest}"
    );
    let turned = render_text("Top count=1 invert", &t);
    assert!(turned.alt_text.contains("$-45.00"), "{}", turned.alt_text);

    // The year is said when there is more than one, and a transaction with
    // nothing in the commodity shown isn't in the chart.
    let mut t = register(&[
        ("2025-12-31", "Party", "expenses:fun", 9_000, 9_000),
        ("2026-01-02", "", "expenses:food", 1_000, 10_000),
        ("2026-01-03", "Museum", "expenses:fun", 0, 10_000),
    ]);
    t.rows[2].cells[0] = cell(&[("EUR", 1_200, 2)]);
    let r = render_text("Top", &t);
    assert_eq!(
        r.alt_text,
        "Top 2 by total: Dec 31, 2025 Party and Jan 2, 2026; largest Dec 31, 2025 Party at $90.00."
    );
    // An empty register says so, as any chart does.
    let none = render_text("Top", &register(&[]));
    assert!(none.alt_text.contains("No rows"), "{}", none.alt_text);
}

#[test]
fn table_group_sections_detail_rows_with_subtotals() {
    let t = register(&[
        (
            "2026-11-02",
            "Corner Grocer | milk",
            "expenses:food",
            450,
            450,
        ),
        ("2026-11-03", "Bean Bar", "expenses:coffee", 375, 825),
        (
            "2026-11-09",
            "Corner Grocer | bread",
            "expenses:food",
            600,
            1_425,
        ),
        ("2026-12-01", "Bean Bar", "expenses:coffee", 400, 1_825),
    ]);
    let r = render_text("Table group=payee", &t);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let html = r.html.unwrap();
    check_markup(&html).unwrap();
    // Groups in order of first appearance, a heading then the rows then a
    // subtotal; the running Total column is left out.
    let grocer = html.find("<td>Corner Grocer</td>").expect("a heading");
    let bean = html.find("<td>Bean Bar</td>").expect("a heading");
    assert!(grocer < bean, "{html}");
    assert!(!html.contains("<th class=\"num\">Total</th>"), "{html}");
    assert!(html.contains("<td class=\"num\">$10.50</td>"), "{html}");
    assert!(html.contains("<td class=\"num\">$7.75</td>"), "{html}");
    assert_eq!(html.matches("<tr class=\"strong\">").count(), 4, "{html}");
    // totals=no keeps the headings, drops the subtotals.
    let bare = render_text("Table group=payee totals=no", &t).html.unwrap();
    assert!(bare.contains("<td>Bean Bar</td>") && !bare.contains("$7.75"));

    // The markdown (snapshots) groups as the HTML does.
    let grouped = t.grouped("Account").unwrap();
    let md = grouped.to_markdown();
    assert!(md.contains("| **expenses:food** |"), "{md}");
    assert!(md.contains("| **Total** |  |  | $10.50 |"), "{md}");
    let body = crate::grammar::BlockBody::parse("reg x\n\nTable group=month\n");
    let by_month = grouped_table(&body, &t).unwrap();
    assert_eq!(
        by_month
            .sections
            .iter()
            .map(|s| s.title.as_str())
            .collect::<Vec<_>>(),
        ["2026-11", "2026-12"]
    );
    assert!(grouped_table(&crate::grammar::BlockBody::parse("reg x\n\nTable\n"), &t).is_none());
}

#[test]
fn table_group_says_why_it_cannot() {
    let t = register(&[("2026-11-02", "Shop", "expenses:food", 450, 450)]);
    let r = render_text("Table group=client", &t);
    assert!(
        r.warnings[0].message.contains("no such field") && r.warnings[0].message.contains("pivot"),
        "{:?}",
        r.warnings
    );
    assert!(
        r.html.unwrap().contains("<th class=\"num\">Total</th>"),
        "ungrouped"
    );
    let r = render_text("Table group=account", &money(&[("a", &[1])]));
    assert!(
        r.warnings[0].message.contains("detail report"),
        "{:?}",
        r.warnings
    );
    let mut ledger = t.clone();
    ledger.kind = TableKind::Ledger;
    assert!(ledger.grouped("payee").unwrap_err().contains("ledger"));
    // A row with no value for the field is grouped under "(none)".
    assert_eq!(t.grouped("code").unwrap().sections[0].title, "(none)");
}

/// A flat table lists a parent with only its OWN postings (hledger 2's
/// default `balance`), so its chart value is its row; only a tree's parents
/// include their children and keep just their own share as "(other)".
#[test]
fn only_a_tree_parent_is_reduced_to_its_own_share() {
    let rows = || money(&[("expenses", &[300]), ("expenses:food", &[500])]);
    let flat = rows();
    let frame = data::Frame::build(&flat, &options::Common::default(), &mut Vec::new());
    let got: Vec<(&str, Dec)> = frame
        .series
        .iter()
        .map(|s| (s.name.as_str(), s.values[0]))
        .collect();
    assert_eq!(
        got,
        [
            ("expenses", Dec::new(300, 2)),
            ("expenses:food", Dec::new(500, 2))
        ],
        "a flat parent is not given a negative (other)"
    );

    let mut tree = money(&[("expenses", &[800]), ("expenses:food", &[500])]);
    tree.show.tree = true;
    let frame = data::Frame::build(&tree, &options::Common::default(), &mut Vec::new());
    let got: Vec<(&str, Dec)> = frame
        .series
        .iter()
        .map(|s| (s.label.as_str(), s.values[0]))
        .collect();
    assert_eq!(got[0].1, Dec::new(300, 2), "{got:?}");
    assert!(got[0].0.ends_with("(other)"), "{got:?}");
}
