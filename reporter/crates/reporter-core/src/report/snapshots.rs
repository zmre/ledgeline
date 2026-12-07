//! Snapshot regions (plan 57 §5): the results Reporter embeds after a block
//! so any markdown viewer shows them.
//!
//! ```text
//! <!-- ledgeline-report:begin lr-3f2a91c0 -->
//! ![Expenses by color][lr-3f2a91c0]
//!
//! <!-- ledgeline-report:data -->
//! | Color | Amount |
//! …
//! <!-- /ledgeline-report:data -->
//! <!-- ledgeline-report:end lr-3f2a91c0 -->
//! …
//! <!-- ledgeline-report:images -->
//! [lr-3f2a91c0]: data:image/svg+xml;base64,…
//! <!-- /ledgeline-report:images -->
//! ```
//!
//! A marker counts only as a top-level HTML comment block on a line of its
//! own, found by the same CommonMark parse as everything else: a marker
//! inside a code fence (a report documenting Reporter), a list or a quote is
//! text. The `ledgeline-report:data` markers inside a region are not region
//! markers (MBR folds that part, MD3b). Malformed markers never cost the user text: an unterminated begin,
//! a stray end or a mismatched pair is left in place with a warning, and
//! only a well-formed pair is a region.

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, Tag};

use super::{body_events, line_span};
use crate::Warning;
use crate::report::frontmatter::line_of;

/// What a region holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionKind {
    /// One block's snapshot, by block id.
    Snapshot(String),
    /// The images block (link reference definitions for inline images).
    Images,
}

/// A well-formed marker pair and what is between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    /// Which region.
    pub kind: RegionKind,
    /// From the start of the begin marker's line through the end marker's
    /// line end: what stripping removes.
    pub span: Range<usize>,
    /// Between the two marker lines.
    pub inner: Range<usize>,
    /// The 1-based line of the begin marker.
    pub line: usize,
}

impl Region {
    /// The block id of a snapshot region.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match &self.kind {
            RegionKind::Snapshot(id) => Some(id),
            RegionKind::Images => None,
        }
    }
}

/// Every region in a document, in order, and warnings about malformed
/// markers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SnapshotScan {
    /// The regions, in document order, never overlapping.
    pub regions: Vec<Region>,
    /// Unterminated, stray, mismatched or duplicate markers.
    pub warnings: Vec<Warning>,
    /// Whether any marker is unterminated, stray or mismatched (a duplicate
    /// id is not malformed). The snapshot writer touches nothing then.
    pub malformed: bool,
}

impl SnapshotScan {
    /// Scan `text` (a whole report, frontmatter included).
    #[must_use]
    pub fn scan(text: &str) -> Self {
        let mut scan = Self::default();
        let mut open: Option<Open> = None;
        let mut depth = 0usize;
        let mut top_level_html = false;
        // pulldown-cmark can split one line into several HTML events (with
        // CRLF, the `\n` after the `\r` is its own event): read a line once.
        let mut last_line = None;
        for (event, range) in body_events(text) {
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        top_level_html = matches!(tag, Tag::HtmlBlock);
                    }
                    depth += 1;
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Html(_) if depth == 1 && top_level_html => {
                    let line = line_span(text, range.start);
                    if last_line.replace(line.start) == Some(line.start) {
                        continue;
                    }
                    if let Some(marker) = Marker::parse(&text[line.clone()]) {
                        scan.marker(text, marker, line, &mut open);
                    }
                }
                _ => {}
            }
        }
        if let Some(open) = open {
            scan.unterminated(&open);
        }
        scan
    }

    /// The first snapshot region for block `id`.
    #[must_use]
    pub fn region(&self, id: &str) -> Option<&Region> {
        self.regions.iter().find(|r| r.id() == Some(id))
    }

    /// The first images region.
    #[must_use]
    pub fn images(&self) -> Option<&Region> {
        self.regions.iter().find(|r| r.kind == RegionKind::Images)
    }

    fn marker(&mut self, text: &str, marker: Marker, line: Range<usize>, open: &mut Option<Open>) {
        let line_no = line_of(text, line.start);
        match marker {
            Marker::Begin(kind) => {
                if let Some(previous) = open.take() {
                    self.unterminated(&previous);
                }
                *open = Some(Open {
                    kind,
                    line,
                    line_no,
                });
            }
            Marker::End(kind) => match open.take() {
                Some(begin) if begin.kind == kind => {
                    if let RegionKind::Snapshot(id) = &kind
                        && self.region(id).is_some()
                    {
                        self.warnings.push(Warning::new(
                            Some(begin.line_no),
                            format!("a second snapshot for `{id}`; the first one is used"),
                        ));
                    }
                    self.regions.push(Region {
                        kind,
                        span: begin.line.start..line.end,
                        inner: begin.line.end..line.start,
                        line: begin.line_no,
                    });
                }
                Some(begin) => {
                    self.malformed = true;
                    self.warnings.push(Warning::new(
                        Some(line_no),
                        format!(
                            "this end marker doesn't match the begin marker on line {}; both are left as they are",
                            begin.line_no
                        ),
                    ));
                }
                None => {
                    self.malformed = true;
                    self.warnings.push(Warning::new(
                        Some(line_no),
                        "an end marker with no begin marker; left as it is",
                    ));
                }
            },
        }
    }

    fn unterminated(&mut self, open: &Open) {
        self.malformed = true;
        self.warnings.push(Warning::new(
            Some(open.line_no),
            "a snapshot begin marker with no end marker; the text after it is left as it is",
        ));
    }
}

struct Open {
    kind: RegionKind,
    line: Range<usize>,
    line_no: usize,
}

enum Marker {
    Begin(RegionKind),
    End(RegionKind),
}

impl Marker {
    /// A marker line: exactly one comment, nothing else on the line.
    fn parse(line: &str) -> Option<Self> {
        let inner = line
            .trim()
            .strip_prefix("<!--")?
            .strip_suffix("-->")?
            .trim();
        match inner {
            "ledgeline-report:images" => return Some(Self::Begin(RegionKind::Images)),
            "/ledgeline-report:images" => return Some(Self::End(RegionKind::Images)),
            _ => {}
        }
        let (word, id) = inner.strip_prefix("ledgeline-report:")?.split_once(' ')?;
        let id = id.trim();
        let valid = !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid {
            return None;
        }
        let kind = RegionKind::Snapshot(id.to_string());
        match word {
            "begin" => Some(Self::Begin(kind)),
            "end" => Some(Self::End(kind)),
            _ => None,
        }
    }
}

/// `text` without its snapshot regions: what MBR reads through Reporter's
/// `StripVault` (spike S1). Borrowed when there is nothing to strip.
/// Text outside well-formed marker pairs is never removed.
#[must_use]
pub fn strip_snapshots(text: &str) -> Cow<'_, str> {
    let scan = SnapshotScan::scan(text);
    if scan.regions.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for region in &scan.regions {
        out.push_str(&text[at..region.span.start]);
        at = region.span.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\
---
type: report
---

```ledgeline-report
bal expenses --pivot color
```

<!-- ledgeline-report:begin lr-3f2a91c0 -->
| Color | Amount |
| ----- | -----: |
| blue  | $120   |

![Expenses by color][lr-3f2a91c0]
<!-- ledgeline-report:end lr-3f2a91c0 -->

Closing prose.

<!-- ledgeline-report:images -->
[lr-3f2a91c0]: data:image/svg+xml;base64,PHN2Zy8+
<!-- /ledgeline-report:images -->
";

    #[test]
    fn finds_and_strips_regions() {
        let scan = SnapshotScan::scan(DOC);
        assert!(scan.warnings.is_empty(), "{:?}", scan.warnings);
        assert_eq!(scan.regions.len(), 2);
        let region = scan.region("lr-3f2a91c0").unwrap();
        assert!(DOC[region.inner.clone()].starts_with("| Color"));
        assert!(DOC[region.inner.clone()].ends_with("[lr-3f2a91c0]\n"));
        assert_eq!(region.line, 9);
        assert!(scan.images().is_some());
        let stripped = strip_snapshots(DOC);
        assert!(!stripped.contains("ledgeline-report:"));
        assert!(!stripped.contains("blue"));
        assert!(!stripped.contains("base64"));
        assert!(stripped.contains("bal expenses --pivot color"));
        assert!(stripped.contains("\n\nClosing prose.\n\n"));
    }

    #[test]
    fn nothing_to_strip_borrows() {
        assert!(matches!(
            strip_snapshots("# Hi\n\ntext\n"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn a_caution_callout_region() {
        let doc = "<!-- ledgeline-report:begin lr-1 -->\n> [!CAUTION]\n> hledger failed\n<!-- ledgeline-report:end lr-1 -->\nafter\n";
        assert_eq!(strip_snapshots(doc), "after\n");
    }

    #[test]
    fn crlf_regions() {
        let doc = "a\r\n\r\n<!-- ledgeline-report:begin lr-1 -->\r\nx\r\n<!-- ledgeline-report:end lr-1 -->\r\nb\r\n";
        assert_eq!(strip_snapshots(doc), "a\r\n\r\nb\r\n");
        let scan = SnapshotScan::scan(doc);
        assert!(
            scan.warnings.is_empty() && !scan.malformed,
            "{:?}",
            scan.warnings
        );
    }

    #[test]
    fn unterminated_begin_keeps_everything() {
        let doc = "a\n\n<!-- ledgeline-report:begin lr-1 -->\nkeep me\n\nand me\n";
        let scan = SnapshotScan::scan(doc);
        assert!(scan.regions.is_empty());
        assert_eq!(scan.warnings.len(), 1);
        assert!(scan.malformed);
        assert_eq!(strip_snapshots(doc), doc);
    }

    #[test]
    fn stray_and_mismatched_markers_keep_everything() {
        let doc = "<!-- ledgeline-report:end lr-1 -->\n\n<!-- ledgeline-report:begin lr-2 -->\nx\n<!-- ledgeline-report:end lr-3 -->\n";
        let scan = SnapshotScan::scan(doc);
        assert!(scan.regions.is_empty());
        assert_eq!(scan.warnings.len(), 2, "{:?}", scan.warnings);
        assert_eq!(strip_snapshots(doc), doc);
    }

    #[test]
    fn a_begin_inside_an_open_region_restarts_it() {
        let doc = "<!-- ledgeline-report:begin lr-1 -->\nkeep\n<!-- ledgeline-report:begin lr-2 -->\ngo\n<!-- ledgeline-report:end lr-2 -->\n";
        let scan = SnapshotScan::scan(doc);
        assert_eq!(scan.regions.len(), 1);
        assert_eq!(scan.warnings.len(), 1);
        assert_eq!(
            strip_snapshots(doc),
            "<!-- ledgeline-report:begin lr-1 -->\nkeep\n"
        );
    }

    #[test]
    fn markers_in_fences_lists_and_quotes_are_text() {
        for doc in [
            "````markdown\n<!-- ledgeline-report:begin lr-1 -->\nx\n<!-- ledgeline-report:end lr-1 -->\n````\n",
            "- <!-- ledgeline-report:begin lr-1 -->\n- x\n- <!-- ledgeline-report:end lr-1 -->\n",
            "> <!-- ledgeline-report:begin lr-1 -->\n> x\n> <!-- ledgeline-report:end lr-1 -->\n",
            "text <!-- ledgeline-report:begin lr-1 --> inline\n\nx <!-- ledgeline-report:end lr-1 -->\n",
        ] {
            assert_eq!(strip_snapshots(doc), doc, "{doc}");
        }
    }

    #[test]
    fn duplicate_ids_warn() {
        let doc = "<!-- ledgeline-report:begin lr-1 -->\na\n<!-- ledgeline-report:end lr-1 -->\n\n<!-- ledgeline-report:begin lr-1 -->\nb\n<!-- ledgeline-report:end lr-1 -->\n";
        let scan = SnapshotScan::scan(doc);
        assert_eq!(scan.regions.len(), 2);
        assert_eq!(scan.warnings.len(), 1);
        assert!(!scan.malformed);
        assert_eq!(&doc[scan.region("lr-1").unwrap().inner.clone()], "a\n");
    }

    #[test]
    fn markers_need_their_own_line_and_a_valid_id() {
        assert!(Marker::parse("<!-- ledgeline-report:begin lr-1 -->").is_some());
        assert!(Marker::parse("  <!--ledgeline-report:begin lr-1-->  \n").is_some());
        assert!(Marker::parse("<!-- ledgeline-report:begin -->").is_none());
        assert!(Marker::parse("<!-- ledgeline-report:begin a b -->").is_none());
        assert!(Marker::parse("<!-- ledgeline-report:begin a\"b -->").is_none());
        assert!(Marker::parse("<!-- ledgeline-report:middle lr-1 -->").is_none());
        assert!(Marker::parse("<!-- something else -->").is_none());
    }

    #[test]
    fn a_marker_after_a_table_or_image_line_still_counts() {
        let doc = "<!-- ledgeline-report:begin lr-1 -->\n| a |\n| - |\n| 1 |\n<!-- ledgeline-report:end lr-1 -->\n<!-- ledgeline-report:begin lr-2 -->\n![x][lr-2]\n<!-- ledgeline-report:end lr-2 -->\nz\n";
        assert_eq!(strip_snapshots(doc), "z\n");
    }
}
