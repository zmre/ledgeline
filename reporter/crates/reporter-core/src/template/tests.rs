use ledgeline_core::Dec;
use ledgeline_core::model::{AmountStyle, CommoditySide};

use super::*;
use crate::table::{Cell, Column, Mixed, Quantity, Row, Show, Styles, TableKind};

fn dollars(cents: i128) -> Cell {
    Cell::amount(Mixed::new([Quantity {
        commodity: "$".to_string(),
        value: Dec::new(cents, 2),
    }]))
}

fn row(name: &str, cents: &[i128], section: Option<usize>) -> Row {
    Row {
        name: name.to_string(),
        label: name.to_string(),
        depth: None,
        section,
        fields: Vec::new(),
        detail: None,
        cells: cents.iter().map(|&c| dollars(c)).collect(),
        total: None,
        average: None,
    }
}

fn table() -> DataTable {
    let mut styles = Styles::default();
    styles.learn(
        "$",
        &AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: 2,
        },
    );
    DataTable {
        kind: TableKind::Periodic,
        title: None,
        row_header: "Account".to_string(),
        fields: Vec::new(),
        columns: ["2026-10", "2026-11"]
            .iter()
            .map(|l| Column {
                label: (*l).to_string(),
                period: None,
                unsummed: false,
            })
            .collect(),
        rows: vec![
            row("expenses:food", &[10_000, 25_050], Some(0)),
            row("expenses:rent", &[90_000, 90_000], Some(1)),
            row("expenses:fun", &[1_000, 0], Some(0)),
        ],
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles,
        converted: None,
    }
}

fn opts(pairs: &[(&str, &str)]) -> Vec<DisplayOption> {
    pairs
        .iter()
        .map(|(k, v)| DisplayOption {
            key: (*k).to_string(),
            value: (*v).to_string(),
            line: 1,
        })
        .collect()
}

fn run(source: &str) -> Result<String, TemplateError> {
    run_in(ThemeMode::Snapshot, source)
}

fn run_in(theme: ThemeMode, source: &str) -> Result<String, TemplateError> {
    let t = table();
    let options = opts(&[("file", "blocks/t.html"), ("label", "Spend")]);
    let input = TemplateInput {
        table: &t,
        options: &options,
        theme,
        block_id: "lr-0000abcd",
    };
    render_template("blocks/t.html", source, &input)
}

fn body(html: &str) -> &str {
    html.strip_prefix("<div class=\"lr-template\">")
        .and_then(|h| h.strip_suffix("</div>"))
        .map_or(html, str::trim)
}

#[test]
fn paths_resolve_like_args_files() {
    let ok = |raw: &str, dir: &str| TemplatePath::resolve(raw, dir).map(|p| p.0);
    assert_eq!(
        ok("blocks/x.html", "reports").unwrap(),
        "reports/blocks/x.html"
    );
    assert_eq!(ok("../blocks/x.html", "reports").unwrap(), "blocks/x.html");
    assert_eq!(
        ok("/blocks/x.html", "reports/deep").unwrap(),
        "blocks/x.html"
    );
    for bad in [
        "../../etc/x.html",
        "/../x.html",
        "~/x.html",
        "C:\\x.html",
        "//server/x.html",
        "\\\\server\\x.html",
        "blocks/x.txt",
        "blocks/x.html/",
        ".html",
        "",
        "blocks/\u{7}.html",
        "..\\..\\x.html",
    ] {
        assert!(ok(bad, "reports").is_err(), "{bad:?}");
    }
}

#[test]
fn the_context_and_every_helper() {
    let html = run(concat!(
        "{{ options.label }} {{ block.id }} {{ table.kind }} {{ table.commodity }}|",
        "{{ rows | length }} {{ columns[1].label }}|",
        "{% for r in rows | top(n=2, attribute=\"total.value\") %}{{ r.label }}={{ r.total.value | format_amount }};{% endfor %}|",
        "{{ rows | sum(attribute=\"total.value\") | format_amount }}|",
        "{{ rows[0].series | avg }}|",
        "{% for r in rows | sort_by(attribute=\"label\") %}{{ r.label }},{% endfor %}|",
        "{% for r in rows | sort_by(attribute=\"total.value\", reverse=true) %}{{ r.label }},{% endfor %}|",
        "{% for g in rows | group_by(attribute=\"section\") %}{{ g.key }}:{{ g.items | length }},{% endfor %}|",
        "{{ 25 | percent(of=200) }} {{ 1 | percent(of=3, precision=1) }} {{ 1 | percent(of=0) }}|",
        "{{ none | format_amount }}|{{ 3.5 | format_amount(commodity=\"mi\") }}|",
        "{{ theme.chart[0] }} {{ theme.good }}|",
        "{{ rows[0].cells[1].text }} {{ rows[0].cells[1].amounts[0].quantity }}",
    ))
    .unwrap();
    let text = body(&html);
    let parts: Vec<&str> = text.split('|').collect();
    assert_eq!(parts[0], "Spend lr-0000abcd periodic $", "{text}");
    assert_eq!(parts[1], "3 2026-11");
    assert_eq!(parts[2], "expenses:rent=$1800.00;expenses:food=$350.50;");
    assert_eq!(parts[3], "$2160.50");
    assert_eq!(parts[4], "175.25");
    assert_eq!(parts[5], "expenses:food,expenses:fun,expenses:rent,");
    assert_eq!(parts[6], "expenses:rent,expenses:food,expenses:fun,");
    assert_eq!(parts[7], "0:2,1:1,");
    assert_eq!(parts[8], "13% 33.3% –");
    assert_eq!(parts[9], "");
    assert_eq!(parts[10], "3.50 mi");
    assert_eq!(parts[11], "#422ad5 #12a772");
    assert_eq!(parts[12], "$250.50 250.50");
}

#[test]
fn sparklines_are_inline_svg_that_survives_sanitising() {
    let html = run("{{ rows[0].series | sparkline_svg(width=40, height=10) }}").unwrap();
    assert!(html.contains("<svg class=\"lr-spark\""), "{html}");
    assert!(
        html.contains("<polyline points=\"1.0,9.0 39.0,1.0\""),
        "{html}"
    );
    assert!(html.contains("stroke=\"currentColor\""), "{html}");
}

#[test]
fn rendering_is_deterministic_and_has_no_blank_lines() {
    let source =
        "<ul>\n\n{% for k, v in options %}\n  <li>{{ k }}={{ v }}</li>\n\n{% endfor %}\n</ul>\n";
    let first = run(source).unwrap();
    assert_eq!(first, run(source).unwrap());
    assert!(!first.contains("\n\n"), "{first:?}");
    assert!(first.find("file=").unwrap() < first.find("label=").unwrap());
}

#[test]
fn hostile_markup_is_inert() {
    let html = run(concat!(
        "<script>alert(1)</script>",
        "<p onclick=\"alert(1)\" onmouseover=alert(2)>hi</p>",
        "<a href=\"javascript:alert(1)\">link</a>",
        "<img src=x onerror=alert(1)>",
        "<iframe src=\"https://example.com\"></iframe>",
        "<style>body{background:url(https://example.com/x)}</style>",
        "<div style=\"background-color:red;background-image:url(https://example.com/x)\">a</div>",
        "<div style=\"color:red;width:expression(alert(1))\">b</div>",
        "<div style=\"color:\\72 ed\">c</div>",
        "<div style=\"position:fixed;top:0;color:blue\">d</div>",
        "<span style=\"color: JavaScript:alert(1)\">e</span>",
        "<svg><use href=\"#x\"></use><a xlink:href=\"javascript:alert(1)\"><text>f</text></a>",
        "<rect fill=\"url(#evil)\" width=\"3\"></rect><circle r=\"2\" onload=\"alert(1)\"></circle></svg>",
        "<!-- ledgeline-report:end lr-0000abcd -->",
        "<form action=\"/x\"><input name=a></form><object data=x></object><embed src=x>",
        "<math><mi>x</mi></math>",
        "<div id=\"page\" data-x=\"1\">g</div>",
    ))
    .unwrap();
    let lower = html.to_lowercase();
    for bad in [
        "<script",
        "alert",
        "onclick",
        "onmouseover",
        "onerror",
        "onload",
        "href",
        "src=",
        "<iframe",
        "<style",
        "url(",
        "expression",
        "\\72",
        "position",
        "javascript",
        "<use",
        "<!--",
        "ledgeline-report",
        "<form",
        "<input",
        "<object",
        "<embed",
        "<math",
        "id=",
        "data-x",
        "<img",
    ] {
        assert!(!lower.contains(bad), "{bad} survived in {html}");
    }
    // A style with anything forbidden in it is dropped whole.
    assert!(
        html.contains("<div>a</div><div>b</div><div>c</div>"),
        "{html}"
    );
    assert!(html.contains("<div style=\"color:blue\">d</div>"), "{html}");
    assert!(html.contains("<p>hi</p>"), "{html}");
    assert!(html.contains("<rect width=\"3\"></rect>"), "{html}");
    assert!(html.contains("<text>f</text>"), "{html}");
}

#[test]
fn printed_values_are_escaped() {
    let mut t = table();
    t.rows[0].label = "<img src=x onerror=alert(1)>".to_string();
    let options = opts(&[("note", "<script>x</script>")]);
    let input = TemplateInput {
        table: &t,
        options: &options,
        theme: ThemeMode::Live,
        block_id: "lr-1",
    };
    let html = render_template(
        "t.html",
        "{{ rows[0].label }}{{ options.note }}{{ theme.chart[0] }}",
        &input,
    )
    .unwrap();
    assert!(
        html.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "{html}"
    );
    assert!(html.contains("&lt;script&gt;x&lt;/script&gt;"), "{html}");
    assert!(html.contains("var(--chart-1,#422ad5)"), "{html}");
    assert!(!html.contains("<img"), "{html}");
}

#[test]
fn includes_imports_and_extends_name_nothing() {
    for source in [
        "{% include \"../../etc/passwd\" %}",
        "{% include \"/etc/passwd\" %}",
        "{% include \"block.html\" %}",
        "{% extends \"../../etc/base.html\" %}",
        "{% import \"macros.html\" as m %}",
        "{{ get_env(name=\"HOME\") }}",
        "{{ read_file(path=\"/etc/passwd\") }}",
        "{{ now() }}",
        "{% for x in %}",
    ] {
        match run(source) {
            Err(TemplateError::Syntax { .. } | TemplateError::Render { .. }) => {}
            other => panic!("{source}: {other:?}"),
        }
    }
}

#[test]
fn output_loops_and_ranges_are_bounded() {
    let big = "{% for i in range(end=1000) %}{% for j in range(end=1000) %}xxxxxxxxxxxxxxxxxxxx{% endfor %}{% endfor %}";
    assert!(
        matches!(run(big), Err(TemplateError::TooLarge(_))),
        "{:?}",
        run(big).err()
    );
    let deep = "{% for a in rows %}{% for b in rows %}{% for c in rows %}.{% endfor %}{% endfor %}{% endfor %}";
    assert!(matches!(run(deep), Err(TemplateError::TooDeep(_))));
    let ok_deep = "{% for a in rows %}{% for b in rows %}.{% endfor %}{% endfor %}";
    assert_eq!(body(&run(ok_deep).unwrap()), ".".repeat(9));
    let range = run("{% for i in range(end=1001) %}{% endfor %}").unwrap_err();
    assert!(range.to_string().contains("at most 1000"), "{range}");
}

#[test]
fn a_loop_that_prints_nothing_cannot_run_away() {
    // Such a loop can't be interrupted (only writes are checked), so nesting
    // is what bounds it: three deep is refused before anything runs, and the
    // worst two-deep loop (10⁶ empty iterations) ends well inside the limit.
    let three = "{% for i in range(end=1000) %}{% for j in range(end=1000) %}{% for k in range(end=1000) %}{% endfor %}{% endfor %}{% endfor %}";
    assert!(matches!(run(three), Err(TemplateError::TooDeep(_))));
    let two =
        "{% for i in range(end=1000) %}{% for j in range(end=1000) %}{% endfor %}{% endfor %}";
    let started = Instant::now();
    assert!(run(two).is_ok());
    assert!(started.elapsed() < RENDER_TIME_LIMIT);
}

#[test]
fn a_detail_rows_amount_and_balance_are_not_added_up() {
    let mut t = table();
    t.kind = TableKind::Register;
    for r in &mut t.rows {
        r.detail = Some(crate::table::Detail {
            date: "2026-10-05".to_string(),
            description: "pay".to_string(),
            code: String::new(),
            transaction: 0,
        });
    }
    let input = TemplateInput {
        table: &t,
        options: &[],
        theme: ThemeMode::Snapshot,
        block_id: "lr-0000abcd",
    };
    let source = "{% for r in rows %}[{{ r.total.text }}]{% endfor %}";
    let html = render_template("blocks/t.html", source, &input);
    assert_eq!(html.as_deref().map(body), Ok("[$250.50][$900.00][$0.00]"));
    // A report's rows still do.
    assert_eq!(body(&run(source).unwrap()), "[$350.50][$1800.00][$10.00]");
}

#[test]
fn a_component_cannot_hide_loops() {
    // Its loops would nest inside the loops around each use, uncounted.
    let hidden = "{% component c() %}{% for a in range(end=3) %}x{% endfor %}{% endcomponent c %}{% for a in range(end=3) %}{% for b in range(end=3) %}{{<c/>}}{% endfor %}{% endfor %}";
    let error = run(hidden).unwrap_err();
    assert!(matches!(error, TemplateError::Component(_)), "{error}");
    assert!(run("{%- component c() %}x{% endcomponent c %}").is_err());
}

#[test]
fn a_loop_cannot_double_a_string_with_set_global() {
    let doubling = "{% set s = 'xxxxxxxx' %}{% for i in range(end=20) %}{%- set_global s = s ~ s -%}{% endfor %}{{ s | length }}";
    let error = run(doubling).unwrap_err();
    assert!(matches!(error, TemplateError::SetGlobal(_)), "{error}");
    let block = "{% set_global s %}x{% endset_global %}";
    assert!(matches!(run(block), Err(TemplateError::SetGlobal(_))));
    // `set` in a loop starts again on every pass, and what the message
    // offers for a running total works.
    let set = doubling.replace("set_global", "set");
    assert_eq!(body(&run(&set).unwrap()), "8");
    let total = "{% set all = rows | sum(attribute='total.value') %}{{ all | format_amount }}";
    assert_eq!(body(&run(total).unwrap()), "$2160.50");
}

#[test]
fn a_helper_stops_at_the_deadline() {
    // Each of the million passes reads the whole list again and prints
    // nothing, so only the helpers can stop it.
    let source = "{% for a in range(end=1000) %}{% for b in range(end=1000) %}{% set c = range(end=1000) | sum %}{% endfor %}{% endfor %}";
    let mut tera = tera::Tera::new();
    helpers::register(&mut tera, &table());
    tera.add_raw_template(TEMPLATE_NAME, source).unwrap();
    let result = run_bounded(tera, tera::Context::new(), Duration::from_millis(50));
    assert!(matches!(result, Err(Stop::TooSlow)));
    // The worker is gone, so the next template gets its turn at once.
    let asked = Instant::now();
    assert_eq!(
        run("ok").unwrap(),
        "<div class=\"lr-template\">\nok\n</div>"
    );
    assert!(asked.elapsed() < Duration::from_secs(1));
}

#[test]
fn loop_depth_reads_tags() {
    assert_eq!(
        loop_depth("{% for a in b %}{%- for c in d -%}{% endfor %}{% endfor %}"),
        2
    );
    assert_eq!(loop_depth("{% if x %}{% endif %}{{ for }}"), 0);
    assert_eq!(
        loop_depth("{% for a in b %}{% endfor %}{% for a in b %}{% endfor %}"),
        1
    );
}

// Security finding 6: a template keeps only `lr-` class names, so it can't
// use the page's or the app's own classes to cover the screen.
#[test]
fn only_lr_classes_survive_the_allowlist() {
    let html = sanitize_html(
        "<div class=\"fixed inset-0 z-50 lr-kpi\">a</div>\
         <p class=\"container mbr-grid\">b</p>\
         <span class=\"lr-  LR-x lr-big\">c</span>\
         <svg class=\"lr-spark\"></svg>",
    );
    assert!(html.contains("<div class=\"lr-kpi\">a</div>"), "{html}");
    assert!(html.contains("<p>b</p>"), "an empty class goes: {html}");
    assert!(html.contains("<span class=\"lr-big\">c</span>"), "{html}");
    assert!(html.contains("<svg class=\"lr-spark\">"), "{html}");
    for gone in ["fixed", "inset-0", "z-50", "container", "mbr-grid", "LR-x"] {
        assert!(!html.contains(gone), "{gone}: {html}");
    }
}

/// The `style` of the one `<p>` in `html`, or nothing when it lost it.
fn style_of(style: &str) -> String {
    let html = sanitize_html(&format!("<p style=\"{style}\">x</p>"));
    html.strip_prefix("<p style=\"")
        .and_then(|rest| rest.strip_suffix("\">x</p>"))
        .unwrap_or_default()
        .to_string()
}

// The sanitiser refuses `var()`, and the live theme's colours are all written
// with it.
#[test]
fn a_theme_colour_survives_the_allowlist() {
    for (style, kept) in [
        (
            "color: var(--chart-2, #16a773)",
            "color:var(--chart-2,#16a773)",
        ),
        ("color:var(--chart-2)", "color:var(--chart-2)"),
        (
            "color:var( --color-base-content , #18181BFF )",
            "color:var(--color-base-content,#18181BFF)",
        ),
        (
            "border:1px solid var(--a,#fff);fill:var(--b)",
            "border:1px solid var(--a,#fff);fill:var(--b)",
        ),
        (
            "color:var(--a,#fff)!important",
            "color:var(--a,#fff) ! important",
        ),
        ("width:calc(var(--a) * 2)", "width:calc(var(--a) * 2)"),
    ] {
        assert_eq!(style_of(style), kept, "{style}");
    }
    // Every colour a template is handed, faded ones included.
    let live = run_in(
        ThemeMode::Live,
        concat!(
            "{% for c in theme.chart %}<p style=\"color:{{ c }}\"></p>{% endfor %}",
            "<p style=\"color:{{ theme.ink }}\"></p><p style=\"color:{{ theme.muted }}\"></p>",
            "<p style=\"color:{{ theme.surface }}\"></p><p style=\"color:{{ theme.track }}\"></p>",
            "<p style=\"color:{{ theme.good }}\"></p><p style=\"color:{{ theme.warn }}\"></p>",
            "<p style=\"color:{{ theme.bad }}\"></p><p style=\"color:{{ theme.info }}\"></p>",
        ),
    )
    .unwrap();
    assert_eq!(live.matches("var(--").count(), 22, "{live}");
    assert_eq!(
        live.matches('(').count(),
        live.matches(')').count(),
        "{live}"
    );
    assert!(live.contains("color-mix(in srgb"), "{live}");
}

// The sanitiser knows `rgb()` and `hsl()` but not the older names for the same
// two functions, which most people write.
#[test]
fn a_colour_with_an_alpha_survives_the_allowlist() {
    for (style, kept) in [
        (
            "color:rgba(0,0,0,.5);font-weight:700",
            "color:rgb(0, 0, 0, 0.5);font-weight:700",
        ),
        (
            "color: hsla(120, 50%, 40%, .5); font-weight: 700",
            "color:hsl(120, 50%, 40%, 0.5);font-weight:700",
        ),
        (
            "color:RGBA(1 2 3 / 50%);fill:Hsla(1 2% 3% / 1)",
            "color:RGB(1 2 3 / 50%);fill:Hsl(1 2% 3% / 1)",
        ),
        (
            "border:1px solid rgba(0,0,0,.1);color:var(--a,#fff)",
            "border:1px solid rgb(0, 0, 0, 0.1);color:var(--a,#fff)",
        ),
        (
            "border:1px solid hsla(0,0%,0%,.1);background-color:rgba(var(--rgb),.5)",
            "border:1px solid hsl(0, 0%, 0%, 0.1);background-color:rgb(var(--rgb), 0.5)",
        ),
        (
            "background-color:hsla(0,0%,0%,1);background-color:rgba(1,2,3,1)",
            "background-color:hsl(0, 0%, 0%, 1);background-color:rgb(1, 2, 3, 1)",
        ),
        (
            "color:color-mix(in srgb,rgba(0,0,0,1) 50%,hsla(0,0%,0%,1))",
            "color:color-mix(in srgb, rgb(0, 0, 0, 1) 50%, hsl(0, 0%, 0%, 1))",
        ),
        (
            "color:/*'*/rgba(0,0,0,1);opacity:1",
            "color:rgb(0, 0, 0, 1);opacity:1",
        ),
    ] {
        assert_eq!(style_of(style), kept, "{style}");
    }
}

#[test]
fn only_the_name_of_a_colour_function_is_rewritten() {
    // In a string, whichever quotes it has and whatever comes before it.
    for style in [
        "text-overflow:'rgba(0)'",
        "text-overflow:/*'*/'hsla(0)'",
        "text-overflow:'/*' 'rgba(0)'",
    ] {
        let kept = style_of(style);
        assert!(kept.contains("a(0)"), "{style} became {kept}");
    }
    let html = sanitize_html("<p style='text-overflow:\"it&#39;s rgba(0)\"'>rgba(0) hsla(0)</p>");
    assert!(html.contains("s rgba(0)"), "{html}");
    assert!(html.ends_with(">rgba(0) hsla(0)</p>"), "{html}");
    // As the end of a longer name, or as a word: still not a colour.
    for style in [
        "color:xrgba(0,0,0,1)",
        "color:-rgba(0,0,0,1)",
        "color:_hsla(0,0%,0%,1)",
        "color:\u{e9}rgba(0,0,0,1)",
        "color:#rgba(0,0,0,1)",
        "color:rgba (0,0,0,1)",
        "color:rgbax(0,0,0,1)",
    ] {
        let kept = style_of(style);
        assert!(
            !kept.contains("rgb(") && !kept.contains("hsl("),
            "{style} became {kept}"
        );
    }
}

#[test]
fn a_variable_can_be_multiplied_and_divided() {
    for (style, kept) in [
        ("width:calc(var(--a)*2)", "width:calc(var(--a) * 2)"),
        ("width:calc(2*var(--a))", "width:calc(2 * var(--a))"),
        ("width:calc(100%/var(--n))", "width:calc(100% / var(--n))"),
        ("width:calc(var(--a)/2)", "width:calc(var(--a) / 2)"),
        (
            "width:calc(var(--a)*var(--b)/var(--c))",
            "width:calc(var(--a) * var(--b) / var(--c))",
        ),
        ("grid-column:1/var(--n)", "grid-column:1 / var(--n)"),
        // A comment beside one goes, and what is in a comment goes with it.
        (
            "color:/**/var(--a)/**/;opacity:1",
            "color:var(--a);opacity:1",
        ),
        ("color:red/*var(--a)*/;opacity:1", "color:red;opacity:1"),
        ("color:red/*var(--a);opacity:1", "color:red"),
        ("width:calc(1px/*var(--a)*/*2)", "width:calc(1px * 2)"),
    ] {
        assert_eq!(style_of(style), kept, "{style}");
    }
}

#[test]
fn a_variable_with_anything_else_in_it_is_removed() {
    for style in [
        "color:var(--a, url(https://example.com/x))",
        "color:var(--a, var(--b))",
        "color:var(--a, var(--b, #fff))",
        "color:var(--a, image-set('https://example.com/x'))",
        "color:var(--a, image(x))",
        "color:var(--a, red)",
        "color:var(--a, #ggg)",
        "color:var(--a, #12345)",
        "color:var(--a, #fff, #000)",
        "color:var(--a, #fff;background-color:red)",
        "color:var(--a b)",
        "color:var(--a_b)",
        "color:var(--)",
        "color:var(-a)",
        "color:var(a)",
        "color:var(--a",
        "color:var(--a/**/)",
        "color:attr(--a)",
        "color:foovar(--a)",
        "color:-var(--a)",
        "color:\u{e9}var(--a)",
        "color:VAR(--a)",
    ] {
        let kept = style_of(style);
        assert!(!kept.contains("--a"), "{style} kept {kept}");
        assert!(!kept.contains("example.com"), "{style} kept {kept}");
    }
    // Nor can a template give a variable a value of its own.
    for style in [
        "--chart-1:red",
        "--chart-1:url(https://example.com/x)",
        "--chart-1:var(--a)",
        "color:red;--chart-1:blue",
    ] {
        assert!(!style_of(style).contains("--"), "{style}");
    }
}

// The stand-in for a `var()` can't be told from the outside, and a name that
// looks like one, or like a `var()`, is only text.
#[test]
fn a_name_like_a_variable_is_shown_as_typed() {
    for name in [
        "var(--x)",
        "var(--x, #fff)",
        "lrvar",
        "lrvar0123456789abcdef0123456789abcdef--x_fff_",
        "lrvar--x__",
    ] {
        let html = sanitize_html(&format!(
            "<p title=\"{name}\" style=\"color:var(--y)\">{name}</p>"
        ));
        assert_eq!(
            html,
            format!("<p title=\"{name}\" style=\"color:var(--y)\">{name}</p>")
        );
    }
    // In a style too: it is the plain word it was.
    assert_eq!(style_of("color:lrvar--x__"), "color:lrvar--x__");
}

#[test]
fn deeply_nested_css_does_not_panic() {
    for (open, close) in [("(", ")"), ("calc(", ")"), ("[", "]"), ("{", "}")] {
        let deep = format!("color:{}1{}", open.repeat(20_000), close.repeat(20_000));
        let html = sanitize_html(&format!("<p style=\"{deep}\">shown</p>"));
        assert!(html.contains(">shown</p>"), "{open}");
    }
}
