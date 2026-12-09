//! The renderer gallery for visual review (plan 57 phase 2): every display
//! type with representative options, run through hledger over the invented
//! books in `tests/fixtures/books`, written to `target/reporter-gallery/`:
//!
//! - `NN-name.svg`: the snapshot SVG (built-in colours, light and dark);
//! - `index.html`: every chart three ways: the live SVG inlined inside a
//!   box carrying Ledgeline's default-light theme variables, the same inside
//!   default-dark, and the snapshot as an `<img>` (which follows the OS
//!   colour scheme).
//!
//! Runs when `LEDGELINE_HLEDGER` names an hledger (like the CLI tests);
//! every SVG is also checked for well-formedness and for no script, `url(`
//! or event attribute.

use std::fmt::Write as _;
use std::path::PathBuf;

use ledgeline_core::vault::VaultPath;
use reporter_core::grammar::NoArgsFiles;
use reporter_core::render::{RenderContext, ThemeMode, render_block};
use reporter_core::{BlockBody, Engine, HledgerEngine, ReportRoot};

/// Today, for streaks, pace and calendars: the fixtures end on 2026-12-06.
const TODAY: &str = "2026-12-07";

/// (file name, what it shows, source, display block).
const ITEMS: &[(&str, &str, &str, &str)] = &[
    (
        "value-goal",
        "Value toward a goal (November's miles)",
        "bal fitness:run -M -b 2026-09 -e 2026-12",
        "Value goal=40",
    ),
    (
        "value-over",
        "Value with better=down, over its goal",
        "bal expenses:food -M -b 2026-09 -e 2026-12",
        "Value goal=400 better=down",
    ),
    (
        "value-total",
        "Value of=total with a title",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "Value of=total title=\"Household, March to August\"",
    ),
    (
        "change-weight",
        "ValueChange of a weekly level, better=down",
        "bal health:weight -W -H -b 2026-06-01 -e 2026-12-01",
        "ValueChange better=down",
    ),
    (
        "change-pct",
        "ValueChange show=pct, better=down",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "ValueChange show=pct better=down",
    ),
    (
        "average",
        "Average per month, lowest to highest",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "Average",
    ),
    (
        "average-p10p90",
        "Average range=p10p90 (stretch days per week)",
        "bal routine:stretch -W --count -b 2026-06-01 -e 2026-11-30",
        "Average range=p10p90",
    ),
    (
        "top",
        "Top count=4 others=yes (a very long account name)",
        "bal expenses:household -b 2026-03 -e 2026-09",
        "Top count=4 others=yes",
    ),
    (
        "bar-goal",
        "Bar, one series, goal-line",
        "bal fitness:run -M -b 2026-09 -e 2026-12",
        "Bar goal-line=40",
    ),
    (
        "bar-grouped",
        "Bar, three series grouped",
        "bal expenses:household:groceries expenses:household:dining expenses:household:utilities -M -b 2026-03 -e 2026-09",
        "Bar",
    ),
    (
        "bar-stacked",
        "Bar stacked, six series",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "Bar stacked",
    ),
    (
        "bar-horizontal",
        "Bar horizontal stacked, legend right",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "Bar horizontal stacked legend=right",
    ),
    (
        "bar-negative",
        "Bar with negative values (income is negative in hledger)",
        "bal income expenses -M -b 2026-09 -e 2026-12",
        "Bar labels=yes",
    ),
    (
        "bar-multi-commodity",
        "Bar over two commodities: a warning names the other",
        "bal fitness health:weight -M -H -b 2026-09 -e 2026-12",
        "Bar",
    ),
    (
        "line-points",
        "Line, six series with points",
        "bal expenses:household -M -b 2026-03 -e 2026-09",
        "Line points",
    ),
    (
        "line-register",
        "Line of a register (weigh-ins by date), goal-line",
        "reg health:weight",
        "Line goal-line=175",
    ),
    (
        "line-cumulative",
        "Line cumulative area (stretch days)",
        "bal routine:stretch -W --count -b 2026-06-01 -e 2026-12-07",
        "Line cumulative area",
    ),
    (
        "pie",
        "Pie",
        "bal expenses:household -b 2026-03 -e 2026-09",
        "Pie",
    ),
    (
        "pie-donut",
        "Pie donut others-after=3",
        "bal expenses:household -b 2026-03 -e 2026-09",
        "Pie donut others-after=3",
    ),
    (
        "goal-pace",
        "ActualVsGoal in the current period (pace tick)",
        "bal expenses fitness -M --budget -b 2026-10 -e 2027-01",
        "ActualVsGoal",
    ),
    (
        "goal-past",
        "ActualVsGoal, a past period (no pace)",
        "bal expenses -M --budget -b 2026-09 -e 2026-12",
        "ActualVsGoal",
    ),
    (
        "streak",
        "Streak show=both score=yes (today not yet logged)",
        "bal routine -D --count -b 2026-09-01",
        "Streak show=both score=yes",
    ),
    (
        "streak-goal",
        "Streak of=goal: weekends are rest days",
        "bal routine:floss -D --budget -b 2026-10-01 -e 2026-12-07",
        "Streak of=goal show=both score=yes",
    ),
    (
        "calendar",
        "Calendar weeks=27",
        "bal routine:stretch -D --count -b 2026-06-01",
        "Calendar weeks=27",
    ),
    (
        "calendar-goal",
        "Calendar with goals, week-start=sunday",
        "bal routine:floss -D --budget -b 2026-09-01 -e 2026-12-07",
        "Calendar weeks=14 week-start=sunday",
    ),
    (
        "stacked-displays",
        "Two displays in one block (stacked into one SVG)",
        "bal fitness:run -M -b 2026-09 -e 2026-12",
        "Value goal=40\n\nBar goal-line=40",
    ),
    ("empty", "No data", "bal nothing:here -M", "Bar"),
    (
        "table",
        "Table (HTML, no SVG)",
        "bal expenses:household -M -b 2026-06 -e 2026-09 -T",
        "Table",
    ),
    // New cases go last, so the numbered files above keep their names.
    (
        "goal-all",
        "ActualVsGoal span=all (September to December summed, pace over the range)",
        "bal expenses fitness -M --budget -b 2026-09 -e 2027-01",
        "ActualVsGoal span=all",
    ),
];

fn hledger() -> Option<String> {
    std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|p| !p.is_empty())
}

fn books() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/books")
}

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/reporter-gallery")
}

/// Ledgeline's default themes (`packages/ui/src/themes/default.css`), the
/// variables the live SVGs read.
const LIGHT_VARS: &str = "--chart-1:#422ad5;--chart-2:#16a773;--chart-3:#0088ff;--chart-4:#00ab30;--chart-5:#03a2b7;--chart-6:#f6644b;--chart-7:#f02bc9;--chart-8:#be8a0e;--chart-9:#ff21a2;--chart-10:#dc7a11;--chart-11:#b947ea;--chart-12:#839e0a;--chart-13:#0c99ef;--chart-14:#ff4279;--chart-other:#81878d;--chart-in:#12a772;--chart-out:#9f1239;--color-base-100:oklch(100% 0 0);--color-base-200:oklch(98% 0 0);--color-base-300:oklch(95% 0 0);--color-base-content:oklch(21% 0.006 285.885);--color-success:oklch(76% 0.177 163.223);--color-warning:oklch(82% 0.189 84.429);--color-error:oklch(71% 0.194 13.428);--color-info:oklch(74% 0.16 232.661);color-scheme:light";
const DARK_VARS: &str = "--chart-1:#615dff;--chart-2:#00c184;--chart-3:#f02bc9;--chart-4:#ff942e;--chart-5:#b947ea;--chart-6:#a3c500;--chart-7:#ff4279;--chart-8:#00b5cc;--chart-9:#ff6c53;--chart-10:#0088ff;--chart-11:#00c83a;--chart-12:#00a3ff;--chart-13:#ff21a2;--chart-14:#fcb700;--chart-other:#81878d;--chart-in:#00d390;--chart-out:#e44062;--color-base-100:oklch(25.33% 0.016 252.42);--color-base-200:oklch(23.26% 0.014 253.1);--color-base-300:oklch(21.15% 0.012 254.09);--color-base-content:oklch(97.807% 0.029 256.847);--color-success:oklch(76% 0.177 163.223);--color-warning:oklch(82% 0.189 84.429);--color-error:oklch(71% 0.194 13.428);--color-info:oklch(74% 0.16 232.661);color-scheme:dark";

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A tag-balance check: every element opened is closed in order, and no
/// script, `url(` or event attribute appears.
fn check_svg(svg: &str) -> Result<(), String> {
    if svg.contains("<script") || svg.contains("url(") {
        return Err("script or url(".to_string());
    }
    let mut stack: Vec<String> = Vec::new();
    let mut rest = svg;
    while let Some(open) = rest.find('<') {
        let close = rest[open..].find('>').ok_or("unclosed tag")? + open;
        let tag = &rest[open + 1..close];
        if let Some(name) = tag.strip_prefix('/') {
            let top = stack.pop().ok_or("close without open")?;
            if top != name {
                return Err(format!("</{name}> closes <{top}>"));
            }
        } else if !tag.ends_with('/') {
            let name = tag.split_whitespace().next().unwrap_or("").to_string();
            stack.push(name);
        }
        let attrs = tag.split_whitespace().skip(1);
        for attr in attrs {
            if attr.to_ascii_lowercase().starts_with("on") && attr.contains('=') {
                return Err(format!("event attribute {attr}"));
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

#[test]
fn gallery_renders_every_kind() {
    let Some(hledger) = hledger() else {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to build the gallery");
        return;
    };
    let engine = HledgerEngine::resolve([PathBuf::from(hledger)]).expect("hledger");
    let root = ReportRoot::local(&books());
    let journal = VaultPath::new("all.journal").expect("a path");
    let inputs = root.preflight(&[journal]).expect("pre-flight");
    // target/ beside the sources; a temp folder where that isn't writable
    // (a read-only source tree in a build sandbox).
    let dir = Some(out_dir())
        .filter(|d| std::fs::create_dir_all(d).is_ok())
        .unwrap_or_else(|| {
            let d = std::env::temp_dir().join("reporter-gallery");
            std::fs::create_dir_all(&d).expect("a gallery folder");
            d
        });

    let mut sections = String::new();
    for (index, (name, what, source, display)) in ITEMS.iter().enumerate() {
        let file = format!("{:02}-{name}", index + 1);
        let body = BlockBody::parse(&format!("{source}\n\n{display}\n"));
        let spec = body.data_spec(&NoArgsFiles).expect("a valid source");
        let table = engine
            .run(&spec, &inputs)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let id = format!("lr-{name}");
        let snapshot = RenderContext {
            theme: ThemeMode::Snapshot,
            today: Some(TODAY.to_string()),
            ..RenderContext::new(id.clone())
        };
        let live = RenderContext {
            theme: ThemeMode::Live,
            ..snapshot.clone()
        };
        let snap = render_block(&body, &table, &snapshot);
        let lived = render_block(&body, &table, &live);
        let mut warnings: Vec<String> = body.warnings.iter().map(ToString::to_string).collect();
        warnings.extend(
            snap.parts
                .iter()
                .flat_map(|p| &p.warnings)
                .map(ToString::to_string),
        );

        let mut panes = String::new();
        match (&snap.svg, &lived.svg) {
            (Some(s), Some(l)) => {
                check_svg(s).unwrap_or_else(|e| panic!("{name} snapshot: {e}"));
                check_svg(l).unwrap_or_else(|e| panic!("{name} live: {e}"));
                std::fs::write(dir.join(format!("{file}.svg")), format!("{s}\n")).expect("write");
                // The light and dark panes need distinct ids: the same SVG
                // twice on one page would repeat its title id.
                let dark = render_block(
                    &body,
                    &table,
                    &RenderContext {
                        id: format!("{id}-dark"),
                        ..live.clone()
                    },
                );
                let _ = write!(
                    panes,
                    r#"<div class="pane" style="{LIGHT_VARS};background:var(--color-base-100);color:var(--color-base-content)"><span>live · default-light</span>{l}</div><div class="pane" style="{DARK_VARS};background:var(--color-base-100);color:var(--color-base-content)"><span>live · default-dark</span>{}</div><div class="pane snap"><span>snapshot &lt;img&gt; (follows the OS)</span><img src="{file}.svg" alt="{}"></div>"#,
                    dark.svg.unwrap_or_default(),
                    html_escape(&snap.alt_text)
                );
            }
            _ => {
                for part in &snap.parts {
                    if let Some(html) = &part.html {
                        let _ = write!(
                            panes,
                            r#"<div class="pane" style="{LIGHT_VARS};background:var(--color-base-100);color:var(--color-base-content)"><span>HTML</span>{html}</div>"#
                        );
                    }
                }
            }
        }
        let warn_html = if warnings.is_empty() {
            String::new()
        } else {
            format!(
                "<ul class=\"warn\">{}</ul>",
                warnings
                    .iter()
                    .map(|w| format!("<li>{}</li>", html_escape(w)))
                    .collect::<String>()
            )
        };
        let _ = write!(
            sections,
            "<section><h2>{:02} · {}</h2><pre>{}\n\n{}</pre>{warn_html}<p class=\"alt\">alt: {}</p><div class=\"panes\">{panes}</div></section>\n",
            index + 1,
            html_escape(what),
            html_escape(source),
            html_escape(display),
            html_escape(&snap.alt_text)
        );
    }
    let page = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Ledgeline Reporter · renderer gallery</title>
<style>
body{{font-family:system-ui,-apple-system,sans-serif;margin:24px;background:#f4f4f5;color:#18181b}}
@media (prefers-color-scheme:dark){{body{{background:#111418;color:#e5e7eb}}}}
h1{{font-size:20px}} h2{{font-size:15px;margin:28px 0 6px}}
pre{{font-size:12px;background:rgba(127,127,127,.12);padding:8px 10px;border-radius:6px;white-space:pre-wrap}}
.panes{{display:grid;grid-template-columns:repeat(auto-fit,minmax(360px,1fr));gap:12px;align-items:start}}
.pane{{border-radius:8px;padding:10px;border:1px solid rgba(127,127,127,.25);overflow:auto}}
.pane span{{display:block;font-size:11px;opacity:.6;margin-bottom:6px}}
.pane svg,.pane img{{max-width:100%;height:auto;display:block}}
.warn{{font-size:12px;color:#b45309}} .alt{{font-size:12px;opacity:.7}}
table.lr-table{{border-collapse:collapse;font-size:12px}} .lr-table td,.lr-table th{{padding:3px 8px;border-bottom:1px solid rgba(127,127,127,.25)}} .lr-table .num{{text-align:right;font-variant-numeric:tabular-nums}} .lr-table tr.strong td{{font-weight:600}}
</style></head><body><h1>Ledgeline Reporter · renderer gallery</h1>
<p>Invented books (<code>reporter/crates/ledgeline-reporter/tests/fixtures/books</code>), today = {TODAY}. Each chart: live SVG in Ledgeline's default-light and default-dark theme variables, then the snapshot SVG as an image.</p>
{sections}</body></html>
"#
    );
    std::fs::write(dir.join("index.html"), page).expect("index");
    eprintln!("gallery: {}", dir.join("index.html").display());
}

#[test]
fn the_svg_check_catches_what_it_should() {
    assert!(check_svg(r#"<svg><g><rect/></g></svg>"#).is_ok());
    assert!(check_svg(r#"<svg><g></svg>"#).is_err());
    assert!(check_svg(r#"<svg onload="x"></svg>"#).is_err());
    assert!(check_svg(r#"<svg><style>a{b:url(x)}</style></svg>"#).is_err());
}
