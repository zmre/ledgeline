//! `Table` (no SVG: an HTML table; snapshots use the markdown one) and the
//! `Template` stub.

use super::super::Drawn;
use super::super::options::{Common, TableOptions, TemplateOptions};
use crate::Warning;
use crate::table::DataTable;

pub(super) fn draw(table: &DataTable, o: TableOptions, common: &Common) -> Drawn {
    let rows = table.rows.len();
    let columns = table.columns.len();
    Drawn {
        canvas: None,
        html: Some(table.to_html(o.totals, o.transpose)),
        title: common.title.clone().unwrap_or_else(|| "Table".to_string()),
        alt: format!(
            "Table of {rows} row{} by {columns} column{}.",
            if rows == 1 { "" } else { "s" },
            if columns == 1 { "" } else { "s" }
        ),
    }
}

/// Template blocks arrive with plan 57 §11's template phase; until then the
/// block shows its table and says so.
pub(super) fn template(
    table: &DataTable,
    o: &TemplateOptions,
    common: &Common,
    warnings: &mut Vec<Warning>,
) -> Drawn {
    let file = o.file.as_deref().unwrap_or("(no file=)");
    warnings.push(Warning::new(
        None,
        format!("template blocks are not supported yet ({file}); showing the table"),
    ));
    draw(
        table,
        TableOptions {
            totals: true,
            transpose: false,
        },
        common,
    )
}
