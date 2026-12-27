//! Block writers: rewrite, insert, delete and move one `ledgeline-report`
//! block as a minimal text edit (see the [module docs](super)).

use std::ops::Range;

use super::sections::reorder_sections;
use super::{EditError, Edited, apply, block_chunk, drop_dead_snapshots, eol_of, with_eol};
use crate::grammar::normalise;
use crate::report::{FENCE_LANGUAGE, Report, line_span};

/// Up or down, for [`move_block`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Toward the start of the report.
    Up,
    /// Toward the end.
    Down,
}

/// Where [`insert_block`] puts a new block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    /// As the report is laid out: its own `---` section in a dashboard or
    /// slides report, or when the block it follows has a section to itself;
    /// otherwise inline.
    #[default]
    Auto,
    /// In the same section, right after the block (and its snapshot).
    Inline,
    /// As a new `---` section after the block's section.
    Section,
}

/// Rewrite block `id`'s body (its source and display blocks) and return the
/// new report text. The simple form of [`rewrite_block_edit`].
///
/// `body` is what goes between the fences; a whole fenced block
/// (```` ```ledgeline-report … ``` ````) is accepted too. Line ends follow
/// the report's. The block keeps its fence and indentation; its snapshot
/// region is dropped when its id changes (the result it showed is no longer
/// the block's), together with its image definition.
///
/// # Errors
/// [`EditError`]: no such block, a nested or unclosed one, a body that
/// would close the fence or is empty, or a result that didn't read back.
pub fn rewrite_block(text: &str, id: &str, body: &str) -> Result<String, EditError> {
    rewrite_block_edit(text, id, body).map(|e| e.text)
}

/// [`rewrite_block`], with the block's new id.
///
/// # Errors
/// As [`rewrite_block`].
pub fn rewrite_block_edit(text: &str, id: &str, body: &str) -> Result<Edited, EditError> {
    let report = Report::parse(text);
    let block = report
        .block(id)
        .ok_or_else(|| EditError::NoBlock(id.to_string()))?;
    usable(&report, block.ordinal)?;
    let body = prepare_body(body)?;
    let opening = &text[line_span(text, block.fence.start)];
    let indent = opening.len() - opening.trim_start_matches(' ').len();
    let (mark, width) = fence_mark(opening.trim_start());
    if let Some(line) = closing_line(&body, mark, width) {
        return Err(EditError::FenceInBody(format!("`{}`", line.trim())));
    }
    let eol = eol_of(text);
    let indented: String = body
        .split_inclusive('\n')
        .map(|line| {
            if line.trim().is_empty() || indent == 0 {
                line.to_string()
            } else {
                format!("{}{line}", " ".repeat(indent))
            }
        })
        .collect();
    let start = line_span(text, block.fence.start).end;
    let end = closing_span(text, &block.fence).start;
    let mut edits = vec![(start..end, with_eol(&indented, eol))];
    let new_text = drop_dead_snapshots(apply(text, &mut edits));
    let ordinal = block.ordinal;
    let expected: Vec<String> = report
        .blocks
        .iter()
        .map(|b| {
            if b.ordinal == ordinal {
                normalise(&body)
            } else {
                normalise(&b.body_text)
            }
        })
        .collect();
    let new_id = verify_bodies(&new_text, &expected, Some(ordinal))?;
    Ok(Edited {
        text: new_text,
        id: new_id,
    })
}

/// Insert a new block with `body` after block `after` (with its snapshot),
/// or at the end of the report (before the images region) when `after` is
/// `None`. Returns the new text and the new block's id.
///
/// # Errors
/// [`EditError`]: no such block, a nested one, an empty body, or a result
/// that didn't read back.
pub fn insert_block(
    text: &str,
    after: Option<&str>,
    body: &str,
    placement: Placement,
) -> Result<Edited, EditError> {
    insert_block_under(text, after, None, body, placement)
}

/// [`insert_block`], with a `## heading` above the block when it isn't
/// blank.
///
/// # Errors
/// As [`insert_block`], and [`EditError::Heading`] for more than one line.
pub fn insert_block_under(
    text: &str,
    after: Option<&str>,
    heading: Option<&str>,
    body: &str,
    placement: Placement,
) -> Result<Edited, EditError> {
    let heading = heading.map(str::trim).filter(|h| !h.is_empty());
    if heading.is_some_and(|h| h.contains(['\n', '\r'])) {
        return Err(EditError::Heading);
    }
    let report = Report::parse(text);
    if report.snapshots.malformed {
        return Err(EditError::Markers);
    }
    let reference = match after {
        Some(id) => {
            let block = report
                .block(id)
                .ok_or_else(|| EditError::NoBlock(id.to_string()))?;
            usable(&report, block.ordinal)?;
            Some(block.ordinal)
        }
        None => None,
    };
    let body = prepare_body(body)?;
    let eol = eol_of(text);
    let fenced = with_eol(&fenced_block(&body), eol);
    let as_section = match placement {
        Placement::Inline => false,
        Placement::Section => true,
        Placement::Auto => {
            let laid_out = report.frontmatter.grid_template.is_some()
                || report
                    .frontmatter
                    .style
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case("slides"));
            let last = reference.or_else(|| report.blocks.len().checked_sub(1));
            laid_out
                || (report.sections.len() > 1 && last.is_some_and(|o| alone_in_section(&report, o)))
        }
    };
    let images_start = report.snapshots.images().map(|r| r.span.start);
    let at = if as_section {
        let section = reference.map_or(report.sections.len() - 1, |o| report.blocks[o].section);
        let span = &report.sections[section].span;
        images_start
            .filter(|s| span.contains(s) || *s == span.end)
            .unwrap_or(span.end)
    } else {
        match reference {
            Some(ordinal) => block_chunk(&report, ordinal).end,
            None => images_start.unwrap_or(text.len()),
        }
    };
    let before = &text[..at];
    let after_text = &text[at..];
    let mut insert = String::new();
    insert.push_str(&blank_line_before(
        before,
        report.frontmatter.body_start(text),
        eol,
    ));
    if as_section {
        insert.push_str("---");
        insert.push_str(eol);
        insert.push_str(eol);
    }
    if let Some(heading) = heading {
        insert.push_str(&format!("## {heading}{eol}{eol}"));
    }
    insert.push_str(&fenced);
    if !after_text.is_empty() && !starts_with_blank_line(after_text) {
        insert.push_str(eol);
    }
    let mut edits = vec![(at..at, insert)];
    let new_text = apply(text, &mut edits);
    let new_ordinal = match reference {
        Some(o) if as_section => {
            let section = report.blocks[o].section;
            report
                .blocks
                .iter()
                .filter(|b| b.section <= section)
                .count()
        }
        Some(o) => o + 1,
        None => report.blocks.len(),
    };
    let mut expected: Vec<String> = report
        .blocks
        .iter()
        .map(|b| normalise(&b.body_text))
        .collect();
    expected.insert(new_ordinal, normalise(&body));
    let id = verify_bodies(&new_text, &expected, Some(new_ordinal))?;
    Ok(Edited { text: new_text, id })
}

/// Delete block `id`, its snapshot region and image definition, and its
/// section when nothing else is left in it.
///
/// # Errors
/// [`EditError`]: no such block, a nested or unclosed one, or a result that
/// didn't read back.
pub fn delete_block(text: &str, id: &str) -> Result<Edited, EditError> {
    let report = Report::parse(text);
    let block = report
        .block(id)
        .ok_or_else(|| EditError::NoBlock(id.to_string()))?;
    usable(&report, block.ordinal)?;
    let eol = eol_of(text);
    let chunk = removal(text, block_chunk(&report, block.ordinal), eol);
    let section = &report.sections[block.section];
    let images = report.snapshots.images().map(|r| r.span.clone());
    let content_end = images
        .as_ref()
        .filter(|r| section.span.contains(&r.start))
        .map_or(section.span.end, |r| r.start);
    let left_over = format!(
        "{}{}",
        &text[section.span.start..chunk.start.max(section.span.start)],
        &text[chunk.end.min(content_end)..content_end]
    );
    let mut edits = if left_over.trim().is_empty() && report.sections.len() > 1 {
        if block.section > 0 {
            let rule = section.rule.clone().unwrap_or(section.span.clone());
            vec![(rule.start..content_end, String::new())]
        } else {
            // The first section goes; the next one's rule with it, its
            // attributes kept as a leading attributed rule.
            let next = &report.sections[1];
            let start = section
                .rule
                .as_ref()
                .map_or(section.span.start, |r| r.start);
            let lead = next
                .attrs
                .as_ref()
                .map(|attrs| format!("--- {attrs}{eol}"))
                .unwrap_or_default();
            vec![(start..next.span.start, lead)]
        }
    } else {
        vec![(chunk, String::new())]
    };
    let new_text = drop_dead_snapshots(apply(text, &mut edits));
    let expected: Vec<String> = report
        .blocks
        .iter()
        .filter(|b| b.ordinal != block.ordinal)
        .map(|b| normalise(&b.body_text))
        .collect();
    verify_bodies(&new_text, &expected, None)?;
    Ok(Edited {
        text: new_text,
        id: None,
    })
}

/// Move block `id` one step: past its neighbour in the same section; or,
/// at the edge of a section it shares, into the next section; or, alone in
/// its section, the whole section past the next one (moving
/// blocks moves `---` sections, attributed rules with them).
///
/// # Errors
/// [`EditError::AtEdge`] when there is nowhere to go, and the others as
/// [`delete_block`].
pub fn move_block(text: &str, id: &str, direction: Direction) -> Result<Edited, EditError> {
    let report = Report::parse(text);
    if report.snapshots.malformed {
        return Err(EditError::Markers);
    }
    let block = report
        .block(id)
        .ok_or_else(|| EditError::NoBlock(id.to_string()))?;
    usable(&report, block.ordinal)?;
    let ordinal = block.ordinal;
    let section = block.section;
    let neighbour = match direction {
        Direction::Up => ordinal.checked_sub(1),
        Direction::Down => Some(ordinal + 1).filter(|n| *n < report.blocks.len()),
    };
    let edge = match direction {
        Direction::Up => "first",
        Direction::Down => "last",
    };
    let bodies: Vec<String> = report
        .blocks
        .iter()
        .map(|b| normalise(&b.body_text))
        .collect();
    let eol = eol_of(text);

    // Past its neighbour in the same section.
    if let Some(n) = neighbour.filter(|n| report.blocks[*n].section == section) {
        usable(&report, n)?;
        let (first, second) = if n < ordinal {
            (n, ordinal)
        } else {
            (ordinal, n)
        };
        let a = block_chunk(&report, first);
        let b = block_chunk(&report, second);
        let mut edits = vec![
            (a.clone(), text[b.clone()].to_string()),
            (b, text[a].to_string()),
        ];
        let new_text = apply(text, &mut edits);
        let mut expected = bodies;
        expected.swap(first, second);
        let id = verify_bodies(&new_text, &expected, Some(n))?;
        return Ok(Edited { text: new_text, id });
    }

    let target = match direction {
        Direction::Up => section.checked_sub(1),
        Direction::Down => Some(section + 1).filter(|s| *s < report.sections.len()),
    }
    .ok_or(EditError::AtEdge(edge))?;

    // Alone: the whole section moves.
    if alone_in_section(&report, ordinal) {
        let mut order: Vec<usize> = (0..report.sections.len()).collect();
        order.swap(section, target);
        let new_text = reorder_sections(&report, &order)?;
        let id = Report::parse(&new_text)
            .blocks
            .iter()
            .find(|b| normalise(&b.body_text) == bodies[ordinal])
            .map(|b| b.id.clone());
        return Ok(Edited { text: new_text, id });
    }

    // Shared: into the next section, at its near end.
    let chunk = block_chunk(&report, ordinal);
    let moved = text[chunk.clone()]
        .trim_end_matches(['\r', '\n'])
        .to_string();
    let removed = removal(text, chunk, eol);
    let span = &report.sections[target].span;
    let insert = match direction {
        Direction::Up => {
            let at = span.start + text[span.clone()].trim_end().len();
            let lead = if text[..at].ends_with('\n') {
                eol.to_string()
            } else {
                format!("{eol}{eol}")
            };
            (at..at, format!("{lead}{moved}"))
        }
        Direction::Down => {
            let content = &text[span.clone()];
            let at = span.start + (content.len() - content.trim_start_matches(['\r', '\n']).len());
            (at..at, format!("{moved}{eol}{eol}"))
        }
    };
    let mut edits = vec![(removed, String::new()), insert];
    let new_text = apply(text, &mut edits);
    let id = verify_bodies(&new_text, &bodies, Some(ordinal))?;
    Ok(Edited { text: new_text, id })
}

/// Refuse blocks a plain-lines edit can't handle.
fn usable(report: &Report, ordinal: usize) -> Result<(), EditError> {
    let block = &report.blocks[ordinal];
    if block.nested {
        return Err(EditError::Nested(block.id.clone()));
    }
    let close = closing_span(&report.text, &block.fence);
    let (mark, width) =
        fence_mark(report.text[line_span(&report.text, block.fence.start)].trim_start());
    let closing = report.text[close].trim();
    let closed = close_line_is_fence(closing, mark, width)
        && line_span(&report.text, block.fence.start).start
            != line_span(&report.text, block.fence.end.saturating_sub(1)).start;
    if !closed {
        return Err(EditError::Unclosed(block.id.clone()));
    }
    if report.snapshots.malformed {
        return Err(EditError::Markers);
    }
    Ok(())
}

/// The closing fence line of a fence span.
fn closing_span(text: &str, fence: &Range<usize>) -> Range<usize> {
    line_span(text, fence.end.saturating_sub(1).max(fence.start))
}

/// The marker character and width of an opening fence line (trimmed).
fn fence_mark(opening: &str) -> (char, usize) {
    let mark = opening
        .chars()
        .next()
        .filter(|c| matches!(c, '`' | '~'))
        .unwrap_or('`');
    (
        mark,
        opening.chars().take_while(|&c| c == mark).count().max(3),
    )
}

fn close_line_is_fence(line: &str, mark: char, width: usize) -> bool {
    !line.is_empty() && line.chars().all(|c| c == mark) && line.chars().count() >= width
}

/// A line of `body` that would close a fence of `width` `mark`s.
fn closing_line(body: &str, mark: char, width: usize) -> Option<&str> {
    body.lines()
        .find(|line| close_line_is_fence(line.trim(), mark, width))
}

/// A body as written into a file: LF line ends, a wrapping fence taken off,
/// blank lines at either end dropped, one final line end. Refuses an empty
/// one.
pub(crate) fn prepare_body(body: &str) -> Result<String, EditError> {
    let lf = body.replace("\r\n", "\n");
    let mut lines: Vec<&str> = lf.lines().collect();
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if let Some(first) = lines.first().map(|l| l.trim())
        && matches!(first.chars().next(), Some('`' | '~'))
    {
        let (mark, width) = fence_mark(first);
        let info = first.trim_start_matches(mark).trim();
        if info == FENCE_LANGUAGE {
            lines.remove(0);
            if lines
                .last()
                .is_some_and(|l| close_line_is_fence(l.trim(), mark, width))
            {
                lines.pop();
            }
            while lines.first().is_some_and(|l| l.trim().is_empty()) {
                lines.remove(0);
            }
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
        }
    }
    if lines.is_empty() {
        return Err(EditError::EmptyBody);
    }
    let mut out = lines
        .iter()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    Ok(out)
}

/// `body` in a new fence, long enough that no line of the body closes it.
pub(crate) fn fenced_block(body: &str) -> String {
    let longest = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.chars().all(|c| c == '`'))
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{FENCE_LANGUAGE}\n{body}{fence}\n")
}

fn alone_in_section(report: &Report, ordinal: usize) -> bool {
    let section = report.blocks[ordinal].section;
    report
        .blocks
        .iter()
        .filter(|b| b.section == section)
        .count()
        == 1
}

/// What to put before an insertion so the inserted text starts after a
/// blank line (a `---` straight under text would be a setext heading).
fn blank_line_before(before: &str, body_start: usize, eol: &str) -> String {
    if before.len() <= body_start || before.ends_with("\n\n") || before.ends_with("\r\n\r\n") {
        String::new()
    } else if before.ends_with('\n') {
        eol.to_string()
    } else {
        format!("{eol}{eol}")
    }
}

fn starts_with_blank_line(text: &str) -> bool {
    text.starts_with('\n') || text.starts_with("\r\n")
}

/// The span to remove for `chunk`, with one of the blank lines around it
/// when it sits between two.
fn removal(text: &str, chunk: Range<usize>, eol: &str) -> Range<usize> {
    let before_blank = text[..chunk.start].ends_with("\n\n")
        || text[..chunk.start].ends_with("\r\n\r\n")
        || chunk.start == 0;
    if before_blank && text[chunk.end..].starts_with(eol) {
        chunk.start..chunk.end + eol.len()
    } else {
        chunk
    }
}

/// Parse `text` and check its blocks' bodies are `expected` (normalised),
/// in order. The id of the block at `ordinal`, if asked.
pub(crate) fn verify_bodies(
    text: &str,
    expected: &[String],
    ordinal: Option<usize>,
) -> Result<Option<String>, EditError> {
    let report = Report::parse(text);
    let got: Vec<String> = report
        .blocks
        .iter()
        .map(|b| normalise(&b.body_text))
        .collect();
    if got.len() != expected.len() {
        return Err(EditError::Verify(format!(
            "{} blocks instead of {}",
            got.len(),
            expected.len()
        )));
    }
    if let Some(at) = got.iter().zip(expected).position(|(g, e)| g != e) {
        return Err(EditError::Verify(format!("block {} differs", at + 1)));
    }
    Ok(ordinal
        .and_then(|o| report.blocks.get(o))
        .map(|b| b.id.clone()))
}
