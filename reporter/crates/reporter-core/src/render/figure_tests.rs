//! Every kind's figure against small known tables, as the JSON a widget
//! reads.

use serde_json::{Value, json};

use super::tests::{cell, days, display, mixed, money, months, row, table};
use super::*;
use crate::blocks::KINDS;
use crate::table::{Cell, DataTable, TableKind};

fn at(today: &str) -> RenderContext {
    RenderContext {
        today: Some(today.to_string()),
        ..RenderContext::new("lr-test")
    }
}

/// The figures of `text`'s displays over `t` as of `today`.
fn shown(text: &str, t: &DataTable, today: &str) -> Vec<Result<Value, String>> {
    figures(&display(text), t, &at(today))
        .into_iter()
        .map(|f| f.map(|f| serde_json::to_value(f).expect("JSON")))
        .collect()
}

fn one(text: &str, t: &DataTable, today: &str) -> Value {
    let mut all = shown(text, t, today);
    assert_eq!(all.len(), 1);
    all.remove(0).expect("a figure")
}

fn nothing(text: &str, t: &DataTable, today: &str) -> String {
    let mut all = shown(text, t, today);
    assert_eq!(all.len(), 1);
    all.remove(0).expect_err("nothing to draw")
}

/// One habit's days from `first`.
fn habit(first: &str, done: &[i128]) -> DataTable {
    table(
        TableKind::Periodic,
        days(first, done.len()),
        vec![row(
            "habits:read",
            done.iter().map(|v| cell(&[("", *v, 0)])).collect(),
        )],
    )
}

/// Days with a goal each (0: a rest day).
fn budgeted(first: &str, days_: &[(i128, i128)]) -> DataTable {
    let cells = days_
        .iter()
        .map(|(actual, goal)| Cell {
            goal: Some(mixed(&[("", *goal, 0)])),
            ..cell(&[("", *actual, 0)])
        })
        .collect();
    table(
        TableKind::Budget,
        days(first, days_.len()),
        vec![row("habits:read", cells)],
    )
}

/// One December 2026 budget: (account, dollars, goal).
fn december(rows: &[(&str, i128, i128)]) -> DataTable {
    let mut columns = months(12);
    let last = columns.split_off(11);
    table(
        TableKind::Budget,
        last,
        rows.iter()
            .map(|(name, actual, goal)| {
                row(
                    name,
                    vec![Cell {
                        goal: Some(mixed(&[("$", *goal, 0)])),
                        ..cell(&[("$", *actual, 0)])
                    }],
                )
            })
            .collect(),
    )
}

const RED: &str = "#422ad5";

#[test]
fn a_value_has_its_goal_period_and_trend() {
    let t = money(&[("income", &[1000, 2000, 1500, 3000])]);
    let v = one("Value goal=60 title=Pay", &t, "2026-04-10");
    assert_eq!(v["kind"], "value");
    assert_eq!((&v["label"], &v["title"]), (&json!("Pay"), &json!("Pay")));
    assert_eq!(v["value"], "$30.00");
    assert_eq!(v["period"], "Apr 2026 so far");
    assert_eq!(
        v["goal"],
        json!({"text": "50% of $60.00 goal", "share": 0.5, "tone": "none"})
    );
    assert_eq!(v["spark"], json!([10.0, 20.0, 15.0, 30.0]));
    assert_eq!(v["color"], json!({"light": RED, "dark": "#615dff"}));
    // Over a limit, in words and tone.
    let v = one("Value goal=20 better=down", &t, "2026-04-10");
    assert_eq!(v["goal"]["state"], "over goal");
    assert_eq!(v["goal"]["tone"], "bad");
    assert_eq!(v["goal"]["share"], 1.0);
}

#[test]
fn a_value_with_a_zero_goal_a_negative_or_one_period() {
    let t = money(&[("cash", &[-2550])]);
    let v = one("Value goal=0", &t, "2026-01-10");
    assert_eq!(v["value"], "$-25.50");
    assert_eq!(v["spark"], json!([]), "one period is no trend");
    assert_eq!(v["goal"]["share"], 1.0, "as the SVG's meter");
    // A total is no point in time: no trend either.
    let t = money(&[("cash", &[100, 200, 300])]);
    assert_eq!(one("Value of=total", &t, "2026-03-10")["spark"], json!([]));
}

#[test]
fn a_change_says_which_way_and_whether_it_is_better() {
    let t = money(&[("fun", &[4000, 3000])]);
    let v = one("ValueChange better=down", &t, "2026-02-10");
    assert_eq!(v["kind"], "change");
    assert_eq!(v["delta"], "$-10.00 (-25%)");
    assert_eq!(v["direction"], "down");
    assert_eq!(
        (&v["tone"], &v["verdict"]),
        (&json!("good"), &json!("better"))
    );
    assert_eq!(v["compared"], "vs Jan 2026");
    assert_eq!(v["period"], "Feb 2026 so far");
    // The other way round, with no direction, and level.
    let worse = one("ValueChange better=up", &t, "2026-02-10");
    assert_eq!(worse["tone"], "bad");
    assert_eq!(worse["verdict"], "worse");
    let plain = one("ValueChange", &t, "2026-02-10");
    assert_eq!(plain["tone"], "none");
    assert!(plain.get("verdict").is_none());
    let flat = money(&[("fun", &[4000, 4000])]);
    let v = one("ValueChange better=down", &flat, "2026-02-10");
    assert_eq!(
        (&v["direction"], &v["tone"]),
        (&json!("flat"), &json!("none"))
    );
    // One period: nothing to compare with.
    let v = one("ValueChange", &money(&[("fun", &[4000])]), "2026-01-10");
    assert_eq!(v["direction"], "none");
    assert!(v.get("delta").is_none() && v.get("compared").is_none());
}

#[test]
fn an_average_sits_between_its_ends() {
    let t = money(&[("fun", &[1000, 2000, 6000])]);
    let v = one("Average", &t, "2026-04-10");
    assert_eq!(v["kind"], "average");
    assert_eq!(v["value"], "$30.00");
    assert_eq!(v["position"], 0.4);
    assert_eq!(
        v["low"],
        json!({"text": "$10.00", "words": "lowest", "position": 0.0})
    );
    assert_eq!(
        v["high"],
        json!({"text": "$60.00", "words": "highest", "position": 1.0})
    );
    assert_eq!(v["latest"], "$60.00");
    assert_eq!(v["period"], "2026-01-01 to 2026-03-31");
}

#[test]
fn an_average_can_leave_out_periods_with_nothing_recorded() {
    let t = money(&[("sleep", &[0, 2000, 4000])]);
    let v = one("Average skip-empty=yes", &t, "2026-04-10");
    assert_eq!(v["value"], "$30.00");
    assert_eq!(v["low"]["text"], "$20.00");
    assert_eq!(v["period"], "2026-01-01 to 2026-03-31");
    // Every period counts unless told otherwise.
    assert_eq!(one("Average", &t, "2026-04-10")["value"], "$20.00");
}

#[test]
fn a_top_ranks_folds_and_sizes_by_magnitude() {
    let t = money(&[
        ("expenses:food", &[4000]),
        ("expenses:rent", &[10_000]),
        ("expenses:fun", &[1000]),
        ("expenses:refund", &[-5000]),
    ]);
    let v = one("Top count=2 others", &t, "2026-01-31");
    assert_eq!(v["kind"], "top");
    let rows = v["rows"].as_array().expect("rows");
    let read: Vec<(&str, &str, f64)> = rows
        .iter()
        .map(|r| {
            (
                r["label"].as_str().unwrap(),
                r["value"].as_str().unwrap(),
                r["share"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("rent", "$100.00", 1.0),
            ("refund", "$-50.00", 0.5),
            ("(other)", "$50.00", 0.5)
        ]
    );
    assert_eq!(rows[2]["color"]["light"], "#81878d");
}

#[test]
fn a_bar_folds_its_tail_and_keeps_the_axis() {
    let names: Vec<String> = (0..12).map(|i| format!("expenses:a{i:02}")).collect();
    let values: Vec<[i128; 2]> = (0..12).map(|i| [100 * (i + 1), 100]).collect();
    let rows: Vec<(&str, &[i128])> = names
        .iter()
        .map(String::as_str)
        .zip(values.iter().map(|v| &v[..]))
        .collect();
    let v = one("Bar stacked goal-line=50", &money(&rows), "2026-02-10");
    assert_eq!(v["kind"], "bar");
    assert_eq!(
        (&v["stacked"], &v["horizontal"]),
        (&json!(true), &json!(false))
    );
    let series = v["series"].as_array().expect("series");
    assert_eq!(series.len(), 9, "eight and the rest");
    assert_eq!(series[8]["name"], "(other)");
    // a00 … a03: $1 + $2 + $3 + $4.
    assert_eq!(series[8]["values"], json!([10.0, 4.0]));
    assert_eq!(series[8]["texts"], json!(["$10.00", "$4.00"]));
    assert_eq!(
        v["points"][1],
        json!({"key": "2026-02-01", "tick": "Feb", "label": "Feb 2026", "day": "2026-02-01"})
    );
    assert_eq!(v["goalLine"], json!({"value": 50.0, "text": "goal $50.00"}));
    // The axis covers the stack ($78), not the largest series.
    let ticks = v["ticks"].as_array().expect("ticks");
    assert_eq!(ticks[0], json!({"value": 0.0, "text": "$0"}));
    assert!(ticks.last().unwrap()["value"].as_f64().unwrap() >= 78.0);
}

#[test]
fn colours_follow_the_colors_option() {
    let t = money(&[("a", &[100]), ("b", &[200])]);
    let v = one("Bar colors=\"3 out\"", &t, "2026-01-10");
    assert_eq!(
        v["series"][0]["color"],
        json!({"light": "#0088ff", "dark": "#f02bc9"})
    );
    assert_eq!(
        v["series"][1]["color"],
        json!({"light": "#9f1239", "dark": "#e44062"})
    );
}

#[test]
fn a_line_accumulates_and_needs_two_points() {
    let t = money(&[("savings", &[1000, -500, 2000])]);
    let v = one("Line cumulative area", &t, "2026-03-10");
    assert_eq!(v["kind"], "line");
    assert_eq!(v["area"], true);
    assert_eq!(v["series"][0]["values"], json!([10.0, 5.0, 25.0]));
    assert!(v.get("goalLine").is_none());
    assert_eq!(
        nothing("Line", &money(&[("savings", &[1000])]), "2026-01-10"),
        "A line needs two or more points, and there is only one."
    );
}

#[test]
fn goals_place_the_fill_the_marker_and_the_pace() {
    // December 10th: 10 of 31 days gone.
    let t = december(&[
        ("expenses:food", 500, 400),
        ("expenses:fun", 40, 100),
        ("expenses:gifts", 0, 0),
    ]);
    let v = one("ActualVsGoal better=down", &t, "2026-12-10");
    assert_eq!(v["kind"], "goal");
    assert_eq!(v["period"], "Dec 2026 · day 10 of 31");
    let rows = v["rows"].as_array().expect("rows");
    assert_eq!(rows[0]["words"], "$100.00 over");
    assert_eq!(rows[0]["tone"], "bad");
    assert_eq!(
        (&rows[0]["share"], &rows[0]["marker"]),
        (&json!(1.0), &json!(0.8))
    );
    assert_eq!(rows[0]["pace"], 0.2581);
    // $40 of $100 when $32.26 was due: ahead of pace, on a track to $125.
    assert_eq!(rows[1]["words"], "$7.74 ahead of pace");
    assert_eq!(rows[1]["tone"], "warn");
    assert_eq!(
        (&rows[1]["share"], &rows[1]["marker"]),
        (&json!(0.32), &json!(0.8))
    );
    // A zero goal, kept: no pace to show, nothing filled.
    assert_eq!(rows[2]["words"], "on plan");
    assert_eq!(
        (&rows[2]["share"], &rows[2]["marker"]),
        (&json!(0.0), &json!(0.0))
    );
    assert!(rows[2].get("pace").is_none());
}

#[test]
fn the_year_ends_and_the_pace_goes_with_it() {
    let t = december(&[("expenses:food", 300, 400)]);
    let before = one("ActualVsGoal", &t, "2026-12-31");
    assert_eq!(before["period"], "Dec 2026 · day 31 of 31");
    // The next day is in no column of this table: its last one, no pace.
    let after = one("ActualVsGoal", &t, "2027-01-01");
    assert_eq!(after["period"], "Dec 2026");
    assert!(after["rows"][0].get("pace").is_none());
}

#[test]
fn a_streak_survives_midnight() {
    let t = habit("2026-12-28", &[1, 0, 1, 1]);
    let today = one("Streak show=both", &t, "2026-12-31");
    let row = &today["rows"][0];
    assert_eq!((&row["count"], &row["unit"]), (&json!(2), &json!("days")));
    assert_eq!(row["best"], 2);
    assert_eq!(row["dots"], json!(["done", "missed", "done", "done"]));
    let tomorrow = one("Streak show=both", &t, "2027-01-01");
    let row = &tomorrow["rows"][0];
    assert_eq!(row["count"], 2, "not yet is not missed");
    assert_eq!(
        row["dots"],
        json!(["done", "missed", "done", "done", "notYet"])
    );
}

#[test]
fn a_streak_passes_over_rest_days() {
    let t = budgeted("2026-12-04", &[(1, 1), (0, 0), (0, 0), (1, 1), (0, 1)]);
    let v = one("Streak of=goal score", &t, "2026-12-08");
    let row = &v["rows"][0];
    assert_eq!(row["count"], 2);
    assert_eq!(
        row["dots"],
        json!(["done", "rest", "rest", "done", "notYet"])
    );
    let score = row["score"].as_f64().expect("a score");
    assert!(score > 0.0 && score < 1.0);
    assert!(row.get("best").is_none());
}

#[test]
fn a_streak_has_at_most_a_month_of_dots() {
    let t = habit("2026-01-01", &[1; 90]);
    let v = one("Streak", &t, "2026-03-31");
    assert_eq!(v["rows"][0]["count"], 90);
    assert_eq!(v["rows"][0]["dots"].as_array().unwrap().len(), 31);
}

#[test]
fn a_calendar_has_every_day_drawn_and_no_other() {
    let t = habit("2026-12-28", &[0, 1, 2, 4]);
    // 2026-12-31 is a Thursday.
    let v = one("Calendar weeks=2 goal=4", &t, "2026-12-31");
    assert_eq!(v["kind"], "calendar");
    assert_eq!(v["weekStart"], "monday");
    let drawn = v["days"].as_array().expect("days");
    assert_eq!(drawn.len(), 7 + 4);
    assert_eq!(drawn[0]["day"], "2026-12-21");
    let levels: Vec<u64> = drawn[7..]
        .iter()
        .map(|d| d["level"].as_u64().unwrap())
        .collect();
    assert_eq!(levels, [0, 1, 2, 4]);
    // Tomorrow, in another year: one more day.
    let v = one(
        "Calendar weeks=2 goal=4 week-start=sunday",
        &t,
        "2027-01-01",
    );
    assert_eq!(v["weekStart"], "sunday");
    let drawn = v["days"].as_array().expect("days");
    assert_eq!(drawn.last().unwrap()["day"], "2027-01-01");
    assert_eq!(
        nothing("Calendar", &money(&[("a", &[1])]), "2026-01-01"),
        "A calendar needs one number a day."
    );
}

#[test]
fn nothing_to_draw_says_so() {
    let empty = table(TableKind::Periodic, Vec::new(), Vec::new());
    for (text, words) in [
        ("Value", "No data"),
        ("ValueChange", "No data"),
        ("Average", "No data"),
        ("Top", "No rows"),
        ("Bar", "No data"),
        ("Line", "No data"),
        ("ActualVsGoal", "No goals"),
        ("Streak", "No data"),
        ("Calendar", "No data"),
    ] {
        assert_eq!(nothing(text, &empty, "2026-12-31"), words, "{text}");
    }
}

#[test]
fn a_block_shows_what_a_widget_can_draw_and_leaves_out_the_rest() {
    let t = money(&[("a", &[100, 200]), ("b", &[200, 100])]);
    let text = "Table\n\nBar\n\nPie\n\nValue";
    let kinds: Vec<Value> = shown(text, &t, "2026-02-10")
        .into_iter()
        .map(|f| f.expect("a figure")["kind"].clone())
        .collect();
    assert_eq!(kinds, [json!("bar"), json!("value")]);
    assert_eq!(figure::shown_as(&display(text)), Ok("bar"));
    assert_eq!(
        figure::shown_as(&display("Pie\n\nTable")),
        Err(("pie", "Pie charts can't be shown in a widget yet."))
    );
    // No display is a table.
    assert_eq!(
        figure::shown_as(&display("")),
        Err(("table", "Tables can't be shown in a widget yet."))
    );
}

#[test]
fn every_kind_is_either_drawn_or_explained() {
    for kind in KINDS {
        let word = figure::kind_word(kind.id);
        let found = figure::shown_as(&display(kind.name));
        match figure::why_not(kind.id) {
            Some(why) => {
                assert_eq!(found, Err((word, why)));
                assert!(why.ends_with('.'), "{why}");
            }
            None => assert_eq!(found, Ok(word)),
        }
    }
}

#[test]
fn a_figure_says_what_its_svg_says() {
    let t = money(&[("a", &[100, 200, -50]), ("b", &[200, 100, 75])]);
    for text in ["Value", "ValueChange", "Average", "Top", "Bar", "Line"] {
        let body = display(text);
        let ctx = at("2026-03-10");
        let rendered = render(body.displays.first(), &t, &ctx);
        let figure = figures(&body, &t, &ctx).remove(0).expect("a figure");
        assert_eq!(figure.alt, rendered.alt_text, "{text}");
        let svg = rendered.svg.expect("a chart");
        assert!(
            svg.contains(&format!(">{}</title>", figure.title)),
            "{text}"
        );
        if let figure::Shape::Bar(bar) = figure.shape {
            for label in bar.series.iter().flat_map(|s| &s.texts) {
                assert!(svg.contains(label.as_str()), "{label}");
            }
        }
    }
}
