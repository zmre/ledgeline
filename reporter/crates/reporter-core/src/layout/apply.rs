//! Reading a report's layout and writing one back, as minimal text edits.
//!
//! - [`read_layout`]: the `grid-template`/`grid-gap` text, the layout (or
//!   why it can't be drawn), and each section with a title and the area MBR
//!   gives it now.
//! - [`apply_layout`]: write a drawn layout and the wanted area per
//!   section. The frontmatter keys are set only when they'd say something
//!   different (an equivalent template the author wrote stays as written);
//!   `grid-gap` goes when the layout has none. Then each section's rule
//!   gets `area=` only where [`explicit_areas`] says MBR's order needs it,
//!   and loses an `area=` it no longer needs; any other attribute on the
//!   rule (`.wide`, `#id`, `style=…`) stays.
//! - [`apply_raw`]: the raw-text fallback for a template the editor can't
//!   draw: the two keys, held to MD1's grammar; sections untouched.
//!
//! Every writer parses its result back and checks the sections, their
//! blocks and (for a drawn layout) the area MBR now gives each section.

use std::ops::Range;

use pulldown_cmark::{Event, Tag, TagEnd};
use serde::Serialize;
use thiserror::Error;

use super::assign::{explicit_areas, mbr_areas};
use super::emit::{gap_text, to_template};
use super::parse::{check_md1, parse, parse_gap, template_areas};
use super::{GridLayout, Undrawable, mbr_area_name};
use crate::edit::frontmatter::{remove_key, set_key, yaml_lines, yaml_scalar};
use crate::edit::{EditError, Edited, apply, eol_of};
use crate::grammar::normalise;
use crate::report::{Report, Section, body_events, line_span};

/// The longest title a section shows with.
const MAX_TITLE_CHARS: usize = 60;

/// Why a layout wasn't written. The text is untouched.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LayoutEditError {
    /// The layout, template or assignment can't be written.
    #[error("{0}")]
    Layout(#[from] Undrawable),
    /// The text edit was refused.
    #[error(transparent)]
    Edit(#[from] EditError),
}

/// Where a section's title came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TitleSource {
    /// Its first heading.
    Heading,
    /// A block's `title=`.
    BlockTitle,
    /// A block's command line.
    Command,
    /// Its first line of text.
    Text,
    /// Nothing: "Section N".
    None,
}

/// One `---` section, as the layout editor lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionInfo {
    /// 0-based.
    pub index: usize,
    /// Its heading, a block's title, a command or a line of text.
    pub title: String,
    pub source: TitleSource,
    /// How many `ledgeline-report` blocks it holds.
    pub blocks: usize,
    /// The area MBR gives it now (`None`: placed automatically, or no grid).
    pub area: Option<String>,
    /// Its own `area=`, when it has one MBR reads.
    pub explicit: Option<String>,
}

/// A report's layout as the editor opens it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutRead {
    /// The `grid-template` text, whitespace folded; `None` without one.
    pub template: Option<String>,
    /// The `grid-gap` text.
    pub gap: Option<String>,
    /// The layout to draw, when it can be drawn.
    pub layout: Option<GridLayout>,
    /// Why it can't (the template or the gap); `None` when it can, or there
    /// is no template.
    pub undrawable: Option<String>,
    /// The sections, in order.
    pub sections: Vec<SectionInfo>,
}

/// The report's `grid-template`, its `grid-gap` (each only when the YAML
/// value is text, as MBR reads them), and its sections.
#[must_use]
pub fn read_layout(text: &str) -> LayoutRead {
    let report = Report::parse(text);
    let template = report.frontmatter.grid_template.as_deref().map(fold);
    let gap = frontmatter_text(text, "grid-gap").map(|g| fold(&g));
    let (layout, undrawable) = match &template {
        None => (None, None),
        Some(t) => match parse(t).and_then(|layout| with_gap(layout, gap.as_deref())) {
            Ok(layout) => (Some(layout), None),
            Err(why) => (None, Some(why.0)),
        },
    };
    // The areas MBR gives sections: none when there's no template or MD1
    // refuses it (the page renders without a grid then).
    let names = template
        .as_deref()
        .filter(|t| check_md1("grid-template", t, true).is_ok())
        .map(template_areas);
    let explicit: Vec<Option<String>> = report.sections.iter().map(section_area).collect();
    let areas = names.map_or_else(
        || vec![None; report.sections.len()],
        |names| mbr_areas(&names, &explicit),
    );
    let sections = report
        .sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            let (title, source) = section_title(&report, index, section);
            SectionInfo {
                index,
                title,
                source,
                blocks: report.blocks.iter().filter(|b| b.section == index).count(),
                area: areas[index].clone(),
                explicit: explicit[index].clone(),
            }
        })
        .collect();
    LayoutRead {
        template,
        gap,
        layout,
        undrawable,
        sections,
    }
}

/// Write `layout` to the report, with section `i` in area `wanted[i]`
/// (`None`: placed automatically after the areas).
///
/// # Errors
/// [`LayoutEditError::Layout`] when `wanted` doesn't fit the report's
/// sections or the layout's areas; [`LayoutEditError::Edit`] when the
/// frontmatter can't be edited, the snapshot markers are malformed, or the
/// result doesn't read back as intended.
pub fn apply_layout(
    text: &str,
    layout: &GridLayout,
    wanted: &[Option<String>],
) -> Result<Edited, LayoutEditError> {
    let report = Report::parse(text);
    if report.snapshots.malformed {
        return Err(EditError::Markers.into());
    }
    if wanted.len() != report.sections.len() {
        return Err(Undrawable::new(format!(
            "the report has {} sections, not {}; it may have changed, reload it",
            report.sections.len(),
            wanted.len()
        ))
        .into());
    }
    let names = layout.area_names();
    let explicit = explicit_areas(&names, wanted)?;
    let template = to_template(layout);
    check_md1("grid-template", &template, true)?;
    let gap = layout.gap().map(gap_text);

    // Frontmatter: only what would read differently.
    let mut out = text.to_string();
    let same_template = report
        .frontmatter
        .grid_template
        .as_deref()
        .and_then(|t| parse(t).ok())
        .is_some_and(|old| to_template(&old) == template);
    if !same_template {
        out = set_key(&out, "grid-template", &template_yaml(&template))?;
    }
    let old_gap = frontmatter_text(&out, "grid-gap");
    match &gap {
        None if old_gap.is_some() => out = remove_key(&out, "grid-gap")?,
        None => {}
        Some(new) => {
            let old = old_gap.as_deref().map(parse_gap).and_then(Result::ok);
            if old != layout.gap().copied() {
                out = set_key(&out, "grid-gap", &yaml_scalar(new))?;
            }
        }
    }

    // Sections: `area=` where needed, gone where not.
    out = set_section_areas(&out, &explicit)?;

    // Read it back.
    let after = Report::parse(&out);
    verify_sections(&report, &after)?;
    let written = after.frontmatter.grid_template.as_deref().map(fold);
    let written_names = written.as_deref().map(template_areas).unwrap_or_default();
    if written
        .as_deref()
        .and_then(|t| parse(t).ok())
        .map(|l| to_template(&l))
        != Some(template.clone())
    {
        return Err(EditError::Verify("the template reads differently".into()).into());
    }
    let got = mbr_areas(
        &written_names,
        &after.sections.iter().map(section_area).collect::<Vec<_>>(),
    );
    if got.as_slice() != wanted {
        return Err(EditError::Verify("a section lands in another area".into()).into());
    }
    Ok(Edited {
        text: out,
        id: None,
    })
}

/// The raw-text fallback: set `grid-template` to `template` and
/// `grid-gap` to `gap` (removed when `None` or blank), each held to MD1's
/// grammar. Sections are left as they are.
///
/// # Errors
/// [`LayoutEditError::Layout`] when MD1 refuses a value;
/// [`LayoutEditError::Edit`] as for [`apply_layout`].
pub fn apply_raw(text: &str, template: &str, gap: Option<&str>) -> Result<Edited, LayoutEditError> {
    let template = fold(template);
    check_md1("grid-template", &template, true)?;
    let gap = gap.map(fold).filter(|g| !g.is_empty());
    if let Some(gap) = &gap {
        check_md1("grid-gap", gap, false)?;
    }
    let report = Report::parse(text);
    let mut out = text.to_string();
    if report.frontmatter.grid_template.as_deref().map(fold) != Some(template.clone()) {
        out = set_key(&out, "grid-template", &template_yaml(&template))?;
    }
    let old_gap = frontmatter_text(&out, "grid-gap").map(|g| fold(&g));
    match (&gap, old_gap) {
        (None, Some(_)) => out = remove_key(&out, "grid-gap")?,
        (Some(new), old) if old.as_ref() != Some(new) => {
            out = set_key(&out, "grid-gap", &yaml_scalar(new))?;
        }
        _ => {}
    }
    let after = Report::parse(&out);
    verify_sections(&report, &after)?;
    if after.frontmatter.grid_template.as_deref().map(fold) != Some(template) {
        return Err(EditError::Verify("the template reads differently".into()).into());
    }
    Ok(Edited {
        text: out,
        id: None,
    })
}

/// A folded `grid-template` as frontmatter YAML: with two or more area rows,
/// a block with each row on its own line and the column sizes (`/ …`) on the
/// last, so the template reads as the grid; else one line.
fn template_yaml(template: &str) -> String {
    let lines = template_lines(template);
    let rows = lines.iter().filter(|l| l.contains('"')).count();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    (rows > 1)
        .then(|| yaml_lines(&lines))
        .flatten()
        .unwrap_or_else(|| yaml_scalar(template))
}

/// A folded template split into lines: a new one before each area string
/// (after any `[line names]` leading it) and before the top-level `/`.
pub(super) fn template_lines(template: &str) -> Vec<String> {
    let mut lines: Vec<String> = vec![String::new()];
    let (mut in_string, mut depth) = (false, 0_usize);
    for c in template.chars() {
        let line = lines
            .last_mut()
            .map(|l| l.trim_end().to_string())
            .unwrap_or_default();
        let only_names = line
            .split_whitespace()
            .all(|w| w.starts_with('[') || w.ends_with(']'));
        let breaks =
            !in_string && depth == 0 && !line.is_empty() && ((c == '"' && !only_names) || c == '/');
        if breaks {
            if let Some(last) = lines.last_mut() {
                *last = line;
            }
            lines.push(String::new());
        }
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth = depth.saturating_sub(1),
            _ => {}
        }
        if let Some(last) = lines.last_mut()
            && !(last.is_empty() && c == ' ')
        {
            last.push(c);
        }
    }
    lines
        .into_iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Folds whitespace runs into one space, as MBR reads the values.
fn fold(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn with_gap(layout: GridLayout, gap: Option<&str>) -> Result<GridLayout, Undrawable> {
    let gap = gap.map(parse_gap).transpose()?;
    GridLayout::new(
        layout.columns().to_vec(),
        layout.rows().to_vec(),
        layout.areas().to_vec(),
        gap,
    )
}

/// A top-level frontmatter key's value when it is YAML text (MBR reads
/// `grid-gap` only then).
fn frontmatter_text(text: &str, key: &str) -> Option<String> {
    let located = crate::report::frontmatter::locate(text)?;
    let docs = yaml_rust2::YamlLoader::load_from_str(&text[located.content]).ok()?;
    let hash = docs.into_iter().next()?.into_hash()?;
    match hash.get(&yaml_rust2::Yaml::String(key.to_string()))? {
        yaml_rust2::Yaml::String(value) => Some(value.clone()),
        _ => None,
    }
}

/// Same sections, same blocks in each, in order.
fn verify_sections(before: &Report, after: &Report) -> Result<(), EditError> {
    if after.sections.len() != before.sections.len() {
        return Err(EditError::Verify(format!(
            "{} sections instead of {}",
            after.sections.len(),
            before.sections.len()
        )));
    }
    let shape = |r: &Report| -> Vec<(usize, String)> {
        r.blocks
            .iter()
            .map(|b| (b.section, normalise(&b.body_text)))
            .collect()
    };
    if shape(before) != shape(after) {
        return Err(EditError::Verify("the blocks moved".into()));
    }
    Ok(())
}

// ---- section attributes ---------------------------------------------------

/// The area a section's `{…}` names, as MBR reads it: the first `area=`
/// (any case), when its value is a valid name.
#[must_use]
pub fn section_area(section: &Section) -> Option<String> {
    let attrs = section.attrs.as_deref()?;
    attr_tokens(attrs)
        .into_iter()
        .find_map(|token| token.area)
        .filter(|name| mbr_area_name(name))
}

/// One token of an attribute block: its text as written, and its value
/// when it is an `area=`.
struct AttrToken<'a> {
    text: &'a str,
    area: Option<String>,
}

/// Tokenise `{…}` the way MBR's attribute parser does (mbr-core 0.9
/// `attrs.rs`): `#id`, `.class`, `key=value` with a quoted value running to
/// its closing quote, anything else to the next whitespace.
fn attr_tokens(attrs: &str) -> Vec<AttrToken<'_>> {
    const QUOTES: [(char, char); 4] = [
        ('"', '"'),
        ('\'', '\''),
        ('\u{201C}', '\u{201D}'),
        ('\u{2018}', '\u{2019}'),
    ];
    let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let to_space = |s: &str| s.find(char::is_whitespace).unwrap_or(s.len());
    let inner = attrs
        .trim()
        .strip_prefix('{')
        .and_then(|r| r.strip_suffix('}'))
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut rest = inner;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let name_end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
        let (key, after) = rest.split_at(name_end);
        let len = match after.strip_prefix('=') {
            Some(value) if !key.is_empty() => {
                let quoted = QUOTES.iter().find_map(|&(open, close)| {
                    let inside = value.strip_prefix(open)?;
                    let end = inside.find(close)?;
                    Some((&inside[..end], open.len_utf8() + end + close.len_utf8()))
                });
                let (val, used) = quoted.unwrap_or_else(|| {
                    let end = to_space(value);
                    (&value[..end], end)
                });
                let len = name_end + 1 + used;
                out.push(AttrToken {
                    text: &rest[..len],
                    area: key.eq_ignore_ascii_case("area").then(|| val.to_string()),
                });
                rest = &rest[len..];
                continue;
            }
            _ => to_space(rest),
        };
        out.push(AttrToken {
            text: &rest[..len],
            area: None,
        });
        rest = &rest[len..];
    }
    out
}

/// `attrs` with its `area=` tokens replaced by `area` (or removed); `None`
/// once nothing is left.
fn with_area(attrs: Option<&str>, area: Option<&str>) -> Option<String> {
    let mut parts: Vec<String> = area.map(|a| format!("area={a}")).into_iter().collect();
    parts.extend(
        attrs
            .map(attr_tokens)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.area.is_none())
            .map(|t| t.text.to_string()),
    );
    (!parts.is_empty()).then(|| format!("{{{}}}", parts.join(" ")))
}

/// Give each section the `area=` in `explicit` (and none where it says
/// `None`), editing only the rules that change.
fn set_section_areas(text: &str, explicit: &[Option<String>]) -> Result<String, EditError> {
    let report = Report::parse(text);
    let eol = eol_of(text);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (index, section) in report.sections.iter().enumerate() {
        let want = explicit.get(index).cloned().flatten();
        let current_tokens: Vec<String> = section
            .attrs
            .as_deref()
            .map(attr_tokens)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.area)
            .collect();
        // Already exactly one `area=` with this value (or none and none
        // wanted): leave the line as written.
        let unchanged = match &want {
            Some(w) => current_tokens.len() == 1 && &current_tokens[0] == w,
            None => current_tokens.is_empty(),
        };
        if unchanged {
            continue;
        }
        let attrs = with_area(section.attrs.as_deref(), want.as_deref());
        match (&section.rule, index, attrs) {
            // The first section: a leading attributed rule, or none.
            (Some(rule), 0, Some(attrs)) => {
                edits.push((rule.clone(), format!("--- {attrs}{eol}")));
            }
            (Some(rule), 0, None) => {
                let mut end = rule.end;
                let next = line_span(text, end.min(text.len().saturating_sub(1)));
                if end < text.len() && text[next.clone()].trim().is_empty() {
                    end = next.end;
                }
                edits.push((rule.start..end, String::new()));
            }
            (None, 0, Some(attrs)) => {
                // After the blank line that usually follows the frontmatter.
                let mut at = section.span.start;
                if text[at..].starts_with(eol) {
                    at += eol.len();
                }
                let before = if at == 0 || text[..at].ends_with('\n') {
                    ""
                } else {
                    eol
                };
                edits.push((at..at, format!("{before}--- {attrs}{eol}{eol}")));
            }
            (None, _, _) => {}
            (Some(rule), _, attrs) => {
                let line = match attrs {
                    Some(attrs) => format!("--- {attrs}"),
                    None => "---".to_string(),
                };
                // An attributed rule is a one-line paragraph: it needs a
                // blank line on both sides, or it joins its neighbours.
                let blank_before = rule.start == 0
                    || text[..rule.start].ends_with("\n\n")
                    || text[..rule.start].ends_with("\n\r\n");
                let next = line_span(text, rule.end.min(text.len().saturating_sub(1)));
                let blank_after = rule.end >= text.len() || text[next].trim().is_empty();
                let mut replacement = String::new();
                if !blank_before {
                    replacement.push_str(eol);
                }
                replacement.push_str(&line);
                replacement.push_str(eol);
                if !blank_after {
                    replacement.push_str(eol);
                }
                edits.push((rule.clone(), replacement));
            }
        }
    }
    Ok(apply(text, &mut edits))
}

// ---- section titles ---------------------------------------------------------

/// A section's title: its first heading; else its first block's `title=`;
/// else that block's command; else its first line of text; else "Section N".
fn section_title(report: &Report, index: usize, section: &Section) -> (String, TitleSource) {
    let text = report.text.as_str();
    let regions: Vec<Range<usize>> = report
        .snapshots
        .regions
        .iter()
        .map(|r| r.span.clone())
        .collect();
    let rule = section.rule.clone().unwrap_or_default();
    let in_section = |at: usize| {
        section.span.contains(&at)
            && !rule.contains(&at)
            && !regions.iter().any(|r| r.contains(&at))
    };
    let mut heading: Option<String> = None;
    let mut first_text: Option<String> = None;
    let mut paragraph: Option<String> = None;
    let mut depth_heading = false;
    let mut in_code = false;
    for (event, range) in body_events(text) {
        if range.start >= section.span.end {
            break;
        }
        if !in_section(range.start) {
            continue;
        }
        match event {
            Event::Start(Tag::Heading { .. }) => {
                depth_heading = true;
                heading = Some(String::new());
            }
            Event::End(TagEnd::Heading(_)) => {
                if heading.as_deref().is_some_and(|h| !h.trim().is_empty()) {
                    break;
                }
                depth_heading = false;
                heading = None;
            }
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::Text(t) | Event::Code(t) if depth_heading => {
                if let Some(h) = heading.as_mut() {
                    h.push_str(&t);
                }
            }
            Event::Start(Tag::Paragraph) if first_text.is_none() => {
                paragraph = Some(String::new());
            }
            Event::End(TagEnd::Paragraph) => {
                if let Some(p) = paragraph.take().map(|p| fold(&p)).filter(|p| !p.is_empty()) {
                    first_text.get_or_insert(p);
                }
            }
            Event::Text(t) | Event::Code(t) if !in_code => {
                if let Some(p) = paragraph.as_mut() {
                    p.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(p) = paragraph.as_mut() {
                    p.push(' ');
                }
            }
            _ => {}
        }
    }
    if let Some(h) = heading.filter(|h| !h.trim().is_empty()) {
        return (clip(h.trim()), TitleSource::Heading);
    }
    let first_block = report.blocks.iter().find(|b| b.section == index);
    if let Some(block) = first_block {
        if let Some(title) = block
            .body
            .displays
            .iter()
            .find_map(|d| d.option("title"))
            .filter(|t| !t.trim().is_empty())
        {
            return (clip(title.trim()), TitleSource::BlockTitle);
        }
        if let Some(line) = block
            .body
            .source
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
        {
            return (clip(line), TitleSource::Command);
        }
    }
    if let Some(line) = first_text {
        return (clip(&line), TitleSource::Text);
    }
    (format!("Section {}", index + 1), TitleSource::None)
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_TITLE_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_TITLE_CHARS - 1).collect();
    out.push('…');
    out
}
