//! `Table` (no SVG: an HTML table; snapshots use the markdown one) and
//! `Template` (sanitised HTML from a template block).

use super::super::options::{Common, TableOptions, TemplateOptions};
use super::super::{Drawn, RenderContext};
use super::no_figure;
use crate::Warning;
use crate::blocks::KindId;
use crate::grammar::DisplayOption;
use crate::table::DataTable;
use crate::template::{TemplateError, TemplateInput, render_template};

pub(super) fn draw(
    table: &DataTable,
    o: &TableOptions,
    common: &Common,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let grouped = shown(table, o.group.as_deref(), warnings);
    let table = grouped.as_ref().unwrap_or(table);
    let rows = table.rows.len();
    let columns = table.columns.len();
    Drawn {
        canvas: None,
        chart: None,
        figure: Err(no_figure(KindId::Table)),
        html: Some(table.to_html(o.totals, o.transpose)),
        title: common.title.clone().unwrap_or_else(|| "Table".to_string()),
        alt: format!(
            "Table of {rows} row{} by {columns} column{}.",
            if rows == 1 { "" } else { "s" },
            if columns == 1 { "" } else { "s" }
        ),
    }
}

/// The table `group=` asks for, when it can be grouped; `None` (with a
/// warning when grouping was asked for and can't be done) for the table as
/// it is.
pub(in super::super) fn shown(
    table: &DataTable,
    group: Option<&str>,
    warnings: &mut Vec<Warning>,
) -> Option<DataTable> {
    match table.grouped(group?) {
        Ok(grouped) => Some(grouped),
        Err(why) => {
            warnings.push(Warning::new(None, why));
            None
        }
    }
}

/// A template block: its sandboxed, sanitised HTML; on any
/// failure (no `file=`, unreadable, a template error) the table, with a
/// warning saying why.
pub(super) fn template(
    table: &DataTable,
    o: &TemplateOptions,
    common: &Common,
    given: &[DisplayOption],
    ctx: &RenderContext,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let rendered = o
        .file
        .as_deref()
        .ok_or_else(|| TemplateError::NoFile.to_string())
        .and_then(|file| {
            let source = ctx
                .templates
                .get(file)
                .ok_or_else(|| format!("template `{}` wasn't loaded", file.escape_debug()))?;
            let source = source.as_deref().map_err(Clone::clone)?;
            let input = TemplateInput {
                table,
                options: given,
                theme: ctx.theme,
                block_id: &ctx.id,
            };
            render_template(file, source, &input).map_err(|e| e.to_string())
        });
    match rendered {
        Ok(html) => Drawn {
            canvas: None,
            chart: None,
            figure: Err(no_figure(KindId::Template)),
            html: Some(html),
            title: common
                .title
                .clone()
                .unwrap_or_else(|| "Template".to_string()),
            alt: String::new(),
        },
        Err(why) => {
            warnings.push(Warning::new(None, format!("{why}; showing the table")));
            draw(
                table,
                &TableOptions {
                    totals: true,
                    transpose: false,
                    group: None,
                },
                common,
                warnings,
            )
        }
    }
}
