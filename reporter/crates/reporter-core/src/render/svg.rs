//! Writing SVG: a [`Canvas`] that records elements and the colour classes
//! they use, and [`assemble`] that wraps one or more canvases in the root
//! `<svg>` with its title, description and style sheet.
//!
//! Output rules (tested over random tables):
//! - every piece of text from the journal or the report goes through
//!   [`escape`], which also encodes `(` and `=`, so no output ever contains
//!   `url(`, an `on…=` attribute or a `<script`, whatever an account is named;
//! - numbers are written with at most two decimals ([`n`]), so the same input
//!   gives the same bytes on every machine;
//! - no `id` but the root's title and description (prefixed with the block
//!   id), no `url()`, no external reference, no script.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::{RenderContext, theme};

/// A coordinate or length: rounded to 2 decimals, trailing zeros dropped,
/// never `-0`.
#[must_use]
pub fn n(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let rounded = (value * 100.0).round() / 100.0;
    let text = format!("{rounded:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Text for an attribute value or a text node: markup characters escaped,
/// `(` and `=` encoded (see the module docs), control characters dropped.
#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '(' => out.push_str("&#40;"),
            '=' => out.push_str("&#61;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Text anchoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// Left-aligned at x.
    Start,
    /// Centred on x.
    Middle,
    /// Right-aligned at x.
    End,
}

impl Anchor {
    fn attr(self) -> &'static str {
        match self {
            Self::Start => "",
            Self::Middle => r#" text-anchor="middle""#,
            Self::End => r#" text-anchor="end""#,
        }
    }
}

/// What a mark says about itself, for the app's hover and keyboard layer
/// (plan 57 §4.2, §7.1).
#[derive(Debug, Clone)]
pub struct Mark<'a> {
    /// The series (full account or row name).
    pub series: &'a str,
    /// The x key: an ISO date or a column label.
    pub x: &'a str,
    /// The exact value, plain decimal.
    pub value: &'a str,
    /// The formatted value.
    pub label: &'a str,
    /// What a screen reader says.
    pub aria: &'a str,
}

/// A text run's look.
#[derive(Debug, Clone, Copy)]
pub struct Font {
    /// Size in px.
    pub size: f64,
    /// Semibold.
    pub bold: bool,
    /// Tabular figures.
    pub tabular: bool,
}

impl Font {
    /// Regular text at `size`.
    #[must_use]
    pub const fn plain(size: f64) -> Self {
        Self {
            size,
            bold: false,
            tabular: false,
        }
    }

    /// Tabular figures at `size` (axes, value labels).
    #[must_use]
    pub const fn num(size: f64) -> Self {
        Self {
            size,
            bold: false,
            tabular: true,
        }
    }

    /// Semibold at `size`.
    #[must_use]
    pub const fn bold(size: f64) -> Self {
        Self {
            size,
            bold: true,
            tabular: false,
        }
    }
}

/// One chart's drawing, before it is wrapped in the root `<svg>`.
#[derive(Debug, Clone, Default)]
pub struct Canvas {
    /// Width in px (the viewBox's).
    pub width: f64,
    /// Height in px.
    pub height: f64,
    body: String,
    classes: BTreeSet<String>,
}

impl Canvas {
    /// An empty canvas.
    #[must_use]
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            ..Self::default()
        }
    }

    /// The elements written so far.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Note a colour class (so the style sheet defines it) and return it.
    fn class(&mut self, class: &str) -> String {
        for c in class.split_whitespace() {
            self.classes.insert(c.to_string());
        }
        class.to_string()
    }

    /// Append raw, already-safe markup built by this module's callers from
    /// numbers and escaped text.
    fn raw(&mut self, markup: &str) {
        self.body.push_str(markup);
    }

    /// A rectangle.
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, rx: f64, class: &str) {
        let class = self.class(class);
        let rx = if rx > 0.0 {
            format!(r#" rx="{}""#, n(rx))
        } else {
            String::new()
        };
        self.raw(&format!(
            r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{}"{rx}/>"#,
            n(x),
            n(y),
            n(w.max(0.0)),
            n(h.max(0.0))
        ));
    }

    /// A rectangle `(x, y, width, height)` at an opacity (heatmap levels,
    /// the pace tick).
    pub fn rect_faded(&mut self, at: (f64, f64, f64, f64), rx: f64, class: &str, opacity: f64) {
        let (x, y, w, h) = at;
        let class = self.class(class);
        self.raw(&format!(
            r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{}" rx="{}" fill-opacity="{}"/>"#,
            n(x),
            n(y),
            n(w.max(0.0)),
            n(h.max(0.0)),
            n(rx),
            n(opacity)
        ));
    }

    /// A transparent hit area (bigger than the mark it belongs to).
    pub fn hit_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        self.raw(&format!(
            r#"<rect class="hit" x="{}" y="{}" width="{}" height="{}"/>"#,
            n(x),
            n(y),
            n(w.max(0.0)),
            n(h.max(0.0))
        ));
    }

    /// A transparent round hit area.
    pub fn hit_circle(&mut self, cx: f64, cy: f64, r: f64) {
        self.raw(&format!(
            r#"<circle class="hit" cx="{}" cy="{}" r="{}"/>"#,
            n(cx),
            n(cy),
            n(r)
        ));
    }

    /// A path with `class` (fill or stroke classes) and extra attributes
    /// (numbers and fixed words only).
    pub fn path(&mut self, d: &str, class: &str, extra: &str) {
        let class = self.class(class);
        self.raw(&format!(r#"<path class="{class}" d="{d}"{extra}/>"#));
    }

    /// A straight line.
    pub fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, class: &str, width: f64) {
        let class = self.class(class);
        self.raw(&format!(
            r#"<line class="{class}" x1="{}" y1="{}" x2="{}" y2="{}" stroke-width="{}"/>"#,
            n(x1),
            n(y1),
            n(x2),
            n(y2),
            n(width)
        ));
    }

    /// A dashed line (goal lines: a threshold, never a gridline).
    pub fn dashed(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, class: &str, width: f64) {
        let class = self.class(class);
        self.raw(&format!(
            r#"<line class="{class}" x1="{}" y1="{}" x2="{}" y2="{}" stroke-width="{}" stroke-dasharray="4 3"/>"#,
            n(x1),
            n(y1),
            n(x2),
            n(y2),
            n(width)
        ));
    }

    /// A circle; `ring` adds a 2px surface-coloured ring (dataviz: dots
    /// stay legible where they cross a line).
    pub fn circle(&mut self, cx: f64, cy: f64, r: f64, class: &str, ring: bool) {
        let class = if ring {
            self.class(&format!("{class} l-sf"))
        } else {
            self.class(class)
        };
        let ring = if ring { r#" stroke-width="2""# } else { "" };
        self.raw(&format!(
            r#"<circle class="{class}" cx="{}" cy="{}" r="{}"{ring}/>"#,
            n(cx),
            n(cy),
            n(r)
        ));
    }

    /// A hollow circle (stroke only).
    pub fn ring(&mut self, cx: f64, cy: f64, r: f64, class: &str, width: f64, extra: &str) {
        let class = self.class(class);
        self.raw(&format!(
            r#"<circle class="{class}" cx="{}" cy="{}" r="{}" fill="none" stroke-width="{}"{extra}/>"#,
            n(cx),
            n(cy),
            n(r),
            n(width)
        ));
    }

    /// Text. `text` is escaped here.
    pub fn text(&mut self, x: f64, y: f64, text: &str, anchor: Anchor, font: Font, class: &str) {
        let mut classes = class.to_string();
        if font.bold {
            classes.push_str(" b");
        }
        if font.tabular {
            classes.push_str(" num");
        }
        let classes = self.class(&classes);
        // 12px is inherited from the root's `font-size` (an attribute, so a
        // text's own attribute still wins; a style rule would beat both).
        let size = if (font.size - 12.0).abs() < f64::EPSILON {
            String::new()
        } else {
            format!(r#" font-size="{}""#, n(font.size))
        };
        self.raw(&format!(
            r#"<text class="{classes}" x="{}" y="{}"{}{size}>{}</text>"#,
            n(x),
            n(y),
            anchor.attr(),
            escape(text)
        ));
    }

    /// Open a mark: a focusable group the app's widget moves through with the
    /// arrow keys (`tabindex="-1"`: one tab stop for the chart, not one per
    /// mark).
    pub fn open_mark(&mut self, mark: &Mark<'_>) {
        self.raw(&format!(
            r#"<g class="mark" role="img" tabindex="-1" aria-label="{}" data-series="{}" data-x="{}" data-value="{}" data-label="{}">"#,
            escape(mark.aria),
            escape(mark.series),
            escape(mark.x),
            escape(mark.value),
            escape(mark.label)
        ));
    }

    /// Close the mark opened last.
    pub fn close_mark(&mut self) {
        self.raw("</g>");
    }

    /// Open a plain group (decoration the screen reader skips).
    pub fn open_hidden(&mut self) {
        self.raw(r#"<g aria-hidden="true">"#);
    }

    /// Open a translated group.
    pub fn open_translate(&mut self, x: f64, y: f64) {
        self.raw(&format!(r#"<g transform="translate({} {})">"#, n(x), n(y)));
    }

    /// Close a plain group.
    pub fn close(&mut self) {
        self.raw("</g>");
    }

    /// Draw another canvas into this one at `(x, y)`.
    pub fn place(&mut self, other: &Self, x: f64, y: f64) {
        self.open_translate(x, y);
        self.body.push_str(&other.body);
        self.close();
        self.classes.extend(other.classes.iter().cloned());
    }
}

/// A bar's path: a rectangle from `base` to `end` along the value axis with
/// the two corners at the data end rounded by `r` (dataviz: square at the
/// baseline, rounded at the data end). `vertical`: the value axis is y.
#[must_use]
pub fn bar_path(cross0: f64, cross1: f64, base: f64, end: f64, r: f64, vertical: bool) -> String {
    let thick = (cross1 - cross0).abs();
    let long = (end - base).abs();
    let r = r.min(thick / 2.0).min(long).max(0.0);
    let dir = if end >= base { 1.0 } else { -1.0 };
    // Walk: base/cross0 → end-r/cross0 → arc → end/cross0+r … in (value, cross) space.
    let pt = |value: f64, cross: f64| -> String {
        if vertical {
            format!("{} {}", n(cross), n(value))
        } else {
            format!("{} {}", n(value), n(cross))
        }
    };
    let (c0, c1) = (cross0.min(cross1), cross0.max(cross1));
    let inner = end - dir * r;
    let mut d = String::new();
    let _ = write!(d, "M{}", pt(base, c0));
    let _ = write!(d, "L{}", pt(inner, c0));
    if r > 0.0 {
        let _ = write!(d, "Q{} {}", pt(end, c0), pt(end, c0 + r));
    }
    let _ = write!(d, "L{}", pt(end, c1 - r));
    if r > 0.0 {
        let _ = write!(d, "Q{} {}", pt(end, c1), pt(inner, c1));
    }
    let _ = write!(d, "L{}Z", pt(base, c1));
    d
}

/// Wrap canvases, stacked top to bottom with `gap` px between them, in the
/// root `<svg>`.
#[must_use]
pub fn assemble(
    parts: &[&Canvas],
    title: &str,
    alt: &str,
    ctx: &RenderContext,
    kind: &str,
) -> String {
    let gap = 16.0;
    let width = parts.iter().map(|c| c.width).fold(0.0_f64, f64::max);
    let height =
        parts.iter().map(|c| c.height).sum::<f64>() + gap * parts.len().saturating_sub(1) as f64;
    let mut all = Canvas::new(width, height);
    // A snapshot is an image on a page of unknown colour (a light viewer on
    // a dark OS, a PDF): it brings its own surface, so its ink always
    // contrasts with what is behind it. A live chart sits on the app's.
    if ctx.theme == super::ThemeMode::Snapshot {
        all.rect(0.0, 0.0, width, height, 6.0, "sf");
    }
    let mut y = 0.0;
    for part in parts {
        if parts.len() == 1 {
            all.body.push_str(&part.body);
            all.classes.extend(part.classes.iter().cloned());
        } else {
            all.place(part, 0.0, y);
        }
        y += part.height + gap;
    }
    let scope = match ctx.theme {
        super::ThemeMode::Live => "lr-live",
        super::ThemeMode::Snapshot => "lr-snap",
    };
    let id = escape(&ctx.id);
    let style = theme::style_sheet(all.classes.iter().map(String::as_str), ctx.theme);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" class="lr {scope}" viewBox="0 0 {w} {h}" width="{w}" height="{h}" font-size="12" role="group" tabindex="0" aria-labelledby="{id}-t" aria-describedby="{id}-d" data-kind="{kind}"><title id="{id}-t">{title}</title><desc id="{id}-d">{alt}</desc><style>{style}</style>{body}</svg>"#,
        w = n(width),
        h = n(height),
        title = escape(title),
        alt = escape(alt),
        body = all.body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_stable() {
        assert_eq!(n(1.0), "1");
        assert_eq!(n(1.5), "1.5");
        assert_eq!(n(1.234_567), "1.23");
        assert_eq!(n(-0.001), "0");
        assert_eq!(n(f64::NAN), "0");
        assert_eq!(n(-12.345), "-12.35");
    }

    #[test]
    fn escape_neutralises_markup_css_and_handlers() {
        let e = escape(r#"<script>x" onload=url(evil)'&"#);
        assert!(!e.contains('<') && !e.contains('"') && !e.contains("url("));
        assert!(!e.contains("onload="));
        assert_eq!(escape("a\u{7}b"), "a b");
    }

    #[test]
    fn bar_paths_round_only_the_data_end() {
        let up = bar_path(0.0, 10.0, 100.0, 20.0, 4.0, true);
        assert!(up.starts_with("M0 100"));
        assert!(up.contains('Q'));
        let flat = bar_path(0.0, 10.0, 100.0, 100.0, 4.0, true);
        assert!(!flat.contains('Q'));
    }
}
