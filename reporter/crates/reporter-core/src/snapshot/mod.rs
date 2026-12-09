//! Snapshots embedded in a report (plan 57 §5): each block's result written
//! after its fence, so any markdown viewer shows it.
//!
//! ````text
//! ```ledgeline-report
//! bal expenses --pivot color
//!
//! Pie
//! ```
//! <!-- ledgeline-report:begin lr-3f2a91c0 -->
//! ![Pie chart of …][lr-3f2a91c0]
//!
//! <!-- ledgeline-report:data -->
//! | Color | Amount |
//! | --- | ---: |
//! | blue | $120.00 |
//!
//! <!-- /ledgeline-report:data -->
//! <!-- ledgeline-report:end lr-3f2a91c0 -->
//! …
//! <!-- ledgeline-report:images -->
//! [lr-3f2a91c0]: data:image/svg+xml;base64,PHN2Zy…
//! <!-- /ledgeline-report:images -->
//! ````
//!
//! # What a region holds
//!
//! - **A chart** (any display that draws one): the image reference first,
//!   then the table inside `ledgeline-report:data` markers, which MBR folds
//!   behind "Show data" in a `type: report` note (MD3b). Several charts in a
//!   block are one stacked image.
//! - **A template block** (§11): its sanitised HTML inline (one HTML block,
//!   no blank line), then the table as data.
//! - **A table only** (Table display, or a chart over
//!   [`MAX_SVG_BYTES`], with a warning): the table, no data markers, so it
//!   always shows.
//! - **An error**: a `> [!CAUTION]` callout with the (already redacted)
//!   message.
//!
//! Images are link references defined in one trailing `ledgeline-report:images`
//! region: `data:` URIs in `inline` mode, `<stem>.snapshots/<id>.svg` paths
//! in `files` mode ([`SnapshotImages`]).
//!
//! # Minimal, idempotent edits ([`embed`])
//!
//! A region is inserted directly after its block's closing fence line, so
//! stripping it ([`crate::strip_snapshots`]) gives back exactly the text it
//! was inserted into. An existing region (matched by id) is replaced in
//! place, wherever the author moved it; a region whose block is gone, and a
//! second region for one id, is removed; the images region is rebuilt in
//! place or appended at the end. Every other byte is left alone, and the
//! same results give the same bytes, so a second run changes nothing.
//! Malformed markers (unterminated, stray, mismatched) stop the whole edit:
//! the writer never guesses where user text ends. Only when the body
//! changed is frontmatter `modified:` set (one line replaced, or inserted
//! before the closing `---`).
//!
//! Writing to the vault, the files mode's SVG files, their cleanup and the
//! orphan folders are in [`store`].

pub mod store;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use base64::Engine as _;
use thiserror::Error;

use crate::Warning;
use crate::blocks::KindId;
use crate::render::BlockRender;
use crate::report::{Block, Region, RegionKind, Report, SnapshotImages, line_span};
use crate::table::DataTable;
use crate::template::WRAPPER_CLASS;

pub use store::{
    Changes, StoreError, orphan_folders, prune_folder, resolve_images, snapshots_folder, write,
};

/// A chart larger than this (bytes of SVG) is left out of the snapshot,
/// with a warning; the table still is.
pub const MAX_SVG_BYTES: usize = 200 * 1024;

/// The folder suffix for `files` mode: `<report stem>.snapshots/`.
pub const FOLDER_SUFFIX: &str = ".snapshots";

/// One block's result, as the caller got it.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// It ran and rendered.
    Rendered(Box<RenderedBlock>),
    /// It failed; the message is already redacted.
    Failed(String),
}

/// A block that ran: its displays rendered (snapshot colours) and its table.
#[derive(Debug, Clone)]
pub struct RenderedBlock {
    /// The block's displays rendered.
    pub render: BlockRender,
    /// Its table.
    pub table: DataTable,
}

impl Outcome {
    /// A block that ran.
    #[must_use]
    pub fn rendered(render: BlockRender, table: DataTable) -> Self {
        Self::Rendered(Box::new(RenderedBlock { render, table }))
    }
}

/// How to embed.
pub struct Request<'a> {
    /// Inline `data:` images or files beside the report.
    pub images: SnapshotImages,
    /// The report's file name without `.md` (`files` mode links
    /// `<stem>.snapshots/<id>.svg`).
    pub report_stem: &'a str,
    /// The time for `modified:` (ISO 8601 with offset); asked only when the
    /// body changed.
    pub now: &'a dyn Fn() -> String,
}

/// The new text and what goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embedded {
    /// The whole new text (the old text when nothing changed).
    pub text: String,
    /// Whether `text` differs from the report's.
    pub changed: bool,
    /// `files` mode: the SVG files the new text needs, by block id.
    pub files: BTreeMap<String, String>,
    /// `files` mode: every block id whose file the new text links (also
    /// links kept from blocks that weren't run). Cleanup keeps exactly these.
    pub referenced: BTreeSet<String>,
    /// Blocks left without a snapshot and why (nested, unterminated fence,
    /// an image too large), `modified:` not updated.
    pub warnings: Vec<Warning>,
}

/// Why nothing was embedded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EmbedError {
    /// Malformed snapshot markers: the text is left alone.
    #[error(
        "the snapshot markers are malformed ({}); fix or remove them and run again",
        .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
    )]
    Markers(Vec<Warning>),
}

/// The marker lines.
fn begin(id: &str) -> String {
    format!("<!-- ledgeline-report:begin {id} -->")
}
fn end(id: &str) -> String {
    format!("<!-- ledgeline-report:end {id} -->")
}
const DATA_BEGIN: &str = "<!-- ledgeline-report:data -->";
const DATA_END: &str = "<!-- /ledgeline-report:data -->";
const IMAGES_BEGIN: &str = "<!-- ledgeline-report:images -->";
const IMAGES_END: &str = "<!-- /ledgeline-report:images -->";

/// Embed `outcomes` (by block id) into `report`. A block with no outcome
/// keeps whatever region it has. See the [module docs](self).
///
/// # Errors
/// [`EmbedError::Markers`] when the report's markers are malformed.
pub fn embed(
    report: &Report,
    outcomes: &BTreeMap<String, Outcome>,
    request: &Request<'_>,
) -> Result<Embedded, EmbedError> {
    if report.snapshots.malformed {
        return Err(EmbedError::Markers(report.snapshots.warnings.clone()));
    }
    let text = report.text.as_str();
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let old_defs = image_definitions(text, report.snapshots.images());
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut warnings = Vec::new();
    let mut files = BTreeMap::new();
    let mut referenced = BTreeSet::new();
    let mut defs: Vec<String> = Vec::new();

    for block in &report.blocks {
        let existing = report.snapshots.region(&block.id);
        let keep_old_def = |defs: &mut Vec<String>, referenced: &mut BTreeSet<String>| {
            if let Some(line) = old_defs.get(&block.id) {
                if !line.contains("data:") {
                    referenced.insert(block.id.clone());
                }
                defs.push(line.clone());
            }
        };
        let Some(outcome) = outcomes.get(&block.id) else {
            keep_old_def(&mut defs, &mut referenced);
            continue;
        };
        let skip = if block.nested {
            Some("it is inside a list or quote")
        } else if !closed_fence(text, &block.fence) {
            Some("its fence is never closed")
        } else {
            None
        };
        if let Some(why) = skip {
            warnings.push(Warning::new(
                Some(block.line),
                format!("{}: no snapshot: {why}", block.id),
            ));
            keep_old_def(&mut defs, &mut referenced);
            continue;
        }
        let built = region(block, outcome, request, eol, &mut warnings);
        if let Some((def, svg)) = built.image {
            if request.images == SnapshotImages::Files {
                files.insert(block.id.clone(), svg);
                referenced.insert(block.id.clone());
            }
            defs.push(def);
        }
        match existing {
            Some(region) => {
                if text[region.span.clone()] != built.text {
                    edits.push((region.span.clone(), built.text));
                }
            }
            None => {
                // After the closing fence's line (its range may stop short
                // of the line break).
                let at = line_span(
                    text,
                    block.fence.end.saturating_sub(1).max(block.fence.start),
                )
                .end;
                let lead = if text[..at].ends_with('\n') { "" } else { eol };
                edits.push((at..at, format!("{lead}{}", built.text)));
            }
        }
    }

    // Regions whose block is gone, and repeats of one id.
    let mut seen = BTreeSet::new();
    for region in &report.snapshots.regions {
        let RegionKind::Snapshot(id) = &region.kind else {
            continue;
        };
        let first = seen.insert(id.clone());
        if !first || report.block(id).is_none() {
            edits.push((region.span.clone(), String::new()));
        }
    }
    images_edit(text, report, &defs, eol, &mut edits);

    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let body = apply(text, &edits);
    let changed = body != text;
    let text = if changed {
        match modified_edit(report, &(request.now)(), eol) {
            Ok(edit) => {
                let mut all = edits;
                all.push(edit);
                all.sort_by_key(|(range, _)| (range.start, range.end));
                apply(text, &all)
            }
            Err(why) => {
                warnings.push(Warning::new(None, why));
                body
            }
        }
    } else {
        body
    };
    Ok(Embedded {
        text,
        changed,
        files,
        referenced,
        warnings,
    })
}

/// A region's text and its image (definition line, SVG).
struct Built {
    text: String,
    image: Option<(String, String)>,
}

fn region(
    block: &Block,
    outcome: &Outcome,
    request: &Request<'_>,
    eol: &str,
    warnings: &mut Vec<Warning>,
) -> Built {
    let id = &block.id;
    let mut lines = vec![begin(id)];
    let mut image = None;
    match outcome {
        Outcome::Failed(message) => {
            lines.push("> [!CAUTION]".to_string());
            for line in message.lines() {
                // Messages quote flags and paths in backticks: kept as code.
                let line = escape(line.trim_end(), true);
                lines.push(if line.is_empty() {
                    ">".to_string()
                } else {
                    format!("> {line}")
                });
            }
        }
        Outcome::Rendered(done) => {
            let RenderedBlock { render, table } = done.as_ref();
            let svg = render.svg.as_deref().filter(|svg| {
                let fits = svg.len() <= MAX_SVG_BYTES;
                if !fits {
                    warnings.push(Warning::new(
                        Some(block.line),
                        format!(
                            "{id}: the chart is {} KB, over the snapshot limit of {} KB; only the table is embedded",
                            svg.len() / 1024,
                            MAX_SVG_BYTES / 1024
                        ),
                    ));
                }
                fits
            });
            let templates: Vec<&str> = render
                .parts
                .iter()
                .filter(|p| p.kind == KindId::Template)
                .filter_map(|p| p.html.as_deref())
                .filter(|h| h.starts_with(&format!("<div class=\"{WRAPPER_CLASS}\"")))
                .collect();
            if let Some(svg) = svg {
                let alt = if render.alt_text.trim().is_empty() {
                    "Chart".to_string()
                } else {
                    escape(&render.alt_text, false)
                };
                lines.push(format!("![{alt}][{id}]"));
                lines.push(String::new());
                let destination = match request.images {
                    SnapshotImages::Inline => format!(
                        "data:image/svg+xml;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(svg)
                    ),
                    SnapshotImages::Files => file_link(request.report_stem, id),
                };
                image = Some((format!("[{id}]: {destination}"), format!("{svg}\n")));
            }
            for html in &templates {
                lines.extend(html.lines().map(str::to_string));
                lines.push(String::new());
            }
            let hidden = image.is_some() || !templates.is_empty();
            if hidden {
                lines.push(DATA_BEGIN.to_string());
            }
            // MERGE SEAM (render fixes): a `Table group=` display's markdown
            // is grouped as its HTML is.
            let grouped = crate::render::grouped_table(&block.body, table);
            let table = grouped.as_ref().unwrap_or(table);
            lines.extend(table.to_markdown().lines().map(str::to_string));
            lines.push(String::new());
            if hidden {
                lines.push(DATA_END.to_string());
            }
        }
    }
    lines.push(end(id));
    let mut text = lines.join(eol);
    text.push_str(eol);
    Built { text, image }
}

/// The images region: rebuilt in place, appended, or removed.
fn images_edit(
    text: &str,
    report: &Report,
    defs: &[String],
    eol: &str,
    edits: &mut Vec<(Range<usize>, String)>,
) {
    let existing = report.snapshots.images();
    let wanted = (!defs.is_empty()).then(|| {
        let mut region = vec![IMAGES_BEGIN.to_string()];
        region.extend(defs.iter().cloned());
        region.push(IMAGES_END.to_string());
        let mut out = region.join(eol);
        out.push_str(eol);
        out
    });
    // Later images regions are repeats: removed.
    for extra in report
        .snapshots
        .regions
        .iter()
        .filter(|r| r.kind == RegionKind::Images)
        .skip(1)
    {
        edits.push((extra.span.clone(), String::new()));
    }
    match (existing, wanted) {
        (Some(region), Some(wanted)) => {
            if text[region.span.clone()] != wanted {
                edits.push((region.span.clone(), wanted));
            }
        }
        (Some(region), None) => edits.push((region.span.clone(), String::new())),
        (None, Some(wanted)) => {
            let at = text.len();
            let lead = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                eol
            };
            edits.push((at..at, format!("{lead}{wanted}")));
        }
        (None, None) => {}
    }
}

/// `[id]: destination` lines in the images region, by id, as written.
fn image_definitions(text: &str, images: Option<&Region>) -> BTreeMap<String, String> {
    images
        .map(|region| {
            text[region.inner.clone()]
                .lines()
                .filter_map(|line| {
                    let line = line.trim_end();
                    let id = line.strip_prefix('[')?.split_once("]:")?.0;
                    Some((id.to_string(), line.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `files` mode's link: `<stem>.snapshots/<id>.svg`, percent-encoded so any
/// file name is a valid markdown link destination.
#[must_use]
pub fn file_link(stem: &str, id: &str) -> String {
    let mut out = String::new();
    for byte in format!("{stem}{FOLDER_SUFFIX}/{id}.svg").bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether the fence at `fence` has a closing fence line (an unterminated
/// one runs to the end of the document, and anything put after it would be
/// inside it).
pub(crate) fn closed_fence(text: &str, fence: &Range<usize>) -> bool {
    let block = text[fence.clone()].trim_end_matches(['\r', '\n']);
    let mut lines = block.lines();
    let Some(open) = lines.next().map(str::trim_start) else {
        return false;
    };
    let Some(mark) = open.chars().next().filter(|c| matches!(c, '`' | '~')) else {
        return false;
    };
    let width = open.chars().take_while(|&c| c == mark).count();
    lines.last().is_some_and(|close| {
        let close = close.trim();
        close.chars().all(|c| c == mark) && close.chars().count() >= width
    })
}

/// The `modified:` edit (in the original text's offsets).
fn modified_edit(report: &Report, now: &str, eol: &str) -> Result<(Range<usize>, String), String> {
    let frontmatter = &report.frontmatter;
    let Some(located) = &frontmatter.located else {
        return Err("the report has no frontmatter; `modified:` not added".to_string());
    };
    if frontmatter.entries.is_empty() {
        return Err("the frontmatter's layout is unusual; `modified:` not updated".to_string());
    }
    let line = format!("modified: {now}");
    match frontmatter.entries.iter().find(|e| e.key == "modified") {
        Some(entry) => {
            let old = &report.text[entry.span.clone()];
            let ending = if old.ends_with("\r\n") {
                "\r\n"
            } else if old.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            Ok((entry.span.clone(), format!("{line}{ending}")))
        }
        None => {
            let at = located.content.end;
            Ok((at..at, format!("{line}{eol}")))
        }
    }
}

/// Apply sorted, non-overlapping edits.
fn apply(text: &str, edits: &[(Range<usize>, String)]) -> String {
    let mut out =
        String::with_capacity(text.len() + edits.iter().map(|(_, t)| t.len()).sum::<usize>());
    let mut at = 0;
    for (range, replacement) in edits {
        debug_assert!(range.start >= at, "overlapping snapshot edits");
        out.push_str(&text[at..range.start.max(at)]);
        out.push_str(replacement);
        at = at.max(range.end);
    }
    out.push_str(&text[at..]);
    out
}

/// Markdown punctuation backslash-escaped, line breaks flattened: journal
/// text (alt text, error messages) shown as text. `code` keeps backticks,
/// so a message's quoted flags stay code spans (nothing inside one is
/// markup).
fn escape(text: &str, code: bool) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '`' if code => out.push(c),
                '\\' | '|' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '~' | '!' | '#' => {
                    out.push('\\');
                    out.push(c);
                }
                '\r' | '\n' => out.push(' '),
                c if c.is_control() => out.push(' '),
                _ => out.push(c),
            }
            out
        })
}
