//! A report moving to another folder keeps pointing at the same files.
//!
//! When **Rename or move the report…** puts a report in another folder,
//! every path written relative to the report is rewritten so it names the
//! same file from the new folder:
//!
//! | Where | Written as | Rewritten |
//! | --- | --- | --- |
//! | frontmatter `journal:` | `../all.journal` | by [`super::journal::rebase`] |
//! | a block's source | `@shared/x.args` | the word, quoting kept when needed |
//! | a `Template` display | `file=blocks/x.html` | the option's value, its key as written |
//! | prose links and images | `[x](notes/a.md)`, `![](img/c.png)`, `[r]: d.md` | the destination only |
//! | raw HTML in the prose | `<img src="img/c.png">`, `<a href='a.md'>` | the quoted value only |
//!
//! Root-based paths (`/…`, `@/…`), URLs (`https:`, `mailto:`, `data:`),
//! fragments (`#x`), home and drive paths stay as written. A link's `#x` or
//! `?q` suffix is kept. Links inside snapshot regions are left alone (the
//! regions are rewritten by the next snapshot update anyway).
//!
//! Every rewrite is a minimal edit of the bytes of that path, nothing else.
//! A path this can't rewrite with certainty (an escaped or entity-encoded
//! link destination, an args path that leaves the folder) is left as it was
//! and listed in [`Relocated::skipped`], so the move goes ahead and the app
//! can say what to check.
//!
//! A block whose text changes gets a new id (unless it pins one with `id=`),
//! so its old snapshot region is removed here; the caller refreshes the
//! snapshots when the report keeps them ([`Relocated::blocks_changed`]).

use std::ops::Range;

use ledgeline_core::vault::VaultPath;
use pulldown_cmark::{Event, LinkType, Parser, Tag};

use super::EditError;
use super::frontmatter::relative_entry;
use super::journal::{join, lexical_relative, rebase};
use crate::blocks::KindId;
use crate::grammar::confined_path;
use crate::report::frontmatter::locate;
use crate::report::{Block, Report, options};

/// What a move did to a report's text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Relocated {
    /// The new text.
    pub text: String,
    /// Each rewritten path, `old → new`, in file order (journals last).
    pub rewritten: Vec<String>,
    /// Paths left as written, with why.
    pub skipped: Vec<String>,
    /// Whether any block's text changed (its id and snapshot with it).
    pub blocks_changed: bool,
}

/// `text` (a report in folder `from`) as it should read in folder `to`
/// (both root-relative). Unchanged when the folders are the same.
///
/// # Errors
/// [`EditError`] from rewriting `journal:` (an unusual frontmatter layout).
pub fn relocate(text: &str, from: &VaultPath, to: &VaultPath) -> Result<Relocated, EditError> {
    if from == to {
        return Ok(Relocated {
            text: text.to_string(),
            ..Relocated::default()
        });
    }
    let (from_dir, to_dir) = (from.as_str(), to.as_str());
    let report = Report::parse(text);
    let mut out = Relocated::default();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();

    for block in &report.blocks {
        let before = edits.len();
        block_edits(text, block, from_dir, to_dir, &mut edits, &mut out);
        if edits.len() > before {
            out.blocks_changed = true;
            if block.body.explicit_id.is_none()
                && let Some(region) = report.snapshot(&block.id)
            {
                edits.push((region.span.clone(), String::new()));
            }
        }
    }
    let regions: Vec<Range<usize>> = report
        .snapshots
        .regions
        .iter()
        .map(|r| r.span.clone())
        .collect();
    let fences: Vec<Range<usize>> = report.blocks.iter().map(|b| b.fence.clone()).collect();
    link_edits(
        text, from_dir, to_dir, &regions, &fences, &mut edits, &mut out,
    );

    edits.sort_by_key(|(range, _)| range.start);
    let mut moved = String::with_capacity(text.len());
    let mut at = 0;
    for (range, replacement) in &edits {
        if range.start < at {
            // Overlapping (a link inside a removed region): the first wins.
            continue;
        }
        moved.push_str(&text[at..range.start]);
        moved.push_str(replacement);
        at = range.end;
    }
    moved.push_str(&text[at..]);

    // A changed block's old id may still have an image definition
    // (`[id]: data:…`) in the images region: dropped with its region.
    let moved = if out.blocks_changed {
        super::drop_dead_snapshots(moved)
    } else {
        moved
    };
    let journals_before = report.frontmatter.journals.clone();
    out.text = rebase(&moved, from, to)?;
    let journals_after = crate::report::Frontmatter::parse(&out.text, &mut Vec::new()).journals;
    for (old, new) in journals_before.iter().zip(&journals_after) {
        if old != new {
            out.rewritten.push(format!("journal: {old} → {new}"));
        }
    }
    Ok(out)
}

// ---- blocks -----------------------------------------------------------------

/// The edits for one block's `@args` words and template `file=` values.
fn block_edits(
    text: &str,
    block: &Block,
    from_dir: &str,
    to_dir: &str,
    edits: &mut Vec<(Range<usize>, String)>,
    out: &mut Relocated,
) {
    let span = block.body_span.clone();
    let raw_lines = lines_with_offsets(&text[span.clone()], span.start);
    let body_lines: Vec<&str> = block.body_text.lines().collect();
    // The source: the first non-blank lines up to a blank line (grammar.rs).
    let mut source_lines = Vec::new();
    let mut started = false;
    for (index, line) in body_lines.iter().enumerate() {
        let blank = line.trim().is_empty();
        if blank && started {
            break;
        }
        if !blank {
            started = true;
            if !line.trim_start().starts_with('#') {
                source_lines.push(index);
            }
        }
    }
    let template_lines: Vec<usize> = block
        .body
        .displays
        .iter()
        .filter(|d| d.kind.is_some_and(|k| k.id == KindId::Template))
        .flat_map(|d| d.options.iter().filter(|o| o.key == "file").map(|o| o.line))
        .filter(|line| *line > 0)
        .map(|line| line - 1)
        .collect();

    for &index in &source_lines {
        let Some((line, offset)) = raw_lines.get(index) else {
            continue;
        };
        for (range, word) in words(line) {
            let Some(raw) = unquote(word).and_then(|w| w.strip_prefix('@').map(str::to_string))
            else {
                continue;
            };
            let Some(new) = rebased_file(&raw, from_dir, to_dir, ".args", out, block) else {
                continue;
            };
            let replacement = format!("@{}", quoted(&new, word.contains(['\'', '"'])));
            out.rewritten.push(format!("@{raw} → @{new}"));
            edits.push((offset + range.start..offset + range.end, replacement));
        }
    }
    for index in template_lines {
        let Some((line, offset)) = raw_lines.get(index) else {
            continue;
        };
        for (range, word) in words(line) {
            let Some(eq) = word.find('=') else {
                continue;
            };
            if !word[..eq].eq_ignore_ascii_case("file") {
                continue;
            }
            let Some(raw) = unquote(&word[eq + 1..]) else {
                continue;
            };
            let Some(new) = rebased_file(&raw, from_dir, to_dir, ".html", out, block) else {
                continue;
            };
            let value_quoted = word[eq + 1..].contains(['\'', '"']);
            let replacement = format!("{}={}", &word[..eq], quoted(&new, value_quoted));
            out.rewritten.push(format!("file={raw} → file={new}"));
            edits.push((offset + range.start..offset + range.end, replacement));
        }
    }
}

/// The path to write in `to_dir` for `raw` (an args or template path written
/// in `from_dir`), or `None` when it stays as written: root-based, or one
/// that doesn't resolve (left for the block to report; noted).
fn rebased_file(
    raw: &str,
    from_dir: &str,
    to_dir: &str,
    extension: &str,
    out: &mut Relocated,
    block: &Block,
) -> Option<String> {
    if raw.starts_with('/') {
        return None;
    }
    let Ok(target) = confined_path(raw, from_dir, extension, "") else {
        out.skipped.push(format!(
            "block {}: {raw} doesn't name a file in the folder, so it was left as written",
            block.id
        ));
        return None;
    };
    let new = relative_entry(to_dir, &target);
    // Still the same file from the new folder?
    (confined_path(&new, to_dir, extension, "").as_deref() == Ok(target.as_str()) && new != raw)
        .then_some(new)
}

/// Each line of `text` (without its line end) and its offset in the file.
fn lines_with_offsets(text: &str, base: usize) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        out.push((line.trim_end_matches(['\n', '\r']), base + at));
        at += line.len();
    }
    out
}

/// The shell-style words of `line` with their byte ranges, quotes kept.
/// Stops at a word starting with `#` (a comment, as shlex reads it).
fn words(line: &str) -> Vec<(Range<usize>, &str)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'#' {
            break;
        }
        let start = i;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(q) if b == q => quote = None,
                Some(b'"') if b == b'\\' => i += 1,
                Some(_) => {}
                None if b == b'\'' || b == b'"' => quote = Some(b),
                None if b == b'\\' => i += 1,
                None if b.is_ascii_whitespace() => break,
                None => {}
            }
            i += 1;
        }
        let end = i.min(bytes.len());
        out.push((start..end, &line[start..end]));
    }
    out
}

/// One word, unquoted as shlex reads it; `None` unless it is one word.
fn unquote(word: &str) -> Option<String> {
    match shlex::split(word).as_deref() {
        Some([one]) => Some(one.clone()),
        _ => None,
    }
}

/// `path` as a word: quoted when it needs to be (or was).
fn quoted(path: &str, was_quoted: bool) -> String {
    let plain = !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+,:=@%".contains(&b) || b >= 0x80);
    if plain && !was_quoted {
        path.to_string()
    } else {
        shlex::try_quote(path).map_or_else(|_| path.to_string(), |q| q.into_owned())
    }
}

// ---- prose links --------------------------------------------------------------

/// The edits for the prose's inline links and images and its reference
/// definitions, outside `regions` (snapshots) and `fences` (blocks).
fn link_edits(
    text: &str,
    from_dir: &str,
    to_dir: &str,
    regions: &[Range<usize>],
    fences: &[Range<usize>],
    edits: &mut Vec<(Range<usize>, String)>,
    out: &mut Relocated,
) {
    let start = locate(text).map_or_else(
        || if text.starts_with('\u{feff}') { 3 } else { 0 },
        |l| l.body_start,
    );
    let body = &text[start..];
    let skip = |at: usize| {
        regions.iter().any(|r| r.contains(&at)) || fences.iter().any(|f| f.contains(&at))
    };
    let mut iter = Parser::new_ext(body, options()).into_offset_iter();
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    for (event, range) in iter.by_ref() {
        if matches!(event, Event::Html(_) | Event::InlineHtml(_)) {
            if !skip(start + range.start) {
                html_paths(body, range, start, &mut found, out);
            }
            continue;
        }
        let (Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url,
            ..
        })
        | Event::Start(Tag::Image {
            link_type: LinkType::Inline,
            dest_url,
            ..
        })) = event
        else {
            continue;
        };
        if skip(start + range.start) || !is_relative_link(&dest_url) {
            continue;
        }
        let span = &body[range.clone()];
        // The destination follows the last `](` it can be read after (a
        // link's text may hold an image with its own).
        let at = span
            .rmatch_indices("](")
            .find_map(|(i, _)| dest_at(span, i + 2, &dest_url));
        match at {
            Some(offset) => found.push((
                start + range.start + offset..start + range.start + offset + dest_url.len(),
                dest_url.to_string(),
            )),
            None => out.skipped.push(format!(
                "the link to {dest_url} is written with escapes, so it was left as written"
            )),
        }
    }
    for (_, def) in iter.reference_definitions().iter() {
        if skip(start + def.span.start) || !is_relative_link(&def.dest) {
            continue;
        }
        let span = &body[def.span.clone()];
        let at = span
            .find("]:")
            .and_then(|i| dest_at(span, i + 2, &def.dest));
        match at {
            Some(offset) => found.push((
                start + def.span.start + offset..start + def.span.start + offset + def.dest.len(),
                def.dest.to_string(),
            )),
            None => out.skipped.push(format!(
                "the link to {} is written with escapes, so it was left as written",
                def.dest
            )),
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    for (range, dest) in found {
        if let Some(new) = rebased_link(&dest, from_dir, to_dir) {
            out.rewritten.push(format!("{dest} → {new}"));
            edits.push((range, new));
        }
    }
}

/// The relative `src=`/`href=` values in the raw HTML at `range` of `body`
/// (`start`: where `body` starts in the text), for `found`. A value in
/// quotes is rewritten; one written without quotes or with an entity
/// (`&amp;`) is listed in [`Relocated::skipped`] instead, as escaped
/// markdown links are.
fn html_paths(
    body: &str,
    range: Range<usize>,
    start: usize,
    found: &mut Vec<(Range<usize>, String)>,
    out: &mut Relocated,
) {
    let html = &body[range.clone()];
    if html.trim_start().starts_with("<!--") {
        return;
    }
    let lower = html.to_ascii_lowercase();
    for name in ["src", "href"] {
        for (at, _) in lower.match_indices(name) {
            // A whole attribute name: after a space, before `=`.
            if !html[..at].ends_with(|c: char| c.is_ascii_whitespace()) {
                continue;
            }
            let rest = &html[at + name.len()..];
            let Some(after_eq) = rest.trim_start().strip_prefix('=') else {
                continue;
            };
            let value = after_eq.trim_start();
            let value_at = html.len() - value.len();
            let (dest, offset) = match value.chars().next() {
                Some(quote @ ('"' | '\'')) => match value[1..].find(quote) {
                    Some(end) => (&value[1..=end], value_at + 1),
                    None => continue,
                },
                _ => {
                    let end = value
                        .find(|c: char| c.is_ascii_whitespace() || c == '>')
                        .unwrap_or(value.len());
                    let bare = value[..end].trim_end_matches('/');
                    if is_relative_link(bare) {
                        out.skipped.push(format!(
                            "the HTML {name}={bare} has no quotes, so it was left as written"
                        ));
                    }
                    continue;
                }
            };
            if !is_relative_link(dest) {
                continue;
            }
            if dest.contains('&') {
                out.skipped.push(format!(
                    "the HTML {name}=\"{dest}\" is written with entities, so it was left as written"
                ));
                continue;
            }
            let from = start + range.start + offset;
            found.push((from..from + dest.len(), dest.to_string()));
        }
    }
}

/// Where `dest` starts in `span` at or after `from`: past spaces, a line
/// end, and an opening `<`; `None` unless it is written there literally.
fn dest_at(span: &str, from: usize, dest: &str) -> Option<usize> {
    let rest = span.get(from..)?;
    let trimmed = rest.trim_start_matches([' ', '\t', '\n', '\r']);
    let mut at = from + rest.len() - trimmed.len();
    let trimmed = match trimmed.strip_prefix('<') {
        Some(inner) => {
            at += 1;
            inner
        }
        None => trimmed,
    };
    trimmed.starts_with(dest).then_some(at)
}

/// Whether a link destination is a path relative to the report.
fn is_relative_link(dest: &str) -> bool {
    if dest.is_empty() || dest.starts_with(['#', '/', '\\', '~', '?']) {
        return false;
    }
    // A scheme (`https:`, `mailto:`, `data:`, a drive `C:`).
    let scheme = dest.find(':').is_some_and(|colon| {
        let head = &dest[..colon];
        !head.is_empty()
            && head.starts_with(|c: char| c.is_ascii_alphabetic())
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
            && !head.contains('/')
    });
    !scheme
}

/// `dest` (relative to `from_dir`) as written from `to_dir`, its `#x` or
/// `?q` kept; `None` when it reads the same.
fn rebased_link(dest: &str, from_dir: &str, to_dir: &str) -> Option<String> {
    let cut = dest.find(['#', '?']).unwrap_or(dest.len());
    let (path, suffix) = dest.split_at(cut);
    if path.is_empty() {
        return None;
    }
    let target = join(from_dir, path);
    let mut new = if target.is_empty() {
        // The root itself (`..` from a folder one deep).
        relative_entry(to_dir, "")
    } else {
        lexical_relative(to_dir, &target)
    };
    if new.is_empty() {
        new.push('.');
    }
    if path.ends_with('/') && !new.ends_with('/') {
        new.push('/');
    }
    new.push_str(suffix);
    (new != dest).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> VaultPath {
        if p.is_empty() {
            VaultPath::root()
        } else {
            VaultPath::new(p).expect("a path")
        }
    }

    const REPORT: &str = "---\ntype: report\ntitle: Money\njournal: ../all.journal\n---\n\n\
        See [the notes](notes/a.md#top), [the site](https://example.com), [up](/x.md), \
        [here](#money) and ![a logo](../img/logo.png \"Logo\").\n\n\
        [ref]: ../shared/terms.md\n\n\
        ```ledgeline-report\nbal expenses @../shared/spending.args @/shared/root.args\n\n\
        Template\n  file=../blocks/card.html\n```\n";

    #[test]
    fn a_move_rewrites_every_relative_path_and_nothing_else() {
        let moved = relocate(REPORT, &path("reports"), &path("archive/2026")).unwrap();
        let text = &moved.text;
        assert!(text.contains("journal: ../../all.journal\n"), "{text}");
        assert!(
            text.contains("[the notes](../../reports/notes/a.md#top)"),
            "{text}"
        );
        assert!(text.contains("[the site](https://example.com)"));
        assert!(text.contains("[up](/x.md)"));
        assert!(text.contains("[here](#money)"));
        assert!(
            text.contains("![a logo](../../img/logo.png \"Logo\")"),
            "{text}"
        );
        assert!(text.contains("[ref]: ../../shared/terms.md\n"), "{text}");
        assert!(
            text.contains("bal expenses @../../shared/spending.args @/shared/root.args\n"),
            "{text}"
        );
        assert!(text.contains("  file=../../blocks/card.html\n"), "{text}");
        assert!(moved.blocks_changed);
        assert!(moved.skipped.is_empty(), "{:?}", moved.skipped);
        assert_eq!(moved.rewritten.len(), 6, "{:?}", moved.rewritten);
        // Only those bytes changed: moving back restores the file.
        let back = relocate(text, &path("archive/2026"), &path("reports")).unwrap();
        assert_eq!(back.text, REPORT);
    }

    #[test]
    fn a_rename_in_the_same_folder_changes_nothing() {
        let same = relocate(REPORT, &path("reports"), &path("reports")).unwrap();
        assert_eq!(same.text, REPORT);
        assert!(same.rewritten.is_empty() && !same.blocks_changed);
    }

    #[test]
    fn moves_to_and_from_the_root() {
        let up = relocate(REPORT, &path("reports"), &path("")).unwrap();
        assert!(up.text.contains("journal: all.journal\n"));
        assert!(up.text.contains("@shared/spending.args"), "{}", up.text);
        assert!(up.text.contains("(reports/notes/a.md#top)"));
        assert!(up.text.contains("[ref]: shared/terms.md"));
        let down = relocate(&up.text, &path(""), &path("reports")).unwrap();
        assert_eq!(down.text, REPORT);
    }

    #[test]
    fn quoted_args_keep_their_quotes_and_bad_paths_are_noted() {
        let text = "---\ntype: report\n---\n\n```ledgeline-report\nbal x @'my args/a b.args' @../../../out.args # @c.args\n```\n";
        let moved = relocate(text, &path("r"), &path("s/t")).unwrap();
        assert!(
            moved
                .text
                .contains("@'../../r/my args/a b.args' @../../../out.args # @c.args"),
            "{}",
            moved.text
        );
        assert_eq!(moved.skipped.len(), 1, "{:?}", moved.skipped);
        assert!(moved.skipped[0].contains("out.args"));
    }

    #[test]
    fn a_changed_block_loses_its_snapshot_region_but_a_pinned_id_keeps_it() {
        let block = "```ledgeline-report\nbal x @a.args\n```\n";
        let id = Report::parse(&format!("---\ntype: report\n---\n{block}")).blocks[0]
            .id
            .clone();
        let text = format!(
            "---\ntype: report\n---\n{block}<!-- ledgeline-report:begin {id} -->\n| a |\n<!-- ledgeline-report:end {id} -->\n\nafter\n"
        );
        let moved = relocate(&text, &path("r"), &path("s")).unwrap();
        assert!(
            !moved.text.contains("ledgeline-report:begin"),
            "{}",
            moved.text
        );
        assert!(moved.text.contains("@../r/a.args"));
        assert!(moved.text.ends_with("\nafter\n"));

        let pinned = "```ledgeline-report\nbal x @a.args\n\nTable\n  id=kept\n```\n";
        let text = format!(
            "---\ntype: report\n---\n{pinned}<!-- ledgeline-report:begin lr-kept -->\n| a |\n<!-- ledgeline-report:end lr-kept -->\n"
        );
        let moved = relocate(&text, &path("r"), &path("s")).unwrap();
        assert!(moved.text.contains("begin lr-kept"), "{}", moved.text);
    }

    #[test]
    fn links_in_code_and_snapshot_regions_stay() {
        let text = "---\ntype: report\n---\n\n`[a](b.md)`\n\n```\n[c](d.md)\n```\n\n<!-- ledgeline-report:images -->\n[lr-1]: x.snapshots/lr-1.svg\n<!-- /ledgeline-report:images -->\n";
        let moved = relocate(text, &path("r"), &path("s")).unwrap();
        assert_eq!(moved.text, text);
    }

    #[test]
    fn link_kinds() {
        assert!(is_relative_link("a.md"));
        assert!(is_relative_link("../a b.md"));
        assert!(!is_relative_link("https://x"));
        assert!(!is_relative_link("mailto:a@b"));
        assert!(!is_relative_link("data:image/png;base64,xx"));
        assert!(!is_relative_link("C:/x.md"));
        assert!(!is_relative_link("/x.md"));
        assert!(!is_relative_link("#x"));
        assert_eq!(rebased_link("a/", "r", "s").as_deref(), Some("../r/a/"));
        assert_eq!(rebased_link("../", "r", "s"), None);
        assert_eq!(
            rebased_link("x.md?a=1", "", "s").as_deref(),
            Some("../x.md?a=1")
        );
    }

    #[test]
    fn raw_html_paths_move_too() {
        let text = "---\ntype: report\n---\n\n<img src=\"img/a.png\" alt=x> and \
            <a href='notes/b.md#top'>b</a> and <a HREF=\"https://x.org\">x</a>\n\n\
            <div>\n<img data-src=\"no.png\" src=\"/root.png\">\n<img src=bare.png>\n\
            <a href=\"q.md?a=1&amp;b=2\">q</a>\n</div>\n\n<!-- src=\"c.png\" -->\n";
        let moved = relocate(text, &path("r"), &path("s")).unwrap();
        let out = &moved.text;
        assert!(out.contains("<img src=\"../r/img/a.png\" alt=x>"), "{out}");
        assert!(out.contains("<a href='../r/notes/b.md#top'>"), "{out}");
        assert!(out.contains("HREF=\"https://x.org\""), "{out}");
        assert!(
            out.contains("data-src=\"no.png\" src=\"/root.png\""),
            "{out}"
        );
        assert!(out.contains("<!-- src=\"c.png\" -->"), "{out}");
        assert_eq!(moved.rewritten.len(), 2, "{:?}", moved.rewritten);
        assert_eq!(moved.skipped.len(), 2, "{:?}", moved.skipped);
        assert!(moved.skipped.iter().any(|s| s.contains("bare.png")));
        assert!(moved.skipped.iter().any(|s| s.contains("q.md")));
        let back = relocate(out, &path("s"), &path("r")).unwrap();
        assert_eq!(back.text, text);
    }

    #[test]
    fn a_changed_blocks_inline_image_definition_goes_with_it() {
        let block = "```ledgeline-report\nbal x @a.args\n```\n";
        let id = Report::parse(&format!("---\ntype: report\n---\n{block}")).blocks[0]
            .id
            .clone();
        let text = format!(
            "---\ntype: report\n---\n{block}<!-- ledgeline-report:begin {id} -->\n![x][{id}]\n<!-- ledgeline-report:end {id} -->\n\n\
             <!-- ledgeline-report:images -->\n[{id}]: data:image/svg+xml;base64,AAAA\n<!-- /ledgeline-report:images -->\n"
        );
        let moved = relocate(&text, &path("r"), &path("s")).unwrap();
        assert!(moved.blocks_changed);
        assert!(!moved.text.contains("data:image"), "{}", moved.text);
        assert!(!moved.text.contains(id.as_str()), "{}", moved.text);
    }

    #[test]
    fn angle_bracket_destinations() {
        let text = "---\ntype: report\n---\n\n[a](<my notes/a.md>)\n";
        let moved = relocate(text, &path("r"), &path("s")).unwrap();
        assert!(
            moved.text.contains("[a](<../r/my notes/a.md>)"),
            "{}",
            moved.text
        );
    }
}
