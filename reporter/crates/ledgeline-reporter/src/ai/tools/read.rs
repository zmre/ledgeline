//! Reporter's read tools: `list_trackers`, `list_reports`, `run_source`,
//! and the trackers and reports the prompt names.

use std::fmt::Write as _;

use async_trait::async_trait;
use ledgeline_assistant::BooksSnapshot;
use ledgeline_assistant::config::Tier;
use ledgeline_assistant::tools::table::{self, ColumnKind, HostCell, HostTable};
use ledgeline_assistant::tools::{Tool, ToolContext, ToolError, ToolOutput, args, clip};
use ledgeline_core::vault::VaultPath;
use reporter_core::report::Frontmatter;
use reporter_core::table::{Cell, DataTable, Row, TableKind};
use reporter_core::track::goals::goals;
use reporter_core::track::{Source, Tracker, Trackers};
use reporter_core::{BlockBody, DataSpec, Report};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::blocking;
use crate::app::AppState;
use crate::app::blocks::{self, command_line, report_path};

/// The most trackers and reports the prompt names.
const FACTS_MAX: usize = 20;

/// What the prompt says about the folder, after the shared facts: its
/// trackers and reports, by name only (no values).
pub(crate) fn facts(state: &AppState, books: &BooksSnapshot) -> String {
    let mut lines = Vec::new();
    let trackers = Trackers::read(&books.raw);
    if !trackers.list.is_empty() {
        let named: Vec<String> = trackers
            .list
            .iter()
            .take(FACTS_MAX)
            .map(|t| match &t.unit {
                Some(unit) => format!("{} ({}, {unit})", t.account, t.kind),
                None => format!("{} ({})", t.account, t.kind),
            })
            .collect();
        lines.push(format!(
            "- Trackers ({}): {}",
            trackers.list.len(),
            named.join(", ")
        ));
    }
    if let Some(folder) = state.folder() {
        let listing = blocks::listing(&folder);
        if listing.reports.is_empty() {
            lines.push("- No reports in the folder yet".to_string());
        } else {
            let named: Vec<String> = listing
                .reports
                .iter()
                .take(FACTS_MAX)
                .map(|r| format!("{} \"{}\"", r.path, r.title))
                .collect();
            lines.push(format!(
                "- Reports ({}): {}",
                listing.reports.len(),
                named.join(", ")
            ));
        }
    }
    lines.join("\n")
}

/// A decimal as plain digits: `-1234.50`.
fn plain(value: ledgeline_core::Dec) -> String {
    let digits = value.mantissa.unsigned_abs().to_string();
    let places = usize::try_from(value.places).unwrap_or(0);
    let body = if places == 0 {
        digits
    } else if digits.len() > places {
        format!(
            "{}.{}",
            &digits[..digits.len() - places],
            &digits[digits.len() - places..]
        )
    } else {
        format!("0.{}{digits}", "0".repeat(places - digits.len()))
    };
    if value.mantissa < 0 {
        format!("-{body}")
    } else {
        body
    }
}

fn source_words(t: &Tracker) -> String {
    match &t.source {
        Source::Declared => "declared".to_string(),
        Source::Inherited { from } => format!("inherited from {from}"),
        Source::Inferred(evidence) => format!("inferred from {}", evidence.phrase()),
    }
}

// ---------------------------------------------------------------------------
// list_trackers
// ---------------------------------------------------------------------------

pub(crate) struct ListTrackers;

#[async_trait]
impl Tool for ListTrackers {
    fn name(&self) -> &'static str {
        "list_trackers"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "List the trackers: each account Reporter tracks, its kind (sum, level, check, \
         duration, score, money), unit, where the kind came from (declared, inherited or \
         inferred), how many entries it has, the last entry's date and its goals."
    }
    fn schema(&self) -> Json {
        json!({"type": "object", "properties": {}})
    }
    async fn call(&self, ctx: &ToolContext, _arguments: Json) -> Result<ToolOutput, ToolError> {
        let state = ctx.state.clone();
        let (trackers, rows) = blocking(move || {
            let journal = state.snapshot().raw;
            let trackers = Trackers::read(&journal);
            let rows: Vec<Vec<HostCell>> = trackers
                .list
                .iter()
                .map(|t| {
                    let found = goals(&journal, t);
                    let goal = found
                        .budgets
                        .iter()
                        .map(|g| {
                            let unit = g.unit.as_deref().map_or(String::new(), |u| format!(" {u}"));
                            format!("{} {}{unit}", g.period_text, plain(g.amount))
                        })
                        .chain(found.target.map(|n| format!("target {}", plain(n.value))))
                        .collect::<Vec<_>>()
                        .join("; ");
                    vec![
                        HostCell::Text(t.account.clone()),
                        HostCell::Text(t.kind.to_string()),
                        t.unit.clone().map_or(HostCell::Empty, HostCell::Text),
                        HostCell::Text(source_words(t)),
                        HostCell::Int(i64::try_from(t.usage.postings).unwrap_or(i64::MAX)),
                        t.usage.last.clone().map_or(HostCell::Empty, HostCell::Date),
                        if goal.is_empty() {
                            HostCell::Empty
                        } else {
                            HostCell::Text(goal)
                        },
                    ]
                })
                .collect();
            Ok((trackers, rows))
        })
        .await?;
        let lead = if trackers.list.is_empty() {
            "No trackers: no account has a track: tag, and none posts only virtual entries."
                .to_string()
        } else {
            let warnings: Vec<String> = trackers.warnings.iter().map(ToString::to_string).collect();
            let mut lead = format!("{} trackers", trackers.list.len());
            if !warnings.is_empty() {
                let _ = write!(lead, " (warnings: {})", warnings.join("; "));
            }
            lead
        };
        let column = |name: &str, kind| (name.to_string(), kind);
        Ok(table::keep(
            ctx,
            HostTable {
                title: "trackers".to_string(),
                columns: vec![
                    column("tracker", ColumnKind::Account),
                    column("kind", ColumnKind::Text),
                    column("unit", ColumnKind::Text),
                    column("source", ColumnKind::Text),
                    column("entries", ColumnKind::Int),
                    column("last", ColumnKind::Date),
                    column("goals", ColumnKind::Text),
                ],
                rows,
                provenance: vec!["Trackers: account tags and inference".to_string()],
                command: None,
            },
            Some(lead),
        ))
    }
}

// ---------------------------------------------------------------------------
// list_reports
// ---------------------------------------------------------------------------

pub(crate) struct ListReports(pub(crate) AppState);

#[async_trait]
impl Tool for ListReports {
    fn name(&self) -> &'static str {
        "list_reports"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "List the folder's reports: path, title, the journals each reads, and every block \
         with its id, source and display types (or why its source is refused)."
    }
    fn schema(&self) -> Json {
        json!({"type": "object", "properties": {}})
    }
    async fn call(&self, ctx: &ToolContext, _arguments: Json) -> Result<ToolOutput, ToolError> {
        let state = self.0.clone();
        let max = ctx.budget.max_bytes;
        let (text, count) = blocking(move || {
            let folder = state
                .folder()
                .ok_or_else(|| ToolError("no folder is open".to_string()))?;
            let listing = blocks::listing(&folder);
            let mut out = String::new();
            for entry in &listing.reports {
                let Ok(path) = report_path(&entry.path) else {
                    continue;
                };
                let Ok(info) = blocks::info(&folder, &path) else {
                    continue;
                };
                let _ = writeln!(out, "## {} \"{}\"", info.path, info.title);
                if !info.journals.is_empty() {
                    let _ = writeln!(out, "journals: {}", info.journals.join(", "));
                }
                for block in &info.blocks {
                    let body = BlockBody::parse(&block.source);
                    let types: Vec<&str> =
                        body.displays.iter().map(|d| d.type_name.as_str()).collect();
                    let _ = writeln!(
                        out,
                        "- {} (line {}): `{}`{}{}",
                        block.id,
                        block.line,
                        body.source.replace('\n', " "),
                        if types.is_empty() {
                            String::new()
                        } else {
                            format!(" → {}", types.join(", "))
                        },
                        block
                            .error
                            .as_deref()
                            .map_or(String::new(), |e| format!(" [refused: {e}]"))
                    );
                }
                out.push('\n');
            }
            if listing.reports.is_empty() {
                out.push_str("No reports yet: propose_report makes one.\n");
            }
            Ok((out, listing.reports.len()))
        })
        .await?;
        Ok(ToolOutput {
            content: clip(&text, max).0,
            summary: format!("{count} reports"),
        })
    }
}

// ---------------------------------------------------------------------------
// run_source
// ---------------------------------------------------------------------------

pub(crate) struct RunSource(pub(crate) AppState);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunArgs {
    source: String,
    #[serde(default)]
    report: Option<String>,
}

/// The longest source `run_source` takes.
const MAX_SOURCE: usize = 4_000;

#[async_trait]
impl Tool for RunSource {
    fn name(&self) -> &'static str {
        "run_source"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Run one report block source exactly as a report would, through the same allowlist \
         (the only way to hledger here). The source is an hledger command or a Reporter \
         command with its flags and query, e.g. \"bal expenses -M -b 2026-01\", \"is -Q\", \
         \"aging receivable\"; display lines after a blank line are checked too. With report, \
         it reads that report's journals and its @args files. Returns a dataset."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "source": {"type": "string", "description": "the block's source lines, as written in the block"},
                "report": {"type": "string", "description": "a report path (as list_reports shows it) whose journals to read; default the folder's main journal"}
            },
            "required": ["source"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let RunArgs { source, report } = args(arguments)?;
        if source.len() > MAX_SOURCE {
            return Err(ToolError(format!(
                "a source is at most {MAX_SOURCE} characters"
            )));
        }
        let state = self.0.clone();
        let wanted = source.clone();
        let (spec, table, command, warnings) =
            blocking(move || run(&state, &wanted, report.as_deref())).await?;
        let native = matches!(spec, DataSpec::Native(_));
        let shown = spec.to_source_string();
        let mut lead = format!(
            "{} rows from `{shown}`{}",
            table.rows.len(),
            if native {
                " (computed by Reporter)"
            } else {
                ""
            }
        );
        if !warnings.is_empty() {
            let _ = write!(lead, "; display warnings: {}", warnings.join("; "));
        }
        Ok(table::keep(
            ctx,
            host_table(&table, &shown, command),
            Some(lead),
        ))
    }
}

/// Validate and run `source` against `report`'s journals (the folder's
/// main journal when `None`). Blocking.
fn run(
    state: &AppState,
    source: &str,
    report: Option<&str>,
) -> Result<(DataSpec, DataTable, Option<String>, Vec<String>), ToolError> {
    let folder = state
        .folder()
        .ok_or_else(|| ToolError("no folder is open".to_string()))?;
    let root = folder.report_root();
    let (path, frontmatter) = match report.map(str::trim).filter(|r| !r.is_empty()) {
        Some(raw) => {
            let path = report_path(raw).map_err(|e| ToolError(e.to_string()))?;
            let loaded = Report::parse(
                &root
                    .vault()
                    .read_to_string(&path)
                    .map_err(|_| ToolError(format!("there is no report {raw}")))?,
            );
            (path, loaded.frontmatter)
        }
        None => (VaultPath::root(), Frontmatter::default()),
    };
    let body = BlockBody::parse(source);
    let spec = body
        .data_spec(&root.args(&path))
        .map_err(|e| ToolError(format!("refused: {e}")))?;
    let journals = root
        .resolve_journals(&path, &frontmatter)
        .map_err(|e| ToolError(format!("{e}; name a report whose journal: is set")))?;
    let inputs = folder
        .inputs(&journals.paths)
        .map_err(|e| ToolError(e.to_string()))?;
    let table = state.engines().run(&spec, &inputs).map_err(ToolError)?;
    let command = command_line(&spec, &journals.paths);
    let warnings = body.warnings.iter().map(ToString::to_string).collect();
    Ok((spec, table, command, warnings))
}

/// A cell's exact amounts, commodity by commodity.
fn amounts(cell: &Cell) -> HostCell {
    HostCell::Amount(
        cell.value
            .quantities()
            .iter()
            .map(|q| (q.commodity.clone(), q.value))
            .collect(),
    )
}

/// `table` as the assistant's dataset: the row name (with its section in a
/// compound report), any text fields, a detail row's date and description,
/// then one amount column per value column (and its goal in a budget), and
/// the row total when hledger was asked for one.
fn host_table(table: &DataTable, source: &str, command: Option<String>) -> HostTable {
    let detail = table.kind.is_detail();
    let budget = table.kind == TableKind::Budget;
    let mut columns = vec![(table.row_header.clone(), ColumnKind::Text)];
    columns.extend(table.fields.iter().map(|f| (f.clone(), ColumnKind::Text)));
    if detail {
        columns.push(("date".to_string(), ColumnKind::Date));
        columns.push(("description".to_string(), ColumnKind::Text));
    }
    for column in &table.columns {
        columns.push((column.label.clone(), ColumnKind::Amount));
        if budget {
            columns.push((format!("{} goal", column.label), ColumnKind::Amount));
        }
    }
    if table.show.row_total {
        columns.push(("Total".to_string(), ColumnKind::Amount));
    }
    let row = |row: &Row| -> Vec<HostCell> {
        let name = match row.section.and_then(|s| table.sections.get(s)) {
            Some(section) => format!("{}: {}", section.title, row.name),
            None => row.name.clone(),
        };
        let mut cells = vec![HostCell::Text(name)];
        cells.extend(row.fields.iter().map(|f| HostCell::Text(f.clone())));
        if detail {
            match &row.detail {
                Some(d) => {
                    cells.push(HostCell::Date(d.date.clone()));
                    cells.push(HostCell::Text(d.description.clone()));
                }
                None => cells.extend([HostCell::Empty, HostCell::Empty]),
            }
        }
        for cell in &row.cells {
            cells.push(amounts(cell));
            if budget {
                cells.push(cell.goal.as_ref().map_or(HostCell::Empty, |goal| {
                    HostCell::Amount(
                        goal.quantities()
                            .iter()
                            .map(|q| (q.commodity.clone(), q.value))
                            .collect(),
                    )
                }));
            }
        }
        if table.show.row_total {
            cells.push(row.total.as_ref().map_or(HostCell::Empty, amounts));
        }
        cells
    };
    let mut rows: Vec<Vec<HostCell>> = table.rows.iter().map(row).collect();
    if let Some(totals) = &table.totals {
        let mut cells = row(totals);
        cells[0] = HostCell::Text(if totals.name.is_empty() {
            "Total".to_string()
        } else {
            totals.name.clone()
        });
        rows.push(cells);
    }
    HostTable {
        title: table.title.clone().unwrap_or_else(|| source.to_string()),
        columns,
        rows,
        provenance: vec![format!("Report source: {source}")],
        command,
    }
}
