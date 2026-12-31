//! Editing reports: the writers behind the block editor, the
//! source view and report creation.
//!
//! Every writer here is a **minimal text edit**: it changes the bytes it is
//! about and leaves every other byte alone, then parses the result and checks
//! that it says what was asked (the same blocks, in the expected order, with
//! the expected bodies). A writer that can't be sure refuses with an
//! [`EditError`] rather than guess.
//!
//! | Writer | What it changes |
//! | --- | --- |
//! | [`rewrite_block`] | one block's body (source and displays), and drops its snapshot region when its id changes |
//! | [`insert_block`] | a new block after another one, or at the end, inline or as its own `---` section ([`insert_block_under`]: with a heading) |
//! | [`delete_block`] | one block, its snapshot region, and its section once that is empty |
//! | [`move_block`] | one block up or down: within its section, into the next one, or its whole section |
//! | [`move_section`] | one `---` section to another position (attributed rules move with their sections) |
//! | [`frontmatter::set_key`] | one frontmatter key (`journal:`, `title:`) |
//! | [`journal`] | `journal:` written relative to the report; `/x` made relative; rebased for a move |
//! | [`relocate`] | every report-relative path (`journal:`, `@args`, template `file=`, prose links) kept pointing at the same files when a report moves |
//!
//! The file wrappers ([`store`]) read the report with its [`Revision`]
//! and write back only if it is still that file. They also clean up after an
//! edit: snapshot files no longer linked, and `@args` files a block stopped
//! using when nothing else in the folder names them.
//!
//! Report creation ([`create`]): presets, the bundled gallery, starters from
//! the books, one-click tracker blocks, duplicates. Blocks ready to add, from
//! the books' spending: [`ready`]. The structured source builder is [`source`].
//!
//! [`Revision`]: ledgeline_core::vault::Revision

mod blocks;
pub mod create;
pub mod frontmatter;
pub mod journal;
pub mod ready;
pub mod rebase;
pub mod relocate;
mod sections;
pub mod source;
pub mod store;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::ops::Range;

use thiserror::Error;

pub use blocks::{
    Direction, Placement, delete_block, insert_block, insert_block_under, move_block,
    rewrite_block, rewrite_block_edit,
};
pub use sections::move_section;

use crate::report::{RegionKind, Report, line_span};

/// What an edit made: the new text, and the id of the block it was about
/// (the rewritten, inserted or moved block; `None` after a delete).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The whole new text.
    pub text: String,
    /// The block's id in the new text.
    pub id: Option<String>,
}

/// Why an edit wasn't made. The text is untouched.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EditError {
    /// No block has that id.
    #[error("the report has no block `{0}`; it may have changed, reload it")]
    NoBlock(String),
    /// The block is inside a list or a quote.
    #[error("block `{0}` is inside a list or a quote; edit it in the report source")]
    Nested(String),
    /// The block's fence is never closed.
    #[error("block `{0}`'s fence is never closed; close it in the report source first")]
    Unclosed(String),
    /// The new body has a line that would close the fence.
    #[error("the block text has a line of {0}; it would end the block early")]
    FenceInBody(String),
    /// The new body is empty.
    #[error("the block is empty: its first line should be a command such as `balance`")]
    EmptyBody,
    /// A new block's heading has a line break.
    #[error("a heading is one line of text")]
    Heading,
    /// No section with that index.
    #[error("the report has no section {0}")]
    NoSection(usize),
    /// Already first or last.
    #[error("the block is already {0}")]
    AtEdge(&'static str),
    /// The snapshot markers are malformed, so where user text ends isn't known.
    #[error("the report's snapshot markers are malformed; fix them in the report source first")]
    Markers,
    /// The frontmatter's layout is unusual (keys can't be matched to lines).
    #[error("the frontmatter's layout is unusual; edit it in the report source")]
    Frontmatter,
    /// The result didn't read back as intended.
    #[error("the edit didn't read back as intended ({0}); nothing was changed")]
    Verify(String),
}

/// The text's line ending: CRLF when it has any, else LF.
pub(crate) fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// `text` with every line end as `eol`.
pub(crate) fn with_eol(text: &str, eol: &str) -> String {
    let lf = text.replace("\r\n", "\n");
    if eol == "\n" {
        lf
    } else {
        lf.replace('\n', eol)
    }
}

/// Apply sorted, non-overlapping edits.
pub(crate) fn apply(text: &str, edits: &mut [(Range<usize>, String)]) -> String {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out =
        String::with_capacity(text.len() + edits.iter().map(|(_, t)| t.len()).sum::<usize>());
    let mut at = 0;
    for (range, replacement) in edits.iter() {
        out.push_str(&text[at..range.start.max(at)]);
        out.push_str(replacement);
        at = at.max(range.end);
    }
    out.push_str(&text[at..]);
    out
}

/// Remove snapshot regions whose block is gone, and image definitions for
/// ids no block has (the images region goes once it is empty). Leaves
/// everything else alone; the text is returned unchanged when there is
/// nothing dead.
pub(crate) fn drop_dead_snapshots(text: String) -> String {
    let report = Report::parse(&text);
    if report.snapshots.malformed {
        return text;
    }
    let live: BTreeSet<&str> = report.blocks.iter().map(|b| b.id.as_str()).collect();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for region in &report.snapshots.regions {
        match &region.kind {
            RegionKind::Snapshot(id) if !live.contains(id.as_str()) => {
                edits.push((region.span.clone(), String::new()));
            }
            RegionKind::Images => {
                let inner = &text[region.inner.clone()];
                let mut kept = String::with_capacity(inner.len());
                let mut any = false;
                let mut dropped = false;
                for line in inner.split_inclusive('\n') {
                    let id = line
                        .strip_prefix('[')
                        .and_then(|l| l.split_once("]:"))
                        .map(|(id, _)| id);
                    match id {
                        Some(id) if !live.contains(id) => dropped = true,
                        Some(_) => {
                            any = true;
                            kept.push_str(line);
                        }
                        None => kept.push_str(line),
                    }
                }
                if !dropped {
                    continue;
                }
                if any {
                    edits.push((region.inner.clone(), kept));
                } else {
                    edits.push((region.span.clone(), String::new()));
                }
            }
            RegionKind::Snapshot(_) => {}
        }
    }
    if edits.is_empty() {
        return text;
    }
    let out = apply(&text, &mut edits);
    tidy_blank_runs(out)
}

/// Collapse runs of three or more blank lines at the end of the text, which
/// removing a trailing region can leave.
fn tidy_blank_runs(text: String) -> String {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.len() == text.len() {
        return text;
    }
    let eol = eol_of(&text);
    format!("{trimmed}{eol}")
}

/// The ids a report's images region links as files (not `data:` URIs): the
/// snapshot files the text still needs.
pub(crate) fn linked_snapshot_files(report: &Report) -> BTreeSet<String> {
    report
        .snapshots
        .images()
        .map(|region| {
            report.text[region.inner.clone()]
                .lines()
                .filter_map(|line| {
                    let (id, rest) = line.strip_prefix('[')?.split_once("]:")?;
                    (!rest.trim_start().starts_with("data:")).then(|| id.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The span a block occupies with its own snapshot region when that region
/// follows its closing fence directly: from the start of the opening fence
/// line through the region (or the closing fence line).
pub(crate) fn block_chunk(report: &Report, ordinal: usize) -> Range<usize> {
    let block = &report.blocks[ordinal];
    let text = report.text.as_str();
    let start = line_span(text, block.fence.start).start;
    let close = line_span(
        text,
        block.fence.end.saturating_sub(1).max(block.fence.start),
    );
    let mut end = close.end;
    if let Some(region) = report.snapshot(&block.id)
        && region.span.start == end
    {
        end = region.span.end;
    }
    start..end
}
