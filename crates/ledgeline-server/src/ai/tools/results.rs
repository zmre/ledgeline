//! The results tools (plan 49 §5.3): transform a dataset, and put one in the
//! results pane as a table or a chart. The model names columns and a chart
//! kind; it can't supply values or colours.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput, args};
use crate::ai::config::Tier;
use crate::ai::datasets::{self, Dataset, Kind, Styles};
use crate::ai::session::EventBody;
use crate::ai::transform::{self, Step};

fn dataset(ctx: &ToolContext, id: &str) -> Result<std::sync::Arc<Dataset>, ToolError> {
    ctx.session
        .datasets
        .get(id)
        .ok_or_else(|| ToolError(format!("no dataset \"{id}\" in this conversation")))
}

pub(crate) struct Transform;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransformArgs {
    dataset: String,
    steps: Vec<Json>,
}

#[async_trait]
impl Tool for Transform {
    fn name(&self) -> &'static str {
        "transform"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Make a new dataset from one you have, with exact arithmetic. Steps, applied in order: \
         {op:filter, column, test: eq|ne|contains|starts_with|gt|ge|lt|le, value}; \
         {op:select, columns}; {op:group_by, by:[cols], aggregates:[{column, func: sum|count|avg|min|max}]}; \
         {op:pivot, row, column, value}; {op:sort, column, descending}; {op:top_n, column, n, other}; \
         {op:bucket_dates, column, unit: week|month|quarter|year}; {op:running_total, column}; \
         {op:compare, key, before, after} (change and change %)."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "dataset": {"type": "string", "description": "e.g. d1"},
                "steps": {"type": "array", "items": {"type": "object"}, "minItems": 1}
            },
            "required": ["dataset", "steps"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let TransformArgs { dataset: id, steps } = args(arguments)?;
        let source = dataset(ctx, &id)?;
        let steps: Vec<Step> = steps
            .into_iter()
            .enumerate()
            .map(|(n, step)| {
                serde_json::from_value(step)
                    .map_err(|error| ToolError(format!("step {}: {error}", n + 1)))
            })
            .collect::<Result<_, _>>()?;
        let table = transform::run(&source, &steps).map_err(|error| ToolError(error.0))?;
        let made = ctx.session.datasets.add(table);
        ctx.session.log(EventBody::Dataset {
            id: made.id.0.clone(),
            title: made.title.clone(),
            rows: made.rows.len(),
        });
        let styles = Styles::of(&ctx.state.snapshot().raw);
        Ok(ToolOutput {
            content: datasets::preview(&made, &styles, ctx.budget.max_rows, ctx.budget.max_bytes),
            summary: format!("{} → {} ({} rows)", id, made.id.0, made.rows.len()),
        })
    }
}

pub(crate) struct ShowTable;

#[async_trait]
impl Tool for ShowTable {
    fn name(&self) -> &'static str {
        "show_table"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Show a dataset to the user as a table in the results pane (sortable, exportable to Excel)."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {"dataset": {"type": "string"}, "title": {"type": "string"}},
            "required": ["dataset"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct A {
            dataset: String,
            #[serde(default)]
            title: Option<String>,
        }
        let A { dataset: id, title } = args(arguments)?;
        let shown = dataset(ctx, &id)?;
        let title = clean_title(title.as_deref(), &shown.title);
        ctx.session.log(EventBody::View {
            dataset: shown.id.0.clone(),
            title: title.clone(),
            spec: json!({"kind": "table"}),
        });
        Ok(ToolOutput {
            content: format!("Shown {} as a table titled \"{title}\".", shown.id.0),
            summary: format!("table of {}", shown.id.0),
        })
    }
}

/// A user-facing title: one line, bounded.
fn clean_title(given: Option<&str>, fallback: &str) -> String {
    let title = given
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback);
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

pub(crate) const CHART_KINDS: &[&str] = &["bar", "stacked_bar", "line", "area", "pie", "waterfall"];

/// Whether `shown` can be drawn as a `kind` chart of `y` over `x`: the
/// checks `show_chart` makes, shared with saved reports (§6.3) so a report's
/// view is held to the same rules. The kind as one of [`CHART_KINDS`].
pub(crate) fn check_chart(
    shown: &Dataset,
    kind: &str,
    x: &str,
    y: &[String],
) -> Result<&'static str, ToolError> {
    let kind = CHART_KINDS
        .iter()
        .copied()
        .find(|k| *k == kind.trim())
        .ok_or_else(|| ToolError(format!("kind must be one of {}", CHART_KINDS.join(", "))))?;
    let column = |name: &str| {
        shown
            .columns
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| ToolError(format!("no column \"{name}\" in {}", shown.id.0)))
    };
    if matches!(column(x)?.kind, Kind::Amount) {
        return Err(ToolError(
            "x must be a label or date column, not an amount".to_string(),
        ));
    }
    if y.is_empty() || y.len() > 12 {
        return Err(ToolError("y needs 1 to 12 amount columns".to_string()));
    }
    for name in y {
        if !matches!(column(name)?.kind, Kind::Amount | Kind::Int) {
            return Err(ToolError(format!("\"{name}\" is not an amount column")));
        }
    }
    if kind == "pie" && (shown.rows.len() > 8 || y.len() != 1) {
        return Err(ToolError(
            "a pie takes one y column and at most 8 rows; use top_n with other, or a bar chart"
                .to_string(),
        ));
    }
    if kind == "waterfall" && y.len() != 1 {
        return Err(ToolError("a waterfall takes one y column".to_string()));
    }
    if shown.rows.len() > 500 {
        return Err(ToolError(
            "too many rows to chart; group or bucket first".to_string(),
        ));
    }
    Ok(kind)
}

pub(crate) struct ShowChart;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChartArgs {
    dataset: String,
    kind: String,
    x: String,
    y: Vec<String>,
    #[serde(default)]
    title: Option<String>,
}

#[async_trait]
impl Tool for ShowChart {
    fn name(&self) -> &'static str {
        "show_chart"
    }
    fn tier(&self) -> Tier {
        Tier::Read
    }
    fn description(&self) -> &'static str {
        "Show a dataset as a chart in the results pane. kind: bar, stacked_bar, line, area, pie \
         (8 rows at most), waterfall. x is the label or date column; y is one or more amount \
         columns (several y columns become series). Pivot first for one series per category."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "dataset": {"type": "string"},
                "kind": {"type": "string", "enum": CHART_KINDS},
                "x": {"type": "string"},
                "y": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                "title": {"type": "string"}
            },
            "required": ["dataset", "kind", "x", "y"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let ChartArgs {
            dataset: id,
            kind,
            x,
            y,
            title,
        } = args(arguments)?;
        let shown = dataset(ctx, &id)?;
        let kind = check_chart(&shown, &kind, &x, &y)?;
        let title = clean_title(title.as_deref(), &shown.title);
        ctx.session.log(EventBody::View {
            dataset: shown.id.0.clone(),
            title: title.clone(),
            spec: json!({"kind": kind, "x": x, "y": y}),
        });
        Ok(ToolOutput {
            content: format!("Shown {} as a {kind} chart titled \"{title}\".", shown.id.0),
            summary: format!("{kind} chart of {}", shown.id.0),
        })
    }
}
