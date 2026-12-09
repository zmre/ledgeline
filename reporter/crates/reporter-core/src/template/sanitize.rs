//! The allowlist a template's output goes through (plan 57 §11): MBR's
//! sanitiser (ammonia) with Reporter's lists.
//!
//! - **Tags:** text and structure (`div span p h1`–`h6 strong em b i u s
//!   small sub sup mark br hr ul ol li dl dt dd blockquote figure
//!   figcaption section header footer abbr time code kbd var q`), tables,
//!   and inline SVG basics (`svg g path rect circle ellipse line polyline
//!   polygon text tspan title desc`).
//! - **Attributes:** `class`, `style`, `title`, `role`, `aria-*`
//!   (allowlisted names), `lang`, `dir`; table spans and `scope`; SVG
//!   geometry and paint. No `id` (it could clash with the page), no event
//!   attribute, no `href`/`src`/`xlink:href` anywhere, so nothing is
//!   fetched and nothing links out.
//! - **`style`:** only the properties in [`STYLE_PROPERTIES`]; ammonia
//!   re-serialises each declaration through a CSS tokenizer and drops any
//!   `url()` (no URL scheme is allowed).
//! - **`class`:** only names starting `lr-` ([`CLASS_PREFIX`]) are kept, so
//!   a template can't borrow the page's or the app's own classes (MBR's,
//!   Tailwind's) to cover the screen or dress up as the app; a `class` left
//!   empty is dropped.
//! - **Values:** any attribute whose value, lower-cased with whitespace
//!   removed, holds `url(`, `expression`, `@import`, `javascript:`,
//!   `vbscript:`, `data:` or a backslash (a CSS escape could spell any of
//!   them) is dropped whole.
//! - Comments, `<script>`, `<style>` and other dangerous elements are
//!   removed with their content.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// HTML tags kept.
const HTML_TAGS: &[&str] = &[
    "div",
    "span",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "strong",
    "em",
    "b",
    "i",
    "u",
    "s",
    "small",
    "sub",
    "sup",
    "mark",
    "br",
    "hr",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "blockquote",
    "figure",
    "figcaption",
    "section",
    "header",
    "footer",
    "abbr",
    "time",
    "code",
    "kbd",
    "var",
    "q",
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
];

/// SVG tags kept.
const SVG_TAGS: &[&str] = &[
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text",
    "tspan", "title", "desc",
];

/// Attributes kept on every tag.
const GENERIC_ATTRIBUTES: &[&str] = &[
    "class",
    "style",
    "title",
    "role",
    "lang",
    "dir",
    "aria-label",
    "aria-hidden",
    "aria-describedby",
    "aria-labelledby",
    "aria-valuenow",
    "aria-valuemin",
    "aria-valuemax",
    "aria-valuetext",
];

/// Attributes kept on table cells.
const CELL_ATTRIBUTES: &[&str] = &["colspan", "rowspan", "scope", "headers"];

/// SVG geometry and paint attributes kept on every SVG tag.
const SVG_ATTRIBUTES: &[&str] = &[
    "viewBox",
    "viewbox",
    "preserveAspectRatio",
    "preserveaspectratio",
    "width",
    "height",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "dx",
    "dy",
    "d",
    "points",
    "transform",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "text-anchor",
    "dominant-baseline",
    "font-size",
    "font-weight",
    "font-family",
    "xmlns",
];

/// CSS properties a `style` attribute may set.
pub const STYLE_PROPERTIES: &[&str] = &[
    "color",
    "background-color",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-color",
    "border-width",
    "border-style",
    "border-radius",
    "border-collapse",
    "border-spacing",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "width",
    "min-width",
    "max-width",
    "height",
    "min-height",
    "max-height",
    "display",
    "flex",
    "flex-direction",
    "flex-wrap",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
    "gap",
    "row-gap",
    "column-gap",
    "align-items",
    "align-self",
    "justify-content",
    "grid-template-columns",
    "grid-column",
    "text-align",
    "vertical-align",
    "font-size",
    "font-weight",
    "font-style",
    "font-variant-numeric",
    "line-height",
    "letter-spacing",
    "text-transform",
    "text-decoration",
    "white-space",
    "overflow",
    "text-overflow",
    "opacity",
    "fill",
    "stroke",
];

/// The only class names a template's output keeps start with this.
pub const CLASS_PREFIX: &str = "lr-";

/// `value` (a `class` attribute) with only the [`CLASS_PREFIX`] names, or
/// `None` when none is left.
fn template_classes(value: &str) -> Option<String> {
    let kept: Vec<&str> = value
        .split_ascii_whitespace()
        .filter(|name| name.starts_with(CLASS_PREFIX) && name.len() > CLASS_PREFIX.len())
        .collect();
    (!kept.is_empty()).then(|| kept.join(" "))
}

/// What, anywhere in a value, drops the attribute.
const FORBIDDEN: &[&str] = &[
    "url(",
    "expression",
    "@import",
    "javascript:",
    "vbscript:",
    "data:",
    "\\",
];

fn safe_value(value: &str) -> bool {
    let squeezed: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .flat_map(char::to_lowercase)
        .collect();
    !FORBIDDEN.iter().any(|bad| squeezed.contains(bad))
}

fn builder() -> &'static ammonia::Builder<'static> {
    static BUILDER: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
    BUILDER.get_or_init(|| {
        let mut tags: HashSet<&str> = HTML_TAGS.iter().copied().collect();
        tags.extend(SVG_TAGS.iter().copied());
        let mut per_tag: HashMap<&str, HashSet<&str>> = HashMap::new();
        for cell in ["td", "th", "col", "colgroup"] {
            per_tag.insert(cell, CELL_ATTRIBUTES.iter().copied().collect());
        }
        per_tag.insert("time", std::iter::once("datetime").collect());
        for tag in SVG_TAGS {
            per_tag.insert(tag, SVG_ATTRIBUTES.iter().copied().collect());
        }
        let mut builder = ammonia::Builder::empty();
        builder
            .tags(tags)
            .clean_content_tags(["script", "style"].into_iter().collect())
            .generic_attributes(GENERIC_ATTRIBUTES.iter().copied().collect())
            .tag_attributes(per_tag)
            .url_schemes(HashSet::new())
            .url_relative(ammonia::UrlRelative::Deny)
            .link_rel(None)
            .strip_comments(true)
            .filter_style_properties(STYLE_PROPERTIES.iter().copied().collect())
            .attribute_filter(|_element, attribute, value| {
                if !safe_value(value) {
                    return None;
                }
                if attribute == "class" {
                    return template_classes(value).map(Cow::Owned);
                }
                Some(Cow::Borrowed(value))
            });
        builder
    })
}

/// `html` with everything outside the allowlist removed (see the [module
/// docs](self)).
#[must_use]
pub fn sanitize_html(html: &str) -> String {
    builder().clean(html).to_string()
}
