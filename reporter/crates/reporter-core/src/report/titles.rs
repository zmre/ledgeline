//! A name for each block, for people: the Blocks menu's "Edit …" items and
//! the Excel export's sheet names. A block's `title=`; else the heading
//! nearest above it in its section; else its command. Repeats get " (2)",
//! " (3)", … so every name is distinct.

use pulldown_cmark::{Event, Tag, TagEnd};

use super::{Report, body_events};

/// The most characters a block title keeps (Excel's sheet-name limit is 31;
/// the export clips further).
const MAX_CHARS: usize = 60;

/// One title per block, by ordinal.
#[must_use]
pub fn block_titles(report: &Report) -> Vec<String> {
    let text = report.text.as_str();
    // Every heading's text and start, in file order.
    let mut headings: Vec<(usize, String)> = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (event, range) in body_events(text) {
        match event {
            Event::Start(Tag::Heading { .. }) => current = Some((range.start, String::new())),
            Event::End(TagEnd::Heading(_)) => {
                if let Some((at, h)) = current.take() {
                    let h = fold(&h);
                    if !h.is_empty() {
                        headings.push((at, h));
                    }
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, h)) = current.as_mut() {
                    h.push_str(&t);
                }
            }
            _ => {}
        }
    }
    let mut titles: Vec<String> = report
        .blocks
        .iter()
        .map(|block| {
            if let Some(title) = block
                .body
                .displays
                .iter()
                .find_map(|d| d.option("title"))
                .map(fold)
                .filter(|t| !t.is_empty())
            {
                return clip(&title);
            }
            let section = report.sections.get(block.section);
            let heading = headings
                .iter()
                .rev()
                .find(|(at, _)| {
                    *at < block.fence.start && section.is_none_or(|s| s.span.contains(at))
                })
                .map(|(_, h)| h.clone());
            if let Some(h) = heading {
                return clip(&h);
            }
            block
                .body
                .source
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map_or_else(|| format!("Block {}", block.ordinal + 1), clip)
        })
        .collect();
    // Repeats: the second "Spending" is "Spending (2)".
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for title in &mut titles {
        let n = seen.entry(title.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            *title = format!("{title} ({n})");
        }
    }
    titles
}

fn fold(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_CHARS - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(text: &str) -> Vec<String> {
        block_titles(&Report::parse(text))
    }

    #[test]
    fn title_option_then_heading_then_command() {
        let text = "---\ntype: report\n---\n\n## Spending\n\n```ledgeline-report\nbal expenses\n```\n\n```ledgeline-report\nbal income\n\nBar\n  title=\"Money in\"\n```\n\n---\n\n```ledgeline-report\nbal assets -M\n```\n";
        assert_eq!(titles(text), ["Spending", "Money in", "bal assets -M"]);
    }

    #[test]
    fn repeats_are_numbered_and_headings_stay_in_their_section() {
        let text = "---\ntype: report\n---\n\n# Money\n\n```ledgeline-report\nbal expenses\n```\n\n```ledgeline-report\nbal income\n```\n\n---\n\n```ledgeline-report\nbal expenses\n```\n";
        assert_eq!(titles(text), ["Money", "Money (2)", "bal expenses"]);
    }
}
