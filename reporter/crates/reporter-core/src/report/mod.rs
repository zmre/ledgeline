//! A report file: frontmatter, `---` sections,
//! `ledgeline-report` blocks and snapshot regions, all as byte spans into the
//! original text so later phases can rewrite one block or one region and
//! leave every other byte alone.
//!
//! Sections split the way MBR renders them, because the same CommonMark
//! parser (pulldown-cmark, MBR's options) finds them:
//!
//! - only a **top-level** thematic break splits. A `---` inside a list, a
//!   quote or a fence doesn't, and a `---` directly under a line of text is a
//!   setext heading, not a break at all;
//! - a one-line paragraph `--- {attrs}` is MBR's **attributed rule**: it
//!   splits like `---` and its `{…}` text is kept for MBR's grid areas (MD1
//!   decides what it means). One that comes before any content styles the
//!   first section instead of opening a second, as in MBR.

pub mod frontmatter;
pub mod snapshots;
mod titles;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

pub use frontmatter::{Frontmatter, SnapshotImages, SnapshotMode};
pub use snapshots::{Region, RegionKind, SnapshotScan, strip_snapshots};
pub use titles::block_titles;

use crate::Warning;
use crate::grammar::{BlockBody, hashed_id, normalise};
use frontmatter::line_of;

/// The fence info string that marks a block.
pub const FENCE_LANGUAGE: &str = "ledgeline-report";

/// A report file, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The file's text, unchanged. Every span indexes into it.
    pub text: String,
    /// The frontmatter (empty when there is none).
    pub frontmatter: Frontmatter,
    /// The sections, at least one.
    pub sections: Vec<Section>,
    /// The `ledgeline-report` blocks, in order.
    pub blocks: Vec<Block>,
    /// The snapshot regions.
    pub snapshots: SnapshotScan,
    /// Frontmatter, id and snapshot-marker warnings, with file lines. Each
    /// block's own warnings are on [`Block::body`].
    pub warnings: Vec<Warning>,
}

/// A `---`-separated section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// From the end of the rule line that opens it (or the body start) to
    /// the start of the next rule line (or the end of the file).
    pub span: Range<usize>,
    /// The rule line that opens it, with its line end. For the first
    /// section, only a leading attributed rule.
    pub rule: Option<Range<usize>>,
    /// The `{…}` of an attributed rule (`--- {area=kpi}`), as written.
    pub attrs: Option<String>,
}

/// A `ledgeline-report` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// 0-based, in file order.
    pub ordinal: usize,
    /// The index of the section it is in.
    pub section: usize,
    /// The id: explicit, or hashed (with `-N` for identical blocks).
    pub id: String,
    /// The whole fence, opening line through closing fence.
    pub fence: Range<usize>,
    /// The body text's span. Empty (at the line after the opening fence) for
    /// an empty block. For a nested block it includes the container's line
    /// prefixes (`> `); [`Block::body_text`] doesn't.
    pub body_span: Range<usize>,
    /// The body text, as CommonMark reads it.
    pub body_text: String,
    /// Inside a list or quote, so it can't be rewritten as plain lines.
    pub nested: bool,
    /// The parsed body.
    pub body: BlockBody,
    /// The 1-based file line of the opening fence.
    pub line: usize,
}

impl Report {
    /// Parse a report file. Never fails: anything wrong is a warning (on the
    /// report or on the block it concerns) or, for a block's source, an
    /// error that [`BlockBody::data_spec`] reports when the block runs.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut warnings = Vec::new();
        let frontmatter = Frontmatter::parse(text, &mut warnings);
        // Snapshot regions are Reporter's output, not the author's source: a
        // fence or a rule inside one (a template's HTML, an error message)
        // is neither a block nor a section break.
        let snapshots = SnapshotScan::scan(text);
        let regions: Vec<Range<usize>> = snapshots.regions.iter().map(|r| r.span.clone()).collect();
        let (sections, raw_blocks) = scan(text, frontmatter.body_start(text), &regions);
        let blocks = assign_ids(text, raw_blocks, &mut warnings);
        warnings.extend(snapshots.warnings.iter().cloned());
        Self {
            text: text.to_string(),
            frontmatter,
            sections,
            blocks,
            snapshots,
            warnings,
        }
    }

    /// Whether the frontmatter says `type: report`.
    #[must_use]
    pub fn is_report(&self) -> bool {
        self.frontmatter.is_report()
    }

    /// The block with this id.
    #[must_use]
    pub fn block(&self, id: &str) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }

    /// The snapshot region for block `id`.
    #[must_use]
    pub fn snapshot(&self, id: &str) -> Option<&Region> {
        self.snapshots.region(id)
    }
}

/// A block before it has its id.
struct RawBlock {
    section: usize,
    fence: Range<usize>,
    body_span: Option<Range<usize>>,
    body_text: String,
    nested: bool,
}

/// The parser options MBR renders with (`Options::all()`), less the
/// metadata blocks: frontmatter is found by [`frontmatter::locate`] at byte 0
/// only, and the body is parsed after it.
pub(crate) fn options() -> Options {
    Options::all()
        - Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        - Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS
}

/// The CommonMark events of `text`'s body (after frontmatter or a BOM),
/// with ranges into `text`.
pub(crate) fn body_events(text: &str) -> impl Iterator<Item = (Event<'_>, Range<usize>)> {
    let start = frontmatter::locate(text).map_or_else(
        || if text.starts_with('\u{feff}') { 3 } else { 0 },
        |l| l.body_start,
    );
    Parser::new_ext(&text[start..], options())
        .into_offset_iter()
        .map(move |(event, range)| (event, range.start + start..range.end + start))
}

/// The line holding byte `at`, with its line end.
pub fn line_span(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let end = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
    start..end
}

/// The `{…}` of a one-line `--- {attrs}` paragraph, as MBR matches it (its
/// smart-punctuated text is `— {…}`: exactly three dashes, one space, then a
/// brace block to the end of the line).
fn rule_attrs(paragraph: &str) -> Option<&str> {
    let line = paragraph
        .trim_end_matches(['\r', '\n'])
        .trim_start_matches(' ');
    if line.contains('\n') {
        return None;
    }
    let rest = line.strip_prefix("---")?.strip_prefix(" {")?;
    rest.ends_with('}').then(|| &line[4..])
}

/// Walk the body once: sections and raw blocks, ignoring anything that
/// starts inside one of `regions` (snapshot regions).
fn scan(text: &str, body_start: usize, regions: &[Range<usize>]) -> (Vec<Section>, Vec<RawBlock>) {
    let in_region = |at: usize| regions.iter().any(|r| r.contains(&at));
    let mut sections = vec![Section {
        span: body_start..text.len(),
        rule: None,
        attrs: None,
    }];
    let mut blocks: Vec<RawBlock> = Vec::new();
    let mut open_block: Option<RawBlock> = None;
    // A top-level paragraph that may be an attributed rule: its line, and
    // its attrs, until an inline event other than text rules it out.
    let mut candidate: Option<(Range<usize>, String)> = None;
    let mut depth = 0usize;
    let mut seen_content = false;
    for (event, range) in body_events(text) {
        // Any inline event but text inside the candidate paragraph (a link,
        // emphasis, code) means MBR wouldn't match it: it is content.
        if candidate.is_some() && !matches!(event, Event::Text(_) | Event::End(TagEnd::Paragraph)) {
            candidate = None;
            seen_content = true;
        }
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    if matches!(tag, Tag::Paragraph)
                        && !in_region(range.start)
                        && let Some(attrs) = rule_attrs(&text[range.clone()])
                    {
                        candidate = Some((line_span(text, range.start), attrs.to_string()));
                    } else {
                        seen_content = true;
                    }
                }
                if let Tag::CodeBlock(CodeBlockKind::Fenced(info)) = &tag
                    && info.trim() == FENCE_LANGUAGE
                    && !in_region(range.start)
                {
                    open_block = Some(RawBlock {
                        section: sections.len() - 1,
                        fence: range.clone(),
                        body_span: None,
                        body_text: String::new(),
                        nested: depth > 0,
                    });
                }
                depth += 1;
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                if matches!(end, TagEnd::CodeBlock)
                    && let Some(block) = open_block.take()
                {
                    blocks.push(block);
                }
                if depth == 0
                    && matches!(end, TagEnd::Paragraph)
                    && let Some((line, attrs)) = candidate.take()
                {
                    if !seen_content && sections.len() == 1 && sections[0].attrs.is_none() {
                        sections[0].rule = Some(line);
                        sections[0].attrs = Some(attrs);
                    } else {
                        split(&mut sections, line, Some(attrs), text.len());
                        seen_content = true;
                    }
                }
            }
            Event::Text(body) if open_block.is_some() => {
                if let Some(block) = open_block.as_mut() {
                    block.body_text.push_str(&body);
                    let span = block.body_span.get_or_insert(range.clone());
                    span.end = range.end;
                }
            }
            Event::Rule if depth == 0 && !in_region(range.start) => {
                split(
                    &mut sections,
                    line_span(text, range.start),
                    None,
                    text.len(),
                );
                seen_content = true;
            }
            _ if depth == 0 => seen_content = true,
            _ => {}
        }
    }
    (sections, blocks)
}

fn split(sections: &mut Vec<Section>, line: Range<usize>, attrs: Option<String>, text_len: usize) {
    if let Some(last) = sections.last_mut() {
        last.span.end = line.start.max(last.span.start);
    }
    sections.push(Section {
        span: line.end..text_len,
        rule: Some(line),
        attrs,
    });
}

impl Block {
    /// The id written in the block, or [`text_id`](Self::text_id) without one:
    /// its [`id`](Self::id) before a repeat is numbered.
    #[must_use]
    pub fn own_id(&self) -> String {
        self.body
            .explicit_id
            .clone()
            .unwrap_or_else(|| self.text_id())
    }

    /// The id made from the block's text, whether or not one is written in it.
    #[must_use]
    pub fn text_id(&self) -> String {
        hashed_id(&normalise(&self.body_text))
    }
}

/// Give each block its id: an explicit `id=`, or the hash of its normalised
/// body; a repeat gets `-2`, `-3`… (and a warning when it was explicit).
fn assign_ids(text: &str, raw: Vec<RawBlock>, warnings: &mut Vec<Warning>) -> Vec<Block> {
    let mut used: HashSet<String> = HashSet::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    raw.into_iter()
        .enumerate()
        .map(|(ordinal, raw)| {
            let body = BlockBody::parse(&raw.body_text);
            let line = line_of(text, raw.fence.start);
            let base = body
                .explicit_id
                .clone()
                .unwrap_or_else(|| hashed_id(&normalise(&raw.body_text)));
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            let mut n = *count;
            let mut id = if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            while used.contains(&id) {
                n += 1;
                id = format!("{base}-{n}");
            }
            if body.explicit_id.is_some() && id != base {
                warnings.push(Warning::new(
                    Some(line),
                    format!("another block already has id `{base}`; this one is `{id}`"),
                ));
            }
            used.insert(id.clone());
            let body_span = raw.body_span.unwrap_or_else(|| {
                let after_fence_line = line_span(text, raw.fence.start).end.min(raw.fence.end);
                after_fence_line..after_fence_line
            });
            Block {
                ordinal,
                section: raw.section,
                id,
                fence: raw.fence,
                body_span,
                body_text: raw.body_text,
                nested: raw.nested,
                body,
                line,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
