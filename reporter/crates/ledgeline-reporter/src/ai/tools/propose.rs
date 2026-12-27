//! Reporter's proposals: `propose_block`, `propose_report` and
//! `propose_entries`. Each stages a whole-file change for the shared
//! assistant (`ledgeline_assistant::files`): the card shows the diff, and
//! nothing is written until the user approves; approval checks every file
//! is still what was read (Revision-checked) and writes all or none.
//!
//! - A block goes in as the block editor puts it (`reporter_core::edit`), is
//!   checked by the allowlist and run once by the engine.
//! - A report must read as a report, every block's source must validate, and
//!   its journals must resolve.
//! - Entries are written by Track's own writers (`reporter_core::track::log`)
//!   over an [`Overlay`], so the diff is exactly what logging would write.

use std::sync::Arc;

use async_trait::async_trait;
use ledgeline_assistant::config::Tier;
use ledgeline_assistant::files::{self, FileCheck, FileStager, FileStaging, StagedFile};
use ledgeline_assistant::tools::{Tool, ToolContext, ToolError, ToolOutput, args};
use ledgeline_assistant::{AssistantHost, Books};
use ledgeline_core::hledger::Hledger;
use ledgeline_core::vault::{Vault, VaultPath};
use reporter_core::edit::frontmatter::yaml_scalar;
use reporter_core::edit::{Placement, insert_block_under, rewrite_block_edit};
use reporter_core::track::{LogOptions, LogRequest, Outside, Trackers, quick};
use reporter_core::{BlockBody, DataSpec, Report};
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};

use super::today;
use crate::ai::overlay::Overlay;
use crate::app::AppState;
use crate::app::blocks::{candidates, report_path};

/// The largest report the assistant writes or edits.
const MAX_REPORT: u64 = 256 * 1024;
/// The most entries one proposal logs.
const MAX_ENTRIES: usize = 50;

const NO_BOOKS: &str = "no single journal is open for this folder, so nothing can be written \
     here: open a journal, or name one in ledgeline.toml's [reporter] journal";

/// The open books, or why there are none.
fn books(host: &dyn AssistantHost) -> Result<Arc<Books>, String> {
    host.snapshot()
        .storage()
        .ok_or_else(|| NO_BOOKS.to_string())
}

/// The text of the report at `path` and the revision read, refusing what
/// isn't one.
fn read_report(
    vault: &dyn Vault,
    path: &VaultPath,
) -> Result<(String, ledgeline_core::vault::Revision), String> {
    let (bytes, revision) = vault.read_pinned(path, Some(MAX_REPORT)).map_err(|error| {
        if error.is_not_found() {
            format!("there is no report {path}; propose_report makes a new one")
        } else {
            format!(
                "{path} can't be read: {}",
                std::io::Error::from(error.kind())
            )
        }
    })?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text"))?;
    Ok((text, revision))
}

/// Whether a block runs, as a check: it fails when the engine refuses it,
/// and is "not run" when hledger can't be found here.
fn runs(state: &AppState, path: &VaultPath, report: &Report, spec: &DataSpec) -> FileCheck {
    let name = "The block runs";
    if matches!(spec, DataSpec::Hledger(_)) && Hledger::resolve(candidates()).is_err() {
        return FileCheck {
            name: name.to_string(),
            ok: None,
            detail: "not run: hledger isn't available here".to_string(),
            note: false,
        };
    }
    let Some(folder) = state.folder() else {
        return FileCheck::failed(name, "no folder is open");
    };
    let result = folder
        .report_root()
        .resolve_journals(path, &report.frontmatter)
        .map_err(|e| e.to_string())
        .and_then(|journals| folder.inputs(&journals.paths).map_err(|e| e.to_string()))
        .and_then(|inputs| state.engines().run(spec, &inputs));
    match result {
        Ok(table) => FileCheck::passed(format!("The block runs ({} rows)", table.rows.len())),
        Err(error) => FileCheck::failed(name, error),
    }
}

/// The first source line of a block body, for a card's line.
fn first_line(body: &BlockBody) -> String {
    let line = body.source.replace('\n', " ");
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>())
    } else {
        line
    }
}

// ---------------------------------------------------------------------------
// propose_block
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockArgs {
    report: String,
    body: String,
    #[serde(default)]
    block: Option<String>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    heading: Option<String>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    revises: Option<String>,
}

pub(crate) struct ProposeBlock(pub(crate) AppState);

struct BlockStager {
    state: AppState,
    args: BlockArgs,
}

impl FileStager for BlockStager {
    fn kind(&self) -> &'static str {
        "block"
    }
    fn tool(&self) -> &'static str {
        "propose_block"
    }
    fn stage(
        &self,
        host: &dyn AssistantHost,
        _selection: Option<&[usize]>,
    ) -> Result<FileStaging, String> {
        let a = &self.args;
        let folder = self.state.folder().ok_or("no folder is open")?;
        let root = folder.report_root();
        let books = books(host)?;
        let path = report_path(&a.report).map_err(|e| e.to_string())?;
        root.may_write(&path).map_err(|e| e.to_string())?;
        let (text, revision) = read_report(&**books.vault(), &path)?;
        let report = Report::parse(&text);
        if !report.is_report() {
            return Err(format!("{path} is not a report (no `type: report`)"));
        }
        let block = a.block.as_deref().map(str::trim).filter(|b| !b.is_empty());
        let edited = match block {
            Some(id) => rewrite_block_edit(&text, id, &a.body),
            None => insert_block_under(
                &text,
                a.after.as_deref().map(str::trim).filter(|b| !b.is_empty()),
                a.heading.as_deref(),
                &a.body,
                Placement::Auto,
            ),
        }
        .map_err(|e| e.to_string())?;
        // The block as it was written, not as it was sent: the writer takes
        // a fence around it off.
        let after = Report::parse(&edited.text);
        let written = edited
            .id
            .as_deref()
            .and_then(|id| after.block(id))
            .ok_or("the edited report doesn't read back with the block")?;
        let body = &written.body;
        let spec = body
            .data_spec(&root.args(&path))
            .map_err(|e| format!("the block's source is refused: {e}"))?;
        let mut checks = vec![
            FileCheck::passed("The source passes the report allowlist"),
            FileCheck::passed("The report reads back with the block as written"),
            runs(&self.state, &path, &after, &spec),
        ];
        if !body.warnings.is_empty() {
            checks.push(FileCheck::note(
                "Display warnings",
                body.warnings
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        let title = report
            .frontmatter
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| path.to_string());
        let line = match block {
            Some(id) => format!("Replace block {id} in {path} with `{}`", first_line(body)),
            None => format!("Add block {} to {path}: `{}`", written.id, first_line(body)),
        };
        Ok(FileStaging {
            title: match block {
                Some(_) => format!("Change a block in {title}"),
                None => format!("Add a block to {title}"),
            },
            rationale: a.rationale.clone().unwrap_or_default(),
            lines: vec![line],
            files: vec![StagedFile {
                path: path.clone(),
                before: Some((text, revision)),
                after: edited.text,
            }],
            checks,
            report: Some(path.to_string()),
        })
    }
}

#[async_trait]
impl Tool for ProposeBlock {
    fn name(&self) -> &'static str {
        "propose_block"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose adding one ledgeline-report block to a report, or replacing one block's body. \
         body is the block's text: the source lines, then after a blank line any display \
         blocks (a type name, then indented key=value options), without the fence around it. \
         With block (an id from list_reports) it replaces that block; otherwise it adds one \
         after the block named by after (default: at the end), under an optional heading. In a \
         dashboard or slides, or after a block with a `---` section to itself, the new block \
         gets its own section, so don't add one. A line of only backticks that would end the \
         block early is refused. The source is checked by the \
         report allowlist and run once; the user sees a diff and approves it."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "report": {"type": "string", "description": "the report's path, as list_reports shows it"},
                "body": {"type": "string", "description": "e.g. \"bal expenses:coffee -M\\n\\nBar\\n  goal-line=60\""},
                "block": {"type": "string", "description": "the id of the block to replace (lr-…)"},
                "after": {"type": "string", "description": "the id of the block to add the new one after"},
                "heading": {"type": "string", "description": "a ## heading above a new block"},
                "rationale": {"type": "string"},
                "revises": {"type": "string", "description": "the id of an open block proposal this replaces (p1)"}
            },
            "required": ["report", "body"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let parsed: BlockArgs = args(arguments)?;
        let revises = parsed.revises.clone();
        files::propose(
            ctx,
            Arc::new(BlockStager {
                state: self.0.clone(),
                args: parsed,
            }),
            revises.as_deref(),
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// propose_report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    path: String,
    title: String,
    body: String,
    #[serde(default)]
    journal: Vec<String>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    revises: Option<String>,
}

pub(crate) struct ProposeReport(pub(crate) AppState);

struct ReportStager {
    state: AppState,
    args: ReportArgs,
}

/// A new report's text: its frontmatter, then `body`.
fn report_text(title: &str, journals: &[String], body: &str) -> String {
    let mut text = format!("---\ntype: report\ntitle: {}\n", yaml_scalar(title));
    match journals {
        [] => {}
        [one] => text.push_str(&format!("journal: {}\n", yaml_scalar(one))),
        many => text.push_str(&format!(
            "journal: [{}]\n",
            many.iter()
                .map(|j| Json::String(j.clone()).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
    text.push_str("---\n\n");
    text.push_str(body.replace('\r', "").trim_matches('\n'));
    text.push('\n');
    text
}

impl FileStager for ReportStager {
    fn kind(&self) -> &'static str {
        "report"
    }
    fn tool(&self) -> &'static str {
        "propose_report"
    }
    fn stage(
        &self,
        host: &dyn AssistantHost,
        _selection: Option<&[usize]>,
    ) -> Result<FileStaging, String> {
        let a = &self.args;
        let folder = self.state.folder().ok_or("no folder is open")?;
        let root = folder.report_root();
        let books = books(host)?;
        let path = report_path(&a.path).map_err(|e| e.to_string())?;
        root.may_write(&path).map_err(|e| e.to_string())?;
        if books.vault().stat(&path).ok().flatten().is_some() {
            return Err(format!(
                "{path} already exists; change it with propose_block"
            ));
        }
        let title = a.title.trim();
        if title.is_empty() || title.len() > 200 || title.chars().any(char::is_control) {
            return Err("the title is one line of 1 to 200 characters".to_string());
        }
        if a.journal
            .iter()
            .any(|j| j.trim().is_empty() || j.chars().any(char::is_control))
        {
            return Err("each journal is a path on one line".to_string());
        }
        let text = report_text(title, &a.journal, &a.body);
        if text.len() as u64 > MAX_REPORT {
            return Err(format!("a report is at most {} KB", MAX_REPORT / 1024));
        }
        let report = Report::parse(&text);
        if !report.is_report() || report.frontmatter.title.as_deref() != Some(title) {
            return Err(
                "the frontmatter doesn't read back; check the title and journals".to_string(),
            );
        }
        let args = root.args(&path);
        let refused: Vec<String> = report
            .blocks
            .iter()
            .filter_map(|b| {
                b.body
                    .data_spec(&args)
                    .err()
                    .map(|e| format!("block {} (line {}): {e}", b.ordinal + 1, b.line))
            })
            .collect();
        if !refused.is_empty() {
            return Err(format!(
                "blocks refused by the report allowlist:\n- {}",
                refused.join("\n- ")
            ));
        }
        let journals = root
            .resolve_journals(&path, &report.frontmatter)
            .map_err(|e| format!("its journals don't resolve: {e}"))?;
        let mut checks = vec![
            FileCheck::passed("It reads as a report"),
            FileCheck::passed(format!(
                "Every block's source passes the report allowlist ({} blocks)",
                report.blocks.len()
            )),
            FileCheck::passed(format!(
                "It reads {}",
                journals
                    .paths
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        ];
        let warnings: Vec<String> = report
            .warnings
            .iter()
            .map(ToString::to_string)
            .chain(report.blocks.iter().flat_map(|b| {
                b.body
                    .warnings
                    .iter()
                    .map(move |w| format!("{}: {w}", b.id))
            }))
            .collect();
        if !warnings.is_empty() {
            checks.push(FileCheck::note("Warnings", warnings.join("\n")));
        }
        Ok(FileStaging {
            title: format!("New report: {title}"),
            rationale: a.rationale.clone().unwrap_or_default(),
            lines: vec![format!(
                "New report {path} \"{title}\" with {} block(s)",
                report.blocks.len()
            )],
            files: vec![StagedFile {
                path: path.clone(),
                before: None,
                after: text,
            }],
            checks,
            report: Some(path.to_string()),
        })
    }
}

#[async_trait]
impl Tool for ProposeReport {
    fn name(&self) -> &'static str {
        "propose_report"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose a new report file: a markdown page with `type: report`, its title, optional \
         journals, and a body of prose, `---` section breaks and ledgeline-report blocks. Every \
         block's source is checked by the report allowlist. The file must not exist yet (change \
         an existing report with propose_block). The user sees it and approves it."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "a new .md path in the folder, e.g. reports/coffee.md"},
                "title": {"type": "string"},
                "body": {"type": "string", "description": "the markdown after the frontmatter, with its ledgeline-report blocks"},
                "journal": {"type": "array", "items": {"type": "string"}, "description": "journals to read, relative to the report; default the folder's main journal"},
                "rationale": {"type": "string"},
                "revises": {"type": "string", "description": "the id of an open report proposal this replaces (p1)"}
            },
            "required": ["path", "title", "body"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let parsed: ReportArgs = args(arguments)?;
        let revises = parsed.revises.clone();
        files::propose(
            ctx,
            Arc::new(ReportStager {
                state: self.0.clone(),
                args: parsed,
            }),
            revises.as_deref(),
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// propose_entries
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryArgs {
    tracker: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    tags: Map<String, Json>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntriesArgs {
    entries: Vec<EntryArgs>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    revises: Option<String>,
}

pub(crate) struct ProposeEntries;

struct EntriesStager {
    args: EntriesArgs,
    today: String,
}

/// One entry as Track's writer takes it, and the card's line for it.
fn request(
    trackers: &Trackers,
    entry: &EntryArgs,
    today: &str,
) -> Result<(LogRequest, String), String> {
    let tracker = trackers
        .find(entry.tracker.trim())
        .map_err(|e| e.to_string())?;
    let raw = entry.value.as_deref().unwrap_or("done").trim();
    let value = quick::value(tracker, raw).map_err(|e| e.to_string())?;
    let word = entry.date.as_deref().map_or("today", str::trim);
    let date = quick::date(word, today).ok_or_else(|| format!("`{word}` is not a date"))?;
    let tags = entry
        .tags
        .iter()
        .map(|(name, value)| match value {
            Json::String(text) => Ok((name.clone(), text.clone())),
            Json::Number(n) => Ok((name.clone(), n.to_string())),
            _ => Err(format!("the tag `{name}` needs a text value")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let note = entry.note.clone().unwrap_or_default();
    let unit = tracker
        .unit
        .as_deref()
        .map_or(String::new(), |u| format!(" {u}"));
    let shown = if tracker.kind == reporter_core::track::Kind::Check {
        "done".to_string()
    } else if raw.chars().all(|c| c.is_ascii_digit() || c == '.') {
        format!("{raw}{unit}")
    } else {
        raw.to_string()
    };
    let line = format!(
        "{} {shown} on {date}{}",
        tracker.account,
        if note.is_empty() {
            String::new()
        } else {
            format!(" ({note})")
        }
    );
    Ok((
        LogRequest {
            tracker: tracker.account.clone(),
            value,
            date,
            tags,
            note,
        },
        line,
    ))
}

impl FileStager for EntriesStager {
    fn kind(&self) -> &'static str {
        "entries"
    }
    fn tool(&self) -> &'static str {
        "propose_entries"
    }
    fn stage(
        &self,
        host: &dyn AssistantHost,
        selection: Option<&[usize]>,
    ) -> Result<FileStaging, String> {
        let entries = &self.args.entries;
        if entries.is_empty() || entries.len() > MAX_ENTRIES {
            return Err(format!("give 1 to {MAX_ENTRIES} entries"));
        }
        let books = books(host)?;
        let trackers = Trackers::read(&host.snapshot().raw);
        let requests = entries
            .iter()
            .enumerate()
            .map(|(n, entry)| {
                request(&trackers, entry, &self.today).map_err(|e| format!("entry {}: {e}", n + 1))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let picked: Vec<usize> =
            selection.map_or_else(|| (0..requests.len()).collect(), <[usize]>::to_vec);
        if picked.is_empty() || picked.iter().any(|&n| n >= requests.len()) {
            return Err("pick at least one of the entries".to_string());
        }
        // Track's writers, over a vault that keeps what they write.
        let overlay = Arc::new(Overlay::new(Arc::clone(books.vault())));
        let options = LogOptions {
            auto_sort: host.auto_sort_journal(),
            // The user approves each entry: written through a link out of
            // the folder, as their own Track entry would be.
            outside: Outside::WriteThrough,
        };
        let mut undeclared = Vec::new();
        for &n in &picked {
            let logged = reporter_core::track::log(
                Arc::clone(&overlay) as Arc<dyn Vault>,
                books.main(),
                &requests[n].0,
                &options,
            )
            .map_err(|e| format!("entry {}: {e}", n + 1))?;
            if let Some(unit) = logged.undeclared_commodity
                && !undeclared.contains(&unit)
            {
                undeclared.push(unit);
            }
        }
        let files = overlay
            .changes()
            .into_iter()
            .map(|change| {
                Ok(StagedFile {
                    before: Some((
                        String::from_utf8(change.before)
                            .map_err(|_| format!("{} is not UTF-8 text", change.path))?,
                        change.revision,
                    )),
                    after: String::from_utf8(change.after)
                        .map_err(|_| format!("{} would not be UTF-8 text", change.path))?,
                    path: change.path,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut checks = vec![FileCheck::passed(
            "Each entry reads back as its tracker's, in the file Track would write",
        )];
        if !undeclared.is_empty() {
            checks.push(FileCheck::note(
                "Units with no commodity directive",
                format!(
                    "{} {} no `commodity` directive; hledger takes the entry, but `hledger check \
                     commodities` will flag it",
                    undeclared.join(", "),
                    if undeclared.len() == 1 { "has" } else { "have" }
                ),
            ));
        }
        let lines: Vec<String> = requests.iter().map(|(_, line)| line.clone()).collect();
        Ok(FileStaging {
            title: if lines.len() == 1 {
                format!("Log {}", lines[0])
            } else {
                format!("Log {} tracker entries", lines.len())
            },
            rationale: self.args.rationale.clone().unwrap_or_default(),
            lines,
            files,
            checks,
            report: None,
        })
    }
}

#[async_trait]
impl Tool for ProposeEntries {
    fn name(&self) -> &'static str {
        "propose_entries"
    }
    fn tier(&self) -> Tier {
        Tier::Propose
    }
    fn description(&self) -> &'static str {
        "Propose tracker entries (\"log 3 miles yesterday\", \"weight 179.5 today\", \"flossed\"). \
         Each names a tracker (its account, an alias or the end of its name: run for \
         fitness:run), a value (3.1, 3.1 mi, 45m, 1h30m, 9:00-10:30; leave out or \"done\" for a \
         check), a date (today, yesterday, a weekday or YYYY-MM-DD; default today), tags and a \
         note. Track's own writer stages each in the file it belongs in; the user approves the \
         diff."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "entries": {"type": "array", "minItems": 1, "items": {
                    "type": "object",
                    "properties": {
                        "tracker": {"type": "string"},
                        "value": {"type": "string"},
                        "date": {"type": "string"},
                        "tags": {"type": "object", "additionalProperties": {"type": "string"}},
                        "note": {"type": "string"}
                    },
                    "required": ["tracker"],
                    "additionalProperties": false
                }},
                "rationale": {"type": "string"},
                "revises": {"type": "string", "description": "the id of an open entries proposal this replaces (p1)"}
            },
            "required": ["entries"],
            "additionalProperties": false
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let parsed: EntriesArgs = args(arguments)?;
        let revises = parsed.revises.clone();
        files::propose(
            ctx,
            Arc::new(EntriesStager {
                args: parsed,
                today: today(),
            }),
            revises.as_deref(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_plain_unless_yaml_would_misread_them() {
        assert_eq!(yaml_scalar("Coffee"), "Coffee");
        assert_eq!(yaml_scalar("Coffee & tea (2026)"), "Coffee & tea (2026)");
        assert_eq!(yaml_scalar("Q1: costs"), "'Q1: costs'");
        assert_eq!(yaml_scalar("- list"), "'- list'");
        assert_eq!(yaml_scalar("#1"), "'#1'");
        assert_eq!(yaml_scalar("yes"), "'yes'");
    }

    #[test]
    fn a_new_reports_text() {
        assert_eq!(
            report_text(
                "Coffee",
                &["../all.journal".into()],
                "\nIntro.\n\n```ledgeline-report\nbal\n```\n\n"
            ),
            "---\ntype: report\ntitle: Coffee\njournal: ../all.journal\n---\n\nIntro.\n\n```ledgeline-report\nbal\n```\n"
        );
    }
}
