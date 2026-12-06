//! Offline docs for the assistant's help tier (plan 49 §9): the hledger
//! manual built into the user's `hledger` and Ledgeline's own `docs/`,
//! split into sections by heading and searched with BM25.
//!
//! No embeddings model to ship or run, and no network. The manuals are
//! never preloaded into the prompt: a local model's context can't hold them,
//! so the model searches and reads the sections it needs.
//!
//! - Ledgeline's docs are embedded at build time (`build.rs` mirrors the
//!   Markdown into `docs-embed/`).
//! - hledger's manual comes from `hledger help` (see [`Hledger::manual`]),
//!   read once per session and cached; a build or host without hledger
//!   searches Ledgeline's docs only.
//!
//! [`Hledger::manual`]: crate::hledger::Hledger::manual

use std::collections::HashMap;

use rust_embed::RustEmbed;
use serde::Serialize;

#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/docs-embed"]
struct LedgelineDocs;

/// Which manual a section is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Hledger,
    Ledgeline,
}

/// One section of a manual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    /// Stable within a build: `hledger:journal/postings`, `ledgeline:budget.md#targets`.
    pub(crate) id: String,
    pub(crate) source: Source,
    /// The heading path, `Journal > Postings`.
    pub(crate) title: String,
    pub(crate) text: String,
}

/// Lowercase words for indexing and queries. Hyphenated words index whole
/// and by part (`auto-postings`, `auto`, `postings`); a flag's dashes drop
/// (`--pivot` is `pivot`).
fn tokens(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
        "i", "if", "in", "is", "it", "of", "on", "or", "that", "the", "this", "to", "what", "when",
        "with", "you", "your",
    ];
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .flat_map(|word| {
            let word = word.trim_matches('-').to_lowercase();
            let parts: Vec<String> = if word.contains('-') {
                std::iter::once(word.clone())
                    .chain(
                        word.split('-')
                            .filter(|part| !part.is_empty())
                            .map(str::to_string),
                    )
                    .collect()
            } else {
                vec![word]
            };
            parts
        })
        .filter(|word| !word.is_empty() && word.len() <= 40 && !STOP.contains(&word.as_str()))
        .collect()
}

fn slug(text: &str) -> String {
    let slug: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    slug.split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Give each section a unique id (a heading can repeat: "Examples").
fn dedupe(sections: Vec<Section>) -> Vec<Section> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    sections
        .into_iter()
        .map(|section| {
            let count = seen.entry(section.id.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                section
            } else {
                Section {
                    id: format!("{}-{count}", section.id),
                    ..section
                }
            }
        })
        .collect()
}

/// Split the text `hledger help` prints (man page layout: level-1 headings
/// at column 0, level-2 at column 3, body at column 5) into sections.
pub(crate) fn split_hledger_manual(text: &str) -> Vec<Section> {
    let lines: Vec<&str> = text.lines().collect();
    let blank = |index: usize| lines.get(index).is_none_or(|line| line.trim().is_empty());
    let mut top = String::new();
    let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_end();
        if trimmed.contains("HLEDGER(1)") {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        let short = trimmed.trim().len() <= 60;
        let is_top = indent == 0 && !trimmed.is_empty() && short;
        // After a blank line, or straight under a level-1 heading.
        let after_break = blank(index.wrapping_sub(1))
            || lines
                .get(index.wrapping_sub(1))
                .is_some_and(|prev| !prev.starts_with(' ') && !prev.trim().is_empty());
        let is_sub = indent == 3 && short && after_break && {
            let next = lines.get(index + 1).copied().unwrap_or("");
            next.trim().is_empty() || next.starts_with("     ")
        };
        if is_top {
            if trimmed.starts_with("PART ") {
                continue;
            }
            top = trimmed.trim().to_string();
            sections.push((top.clone(), Vec::new()));
        } else if is_sub {
            let title = if top.is_empty() {
                trimmed.trim().to_string()
            } else {
                format!("{top} > {}", trimmed.trim())
            };
            sections.push((title, Vec::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push(line);
        }
    }
    let sections = sections
        .into_iter()
        .filter_map(|(title, body)| {
            let text = dedent(&body);
            (!text.trim().is_empty()).then(|| Section {
                id: format!(
                    "hledger:{}",
                    title.split(" > ").map(slug).collect::<Vec<_>>().join("/")
                ),
                source: Source::Hledger,
                title,
                text,
            })
        })
        .collect();
    dedupe(sections)
}

/// Remove the common indent and the outer blank lines.
fn dedent(lines: &[&str]) -> String {
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let text = lines
        .iter()
        .map(|line| line.get(indent..).unwrap_or("").trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    text.trim_matches('\n').to_string()
}

/// Split one Markdown page into sections at `#`, `##` and `###` headings
/// outside code fences. Image lines are dropped.
pub(crate) fn split_markdown(path: &str, text: &str) -> Vec<Section> {
    let text = strip_front_matter(text);
    let mut page_title = String::new();
    let mut sections: Vec<(u8, String, Vec<&str>)> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
        }
        let level = (!fenced)
            .then(|| line.chars().take_while(|c| *c == '#').count())
            .filter(|level| (1..=3).contains(level) && line[*level..].starts_with(' '));
        match level {
            Some(level) => {
                let heading = line[level..].trim().to_string();
                if level == 1 && page_title.is_empty() {
                    page_title = heading.clone();
                }
                sections.push((u8::try_from(level).unwrap_or(3), heading, Vec::new()));
            }
            None if line.trim_start().starts_with("![") => {}
            None => match sections.last_mut() {
                Some((_, _, body)) => body.push(line),
                None => sections.push((1, String::new(), vec![line])),
            },
        }
    }
    let page_title = if page_title.is_empty() {
        path.to_string()
    } else {
        page_title
    };
    let mut h2 = String::new();
    let sections = sections
        .into_iter()
        .filter_map(|(level, heading, body)| {
            let title = match level {
                1 => page_title.clone(),
                2 => {
                    h2 = heading.clone();
                    format!("{page_title} > {heading}")
                }
                _ if h2.is_empty() => format!("{page_title} > {heading}"),
                _ => format!("{page_title} > {h2} > {heading}"),
            };
            let body = body.join("\n").trim().to_string();
            (!body.is_empty()).then(|| Section {
                id: if level == 1 {
                    format!("ledgeline:{path}")
                } else {
                    format!("ledgeline:{path}#{}", slug(&heading))
                },
                source: Source::Ledgeline,
                title,
                text: body,
            })
        })
        .collect();
    dedupe(sections)
}

fn strip_front_matter(text: &str) -> &str {
    text.strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n").map(|end| &rest[end + 5..]))
        .unwrap_or(text)
}

/// Every section of Ledgeline's embedded docs, in path order.
pub(crate) fn ledgeline_sections() -> Vec<Section> {
    let mut paths: Vec<String> = LedgelineDocs::iter()
        .map(|path| path.into_owned())
        .filter(|path| path.ends_with(".md"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let file = LedgelineDocs::get(path)?;
            let text = std::str::from_utf8(&file.data).ok()?;
            Some(split_markdown(path, text))
        })
        .flatten()
        .collect()
}

/// A BM25 index over sections.
pub(crate) struct DocIndex {
    sections: Vec<Section>,
    postings: HashMap<String, Vec<(usize, u32)>>,
    lengths: Vec<u32>,
    average: f64,
}

/// One search hit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Hit {
    pub(crate) id: String,
    pub(crate) source: Source,
    pub(crate) title: String,
    pub(crate) snippet: String,
}

impl DocIndex {
    /// Index `sections`. A heading's words count three times.
    pub(crate) fn new(sections: Vec<Section>) -> Self {
        let mut postings: HashMap<String, Vec<(usize, u32)>> = HashMap::new();
        let lengths: Vec<u32> = sections
            .iter()
            .enumerate()
            .map(|(index, section)| {
                let title = tokens(&section.title);
                let words: Vec<String> = title
                    .iter()
                    .chain(&title)
                    .chain(&title)
                    .cloned()
                    .chain(tokens(&section.text))
                    .collect();
                let mut counts: HashMap<&str, u32> = HashMap::new();
                for word in &words {
                    *counts.entry(word).or_insert(0) += 1;
                }
                for (word, count) in counts {
                    postings
                        .entry(word.to_string())
                        .or_default()
                        .push((index, count));
                }
                u32::try_from(words.len()).unwrap_or(u32::MAX)
            })
            .collect();
        let average = if lengths.is_empty() {
            1.0
        } else {
            lengths.iter().map(|&n| f64::from(n)).sum::<f64>() / lengths.len() as f64
        };
        Self {
            sections,
            postings,
            lengths,
            average,
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Section> {
        self.sections.iter().find(|section| section.id == id)
    }

    /// The best `limit` sections for `query`, from `source` or both.
    pub(crate) fn search(&self, query: &str, source: Option<Source>, limit: usize) -> Vec<Hit> {
        const K1: f64 = 1.2;
        const B: f64 = 0.75;
        let n = self.sections.len() as f64;
        let terms = tokens(query);
        let mut scores: HashMap<usize, f64> = HashMap::new();
        for term in &terms {
            let Some(list) = self.postings.get(term) else {
                continue;
            };
            let df = list.len() as f64;
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            for &(index, tf) in list {
                let tf = f64::from(tf);
                let length = f64::from(self.lengths[index]);
                let score =
                    idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * length / self.average));
                *scores.entry(index).or_insert(0.0) += score;
            }
        }
        let mut ranked: Vec<(usize, f64)> = scores
            .into_iter()
            .filter(|(index, _)| source.is_none_or(|source| self.sections[*index].source == source))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked
            .into_iter()
            .take(limit)
            .map(|(index, _)| {
                let section = &self.sections[index];
                Hit {
                    id: section.id.clone(),
                    source: section.source,
                    title: section.title.clone(),
                    snippet: snippet(&section.text, &terms),
                }
            })
            .collect()
    }
}

/// The first line mentioning a query word (else the first line), cut to
/// about 200 characters.
fn snippet(text: &str, terms: &[String]) -> String {
    let line = text
        .lines()
        .find(|line| {
            let words = tokens(line);
            terms.iter().any(|term| words.contains(term))
        })
        .or_else(|| text.lines().find(|line| !line.trim().is_empty()))
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(200) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANUAL: &str = "\
HLEDGER(1)                    hledger User Manuals                    HLEDGER(1)

NAME
     hledger - a robust, friendly plain text accounting app

PART 3: REPORTING CONCEPTS
Pivoting
     Normally  hledger  groups amounts by account name.  With --pivot TAG you
     can group by a tag's value, or by payee.

   Pivot examples

     hledger balance expenses -M --pivot payee

Commands
   balance
     (bal)

     A flexible, general purpose \"summing\" report.

   register
     Show postings and their running total.

hledger-1.52                       March 2026                         HLEDGER(1)
";

    #[test]
    fn the_manual_splits_by_heading() {
        let sections = split_hledger_manual(MANUAL);
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "NAME",
                "Pivoting",
                "Pivoting > Pivot examples",
                "Commands > balance",
                "Commands > register"
            ]
        );
        assert_eq!(sections[3].id, "hledger:commands/balance");
        assert!(
            sections[1].text.starts_with("Normally"),
            "dedented: {:?}",
            sections[1].text
        );
        assert!(
            !sections.iter().any(|s| s.text.contains("HLEDGER(1)")),
            "header and footer dropped"
        );
    }

    #[test]
    fn markdown_splits_by_heading_outside_fences() {
        let page = "---\ntitle: x\n---\n# Budget\n\nIntro.\n\n## Targets\n\nSet a target.\n\n```sh\n# not a heading\n```\n\n![shot](images/a.png)\n\n### Monthly\n\nEvery month.\n";
        let sections = split_markdown("budget.md", page);
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Budget", "Budget > Targets", "Budget > Targets > Monthly"]
        );
        assert_eq!(sections[1].id, "ledgeline:budget.md#targets");
        assert!(sections[1].text.contains("# not a heading"));
        assert!(!sections[1].text.contains("images/a.png"));
    }

    #[test]
    fn search_ranks_the_obvious_section_first() {
        let mut sections = split_hledger_manual(MANUAL);
        sections.extend(split_markdown(
            "budget.md",
            "# Budget\n\nBudgets compare spending to a target.\n",
        ));
        let index = DocIndex::new(sections);
        let hits = index.search("how do I pivot by payee", None, 3);
        assert!(
            hits[..2]
                .iter()
                .all(|hit| hit.title.starts_with("Pivoting")),
            "{hits:?}"
        );
        let main = hits
            .iter()
            .find(|hit| hit.title == "Pivoting")
            .expect("the main section");
        assert!(main.snippet.contains("--pivot"), "{:?}", main.snippet);
        let hits = index.search("budget target", Some(Source::Ledgeline), 3);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "ledgeline:budget.md");
        assert!(index.search("budget", Some(Source::Hledger), 3).is_empty());
        assert!(index.search("", None, 3).is_empty());
    }

    #[test]
    fn repeated_headings_get_unique_ids() {
        let page = "# P\n\n## Examples\n\na\n\n## Examples\n\nb\n";
        let ids: Vec<String> = split_markdown("p.md", page)
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(
            ids,
            vec!["ledgeline:p.md#examples", "ledgeline:p.md#examples-2"]
        );
    }

    #[test]
    fn tokens_keep_hyphenated_words_and_drop_flag_dashes() {
        assert_eq!(
            tokens("--pivot auto-postings The"),
            vec!["pivot", "auto-postings", "auto", "postings"]
        );
    }

    #[test]
    fn the_embedded_docs_are_indexed() {
        // Built from the workspace's docs/ (build.rs). A published crate
        // ships its own copy; neither is empty.
        let sections = ledgeline_sections();
        if sections.is_empty() {
            return; // a build with no docs at all (case 3 in build.rs)
        }
        assert!(sections.iter().all(|s| s.source == Source::Ledgeline));
        assert!(
            !sections.iter().any(|s| s.id.contains("development/")),
            "contributor docs are left out"
        );
        let index = DocIndex::new(sections);
        assert!(!index.search("budget", None, 5).is_empty());
    }

    /// The real manual of the hledger on PATH, when there is one, fetched the
    /// way production fetches it ([`Hledger::manual`]), whose arguments
    /// differ between hledger 1 and 2.
    ///
    /// [`Hledger::manual`]: crate::hledger::Hledger::manual
    #[test]
    fn the_real_manual_splits_sensibly() {
        use crate::hledger::{Hledger, Version};
        let Ok(version) = std::process::Command::new("hledger")
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
        else {
            return;
        };
        let Some(version) = Version::parse(&String::from_utf8_lossy(&version.stdout)) else {
            return;
        };
        let hledger = Hledger::for_tests_at(std::path::Path::new("hledger"), version);
        let Ok(output) = hledger.manual() else {
            return;
        };
        let sections = split_hledger_manual(&output.stdout_lossy());
        if sections.is_empty() {
            return;
        }
        assert!(sections.len() > 100, "{} sections", sections.len());
        let index = DocIndex::new(sections);
        let hits = index.search("pivot", None, 5);
        assert!(
            hits.iter().any(|hit| hit.title.contains("Pivot")),
            "{hits:?}"
        );
        let hits = index.search("balance assertions", None, 5);
        assert!(
            hits.iter()
                .any(|hit| hit.title.to_lowercase().contains("assertion")),
            "{hits:?}"
        );
    }
}
