//! The allowlist a template's output goes through: MBR's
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
//! - **`var()`:** ammonia refuses it, since it can't see whether the variable
//!   holds a URL. The live theme's colours are all `var(--chart-1,#…)`, so
//!   exactly `var(--name)` and `var(--name, #hex)` in a `style` are carried
//!   past it ([`hide_variables`]); any other `var()` is left for it to cut.
//!   That is safe here: no property on the list takes an image, a template
//!   can't set a variable (`--name` isn't on the list, and `<style>` goes),
//!   so a variable is only ever one of the page's own.
//! - **`rgba()`, `hsla()`:** written `rgb()` and `hsl()`, the same functions
//!   under the names ammonia knows.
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
use std::hash::{BuildHasher, Hasher, RandomState};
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

/// How much of `rest` the string or comment it starts with takes up, or
/// nothing when it starts with neither. An unclosed one takes all of it, and a
/// string ends with its line.
fn string_or_comment(rest: &str) -> Option<usize> {
    if let Some(comment) = rest.strip_prefix("/*") {
        return Some(comment.find("*/").map_or(rest.len(), |at| at + 4));
    }
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let ends = |c: char| c == quote || matches!(c, '\n' | '\r' | '\u{c}');
    Some(rest[1..].find(ends).map_or(rest.len(), |at| at + 2))
}

/// `style` with `rgba()` and `hsla()` named `rgb()` and `hsl()`. They are two
/// names for the same function, and ammonia knows only the second: it would
/// cut the first, and lose the declarations after it.
fn name_colours_plainly(style: &str) -> String {
    let in_name = |c: char| c.is_ascii_alphanumeric() || !c.is_ascii() || "-_#@".contains(c);
    let mut out = String::with_capacity(style.len());
    let mut rest = style;
    while let Some(first) = rest.chars().next() {
        let taken = string_or_comment(rest).unwrap_or_else(|| {
            rest.find(|c| !in_name(c))
                .unwrap_or(rest.len())
                .max(first.len_utf8())
        });
        let (piece, after) = rest.split_at(taken);
        let old_name = ["rgba", "hsla"]
            .iter()
            .any(|name| piece.eq_ignore_ascii_case(name));
        let kept = if old_name && after.starts_with('(') {
            &piece[..3]
        } else {
            piece
        };
        out.push_str(kept);
        rest = after;
    }
    out
}

/// What a hidden variable starts with. Random for each run, so nothing written
/// in a template or a journal can be mistaken for one.
fn variable_mark() -> &'static str {
    static MARK: OnceLock<String> = OnceLock::new();
    MARK.get_or_init(|| {
        let random = || RandomState::new().build_hasher().finish();
        format!("lrvar{:016x}{:016x}", random(), random())
    })
}

/// `--` and then letters, digits and dashes.
fn is_variable_name(name: &str) -> bool {
    name.strip_prefix("--").is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// The digits of a hex colour, without its `#`.
fn is_hex_colour(digits: &str) -> bool {
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

/// The name and the fallback's digits (empty for none) of the inside of a
/// `var()`, when they are of the two forms kept.
fn variable_parts(inside: &str) -> Option<(&str, &str)> {
    let (name, digits) = match inside.split_once(',') {
        None => (inside, ""),
        Some((name, colour)) => {
            let digits = colour.trim_ascii().strip_prefix('#')?;
            (name, is_hex_colour(digits).then_some(digits)?)
        }
    };
    let name = name.trim_ascii();
    is_variable_name(name).then_some((name, digits))
}

/// `style` with each `var(--name)` and `var(--name, #hex)` written as one
/// plain word, `<mark>--name_hex_`, which a CSS tokenizer keeps whole. Only
/// where it stands as a value of its own, so the word can't join another. `*`
/// and `/` beside it are of a `calc()`, or of a comment, which goes: neither
/// makes anything new with the word, nor with the `var()` it stands for.
fn hide_variables(style: &str) -> String {
    const OPEN: &str = "var(";
    let mut out = String::with_capacity(style.len());
    let mut rest = style;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let alone_before = out
            .chars()
            .next_back()
            .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, ':' | ',' | '(' | '*' | '/'));
        let inside = &from[OPEN.len()..];
        // Nothing past the first character that can't be inside one is read, so
        // a long run of `var(` takes no longer than its length.
        let end = inside.find(|c: char| {
            !(c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || "-,#".contains(c))
        });
        let closed = end.and_then(|end| Some((&inside[..end], inside[end..].strip_prefix(')')?)));
        let hidden = closed.and_then(|(inside, after)| {
            let alone_after = after
                .chars()
                .next()
                .is_none_or(|c| c.is_ascii_whitespace() || ";,)!*/".contains(c));
            let parts = variable_parts(inside)?;
            (alone_before && alone_after).then_some((parts, after))
        });
        rest = if let Some(((name, digits), after)) = hidden {
            for piece in [variable_mark(), name, "_", digits, "_"] {
                out.push_str(piece);
            }
            after
        } else {
            out.push_str(OPEN);
            inside
        };
    }
    out.push_str(rest);
    out
}

/// `html` with the variables [`hide_variables`] hid written out again. What
/// it writes is checked once more, so it can only ever be a `var()` of the two
/// forms kept: nothing that means anything to HTML.
fn show_variables(html: &str) -> String {
    let mark = variable_mark();
    let mut pieces = html.split(mark);
    let mut out = pieces.next().unwrap_or_default().to_string();
    for piece in pieces {
        let hidden = piece.split_once('_').and_then(|(name, rest)| {
            let (digits, after) = rest.split_once('_')?;
            let kept = is_variable_name(name) && (digits.is_empty() || is_hex_colour(digits));
            kept.then_some((name, digits, after))
        });
        if let Some((name, digits, after)) = hidden {
            let comma = if digits.is_empty() { "" } else { ",#" };
            for part in ["var(", name, comma, digits, ")", after] {
                out.push_str(part);
            }
        } else {
            out.push_str(mark);
            out.push_str(piece);
        }
    }
    out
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
                if attribute == "style" {
                    return Some(Cow::Owned(hide_variables(&name_colours_plainly(value))));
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
    show_variables(&builder().clean(html).to_string())
}
