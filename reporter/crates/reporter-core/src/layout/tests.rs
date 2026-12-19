use proptest::prelude::*;

use super::*;
use crate::report::Report;

fn names(layout: &GridLayout) -> Vec<String> {
    layout.area_names()
}

fn area(name: &str, row: usize, column: usize, rows: usize, columns: usize) -> Area {
    Area {
        name: name.into(),
        row,
        column,
        rows,
        columns,
    }
}

/// The 12 × 12 canvas the editor starts from: `1fr` columns, `auto` rows.
fn canvas(areas: Vec<Area>) -> GridLayout {
    GridLayout::new(vec![Track::FR; 12], vec![Track::Auto; 12], areas, None).unwrap()
}

fn some(names: &[&str]) -> Vec<Option<String>> {
    names
        .iter()
        .map(|n| (!n.is_empty()).then(|| (*n).to_string()))
        .collect()
}

// ---- parse ------------------------------------------------------------------

#[test]
fn parses_drawable_templates() {
    let layout = parse(r#""a b" "c c""#).unwrap();
    assert_eq!(layout.columns(), [Track::Auto, Track::Auto]);
    assert_eq!(layout.rows(), [Track::Auto, Track::Auto]);
    assert_eq!(names(&layout), ["a", "b", "c"]);
    assert_eq!(layout.areas()[2], area("c", 1, 0, 1, 2));

    let layout = parse("'a a .' 200px\n  'b c c' 1.5rem / 1fr 2fr 3rem").unwrap();
    assert_eq!(
        layout.columns(),
        [Track::FR, Track::Fr(Milli(2000)), Track::Rem(Milli(3000))]
    );
    assert_eq!(
        layout.rows(),
        [Track::Px(Milli(200_000)), Track::Rem(Milli(1500))]
    );
    assert_eq!(layout.areas()[0], area("a", 0, 0, 1, 2));
    assert_eq!(layout.cells()[0][2], None);

    // `...` is an empty cell too; names keep their case.
    let layout = parse(r#""Head Head" "... side" / 1fr 1fr"#).unwrap();
    assert_eq!(names(&layout), ["Head", "side"]);
}

#[test]
fn every_preset_is_drawable() {
    use crate::edit::create::Preset;
    for preset in Preset::ALL {
        if let Some(grid) = preset.grid_template() {
            let layout = parse(grid).unwrap_or_else(|e| panic!("{grid}: {e}"));
            // And reads back as itself (the presets are already compact).
            assert_eq!(to_template(&layout), grid, "{grid}");
        }
    }
}

#[test]
fn refuses_what_it_cannot_draw_with_a_reason() {
    let cases = [
        ("\"a b\" / repeat(2, 1fr)", "repeat()"),
        ("\"a b\" / minmax(10rem, 1fr) 1fr", "minmax()"),
        ("[top] \"a\" auto [bottom] / 1fr", "names grid lines"),
        ("\"a\" / fit-content(40ch)", "fit-content()"),
        ("\"a a\" \"a .\" / 1fr 1fr", "isn't one rectangle"),
        ("\"a b a\" / 1fr 1fr 1fr", "isn't one rectangle"),
        ("\"a b\" \"c\" / 1fr 1fr", "different numbers of cells"),
        ("\"a b\" / 1fr", "column sizes"),
        ("none", "no area strings"),
        ("auto 1fr / 1fr 1fr", "no area strings"),
        ("1fr \"a\" / 1fr", "before its area string"),
        ("\"a\" 50% / 1fr", "fr, auto, px and rem"),
        ("\"a\" / 0fr", "above zero"),
        ("\"a\" / min-content", "fr, auto, px and rem"),
        ("\"auto b\" / 1fr 1fr", "can't name an area"),
        ("\"a\" / 1fr / 1fr", "more than one"),
        ("\"a\" 1fr 2fr / 1fr", "two sizes"),
        ("\"a\"; background: red", "may not contain `;`"),
        ("\"a\" / url(x.png)", "not a grid function"),
        ("\"a\" } body { color: red", "braces"),
        ("\"a<b\"", "area string"),
        ("\"a b", "unbalanced quotes"),
        ("", "is empty"),
    ];
    for (template, reason) in cases {
        match parse(template) {
            Ok(layout) => panic!("{template:?} parsed as {layout:?}"),
            Err(Undrawable(why)) => assert!(why.contains(reason), "{template:?}: {why}"),
        }
    }
    let wide = format!(
        "\"{}\"",
        (0..13)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    assert!(parse(&wide).unwrap_err().0.contains("up to 12"));
}

#[test]
fn layouts_check_their_areas() {
    let tracks = || (vec![Track::FR; 3], vec![Track::Auto; 2]);
    let (c, r) = tracks();
    assert!(
        GridLayout::new(
            c,
            r,
            vec![area("a", 0, 0, 1, 2), area("b", 0, 1, 2, 1)],
            None
        )
        .unwrap_err()
        .0
        .contains("overlap")
    );
    let (c, r) = tracks();
    assert!(
        GridLayout::new(c, r, vec![area("a", 1, 2, 2, 1)], None)
            .unwrap_err()
            .0
            .contains("outside")
    );
    let (c, r) = tracks();
    assert!(
        GridLayout::new(
            c,
            r,
            vec![area("a", 0, 0, 1, 1), area("a", 1, 1, 1, 1)],
            None
        )
        .unwrap_err()
        .0
        .contains("two areas")
    );
    let (c, r) = tracks();
    assert!(GridLayout::new(c, r, vec![area("9x", 0, 0, 1, 1)], None).is_err());
    let (c, r) = tracks();
    assert!(GridLayout::new(c, r, vec![area("span", 0, 0, 1, 1)], None).is_err());
    assert!(GridLayout::new(vec![], vec![Track::Auto], vec![], None).is_err());
    assert!(GridLayout::new(vec![Track::FR; 13], vec![Track::Auto], vec![], None).is_err());
    // Areas come back in first-appearance order whatever order they came in.
    let (c, r) = tracks();
    let layout = GridLayout::new(
        c,
        r,
        vec![area("z", 1, 0, 1, 3), area("y", 0, 2, 1, 1)],
        None,
    )
    .unwrap();
    assert_eq!(names(&layout), ["y", "z"]);
}

#[test]
fn deserialising_checks_the_layout() {
    let ok: GridLayout = serde_json::from_str(
        r#"{"columns":["1fr","200px"],"rows":["auto"],"areas":[{"name":"a","row":0,"column":0,"rows":1,"columns":2}],"gap":"1rem 2rem"}"#,
    )
    .unwrap();
    assert_eq!(to_template(&ok), r#""a a" / 1fr 200px"#);
    assert_eq!(ok.gap().map(gap_text).as_deref(), Some("1rem 2rem"));
    let json = serde_json::to_value(&ok).unwrap();
    assert_eq!(json["columns"], serde_json::json!(["1fr", "200px"]));
    assert_eq!(json["gap"], "1rem 2rem");
    for bad in [
        r#"{"columns":["1fr"],"rows":["auto"],"areas":[{"name":"a","row":0,"column":0,"rows":1,"columns":2}]}"#,
        r#"{"columns":["calc(1px)"],"rows":["auto"],"areas":[]}"#,
        r#"{"columns":["1fr"],"rows":["auto"],"areas":[],"gap":"1rem; color: red"}"#,
        r#"{"columns":["1fr"],"rows":["auto"],"areas":[],"extra":1}"#,
    ] {
        assert!(serde_json::from_str::<GridLayout>(bad).is_err(), "{bad}");
    }
}

#[test]
fn numbers_and_gaps() {
    assert_eq!(Milli::parse("1.5"), Some(Milli(1500)));
    assert_eq!(Milli::parse(".25"), Some(Milli(250)));
    assert_eq!(Milli::parse("1."), None);
    assert_eq!(Milli::parse("1.2345"), None);
    assert_eq!(Milli::parse("-1"), None);
    assert_eq!(Milli::parse("1e3"), None);
    assert_eq!(Milli::parse("9999999"), None);
    assert_eq!(Milli(1500).to_string(), "1.5");
    assert_eq!(Milli(1250).to_string(), "1.25");
    assert_eq!(Milli(3000).to_string(), "3");
    assert_eq!(gap_text(&parse_gap("1rem").unwrap()), "1rem");
    assert_eq!(gap_text(&parse_gap(" 1rem  1rem ").unwrap()), "1rem");
    assert_eq!(gap_text(&parse_gap("0 12px").unwrap()), "0 12px");
    assert_eq!(gap_text(&parse_gap("2%").unwrap()), "2%");
    for bad in ["", "1rem 2rem 3rem", "calc(1rem)", "\"a\"", "1rem;", "big"] {
        assert!(parse_gap(bad).is_err(), "{bad:?}");
    }
}

// ---- to_template --------------------------------------------------------------

#[test]
fn twelve_columns_drawn_three_six_three_become_one_two_one() {
    let layout = canvas(vec![
        area("left", 0, 0, 1, 3),
        area("main", 0, 3, 1, 6),
        area("right", 0, 9, 1, 3),
    ]);
    assert_eq!(to_template(&layout), r#""left main right" / 1fr 2fr 1fr"#);
}

#[test]
fn a_kpi_row_over_two_charts_compacts_to_the_preset() {
    let layout = canvas(vec![
        area("k1", 0, 0, 1, 4),
        area("k2", 0, 4, 1, 4),
        area("k3", 0, 8, 1, 4),
        area("main", 1, 0, 11, 8),
        area("side", 1, 8, 11, 4),
    ]);
    assert_eq!(
        to_template(&layout),
        r#""k1 k2 k3" "main main side" / 1fr 1fr 1fr"#
    );
}

#[test]
fn merges_only_what_every_row_agrees_on_and_same_kinds() {
    // Columns 0–1 agree in row 0 but not row 1: no merge.
    let layout = GridLayout::new(
        vec![Track::FR; 2],
        vec![Track::Auto; 2],
        vec![
            area("a", 0, 0, 1, 2),
            area("b", 1, 0, 1, 1),
            area("c", 1, 1, 1, 1),
        ],
        None,
    )
    .unwrap();
    assert_eq!(to_template(&layout), r#""a a" "b c" / 1fr 1fr"#);
    // Different kinds don't merge; same fixed units add up.
    let layout = GridLayout::new(
        vec![
            Track::FR,
            Track::Px(Milli(100_000)),
            Track::Px(Milli(50_000)),
        ],
        vec![Track::Rem(Milli(2000)), Track::Rem(Milli(3000))],
        vec![area("a", 0, 0, 2, 3)],
        None,
    )
    .unwrap();
    assert_eq!(to_template(&layout), r#""a a" 5rem / 1fr 150px"#);
}

#[test]
fn empty_auto_tracks_go_and_sized_ones_stay() {
    // Only the top row drawn: the empty auto rows go.
    let layout = canvas(vec![area("a", 0, 0, 1, 6), area("b", 0, 6, 1, 6)]);
    assert_eq!(to_template(&layout), r#""a b" / 1fr 1fr"#);
    // An empty `1fr` column stays (it takes space); an empty sized row too.
    let layout = GridLayout::new(
        vec![Track::FR, Track::Fr(Milli(2000))],
        vec![Track::Auto, Track::Px(Milli(10_000))],
        vec![area("a", 0, 0, 1, 1)],
        None,
    )
    .unwrap();
    assert_eq!(to_template(&layout), r#""a ." ". ." 10px / 1fr 2fr"#);
    // Nothing drawn: one empty row is left, its columns merged.
    assert_eq!(to_template(&canvas(vec![])), r#""." / 1fr"#);
}

#[test]
fn fr_reduction_keeps_the_shares() {
    let reduce = |cols: Vec<Track>| {
        let n = cols.len();
        let areas = (0..n).map(|c| area(&format!("a{c}"), 0, c, 1, 1)).collect();
        to_template(&GridLayout::new(cols, vec![Track::Auto], areas, None).unwrap())
    };
    assert!(reduce(vec![Track::Fr(Milli(1500)), Track::Fr(Milli(3000))]).ends_with("/ 1fr 2fr"));
    assert!(reduce(vec![Track::Fr(Milli(2000)), Track::Fr(Milli(2000))]).ends_with("/ 1fr 1fr"));
    // Under 1 in total: CSS gives them only that share, so they stay.
    assert!(reduce(vec![Track::Fr(Milli(250)), Track::Fr(Milli(500))]).ends_with("/ 0.25fr 0.5fr"));
    // A reduction to big whole numbers isn't shorter: it stays.
    assert!(
        reduce(vec![Track::Fr(Milli(1001)), Track::Fr(Milli(2000))]).ends_with("/ 1.001fr 2fr")
    );
    // fr and fixed sizes together: only the frs reduce.
    assert!(
        reduce(vec![
            Track::Fr(Milli(4000)),
            Track::Px(Milli(80_000)),
            Track::Fr(Milli(2000))
        ])
        .ends_with("/ 2fr 80px 1fr")
    );
}

// ---- assignment -------------------------------------------------------------------

fn owned(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn first_appearance_order_needs_no_attributes() {
    let areas = owned(&["a", "b", "c"]);
    assert_eq!(
        explicit_areas(&areas, &some(&["a", "b", "c"])).unwrap(),
        some(&["", "", ""])
    );
    // Extra sections after the names run out are placed automatically.
    assert_eq!(
        explicit_areas(&areas, &some(&["a", "b", "c", ""])).unwrap(),
        some(&["", "", "", ""])
    );
}

#[test]
fn only_out_of_order_sections_get_an_area() {
    let areas = owned(&["a", "b", "c"]);
    // c, a, b: the run a, b stays implicit; c is named.
    assert_eq!(
        explicit_areas(&areas, &some(&["c", "a", "b"])).unwrap(),
        some(&["c", "", ""])
    );
    // A swap needs one attribute.
    let got = explicit_areas(&areas, &some(&["b", "a", "c"])).unwrap();
    assert_eq!(got.iter().flatten().count(), 1);
    assert_eq!(mbr_areas(&areas, &got), some(&["b", "a", "c"]));
}

#[test]
fn empty_areas_and_unplaced_sections() {
    let areas = owned(&["a", "b", "c"]);
    // Nobody wants `a`: every later implicit section would take it.
    let wanted = some(&["b", "c"]);
    let got = explicit_areas(&areas, &wanted).unwrap();
    assert_eq!(got, some(&["b", "c"]));
    assert_eq!(mbr_areas(&areas, &got), wanted);
    // Nobody wants `c`: the a, b run stays implicit (it comes before `c`).
    let wanted = some(&["a", "b", ""]);
    let got = explicit_areas(&areas, &wanted).unwrap();
    assert_eq!(got, some(&["", "", AUTO]));
    assert_eq!(mbr_areas(&areas, &got), wanted);
    // A section placed automatically in the middle, all names used.
    let wanted = some(&["a", "", "b", "c"]);
    let got = explicit_areas(&areas, &wanted).unwrap();
    assert_eq!(got, some(&["", AUTO, "", ""]));
    assert_eq!(mbr_areas(&areas, &got), wanted);
}

#[test]
fn assignment_refuses_unknown_or_shared_areas() {
    let areas = owned(&["a", "b"]);
    assert!(explicit_areas(&areas, &some(&["x"])).is_err());
    assert!(explicit_areas(&areas, &some(&["a", "a"])).is_err());
}

/// The fewest attributes by trying every set of explicit sections.
fn brute_minimum(areas: &[String], wanted: &[Option<String>]) -> usize {
    let n = wanted.len();
    (0u32..(1 << n))
        .filter_map(|mask| {
            let explicit: Vec<Option<String>> = (0..n)
                .map(|i| {
                    (mask & (1 << i) != 0)
                        .then(|| wanted[i].clone().unwrap_or_else(|| AUTO.to_string()))
                })
                .collect();
            (mbr_areas(areas, &explicit) == wanted).then(|| mask.count_ones() as usize)
        })
        .min()
        .unwrap_or(usize::MAX)
}

fn assignment_case() -> impl Strategy<Value = (Vec<String>, Vec<Option<String>>)> {
    (1usize..6, 0usize..7).prop_flat_map(|(area_count, section_count)| {
        let areas: Vec<String> = (0..area_count).map(|i| format!("a{i}")).collect();
        let choices = proptest::collection::vec(proptest::option::of(0..area_count), section_count);
        (Just(areas), choices).prop_map(|(areas, picks)| {
            let mut used = std::collections::BTreeSet::new();
            let wanted = picks
                .into_iter()
                .map(|p| p.filter(|p| used.insert(*p)).map(|p| areas[p].clone()))
                .collect();
            (areas, wanted)
        })
    })
}

proptest! {
    #[test]
    fn explicit_areas_are_right_and_fewest((areas, wanted) in assignment_case()) {
        let got = explicit_areas(&areas, &wanted).unwrap();
        prop_assert_eq!(mbr_areas(&areas, &got), wanted.clone());
        prop_assert_eq!(got.iter().flatten().count(), brute_minimum(&areas, &wanted));
    }
}

// ---- round trip ------------------------------------------------------------------

fn track() -> impl Strategy<Value = Track> {
    prop_oneof![
        (1u32..=6).prop_map(|n| Track::Fr(Milli(n * 500))),
        Just(Track::Auto),
        (1u32..=40).prop_map(|n| Track::Px(Milli(n * 10_000))),
        (1u32..=12).prop_map(|n| Track::Rem(Milli(n * 250))),
    ]
}

/// Random rectangles laid down in order, each kept only where it fits.
fn layout() -> impl Strategy<Value = GridLayout> {
    (1usize..=MAX_TRACKS, 1usize..=MAX_TRACKS).prop_flat_map(|(c, r)| {
        let rects = proptest::collection::vec((0..r, 0..c, 1..=r, 1..=c), 0..10);
        (
            proptest::collection::vec(track(), c),
            proptest::collection::vec(track(), r),
            rects,
            proptest::option::of((0u32..4, 0u32..4)),
        )
            .prop_map(move |(columns, rows, rects, gap)| {
                let mut areas: Vec<Area> = Vec::new();
                for (i, (row, column, h, w)) in rects.into_iter().enumerate() {
                    let candidate = area(
                        &format!("x{i}"),
                        row,
                        column,
                        h.min(r - row),
                        w.min(c - column),
                    );
                    if areas.iter().all(|a| !a.overlaps(&candidate)) {
                        areas.push(candidate);
                    }
                }
                let gap = gap.map(|(a, b)| Gap {
                    row: Length::Rem(Milli(a * 500)),
                    column: if b == 0 {
                        Length::Zero
                    } else {
                        Length::Px(Milli(b * 4000))
                    },
                });
                GridLayout::new(columns, rows, areas, gap).unwrap()
            })
    })
}

proptest! {
    #[test]
    fn templates_round_trip(layout in layout()) {
        let template = to_template(&layout);
        prop_assert!(check_md1("grid-template", &template, true).is_ok(), "{}", template);
        let back = parse(&template).unwrap();
        // The same areas in the same order, and the template is a fixed point.
        prop_assert_eq!(names(&back), names(&layout));
        prop_assert_eq!(to_template(&back), template.clone());
        // MBR hands the same names out in the same order.
        prop_assert_eq!(template_areas(&template), names(&layout));
        if let Some(gap) = layout.gap() {
            let text = gap_text(gap);
            prop_assert!(check_md1("grid-gap", &text, false).is_ok());
            prop_assert_eq!(parse_gap(&text).unwrap(), *gap);
        }
    }

    #[test]
    fn uncompressible_layouts_come_back_exactly(layout in layout(), sizes in proptest::collection::vec(1u32..50, 24)) {
        // Neighbouring tracks alternate px and rem, so nothing merges, and
        // none is `auto` or `fr`: the compaction has nothing to do.
        let fixed = |count: usize, offset: usize| -> Vec<Track> {
            (0..count)
                .map(|i| {
                    let n = Milli(sizes[offset + i] * 1000);
                    if i % 2 == 0 { Track::Px(n) } else { Track::Rem(n) }
                })
                .collect()
        };
        let layout = GridLayout::new(
            fixed(layout.columns().len(), 0),
            fixed(layout.rows().len(), 12),
            layout.areas().to_vec(),
            None,
        )
        .unwrap();
        prop_assert_eq!(parse(&to_template(&layout)).unwrap(), layout);
    }
}

// ---- reading and writing reports ---------------------------------------------------

const DASH: &str = "---\ntype: report\ntitle: Dash\ngrid-template: '\"a b\" / 1fr 1fr'\n---\n\n# Spending\n\n```ledgeline-report\nbal expenses\n\nValue\n  title=Spent\n```\n\n---\n\n```ledgeline-report\nbal income\n\nBar\n  title=Income\n```\n\n---\n\nSome notes here.\n";

#[test]
fn reads_sections_titles_and_areas() {
    let read = read_layout(DASH);
    assert_eq!(read.template.as_deref(), Some(r#""a b" / 1fr 1fr"#));
    assert!(read.layout.is_some());
    assert_eq!(read.undrawable, None);
    let titles: Vec<(&str, TitleSource)> = read
        .sections
        .iter()
        .map(|s| (s.title.as_str(), s.source))
        .collect();
    assert_eq!(
        titles,
        [
            ("Spending", TitleSource::Heading),
            ("Income", TitleSource::BlockTitle),
            ("Some notes here.", TitleSource::Text),
        ]
    );
    let areas: Vec<Option<&str>> = read.sections.iter().map(|s| s.area.as_deref()).collect();
    assert_eq!(areas, [Some("a"), Some("b"), None]);

    let undrawable = DASH.replace("/ 1fr 1fr", "/ repeat(2, 1fr)");
    let read = read_layout(&undrawable);
    assert!(read.layout.is_none());
    assert!(read.undrawable.unwrap().contains("repeat()"));
    // MBR still lays it out, so the sections still have their areas.
    assert_eq!(read.sections[1].area.as_deref(), Some("b"));

    // No template: no layout, no reason, no areas.
    let read = read_layout("---\ntype: report\n---\n\nText\n");
    assert_eq!(
        (read.template, read.layout, read.undrawable),
        (None, None, None)
    );
    assert_eq!(read.sections[0].area, None);
}

#[test]
fn a_command_titles_a_section_without_heading_or_title() {
    let text = "---\ngrid-template: '\"a\"'\ngrid-gap: 1rem\n---\n\n```ledgeline-report\nbal assets -M\n```\n";
    let read = read_layout(text);
    assert_eq!(read.sections[0].title, "bal assets -M");
    assert_eq!(read.sections[0].source, TitleSource::Command);
    assert_eq!(read.gap.as_deref(), Some("1rem"));
    assert_eq!(
        read.layout.unwrap().gap().map(gap_text).as_deref(),
        Some("1rem")
    );
}

fn two_by_two(gap: Option<Gap>) -> GridLayout {
    GridLayout::new(
        vec![Track::FR, Track::Fr(Milli(2000))],
        vec![Track::Auto; 2],
        vec![
            area("top", 0, 0, 1, 2),
            area("left", 1, 0, 1, 1),
            area("right", 1, 1, 1, 1),
        ],
        gap,
    )
    .unwrap()
}

#[test]
fn writes_the_compact_template_and_only_the_attributes_needed() {
    let edited = apply_layout(DASH, &two_by_two(None), &some(&["top", "left", "right"])).unwrap();
    assert_eq!(
        edited.text,
        DASH.replace(
            r#"'"a b" / 1fr 1fr'"#,
            "|\n  \"top top\"\n  \"left right\"\n  / 1fr 2fr"
        )
    );
    // Out of order: the first section goes in `right`; only it is named.
    let edited = apply_layout(DASH, &two_by_two(None), &some(&["right", "top", "left"])).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections[0].attrs.as_deref(), Some("{area=right}"));
    assert_eq!(report.sections[1].attrs, None);
    assert_eq!(report.sections[2].attrs, None);
    assert!(
        edited
            .text
            .contains("---\n\n--- {area=right}\n\n# Spending"),
        "{}",
        edited.text
    );
    // And back: the attribute goes again, the text is as it was.
    let back = apply_layout(
        &edited.text,
        &two_by_two(None),
        &some(&["top", "left", "right"]),
    )
    .unwrap();
    assert_eq!(
        back.text,
        DASH.replace(
            r#"'"a b" / 1fr 1fr'"#,
            "|\n  \"top top\"\n  \"left right\"\n  / 1fr 2fr"
        )
    );
}

#[test]
fn a_template_of_several_rows_is_written_a_row_per_line() {
    let text =
        "---\ntype: report\ngrid-template: '\"a\"'\n---\n\nOne\n\n---\n\nTwo\n\n---\n\nThree\n";
    let layout = parse(r#""aa bb cc" "d d d" / 1fr 1fr 1fr"#).unwrap();
    let edited = apply_layout(text, &layout, &some(&["aa", "bb", "cc"])).unwrap();
    assert!(
        edited
            .text
            .contains("grid-template: |\n  \"aa bb cc\"\n  \"d d d\"\n  / 1fr 1fr 1fr\n---\n"),
        "{}",
        edited.text
    );
    // Written again unchanged, and the raw editor writes the same block.
    let again = apply_layout(&edited.text, &layout, &some(&["aa", "bb", "cc"])).unwrap();
    assert_eq!(again.text, edited.text);
    let raw = apply_raw(text, "\"aa bb cc\" \"d d d\" / 1fr 1fr 1fr", None).unwrap();
    assert!(
        raw.text.contains("grid-template: |\n  \"aa bb cc\"\n"),
        "{}",
        raw.text
    );
    // CRLF files keep CRLF inside the block.
    let crlf = apply_layout(
        &text.replace('\n', "\r\n"),
        &layout,
        &some(&["aa", "bb", "cc"]),
    )
    .unwrap();
    assert!(
        crlf.text.contains("grid-template: |\r\n  \"aa bb cc\"\r\n"),
        "{}",
        crlf.text
    );
}

#[test]
fn template_lines_keep_line_names_with_their_row() {
    assert_eq!(
        apply::template_lines(r#"[top] "a b" 1fr [mid] "c d" / repeat(2, 1fr)"#),
        [r#"[top] "a b" 1fr [mid]"#, r#""c d""#, "/ repeat(2, 1fr)"]
    );
    assert_eq!(apply::template_lines(r#""a b""#), [r#""a b""#]);
}

#[test]
fn other_attributes_stay_and_spare_area_attributes_go() {
    let text = "---\ngrid-template: '\"a b\"'\n---\n\nOne\n\n--- {.wide area=b style=\"color: red\"}\n\nTwo\n\n--- {area=zzz}\n\nThree\n";
    let layout = parse(r#""a b c""#).unwrap();
    let edited = apply_layout(text, &layout, &some(&["a", "b", "c"])).unwrap();
    assert!(
        edited.text.contains("\n--- {.wide style=\"color: red\"}\n"),
        "{}",
        edited.text
    );
    assert!(edited.text.contains("\n---\n\nThree"), "{}", edited.text);
    assert!(
        edited
            .text
            .contains("grid-template: '\"a b c\" / auto auto auto'"),
        "{}",
        edited.text
    );
}

#[test]
fn an_equivalent_template_stays_as_written_and_writing_twice_changes_nothing() {
    let text = DASH.replace(r#"'"a b" / 1fr 1fr'"#, "'\"a b\"   /  2fr 2fr'");
    let layout = parse(r#""a b" / 1fr 1fr"#).unwrap();
    let edited = apply_layout(&text, &layout, &some(&["a", "b", ""])).unwrap();
    assert_eq!(edited.text, text);
    let once = apply_layout(DASH, &two_by_two(None), &some(&["left", "", "top"])).unwrap();
    let twice = apply_layout(&once.text, &two_by_two(None), &some(&["left", "", "top"])).unwrap();
    assert_eq!(once.text, twice.text);
    let report = Report::parse(&once.text);
    let explicit: Vec<Option<String>> = report.sections.iter().map(apply::section_area).collect();
    assert_eq!(
        mbr_areas(&owned(&["top", "left", "right"]), &explicit),
        some(&["left", "", "top"])
    );
}

#[test]
fn the_gap_is_set_kept_and_removed() {
    let gap = parse_gap("1rem").unwrap();
    let with = apply_layout(
        DASH,
        &two_by_two(Some(gap)),
        &some(&["top", "left", "right"]),
    )
    .unwrap();
    assert!(with.text.contains("grid-gap: 1rem\n"));
    // An equal gap written differently stays.
    let spaced = with.text.replace("grid-gap: 1rem", "grid-gap: 1rem 1rem");
    let again = apply_layout(
        &spaced,
        &two_by_two(Some(gap)),
        &some(&["top", "left", "right"]),
    )
    .unwrap();
    assert_eq!(again.text, spaced);
    let without = apply_layout(
        &with.text,
        &two_by_two(None),
        &some(&["top", "left", "right"]),
    )
    .unwrap();
    assert!(!without.text.contains("grid-gap"));
}

#[test]
fn crlf_and_no_frontmatter() {
    let crlf = DASH.replace('\n', "\r\n");
    let edited = apply_layout(&crlf, &two_by_two(None), &some(&["right", "top", "left"])).unwrap();
    assert!(
        !edited.text.replace("\r\n", "").contains('\n'),
        "{:?}",
        edited.text
    );
    let plain = "One\n\n---\n\nTwo\n";
    let layout = parse(r#""x y""#).unwrap();
    let edited = apply_layout(plain, &layout, &some(&["y", "x"])).unwrap();
    assert!(
        edited
            .text
            .starts_with("---\ngrid-template: '\"x y\" / auto auto'\n---\n"),
        "{}",
        edited.text
    );
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections.len(), 2);
}

#[test]
fn a_rule_without_blank_lines_gets_them() {
    let text = "---\ngrid-template: '\"a b\"'\n---\n\nOne\n***\nTwo\n";
    assert_eq!(Report::parse(text).sections.len(), 2);
    let layout = parse(r#""a b""#).unwrap();
    let edited = apply_layout(text, &layout, &some(&["b", "a"])).unwrap();
    let report = Report::parse(&edited.text);
    assert_eq!(report.sections.len(), 2);
    let explicit: Vec<Option<String>> = report.sections.iter().map(apply::section_area).collect();
    assert_eq!(mbr_areas(&owned(&["a", "b"]), &explicit), some(&["b", "a"]));
}

#[test]
fn refuses_a_stale_section_count() {
    let error = apply_layout(DASH, &two_by_two(None), &some(&["top"])).unwrap_err();
    assert!(error.to_string().contains("3 sections"), "{error}");
}

#[test]
fn raw_templates_are_held_to_md1() {
    let edited = apply_raw(DASH, "\"a b\" / repeat(2, 1fr)", Some("1rem")).unwrap();
    assert!(
        edited
            .text
            .contains("grid-template: '\"a b\" / repeat(2, 1fr)'\n")
    );
    assert!(edited.text.contains("grid-gap: 1rem\n"));
    let removed = apply_raw(&edited.text, "\"a b\" / repeat(2, 1fr)", None).unwrap();
    assert!(!removed.text.contains("grid-gap"));
    assert!(apply_raw(DASH, "\"a\"; color: red", None).is_err());
    assert!(apply_raw(DASH, "url(x)", None).is_err());
    assert!(apply_raw(DASH, "\"a\"", Some("\"x\"")).is_err());
}

/// A report of `n` sections, some with attributes of their own.
fn report_text(sections: &[(bool, Option<&'static str>)]) -> String {
    let mut out = String::from("---\ntype: report\n---\n");
    for (i, (heading, attrs)) in sections.iter().enumerate() {
        if i == 0 {
            if let Some(a) = attrs {
                out.push_str(&format!("--- {a}\n"));
            }
        } else {
            out.push_str(&match attrs {
                Some(a) => format!("\n--- {a}\n"),
                None => "\n---\n".to_string(),
            });
        }
        if *heading {
            out.push_str(&format!("\n## Part {i}\n"));
        }
        out.push_str(&format!("\n```ledgeline-report\nbal acct{i}\n```\n"));
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn writing_any_layout_puts_every_section_where_asked(
        layout in layout(),
        sections in proptest::collection::vec(
            (any::<bool>(), proptest::option::of(prop_oneof![Just("{.wide}"), Just("{area=x0}"), Just("{area=nope .c}")])),
            1..6,
        ),
        picks in proptest::collection::vec(proptest::option::of(0usize..10), 6),
    ) {
        let text = report_text(&sections);
        let names = layout.area_names();
        let mut used = std::collections::BTreeSet::new();
        let wanted: Vec<Option<String>> = (0..sections.len())
            .map(|i| picks[i].and_then(|p| names.get(p).cloned()).filter(|n| used.insert(n.clone())))
            .collect();
        let edited = apply_layout(&text, &layout, &wanted).unwrap();
        let read = read_layout(&edited.text);
        let got: Vec<Option<String>> = read.sections.iter().map(|s| s.area.clone()).collect();
        prop_assert_eq!(got, wanted.clone());
        prop_assert_eq!(read.layout.map(|l| to_template(&l)), Some(to_template(&layout)));
        // Writing it again changes nothing.
        let again = apply_layout(&edited.text, &layout, &wanted).unwrap();
        prop_assert_eq!(again.text, edited.text);
    }
}
