//! Rewriting one block of a report's text (plan 57 §7: "saving rewrites
//! only that block and its snapshot region"), leaving every other byte as
//! it was.
//!
//! MERGE SEAM (assistant): a minimal writer, built for the assistant's
//! `propose_block` (phase 8). The block editor (phase 5) may grow a fuller
//! one; the two should become one.

use super::{FENCE_LANGUAGE, Report};

/// One change to a report's blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockEdit<'a> {
    /// Replace the body of the block `id` (its snapshot region goes too: it
    /// showed the old body).
    Replace { id: &'a str, body: &'a str },
    /// A new block after the block `after` (at the end when `None`), under
    /// an optional `## heading`.
    Insert {
        after: Option<&'a str>,
        heading: Option<&'a str>,
        body: &'a str,
    },
}

/// What [`edit_block`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedReport {
    /// The report's new text.
    pub text: String,
    /// The id the new or changed block has now (a hashed id follows its
    /// body).
    pub id: String,
}

/// Why a block edit can't be made. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BlockEditError {
    #[error("the report has no block `{0}`")]
    NoBlock(String),
    #[error("block `{0}` is inside a list or a quote; edit it by hand")]
    Nested(String),
    #[error("a block body can't be empty")]
    Empty,
    #[error("line {0} of the body starts a code fence, which would end the block")]
    Fence(usize),
    #[error("a heading is one line of text")]
    Heading,
    #[error("the edited report doesn't read back with the block as written")]
    Readback,
}

/// The body as it will be written: trailing blank lines dropped, one line
/// end at the end, `\r` removed.
fn clean_body(body: &str) -> Result<String, BlockEditError> {
    let body = body.replace('\r', "");
    let body = body.trim_end_matches(['\n', ' ', '\t']);
    if body.trim().is_empty() {
        return Err(BlockEditError::Empty);
    }
    if let Some(at) = body.lines().position(|line| {
        line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~")
    }) {
        return Err(BlockEditError::Fence(at + 1));
    }
    Ok(format!("{body}\n"))
}

/// Apply `edit` to `text`.
///
/// # Errors
/// [`BlockEditError`]: no such block, a nested one, or a body that would
/// break the fence. The result is re-parsed and must hold the block as
/// written ([`BlockEditError::Readback`]).
pub fn edit_block(text: &str, edit: &BlockEdit<'_>) -> Result<EditedReport, BlockEditError> {
    let report = Report::parse(text);
    let (new_text, ordinal, body) = match *edit {
        BlockEdit::Replace { id, body } => {
            let block = report
                .block(id)
                .ok_or_else(|| BlockEditError::NoBlock(id.to_string()))?;
            if block.nested {
                return Err(BlockEditError::Nested(id.to_string()));
            }
            let body = clean_body(body)?;
            // Splice from the end so earlier spans stay right.
            let mut spans = vec![(block.body_span.clone(), body.clone())];
            if let Some(region) = report.snapshot(id) {
                spans.push((region.span.clone(), String::new()));
            }
            spans.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
            let mut out = text.to_string();
            for (span, with) in spans {
                out.replace_range(span, &with);
            }
            (out, block.ordinal, body)
        }
        BlockEdit::Insert {
            after,
            heading,
            body,
        } => {
            let body = clean_body(body)?;
            let heading = heading.map(str::trim).filter(|h| !h.is_empty());
            if heading.is_some_and(|h| h.contains(['\n', '\r'])) {
                return Err(BlockEditError::Heading);
            }
            let (at, ordinal) = match after {
                Some(id) => {
                    let block = report
                        .block(id)
                        .ok_or_else(|| BlockEditError::NoBlock(id.to_string()))?;
                    // After its snapshot region, when it has one.
                    let end = report.snapshot(id).map_or(block.fence.end, |region| {
                        region.span.end.max(block.fence.end)
                    });
                    (line_end(text, end), block.ordinal + 1)
                }
                None => (text.len(), report.blocks.len()),
            };
            let mut insert = String::new();
            if at > 0 && !text[..at].ends_with('\n') {
                insert.push('\n');
            }
            if !text[..at].ends_with("\n\n") && at > 0 {
                insert.push('\n');
            }
            if let Some(heading) = heading {
                insert.push_str(&format!("## {heading}\n\n"));
            }
            insert.push_str(&format!("```{FENCE_LANGUAGE}\n{body}```\n"));
            if at < text.len() && !text[at..].starts_with('\n') {
                insert.push('\n');
            }
            let mut out = text.to_string();
            out.insert_str(at, &insert);
            (out, ordinal, body)
        }
    };
    let reread = Report::parse(&new_text);
    let block = reread
        .blocks
        .get(ordinal)
        .filter(|b| b.body_text == body)
        .ok_or(BlockEditError::Readback)?;
    let expected = match edit {
        BlockEdit::Replace { .. } => report.blocks.len(),
        BlockEdit::Insert { .. } => report.blocks.len() + 1,
    };
    if reread.blocks.len() != expected {
        return Err(BlockEditError::Readback);
    }
    Ok(EditedReport {
        id: block.id.clone(),
        text: new_text,
    })
}

/// The end of the line holding byte `at` (after its `\n`), or `at` when it
/// already starts a line.
fn line_end(text: &str, at: usize) -> usize {
    if at == 0 || text[..at].ends_with('\n') {
        return at;
    }
    text[at..].find('\n').map_or(text.len(), |n| at + n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "---\ntype: report\ntitle: T\n---\n\nIntro.\n\n```ledgeline-report\nbal expenses -M\n\nBar\n```\n\n---\n\n```ledgeline-report\nbal assets\n```\n";

    fn first_id() -> String {
        Report::parse(REPORT).blocks[0].id.clone()
    }

    #[test]
    fn replaces_one_body_and_nothing_else() {
        let id = first_id();
        let edited = edit_block(
            REPORT,
            &BlockEdit::Replace {
                id: &id,
                body: "bal expenses -W\n\nLine\n\n",
            },
        )
        .expect("edits");
        assert_eq!(
            edited.text,
            REPORT.replace("bal expenses -M\n\nBar\n", "bal expenses -W\n\nLine\n")
        );
        assert_ne!(edited.id, id, "a hashed id follows the body");
    }

    #[test]
    fn inserts_after_a_block_with_a_heading() {
        let id = first_id();
        let edited = edit_block(
            REPORT,
            &BlockEdit::Insert {
                after: Some(&id),
                heading: Some("Coffee"),
                body: "bal expenses:coffee -M\n\nValue",
            },
        )
        .expect("edits");
        assert!(
            edited.text.contains(
                "Bar\n```\n\n## Coffee\n\n```ledgeline-report\nbal expenses:coffee -M\n\nValue\n```\n\n---"
            ),
            "{}",
            edited.text
        );
        let report = Report::parse(&edited.text);
        assert_eq!(report.blocks.len(), 3);
        assert_eq!(report.blocks[1].id, edited.id);
    }

    #[test]
    fn appends_at_the_end() {
        let edited = edit_block(
            "---\ntype: report\n---\nNo blocks yet.",
            &BlockEdit::Insert {
                after: None,
                heading: None,
                body: "bal assets",
            },
        )
        .expect("edits");
        assert_eq!(
            edited.text,
            "---\ntype: report\n---\nNo blocks yet.\n\n```ledgeline-report\nbal assets\n```\n"
        );
    }

    #[test]
    fn a_replaced_blocks_snapshot_goes_with_it() {
        let id = first_id();
        let text = REPORT.replace(
            "Bar\n```\n",
            &format!("Bar\n```\n<!-- ledgeline-report:begin {id} -->\nold\n<!-- ledgeline-report:end {id} -->\n"),
        );
        assert!(
            Report::parse(&text).snapshot(&id).is_some(),
            "the fixture has a snapshot"
        );
        let edited = edit_block(
            &text,
            &BlockEdit::Replace {
                id: &id,
                body: "bal expenses -Y",
            },
        )
        .expect("edits");
        assert!(!edited.text.contains("old"), "{}", edited.text);
    }

    #[test]
    fn refuses_what_would_break_the_report() {
        let id = first_id();
        for (edit, want) in [
            (
                BlockEdit::Replace {
                    id: "lr-nope",
                    body: "bal",
                },
                BlockEditError::NoBlock("lr-nope".into()),
            ),
            (
                BlockEdit::Replace {
                    id: &id,
                    body: "  \n",
                },
                BlockEditError::Empty,
            ),
            (
                BlockEdit::Replace {
                    id: &id,
                    body: "bal\n```\nrm -rf",
                },
                BlockEditError::Fence(2),
            ),
            (
                BlockEdit::Insert {
                    after: None,
                    heading: Some("a\nb"),
                    body: "bal",
                },
                BlockEditError::Heading,
            ),
        ] {
            assert_eq!(edit_block(REPORT, &edit), Err(want));
        }
        let nested = "---\ntype: report\n---\n- item\n\n  ```ledgeline-report\n  bal\n  ```\n";
        let id = Report::parse(nested).blocks[0].id.clone();
        assert_eq!(
            edit_block(
                nested,
                &BlockEdit::Replace {
                    id: &id,
                    body: "bal x"
                }
            ),
            Err(BlockEditError::Nested(id))
        );
    }
}
