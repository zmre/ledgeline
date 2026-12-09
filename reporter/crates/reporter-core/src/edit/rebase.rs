//! Saves over a file that changed only where snapshot writes write
//! (decisions 2026-12-09, item 2).
//!
//! An editor holds the revision it read. An auto snapshot write (or Refresh
//! snapshots) changes the file under it without changing anything the user
//! wrote: block regions, the images region, and the frontmatter `modified:`
//! line the snapshot writer sets. Such a change is not a conflict:
//!
//! - a block edit (save, add, delete, move, layout) is made again on the
//!   current text, where the block is found by its id;
//! - a whole-text save ([`rebase_text`]) keeps the user's text and takes the
//!   current snapshot parts wherever the user left them as they were.
//!
//! Anything else that changed is a real conflict, left to the client.

use std::ops::Range;

use crate::report::{Region, RegionKind, Report, line_span};
use crate::snapshot::closed_fence;

/// `text` without what snapshot writes own: every well-formed snapshot and
/// images region, and the frontmatter `modified:` entry; trailing line
/// breaks dropped (an appended region may bring one).
#[must_use]
pub fn snapshot_neutral(text: &str) -> String {
    let report = Report::parse(text);
    let mut cuts: Vec<Range<usize>> = report
        .snapshots
        .regions
        .iter()
        .map(|r| r.span.clone())
        .collect();
    if let Some(entry) = modified_entry(&report) {
        cuts.push(entry);
    }
    cuts.sort_by_key(|r| (r.start, r.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for cut in cuts {
        if cut.start < at {
            continue;
        }
        out.push_str(&text[at..cut.start]);
        at = cut.end;
    }
    out.push_str(&text[at..]);
    let kept = out.trim_end_matches(['\r', '\n']).len();
    out.truncate(kept);
    out
}

/// Whether `base` and `current` differ only in what snapshot writes own.
#[must_use]
pub fn differs_only_in_snapshots(base: &str, current: &str) -> bool {
    base == current || snapshot_neutral(base) == snapshot_neutral(current)
}

/// The user's whole text `draft` (edited from `base`) carried onto
/// `current`, when `base` and `current` differ only in snapshot parts; else
/// `None` (a real conflict).
///
/// The draft wins everywhere it differs from `base`. A snapshot part it
/// left exactly as `base` had it takes `current`'s: a block's region
/// (replaced, removed, or inserted after the block's closing fence when
/// `current` added one), the images region, and `modified:`.
#[must_use]
pub fn rebase_text(base: &str, draft: &str, current: &str) -> Option<String> {
    if !differs_only_in_snapshots(base, current) {
        return None;
    }
    if base == current || draft == base {
        return Some(if base == current { draft } else { current }.to_string());
    }
    let base_r = Report::parse(base);
    let draft_r = Report::parse(draft);
    let current_r = Report::parse(current);
    if draft_r.snapshots.malformed {
        // The draft's markers can't be matched safely: the user's text as is.
        return Some(draft.to_string());
    }
    let span = |report: &Report, region: &Region| report.text[region.span.clone()].to_string();
    let eol = if draft.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();

    // Block regions the draft kept as they were.
    for region in &draft_r.snapshots.regions {
        let RegionKind::Snapshot(id) = &region.kind else {
            continue;
        };
        let Some(was) = base_r.snapshots.region(id) else {
            continue;
        };
        if span(&draft_r, region) != span(&base_r, was) {
            continue;
        }
        let now = current_r
            .snapshots
            .region(id)
            .map(|r| span(&current_r, r))
            .unwrap_or_default();
        edits.push((region.span.clone(), now));
    }
    // Regions the current text added for a block the draft still has.
    for region in &current_r.snapshots.regions {
        let RegionKind::Snapshot(id) = &region.kind else {
            continue;
        };
        if base_r.snapshots.region(id).is_some() || draft_r.snapshots.region(id).is_some() {
            continue;
        }
        let Some(block) = draft_r.block(id) else {
            continue;
        };
        if block.nested || !closed_fence(draft, &block.fence) {
            continue;
        }
        let at = line_span(
            draft,
            block.fence.end.saturating_sub(1).max(block.fence.start),
        )
        .end;
        let lead = if draft[..at].ends_with('\n') { "" } else { eol };
        edits.push((at..at, format!("{lead}{}", span(&current_r, region))));
    }
    // The images region.
    let images = |r: &Report| r.snapshots.images().map(|i| span(r, i));
    match (draft_r.snapshots.images(), images(&base_r)) {
        (Some(region), Some(was)) if span(&draft_r, region) == was => {
            edits.push((region.span.clone(), images(&current_r).unwrap_or_default()));
        }
        (None, None) => {
            if let Some(now) = images(&current_r) {
                let lead = if draft.is_empty() || draft.ends_with('\n') {
                    ""
                } else {
                    eol
                };
                edits.push((draft.len()..draft.len(), format!("{lead}{now}")));
            }
        }
        _ => {}
    }
    // `modified:`.
    let modified = |r: &Report| modified_entry(r).map(|e| r.text[e].to_string());
    match (modified_entry(&draft_r), modified(&base_r)) {
        (Some(entry), Some(was)) if draft[entry.clone()] == was => {
            edits.push((entry, modified(&current_r).unwrap_or_default()));
        }
        (None, None) => {
            if let (Some(now), Some(located)) = (modified(&current_r), &draft_r.frontmatter.located)
                && !draft_r.frontmatter.entries.is_empty()
            {
                let at = located.content.end;
                edits.push((at..at, now));
            }
        }
        _ => {}
    }

    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(draft.len());
    let mut at = 0;
    for (range, replacement) in edits {
        if range.start < at {
            continue;
        }
        out.push_str(&draft[at..range.start]);
        out.push_str(&replacement);
        at = range.end;
    }
    out.push_str(&draft[at..]);
    Some(out)
}

/// The frontmatter `modified:` entry's span (its whole line).
fn modified_entry(report: &Report) -> Option<Range<usize>> {
    report
        .frontmatter
        .entries
        .iter()
        .find(|e| e.key == "modified")
        .map(|e| e.span.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "```ledgeline-report\nbal expenses\n\nBar\n```\n";

    fn id(text: &str) -> String {
        Report::parse(text).blocks[0].id.clone()
    }

    fn region(id: &str, inner: &str) -> String {
        format!(
            "<!-- ledgeline-report:begin {id} -->\n{inner}\n<!-- ledgeline-report:end {id} -->\n"
        )
    }

    fn images(defs: &str) -> String {
        format!("<!-- ledgeline-report:images -->\n{defs}\n<!-- /ledgeline-report:images -->\n")
    }

    /// The base text, and the same file after a snapshot write (a new
    /// region for the block, images, and `modified:`).
    fn base_and_snapshotted() -> (String, String) {
        let base = format!("---\ntype: report\n---\n\n# Money\n\n{BLOCK}\nProse.\n");
        let id = id(&base);
        let current = format!(
            "---\ntype: report\nmodified: 2026-12-09T10:00\n---\n\n# Money\n\n{BLOCK}{}\nProse.\n{}",
            region(&id, &format!("![chart][{id}]")),
            images(&format!("[{id}]: data:image/svg+xml;base64,AAA"))
        );
        (base, current)
    }

    #[test]
    fn a_snapshot_write_differs_only_in_snapshots() {
        let (base, current) = base_and_snapshotted();
        assert!(differs_only_in_snapshots(&base, &current));
        assert_eq!(snapshot_neutral(&base), snapshot_neutral(&current));
        // A second write that replaces the region and the date: still only snapshots.
        let again = current
            .replace("![chart]", "![new chart]")
            .replace("10:00", "11:00");
        assert!(differs_only_in_snapshots(&current, &again));
    }

    #[test]
    fn any_other_change_is_a_conflict() {
        let (base, current) = base_and_snapshotted();
        for other in [
            current.replace("Prose.", "Prose!"),
            current.replace("bal expenses", "bal income"),
            current.replace("type: report", "type: report\ntitle: X"),
            format!("{current}more\n"),
        ] {
            assert!(!differs_only_in_snapshots(&base, &other), "{other}");
            assert_eq!(
                rebase_text(&base, &base.replace("Prose.", "Text."), &other),
                None
            );
        }
    }

    #[test]
    fn a_whole_text_draft_takes_the_new_snapshot_parts() {
        let (base, current) = base_and_snapshotted();
        let draft = base.replace("# Money", "# Money, edited");
        let rebased = rebase_text(&base, &draft, &current).unwrap();
        assert_eq!(rebased, current.replace("# Money", "# Money, edited"));
    }

    #[test]
    fn a_draft_over_old_snapshots_takes_the_current_ones() {
        let (_, first) = base_and_snapshotted();
        // The draft started from the snapshotted text; another write followed.
        let current = first
            .replace("![chart]", "![new chart]")
            .replace("AAA", "BBB")
            .replace("10:00", "11:00");
        let draft = first.replace("Prose.", "Prose, edited.");
        let rebased = rebase_text(&first, &draft, &current).unwrap();
        assert_eq!(rebased, current.replace("Prose.", "Prose, edited."));
    }

    #[test]
    fn a_snapshot_part_the_user_edited_is_kept() {
        let (_, first) = base_and_snapshotted();
        let current = first.replace("![chart]", "![new chart]");
        let draft = first.replace("![chart]", "![my words]");
        let rebased = rebase_text(&first, &draft, &current).unwrap();
        assert!(rebased.contains("![my words]"), "{rebased}");
    }

    #[test]
    fn a_removed_region_goes_from_the_draft_too() {
        let (_, first) = base_and_snapshotted();
        let id = id(&first);
        let current = first.replace(&region(&id, &format!("![chart][{id}]")), "");
        let draft = first.replace("Prose.", "Prose, edited.");
        let rebased = rebase_text(&first, &draft, &current).unwrap();
        assert!(!rebased.contains("ledgeline-report:begin"), "{rebased}");
        assert!(rebased.contains("Prose, edited."));
    }

    #[test]
    fn crlf_texts_rebase() {
        let (base, current) = base_and_snapshotted();
        let (base, current) = (base.replace('\n', "\r\n"), current.replace('\n', "\r\n"));
        assert!(differs_only_in_snapshots(&base, &current));
        let draft = base.replace("Prose.", "Prose, edited.");
        let rebased = rebase_text(&base, &draft, &current).unwrap();
        assert_eq!(rebased, current.replace("Prose.", "Prose, edited."));
    }

    #[test]
    fn unchanged_sides_pass_through() {
        let (base, current) = base_and_snapshotted();
        assert_eq!(
            rebase_text(&base, &base, &current).as_deref(),
            Some(current.as_str())
        );
        let draft = base.replace("Prose.", "P.");
        assert_eq!(
            rebase_text(&base, &draft, &base).as_deref(),
            Some(draft.as_str())
        );
    }
}
