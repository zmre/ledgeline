//! Colours, as CSS classes.
//!
//! Marks never carry a colour: they carry a class (`c3` = categorical slot 3
//! as a fill, `l3` as a stroke, `tx` = text, …), and the chart's own
//! `<style>` says what each class is. Only the classes a chart uses are
//! written, in a fixed order, so the same chart is the same bytes.
//!
//! - **Live** ([`ThemeMode::Live`]): every colour is the app's theme token
//!   with the default-light value as its fallback, `var(--chart-3, #0088ff)`.
//!   The SVG is inlined in the page, so a theme switch recolours it.
//! - **Snapshot** ([`ThemeMode::Snapshot`]): built-in colours, Ledgeline's
//!   default-light, then a `@media (prefers-color-scheme: dark)` block with
//!   default-dark. A snapshot is shown as an `<img>`, where no page variable
//!   can reach it.
//!
//! The categorical slots are Ledgeline's (`packages/ui/src/themes/default.css`,
//! fourteen per theme, validated there). Chrome follows daisyUI's
//! `base-content` / `base-100` / `base-300`, and status follows daisyUI's
//! `success` / `warning` / `error` / `info`. Rules are scoped by the root's
//! `lr-live` or `lr-snap` class, so live and snapshot charts can share a page.

use std::fmt::Write as _;

use serde::Serialize;

use super::ThemeMode;

/// How many categorical slots the palette has.
pub const SLOTS: usize = 14;

/// default-light `--chart-1` … `--chart-14`.
const LIGHT: [&str; SLOTS] = [
    "#422ad5", "#16a773", "#0088ff", "#00ab30", "#03a2b7", "#f6644b", "#f02bc9", "#be8a0e",
    "#ff21a2", "#dc7a11", "#b947ea", "#839e0a", "#0c99ef", "#ff4279",
];

/// default-dark `--chart-1` … `--chart-14`.
const DARK: [&str; SLOTS] = [
    "#615dff", "#00c184", "#f02bc9", "#ff942e", "#b947ea", "#a3c500", "#ff4279", "#00b5cc",
    "#ff6c53", "#0088ff", "#00c83a", "#00a3ff", "#ff21a2", "#fcb700",
];

/// A named colour role: its token, its light and dark values, and an opacity
/// applied over the token (for the muted text and hairlines, which
/// Ledgeline draws as `base-content` at an opacity).
struct Role {
    token: &'static str,
    light: &'static str,
    dark: &'static str,
    opacity: Option<&'static str>,
}

const fn role(token: &'static str, light: &'static str, dark: &'static str) -> Role {
    Role {
        token,
        light,
        dark,
        opacity: None,
    }
}

const fn faded(
    token: &'static str,
    light: &'static str,
    dark: &'static str,
    opacity: &'static str,
) -> Role {
    Role {
        token,
        light,
        dark,
        opacity: Some(opacity),
    }
}

/// The folded tail.
const OTHER: Role = role("--chart-other", "#81878d", "#81878d");

/// The colour behind a named class (fill classes and their stroke twins).
fn named(name: &str) -> Option<Role> {
    Some(match name {
        // Ink: base-content; muted ink is base-content at 62 % (Ledgeline's
        // `text-muted`), which on both surfaces is still over 4.5:1.
        "tx" => role("--color-base-content", "#18181b", "#ecf9ff"),
        "tm" => faded("--color-base-content", "#6c6c71", "#99a3ac", ".62"),
        // Hairlines: grid one step off the surface, axis a step further.
        "gr" => faded("--color-base-content", "#e7e7e8", "#323a42", ".1"),
        "ax" => faded("--color-base-content", "#b9b9bb", "#5a636b", ".3"),
        // Surface (gaps and rings) and the meter track.
        "sf" => role("--color-base-100", "#ffffff", "#1d232a"),
        "tr" => role("--color-base-300", "#ededed", "#191e24"),
        // The folded tail and the flow tokens.
        "ot" => OTHER,
        "in" => role("--chart-in", "#12a772", "#00d390"),
        "out" => role("--chart-out", "#9f1239", "#e44062"),
        // Status (never a series colour; always with a word or an icon).
        "good" => role("--color-success", "#12a772", "#00d390"),
        "warn" => role("--color-warning", "#d08700", "#fcb700"),
        "bad" => role("--color-error", "#e11d48", "#ff627d"),
        "info" => role("--color-info", "#0088ff", "#00bafe"),
        _ => return None,
    })
}

/// How a class paints.
#[derive(Clone, Copy)]
enum Paint {
    Fill,
    Stroke,
}

/// A class name → (role, paint). Fill classes are `c1`…`c14` and the named
/// roles; their stroke twins are `l1`…`l14` and `l-<role>`.
fn resolve(class: &str) -> Option<(Role, Paint)> {
    let (base, paint) = match class.strip_prefix("l-") {
        Some(rest) => (rest, Paint::Stroke),
        None => match class.strip_prefix('l') {
            Some(rest) if rest.bytes().all(|b| b.is_ascii_digit()) && !rest.is_empty() => {
                (class, Paint::Stroke)
            }
            _ => (class, Paint::Fill),
        },
    };
    let slot = base
        .strip_prefix('c')
        .or_else(|| base.strip_prefix('l'))
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (1..=SLOTS).contains(n));
    if let Some(n) = slot {
        return Some((
            Role {
                token: SLOT_TOKENS[n - 1],
                light: LIGHT[n - 1],
                dark: DARK[n - 1],
                opacity: None,
            },
            paint,
        ));
    }
    named(base).map(|r| (r, paint))
}

const SLOT_TOKENS: [&str; SLOTS] = [
    "--chart-1",
    "--chart-2",
    "--chart-3",
    "--chart-4",
    "--chart-5",
    "--chart-6",
    "--chart-7",
    "--chart-8",
    "--chart-9",
    "--chart-10",
    "--chart-11",
    "--chart-12",
    "--chart-13",
    "--chart-14",
];

/// The fill class for categorical slot `index` (0-based), folding past the
/// last slot to the muted tail colour rather than cycling (dataviz rule).
#[must_use]
pub fn slot_fill(index: usize) -> String {
    if index < SLOTS {
        format!("c{}", index + 1)
    } else {
        "ot".to_string()
    }
}

/// The stroke twin of a fill class (`c3` → `l3`, `ot` → `l-ot`).
#[must_use]
pub fn stroke_of(fill: &str) -> String {
    match fill.strip_prefix('c') {
        Some(n) if n.bytes().all(|b| b.is_ascii_digit()) => format!("l{n}"),
        _ => format!("l-{fill}"),
    }
}

/// The font stack: the system UI sans, as Ledgeline uses.
const FONT: &str = r#"system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",Arial,sans-serif"#;

/// The `<style>` body for a chart using `classes` (sorted, as a `BTreeSet`
/// gives them).
#[must_use]
pub fn style_sheet<'a>(classes: impl IntoIterator<Item = &'a str>, mode: ThemeMode) -> String {
    let scope = match mode {
        ThemeMode::Live => ".lr-live",
        ThemeMode::Snapshot => ".lr-snap",
    };
    let mut css = String::new();
    let _ = write!(
        css,
        "{scope}{{font-family:{FONT};max-width:100%;height:auto}}\
         {scope} .num{{font-variant-numeric:tabular-nums}}\
         {scope} .b{{font-weight:600}}\
         {scope} .hit{{fill:transparent;stroke:none}}\
         {scope} .mark{{outline:none}}"
    );
    let mut dark = String::new();
    let mut focus_ink = "#18181b".to_string();
    for class in classes {
        let Some((role, paint)) = resolve(class) else {
            continue;
        };
        let property = match paint {
            Paint::Fill => "fill",
            Paint::Stroke => "stroke",
        };
        match mode {
            ThemeMode::Live => {
                // Muted ink and hairlines are the token at an opacity, as
                // Ledgeline draws them; the snapshot values are pre-mixed.
                let opacity = role
                    .opacity
                    .map(|o| format!(";{property}-opacity:{o}"))
                    .unwrap_or_default();
                let _ = write!(
                    css,
                    "{scope} .{class}{{{property}:var({},{}){opacity}}}",
                    role.token, role.light
                );
            }
            ThemeMode::Snapshot => {
                let _ = write!(css, "{scope} .{class}{{{property}:{}}}", role.light);
                let _ = write!(dark, "{scope} .{class}{{{property}:{}}}", role.dark);
            }
        }
        if class == "tx" {
            focus_ink = match mode {
                ThemeMode::Live => "var(--color-base-content,#18181b)".to_string(),
                ThemeMode::Snapshot => role.light.to_string(),
            };
        }
    }
    // Keyboard focus on a mark rings its hit area in ink.
    let _ = write!(
        css,
        "{scope} .mark:focus-visible .hit{{stroke:{focus_ink};stroke-width:1.5}}"
    );
    if !dark.is_empty() {
        let _ = write!(css, "@media (prefers-color-scheme:dark){{{dark}}}");
    }
    css
}

/// A colour resolved for a surface that has no CSS (a native widget).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Color {
    /// On a light background, `#rrggbb`.
    pub light: &'static str,
    /// On a dark one.
    pub dark: &'static str,
}

/// One colour class's snapshot colours, light and dark. An unknown class
/// reads as the folded tail's grey.
#[must_use]
pub fn color(class: &str) -> Color {
    let role = resolve(class).map_or(OTHER, |(role, _)| role);
    Color {
        light: role.light,
        dark: role.dark,
    }
}

/// One colour class's value as a CSS colour, for template blocks' `theme`:
/// `var(--token,#light)` live (a faded role mixes the token, as Ledgeline
/// draws it at an opacity), the default-light colour in a snapshot. An
/// unknown class reads as ink.
#[must_use]
pub fn token_value(class: &str, mode: ThemeMode) -> String {
    let role = resolve(class).map_or_else(|| named("tx").map(|r| (r, Paint::Fill)), Some);
    let Some((role, _)) = role else {
        return "currentColor".to_string();
    };
    match (mode, role.opacity) {
        (ThemeMode::Snapshot, _) => role.light.to_string(),
        (ThemeMode::Live, None) => format!("var({},{})", role.token, role.light),
        (ThemeMode::Live, Some(opacity)) => {
            let percent = opacity
                .trim_start_matches('.')
                .parse::<u32>()
                .map_or(100, |n| if opacity.len() == 2 { n * 10 } else { n });
            format!(
                "color-mix(in srgb,var({},{}) {percent}%,transparent)",
                role.token, role.light
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_resolve() {
        assert!(matches!(resolve("c1"), Some((_, Paint::Fill))));
        assert!(matches!(resolve("l14"), Some((_, Paint::Stroke))));
        assert!(matches!(resolve("l-tx"), Some((_, Paint::Stroke))));
        assert!(matches!(resolve("good"), Some((_, Paint::Fill))));
        assert!(resolve("c15").is_none());
        assert!(resolve("c0").is_none());
        assert!(resolve("nope").is_none());
        assert_eq!(slot_fill(0), "c1");
        assert_eq!(slot_fill(14), "ot");
        assert_eq!(stroke_of("c3"), "l3");
        assert_eq!(stroke_of("ot"), "l-ot");
    }

    #[test]
    fn snapshot_has_dark_block_and_live_uses_tokens() {
        let snap = style_sheet(["c1", "tx"], ThemeMode::Snapshot);
        assert!(snap.contains(".lr-snap .c1{fill:#422ad5}"));
        assert!(snap.contains("@media (prefers-color-scheme:dark){"));
        assert!(snap.contains(".lr-snap .c1{fill:#615dff}"));
        let live = style_sheet(["c1", "l-tx"], ThemeMode::Live);
        assert!(live.contains(".lr-live .c1{fill:var(--chart-1,#422ad5)}"));
        assert!(live.contains("stroke:var(--color-base-content,#18181b)"));
        assert!(!live.contains("@media"));
        assert!(!live.contains("url("));
    }

    #[test]
    fn token_values_for_templates() {
        assert_eq!(token_value("c1", ThemeMode::Snapshot), "#422ad5");
        assert_eq!(token_value("c1", ThemeMode::Live), "var(--chart-1,#422ad5)");
        assert_eq!(
            token_value("tm", ThemeMode::Live),
            "color-mix(in srgb,var(--color-base-content,#6c6c71) 62%,transparent)"
        );
        assert_eq!(
            token_value("gr", ThemeMode::Live),
            "color-mix(in srgb,var(--color-base-content,#e7e7e8) 10%,transparent)"
        );
        assert_eq!(token_value("nope", ThemeMode::Snapshot), "#18181b");
    }

    #[test]
    fn colours_without_css_are_the_snapshot_ones() {
        for class in ["c1", "c14", "ot", "in", "out", "good"] {
            let color = color(class);
            let css = style_sheet([class], ThemeMode::Snapshot);
            let (light, dark) = css.split_once("@media").expect("a dark block");
            assert!(light.contains(&format!(".{class}{{fill:{}}}", color.light)));
            assert!(dark.contains(&format!(".{class}{{fill:{}}}", color.dark)));
        }
        assert_eq!(color("nope"), color("ot"));
    }
}
