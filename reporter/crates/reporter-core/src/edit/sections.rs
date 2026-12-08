//! Reordering `---` sections (plan 57 §7: reordering a dashboard moves its
//! sections; MBR gives named grid areas to sections in order, MD1).
//!
//! A section's content moves with its own rule line, so an attributed rule
//! (`--- {area=kpi}`) stays with the section it styles. The first position
//! has no rule unless its section carries attributes (then a leading
//! attributed rule styles it, as MBR reads one); any other position gets
//! the moved section's own rule, or `---` for the old first section. The
//! images region stays at the end.

use super::blocks::verify_bodies;
use super::{EditError, Edited, eol_of};
use crate::grammar::normalise;
use crate::report::Report;

/// Move section `from` to position `to` (0-based; the others shift).
///
/// # Errors
/// [`EditError::NoSection`], [`EditError::Markers`], or a result that
/// didn't read back.
pub fn move_section(text: &str, from: usize, to: usize) -> Result<Edited, EditError> {
    let report = Report::parse(text);
    let count = report.sections.len();
    if from >= count {
        return Err(EditError::NoSection(from));
    }
    if to >= count {
        return Err(EditError::NoSection(to));
    }
    let mut order: Vec<usize> = (0..count).collect();
    let moved = order.remove(from);
    order.insert(to, moved);
    let new_text = reorder_sections(&report, &order)?;
    let id = report
        .blocks
        .iter()
        .find(|b| b.section == from)
        .and_then(|b| {
            let body = normalise(&b.body_text);
            Report::parse(&new_text)
                .blocks
                .into_iter()
                .find(|n| normalise(&n.body_text) == body)
                .map(|n| n.id)
        });
    Ok(Edited { text: new_text, id })
}

/// The report's text with its sections in `order` (a permutation of the
/// section indexes), checked by parsing it back.
pub(crate) fn reorder_sections(report: &Report, order: &[usize]) -> Result<String, EditError> {
    if report.snapshots.malformed {
        return Err(EditError::Markers);
    }
    let text = report.text.as_str();
    let eol = eol_of(text);
    let body_start = report.frontmatter.body_start(text);
    let images = report.snapshots.images().map(|r| r.span.clone());
    let last = report.sections.len() - 1;
    // (rule line or None, content) per section, the images region left out.
    let parts: Vec<(Option<&str>, &str)> = report
        .sections
        .iter()
        .enumerate()
        .map(|(i, section)| {
            let mut end = section.span.end;
            if i == last
                && let Some(images) = &images
                && images.start >= section.span.start
            {
                end = images.start;
            }
            let rule = section.rule.as_ref().map(|r| &text[r.clone()]);
            // The first section's span starts before its leading rule.
            let start = match (&section.rule, i) {
                (Some(r), 0) => r.end,
                _ => section.span.start,
            };
            (rule, &text[start..end])
        })
        .collect();
    let tail = images
        .as_ref()
        .filter(|r| r.start >= report.sections[last].span.start)
        .map_or("", |r| &text[r.start..]);
    // Frontmatter (and anything before a leading attributed rule).
    let head_end = report.sections[0]
        .rule
        .as_ref()
        .map_or(report.sections[0].span.start, |r| r.start)
        .max(body_start.min(text.len()));
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..head_end]);
    for (position, &index) in order.iter().enumerate() {
        let (rule, content) = parts[index];
        let attrs = report.sections[index].attrs.as_deref();
        if position == 0 {
            // Only an attributed rule may lead.
            if let Some(attrs) = attrs {
                out.push_str(&rule_line(rule, attrs, eol));
            }
        } else {
            ensure_blank_line(&mut out, eol);
            match (rule, attrs) {
                (Some(rule), _) => out.push_str(&with_end(rule, eol)),
                (None, Some(attrs)) => out.push_str(&format!("--- {attrs}{eol}")),
                (None, None) => out.push_str(&format!("---{eol}")),
            }
        }
        out.push_str(content);
    }
    if !tail.is_empty() {
        if !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(tail);
    }
    // Check: same sections, blocks in the permuted order.
    let expected: Vec<String> = order
        .iter()
        .flat_map(|&index| {
            report
                .blocks
                .iter()
                .filter(move |b| b.section == index)
                .map(|b| normalise(&b.body_text))
        })
        .collect();
    let parsed = Report::parse(&out);
    if parsed.sections.len() != report.sections.len() {
        return Err(EditError::Verify(format!(
            "{} sections instead of {}",
            parsed.sections.len(),
            report.sections.len()
        )));
    }
    verify_bodies(&out, &expected, None)?;
    Ok(out)
}

/// The leading attributed rule for a section that moves to the top.
fn rule_line(rule: Option<&str>, attrs: &str, eol: &str) -> String {
    match rule {
        Some(rule) => with_end(rule, eol),
        None => format!("--- {attrs}{eol}"),
    }
}

fn with_end(line: &str, eol: &str) -> String {
    if line.ends_with('\n') {
        line.to_string()
    } else {
        format!("{line}{eol}")
    }
}

/// End `out` with a blank line, so a following `---` is a rule, never a
/// setext underline.
fn ensure_blank_line(out: &mut String, eol: &str) {
    if out.ends_with("\n\n") || out.ends_with("\r\n\r\n") {
        return;
    }
    if out.ends_with('\n') {
        out.push_str(eol);
    } else {
        out.push_str(eol);
        out.push_str(eol);
    }
}
