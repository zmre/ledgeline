//! A report's frontmatter: where it is, the keys Reporter reads, and the
//! span of every top-level key so later phases can edit one minimally.
//!
//! The block is found where MBR finds it ([`locate`] is invoicer-core's port
//! of `mbr_core::frontmatter::leading_metadata`): at byte 0 (after a BOM), a
//! `---` line, a non-blank line, and the first later `---` or `...` line. It
//! is read with yaml-rust2, MBR's parser, so a report reads the same in both.
//! Reports are untrusted, so the alias-expansion guard from invoicer-core
//! comes too. The YAML is never written back: Rust has no
//! formatting-preserving YAML library, so edits will work on [`Entry`] spans.

use std::collections::HashMap;
use std::ops::Range;

use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::{Yaml, YamlLoader};

use crate::Warning;

const BOM: &str = "\u{feff}";

/// Where the frontmatter is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    /// From the opening `---` through the closing line's marker.
    pub block: Range<usize>,
    /// The YAML between the two marker lines.
    pub content: Range<usize>,
    /// The first byte of the body: after the closing line and its line end.
    pub body_start: usize,
}

/// Find a document's frontmatter, as MBR does.
#[must_use]
pub fn locate(source: &str) -> Option<Located> {
    let offset = if source.starts_with(BOM) {
        BOM.len()
    } else {
        0
    };
    let bytes = &source.as_bytes()[offset..];
    if run_of(bytes, b'-') != 3 {
        return None;
    }
    let content_start = next_line(bytes, 3);
    if !bytes[3..content_start].iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let first = &bytes[content_start..];
    if closing_line(first).is_some() || blank_line(first).is_some() {
        return None;
    }
    let mut line = next_line(bytes, content_start);
    while line < bytes.len() {
        if let Some(closer) = closing_line(&bytes[line..]) {
            let end = line + closer;
            return Some(Located {
                block: offset..offset + end,
                content: offset + content_start..offset + line,
                body_start: offset + end + line_end(&bytes[end..]).unwrap_or(0),
            });
        }
        line = next_line(bytes, line);
    }
    None
}

fn run_of(bytes: &[u8], byte: u8) -> usize {
    bytes.iter().take_while(|&&b| b == byte).count()
}

fn next_line(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |at| from + at + 1)
}

fn line_end(bytes: &[u8]) -> Option<usize> {
    match bytes {
        [] => Some(0),
        [b'\r', b'\n', ..] => Some(2),
        [b'\n' | b'\r', ..] => Some(1),
        _ => None,
    }
}

fn blank_line(bytes: &[u8]) -> Option<usize> {
    let spaces = bytes
        .iter()
        .take_while(|&&b| matches!(b, b' ' | b'\t' | 0x0b | 0x0c))
        .count();
    line_end(&bytes[spaces..]).map(|eol| spaces + eol)
}

fn closing_line(bytes: &[u8]) -> Option<usize> {
    if run_of(bytes, b'-') != 3 && run_of(bytes, b'.') != 3 {
        return None;
    }
    let end = 3 + run_of(&bytes[3..], b' ');
    line_end(&bytes[end..]).map(|_| end)
}

/// `snapshots:` — when Reporter writes snapshots into the file (plan 57 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotMode {
    /// Never.
    Off,
    /// When the report is saved in the app.
    OnSave,
    /// Whenever results change, throttled.
    Auto,
}

/// `snapshot-images:` — how snapshot images are stored (plan 57 §5, N7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotImages {
    /// `data:` URIs in the report.
    Inline,
    /// SVG files in `<stem>.snapshots/`.
    Files,
}

/// One top-level key and the lines it spans (its key line plus the indented
/// or `- ` lines under it), for minimal edits later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The key.
    pub key: String,
    /// From the start of its key line to the end of its last line (with the
    /// line end).
    pub span: Range<usize>,
}

/// A report's frontmatter, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frontmatter {
    /// Where it is; `None` when the report has none.
    pub located: Option<Located>,
    /// The top-level keys and their spans, in order. Empty when the lines
    /// can't be matched to the keys YAML reads (an unusual layout), so an
    /// editor refuses rather than guesses.
    pub entries: Vec<Entry>,
    /// `type:`.
    pub note_type: Option<String>,
    /// `title:`.
    pub title: Option<String>,
    /// `journal:`, a string or a list; relative to the report or `/`-rooted.
    pub journals: Vec<String>,
    /// `grid-template:`, uninterpreted (MBR validates it, MD1).
    pub grid_template: Option<String>,
    /// `style:` (`slides` picks the slides view).
    pub style: Option<String>,
    /// `snapshots:`.
    pub snapshots: Option<SnapshotMode>,
    /// `snapshot-images:`.
    pub snapshot_images: Option<SnapshotImages>,
    /// `modified:`, as written.
    pub modified: Option<String>,
    /// `slide-advance:`, seconds between slides when the slides play on
    /// their own (the widget reads the same key; `off` or absent: they
    /// start paused).
    pub slide_advance: Option<u32>,
}

/// The longest `slide-advance:` interval, in seconds (an hour).
pub const MAX_SLIDE_ADVANCE: u32 = 3600;

impl Frontmatter {
    /// Read `source`'s frontmatter. Problems are warnings: a report with
    /// broken frontmatter still shows, with no fields.
    #[must_use]
    pub fn parse(source: &str, warnings: &mut Vec<Warning>) -> Self {
        let Some(located) = locate(source) else {
            return Self::default();
        };
        let first_line = line_of(source, located.content.start);
        let content = &source[located.content.clone()];
        let mut out = Self {
            located: Some(located.clone()),
            ..Self::default()
        };
        let hash = match load(content, first_line) {
            Ok(hash) => hash,
            Err(warning) => {
                warnings.push(warning);
                return out;
            }
        };
        let field = |key: &str| hash.get(&Yaml::String(key.to_string()));
        let mut text = |key: &str| match field(key) {
            None | Some(Yaml::Null) => None,
            Some(value) => scalar(value).or_else(|| {
                warnings.push(Warning::new(
                    Some(first_line),
                    format!("`{key}:` should be text"),
                ));
                None
            }),
        };
        out.note_type = text("type");
        out.title = text("title");
        out.grid_template = text("grid-template");
        out.style = text("style");
        out.modified = text("modified");
        let snapshots = text("snapshots");
        let images = text("snapshot-images");
        let advance = text("slide-advance");
        out.snapshots = snapshots.and_then(|v| match v.as_str() {
            "off" => Some(SnapshotMode::Off),
            "on-save" => Some(SnapshotMode::OnSave),
            "auto" => Some(SnapshotMode::Auto),
            // YAML 1.2 reads `off` as text, but a quoted or odd value lands here.
            other => {
                warnings.push(Warning::new(
                    Some(first_line),
                    format!("`snapshots: {other}` should be off, on-save or auto; ignored"),
                ));
                None
            }
        });
        out.snapshot_images = images.and_then(|v| match v.as_str() {
            "inline" => Some(SnapshotImages::Inline),
            "files" => Some(SnapshotImages::Files),
            other => {
                warnings.push(Warning::new(
                    Some(first_line),
                    format!("`snapshot-images: {other}` should be inline or files; ignored"),
                ));
                None
            }
        });
        out.slide_advance = match advance.as_deref().map(str::trim) {
            None | Some("off" | "no" | "false" | "0") => None,
            Some(value) => match value.parse::<u32>() {
                Ok(seconds) if (1..=MAX_SLIDE_ADVANCE).contains(&seconds) => Some(seconds),
                _ => {
                    warnings.push(Warning::new(
                        Some(first_line),
                        format!(
                            "`slide-advance: {value}` should be seconds from 1 to \
                             {MAX_SLIDE_ADVANCE}, or off; ignored"
                        ),
                    ));
                    None
                }
            },
        };
        out.journals = match field("journal") {
            None | Some(Yaml::Null) => Vec::new(),
            Some(Yaml::Array(items)) => items
                .iter()
                .filter_map(|item| {
                    scalar(item).or_else(|| {
                        warnings.push(Warning::new(
                            Some(first_line),
                            "a `journal:` entry should be a path",
                        ));
                        None
                    })
                })
                .collect(),
            Some(value) => match scalar(value) {
                Some(path) => vec![path],
                None => {
                    warnings.push(Warning::new(
                        Some(first_line),
                        "`journal:` should be a path or a list of paths",
                    ));
                    Vec::new()
                }
            },
        };
        let keys: Vec<String> = hash.keys().filter_map(scalar).collect();
        out.entries = entries(source, &located, &keys);
        out
    }

    /// Whether this is a report (`type: report`).
    #[must_use]
    pub fn is_report(&self) -> bool {
        self.note_type.as_deref() == Some("report")
    }

    /// The first byte of the body (0 without frontmatter, or after a BOM).
    #[must_use]
    pub fn body_start(&self, source: &str) -> usize {
        self.located.as_ref().map_or_else(
            || {
                if source.starts_with(BOM) {
                    BOM.len()
                } else {
                    0
                }
            },
            |l| l.body_start,
        )
    }
}

/// A scalar as text (strings as written, numbers and booleans as YAML prints
/// them); `None` for lists, maps and nulls.
fn scalar(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(s) | Yaml::Real(s) => Some(s.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// 1-based line of byte `at`.
pub(crate) fn line_of(source: &str, at: usize) -> usize {
    source.as_bytes()[..at.min(source.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// The most values a frontmatter block may expand to, each alias counted at
/// the size of what it names (invoicer-core's SEC-4 guard against "billion
/// laughs").
const MAX_YAML_NODES: u64 = 100_000;

fn load(content: &str, first_line: usize) -> Result<yaml_rust2::yaml::Hash, Warning> {
    if let Some(line) = over_expanded(content) {
        return Err(Warning::new(
            Some(first_line + line.saturating_sub(1)),
            format!(
                "the frontmatter's aliases expand to more than {MAX_YAML_NODES} values; ignored"
            ),
        ));
    }
    let docs = YamlLoader::load_from_str(content).map_err(|e| {
        Warning::new(
            Some(first_line + e.marker().line().saturating_sub(1)),
            format!("the frontmatter is not valid YAML: {}", e.info()),
        )
    })?;
    match docs.into_iter().next() {
        None => Ok(yaml_rust2::yaml::Hash::new()),
        Some(Yaml::Hash(hash)) => Ok(hash),
        Some(_) => Err(Warning::new(
            Some(first_line),
            "the frontmatter is not a list of `key: value` lines",
        )),
    }
}

/// The 1-based line (within `content`) where alias expansion passes
/// [`MAX_YAML_NODES`]; syntax errors are left to the loader.
fn over_expanded(content: &str) -> Option<usize> {
    if !content.contains('*') {
        return None;
    }
    let mut parser = Parser::new_from_str(content);
    let mut anchors: HashMap<usize, u64> = HashMap::new();
    let mut open: Vec<(usize, u64)> = Vec::new();
    let mut total: u64 = 0;
    let finish = |anchors: &mut HashMap<usize, u64>, open: &mut Vec<(usize, u64)>, anchor, size| {
        if anchor != 0 {
            anchors.insert(anchor, size);
        }
        if let Some((_, parent)) = open.last_mut() {
            *parent = parent.saturating_add(size);
        }
    };
    loop {
        let (event, mark) = parser.next_token().ok()?;
        match event {
            Event::StreamEnd => return None,
            Event::Scalar(_, _, anchor, _) => {
                total = total.saturating_add(1);
                finish(&mut anchors, &mut open, anchor, 1);
            }
            Event::Alias(id) => {
                let size = anchors.get(&id).copied().unwrap_or(1);
                total = total.saturating_add(size);
                finish(&mut anchors, &mut open, 0, size);
            }
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                total = total.saturating_add(1);
                open.push((anchor, 1));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((anchor, size)) = open.pop() {
                    finish(&mut anchors, &mut open, anchor, size);
                }
            }
            _ => {}
        }
        if total > MAX_YAML_NODES {
            return Some(mark.line());
        }
    }
}

/// The top-level entries of the block, matched against the keys YAML read
/// (`keys`, in order). Empty on any mismatch.
fn entries(source: &str, located: &Located, keys: &[String]) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    let mut at = located.content.start;
    while at < located.content.end {
        let end = source[at..located.content.end]
            .find('\n')
            .map_or(located.content.end, |n| at + n + 1);
        let line = &source[at..end];
        let continuation = line.starts_with([' ', '\t', '-']);
        let blank_or_comment = line.trim().is_empty() || line.starts_with('#');
        if continuation {
            if let Some(entry) = found.last_mut() {
                entry.span.end = end;
            }
        } else if !blank_or_comment {
            let key = line.split_once(':').map(|(k, _)| unquote(k.trim()));
            match key {
                Some(key) => found.push(Entry { key, span: at..end }),
                None => return Vec::new(),
            }
        }
        at = end;
    }
    if found.iter().map(|e| &e.key).eq(keys.iter()) {
        found
    } else {
        Vec::new()
    }
}

fn unquote(key: &str) -> String {
    let quoted = key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')));
    if quoted {
        key[1..key.len() - 1].to_string()
    } else {
        key.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> (Frontmatter, Vec<Warning>) {
        let mut warnings = Vec::new();
        (Frontmatter::parse(source, &mut warnings), warnings)
    }

    #[test]
    fn slide_advance_is_seconds_or_off() {
        let read = |value: &str| {
            parse(&format!("---\ntype: report\nslide-advance: {value}\n---\n"))
        };
        assert_eq!(read("10").0.slide_advance, Some(10));
        assert_eq!(read("\"15\"").0.slide_advance, Some(15));
        for off in ["off", "0", "false"] {
            let (fm, warnings) = read(off);
            assert_eq!(fm.slide_advance, None, "{off}");
            assert!(warnings.is_empty(), "{off}: {warnings:?}");
        }
        for bad in ["fast", "-3", "1.5", "3601"] {
            let (fm, warnings) = read(bad);
            assert_eq!(fm.slide_advance, None, "{bad}");
            assert!(warnings[0].to_string().contains("slide-advance"), "{bad}");
        }
    }

    #[test]
    fn reads_the_report_keys() {
        let source = "---\ntype: report\ntitle: Health\njournal: [../fitness.journal, ../habits.timedot]\n\
                      grid-template: '\"kpi kpi\" / 1fr 1fr'\nstyle: slides\nsnapshots: on-save\n\
                      snapshot-images: files\nmodified: 2026-12-06T09:12:00-07:00\n---\n\nBody\n";
        let (fm, warnings) = parse(source);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(fm.is_report());
        assert_eq!(fm.title.as_deref(), Some("Health"));
        assert_eq!(fm.journals, ["../fitness.journal", "../habits.timedot"]);
        assert_eq!(fm.grid_template.as_deref(), Some("\"kpi kpi\" / 1fr 1fr"));
        assert_eq!(fm.style.as_deref(), Some("slides"));
        assert_eq!(fm.snapshots, Some(SnapshotMode::OnSave));
        assert_eq!(fm.snapshot_images, Some(SnapshotImages::Files));
        assert_eq!(fm.modified.as_deref(), Some("2026-12-06T09:12:00-07:00"));
        assert_eq!(&source[fm.body_start(source)..], "\nBody\n");
        let keys: Vec<&str> = fm.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "type",
                "title",
                "journal",
                "grid-template",
                "style",
                "snapshots",
                "snapshot-images",
                "modified"
            ]
        );
        assert_eq!(&source[fm.entries[1].span.clone()], "title: Health\n");
    }

    #[test]
    fn a_journal_string_and_a_multi_line_list() {
        let (fm, _) = parse("---\njournal: main.journal\n---\n");
        assert_eq!(fm.journals, ["main.journal"]);
        let source = "---\ntype: report\njournal:\n  - a.journal\n  - b.timedot\ntitle: T\n---\n";
        let (fm, _) = parse(source);
        assert_eq!(fm.journals, ["a.journal", "b.timedot"]);
        assert_eq!(
            &source[fm.entries[1].span.clone()],
            "journal:\n  - a.journal\n  - b.timedot\n"
        );
    }

    #[test]
    fn no_frontmatter_and_bom() {
        let (fm, _) = parse("# Title\n---\n");
        assert_eq!(fm, Frontmatter::default());
        let source = "\u{feff}---\ntype: report\n---\nx";
        let (fm, _) = parse(source);
        assert!(fm.is_report());
        assert_eq!(&source[fm.body_start(source)..], "x");
        assert_eq!(Frontmatter::default().body_start("\u{feff}x"), 3);
    }

    #[test]
    fn crlf() {
        let source = "---\r\ntype: report\r\ntitle: T\r\n---\r\nbody\r\n";
        let (fm, warnings) = parse(source);
        assert!(warnings.is_empty());
        assert_eq!(fm.title.as_deref(), Some("T"));
        assert_eq!(&source[fm.body_start(source)..], "body\r\n");
        assert_eq!(&source[fm.entries[0].span.clone()], "type: report\r\n");
    }

    #[test]
    fn bad_values_are_warnings() {
        let (fm, warnings) =
            parse("---\nsnapshots: sometimes\nsnapshot-images: png\njournal: {a: 1}\n---\n");
        assert_eq!(fm.snapshots, None);
        assert_eq!(fm.snapshot_images, None);
        assert!(fm.journals.is_empty());
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let (fm, warnings) = parse("---\n: [\n---\n");
        assert_eq!(fm.note_type, None);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn an_alias_bomb_is_refused() {
        let mut yaml = String::from("a: &a [x, x, x, x, x, x, x, x, x, x]\n");
        for (prev, name) in ["a", "b", "c", "d", "e", "f"]
            .iter()
            .zip(["b", "c", "d", "e", "f", "g"])
        {
            yaml.push_str(&format!("{name}: &{name} [*{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}, *{prev}]\n"));
        }
        let (fm, warnings) = parse(&format!("---\ntype: report\n{yaml}---\n"));
        assert_eq!(fm.note_type, None);
        assert!(warnings[0].message.contains("aliases"), "{warnings:?}");
    }

    #[test]
    fn yaml_1_2_reads_off_as_text() {
        let (fm, warnings) = parse("---\nsnapshots: off\n---\n");
        assert!(warnings.is_empty());
        assert_eq!(fm.snapshots, Some(SnapshotMode::Off));
    }
}
