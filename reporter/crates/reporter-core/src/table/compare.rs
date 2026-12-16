//! Comparing two [`DataTable`]s under the oracle's equivalence rule
//! (`ledgeline_core::oracle`): hledger's table (`expected`) against an
//! engine's (`actual`).
//!
//! - **Exact:** the kind, title, row heading, text fields, column labels and
//!   periods, what is shown, every row's name, label, depth, section and
//!   detail (date, description, code, transaction), section titles, ranges
//!   and signs, and which cells have a total, an average or a goal.
//! - **Numbers:** every quantity equal, or within half a unit of the
//!   commodity's display precision as hledger styled it ([`DataTable::styles`]).
//!   A commodity missing from one side's cell is zero there, so `$0` and an
//!   empty cell agree, and `$0.01` against an empty cell is a sign failure.
//!   Signs are always exact.
//! - **Order:** rows are an ordered list; when reordering them alone would
//!   make the tables equal, one order-only difference says so.
//!
//! Commodity styles themselves (symbol side, digit groups) are display and
//! not compared.

use std::fmt;

use ledgeline_core::Dec;
use ledgeline_core::oracle::{QuantityVerdict, check_quantity, half_unit, plain};

use super::{Cell, DataTable, Mixed, Row};

/// What differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableField {
    /// Kind, title, row heading, text fields or what is shown.
    Shape,
    /// The columns' labels or periods.
    Columns,
    /// The number of rows.
    RowCount,
    /// The same rows in a different order (order only).
    RowOrder,
    /// A row's name, label, depth, section, detail or text fields.
    Row,
    /// The sections: count, titles, row ranges, signs.
    Sections,
    /// Whether a cell, total, average, goal or totals row is there at all.
    Presence,
    /// The sign of a number: always a failure.
    Sign,
    /// A number beyond half a display unit.
    Quantity,
}

impl TableField {
    /// Whether the difference is about row order alone.
    #[must_use]
    pub const fn is_order_only(self) -> bool {
        matches!(self, Self::RowOrder)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Shape => "shape",
            Self::Columns => "columns",
            Self::RowCount => "row count",
            Self::RowOrder => "row order (order only)",
            Self::Row => "row",
            Self::Sections => "sections",
            Self::Presence => "presence",
            Self::Sign => "sign",
            Self::Quantity => "quantity",
        }
    }
}

/// One difference between two tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDifference {
    /// Where: `row 3 (expenses:food) column 2026-01`, `totals`, ….
    pub location: String,
    /// What differs.
    pub field: TableField,
    /// hledger's value.
    pub expected: String,
    /// The engine's value.
    pub actual: String,
}

impl fmt::Display for TableDifference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.location.is_empty() {
            write!(f, "{}: ", self.location)?;
        }
        write!(
            f,
            "{}: hledger {} | ours {}",
            self.field.name(),
            self.expected,
            self.actual
        )
    }
}

/// Every difference between hledger's table and an engine's. Empty means
/// equivalent.
#[must_use]
pub fn compare_tables(expected: &DataTable, actual: &DataTable) -> Vec<TableDifference> {
    let cmp = Comparer { expected };
    let mut out = Vec::new();
    let shape = |t: &DataTable| {
        format!(
            "{} {:?} {:?} {:?} {:?}",
            t.kind.name(),
            t.title,
            t.row_header,
            t.fields,
            t.show
        )
    };
    exact(
        &mut out,
        "",
        TableField::Shape,
        shape(expected),
        shape(actual),
    );
    let columns = |t: &DataTable| {
        t.columns
            .iter()
            .map(|c| match &c.period {
                Some(p) => format!("{} [{:?}, {:?})", c.label, p.start, p.end),
                None => c.label.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    exact(
        &mut out,
        "",
        TableField::Columns,
        columns(expected),
        columns(actual),
    );
    let sections = |t: &DataTable| {
        t.sections
            .iter()
            .map(|s| format!("{} {:?} {}", s.title, s.rows, s.increases_total))
            .collect::<Vec<_>>()
            .join("; ")
    };
    exact(
        &mut out,
        "",
        TableField::Sections,
        sections(expected),
        sections(actual),
    );
    for (i, (e, a)) in expected.sections.iter().zip(&actual.sections).enumerate() {
        out.extend(cmp.row(&format!("section {} totals", i + 1), &e.totals, &a.totals));
    }
    match (&expected.totals, &actual.totals) {
        (Some(e), Some(a)) => out.extend(cmp.row("totals", e, a)),
        (None, None) => {}
        (e, a) => out.push(TableDifference {
            location: "totals".to_string(),
            field: TableField::Presence,
            expected: present(e.is_some()),
            actual: present(a.is_some()),
        }),
    }
    out.extend(cmp.rows(&expected.rows, &actual.rows));
    out
}

fn present(there: bool) -> String {
    if there { "present" } else { "absent" }.to_string()
}

fn exact(out: &mut Vec<TableDifference>, at: &str, field: TableField, e: String, a: String) {
    if e != a {
        out.push(TableDifference {
            location: at.to_string(),
            field,
            expected: e,
            actual: a,
        });
    }
}

struct Comparer<'a> {
    expected: &'a DataTable,
}

impl Comparer<'_> {
    fn rows(&self, expected: &[Row], actual: &[Row]) -> Vec<TableDifference> {
        if expected.len() != actual.len() {
            let names = |rows: &[Row]| {
                rows.iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return vec![TableDifference {
                location: String::new(),
                field: TableField::RowCount,
                expected: format!("{} [{}]", expected.len(), names(expected)),
                actual: format!("{} [{}]", actual.len(), names(actual)),
            }];
        }
        let diffs: Vec<TableDifference> = expected
            .iter()
            .zip(actual)
            .enumerate()
            .flat_map(|(i, (e, a))| self.row(&format!("row {} ({})", i + 1, e.name), e, a))
            .collect();
        if diffs.is_empty() {
            return diffs;
        }
        let mut used = vec![false; expected.len()];
        let reordered = actual.iter().all(|a| {
            let found =
                (0..expected.len()).find(|&i| !used[i] && self.row("", &expected[i], a).is_empty());
            found.inspect(|&i| used[i] = true).is_some()
        });
        if reordered {
            let names = |rows: &[Row]| {
                rows.iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return vec![TableDifference {
                location: String::new(),
                field: TableField::RowOrder,
                expected: format!("[{}]", names(expected)),
                actual: format!("[{}]", names(actual)),
            }];
        }
        diffs
    }

    fn row(&self, at: &str, expected: &Row, actual: &Row) -> Vec<TableDifference> {
        let mut out = Vec::new();
        let ident = |r: &Row| {
            format!(
                "{:?} {:?} depth {:?} section {:?} {:?} {:?}",
                r.name, r.label, r.depth, r.section, r.detail, r.fields
            )
        };
        exact(
            &mut out,
            at,
            TableField::Row,
            ident(expected),
            ident(actual),
        );
        if expected.cells.len() != actual.cells.len() {
            out.push(TableDifference {
                location: at.to_string(),
                field: TableField::Presence,
                expected: format!("{} cells", expected.cells.len()),
                actual: format!("{} cells", actual.cells.len()),
            });
        }
        for (i, (e, a)) in expected.cells.iter().zip(&actual.cells).enumerate() {
            let column = self
                .expected
                .columns
                .get(i)
                .map_or_else(|| (i + 1).to_string(), |c| c.label.clone());
            out.extend(self.cell(&format!("{at} column {column}"), e, a));
        }
        for (what, e, a) in [
            ("total", &expected.total, &actual.total),
            ("average", &expected.average, &actual.average),
        ] {
            let here = format!("{at} {what}");
            match (e, a) {
                (Some(e), Some(a)) => out.extend(self.cell(&here, e, a)),
                (None, None) => {}
                (e, a) => out.push(TableDifference {
                    location: here,
                    field: TableField::Presence,
                    expected: present(e.is_some()),
                    actual: present(a.is_some()),
                }),
            }
        }
        out
    }

    fn cell(&self, at: &str, expected: &Cell, actual: &Cell) -> Vec<TableDifference> {
        let mut out = self.mixed(at, &expected.value, &actual.value);
        match (&expected.goal, &actual.goal) {
            (Some(e), Some(a)) => out.extend(self.mixed(&format!("{at} goal"), e, a)),
            (None, None) => {}
            (e, a) => out.push(TableDifference {
                location: format!("{at} goal"),
                field: TableField::Presence,
                expected: present(e.is_some()),
                actual: present(a.is_some()),
            }),
        }
        out
    }

    fn precision(&self, commodity: &str, value: Dec) -> u32 {
        self.expected
            .styles
            .get(commodity)
            .map_or(value.places, |style| style.precision)
    }

    fn mixed(&self, at: &str, expected: &Mixed, actual: &Mixed) -> Vec<TableDifference> {
        let mut commodities: Vec<&str> = expected.commodities().collect();
        for commodity in actual.commodities() {
            if !commodities.contains(&commodity) {
                commodities.push(commodity);
            }
        }
        commodities
            .into_iter()
            .filter_map(|commodity| {
                let (e, a) = (expected.get(commodity), actual.get(commodity));
                let precision = self.precision(commodity, e);
                let field = match check_quantity(e, a, precision) {
                    QuantityVerdict::Equal | QuantityVerdict::Rounded => return None,
                    QuantityVerdict::SignFlip => TableField::Sign,
                    QuantityVerdict::TooFar => TableField::Quantity,
                };
                let show = |v: Dec| {
                    if commodity.is_empty() {
                        plain(v)
                    } else {
                        format!("{} {commodity}", plain(v))
                    }
                };
                let actual = match field {
                    TableField::Quantity => {
                        format!("{} (beyond ±{})", show(a), plain(half_unit(precision)))
                    }
                    _ => show(a),
                };
                Some(TableDifference {
                    location: at.to_string(),
                    field,
                    expected: show(e),
                    actual,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::DataSpec;
    use crate::table::Quantity;

    /// `bal` over two accounts, dollars at precision 2.
    fn table() -> DataTable {
        let amount = |m: i64| {
            serde_json::json!([{"acommodity": "$",
                "aquantity": {"decimalMantissa": m, "decimalPlaces": 3},
                "astyle": {"ascommodityside": "L", "ascommodityspaced": false, "asprecision": 2}}])
        };
        let json = serde_json::json!([
            [
                ["assets:checking", "assets:checking", 0, amount(-10_555)],
                ["expenses:food", "expenses:food", 0, amount(10_555)]
            ],
            []
        ]);
        let DataSpec::Hledger(spec) = DataSpec::from_words(&["bal"]).expect("spec") else {
            panic!("an hledger spec");
        };
        DataTable::from_hledger_json(&spec, json.to_string().as_bytes()).expect("table")
    }

    fn set(table: &mut DataTable, row: usize, mantissa: i128, places: u32) {
        table.rows[row].cells[0].value = Mixed::new([Quantity {
            commodity: "$".to_string(),
            value: Dec::new(mantissa, places),
        }]);
    }

    fn fields(diffs: &[TableDifference]) -> Vec<TableField> {
        diffs.iter().map(|d| d.field).collect()
    }

    #[test]
    fn identical_tables_pass() {
        assert_eq!(compare_tables(&table(), &table()), Vec::new());
    }

    #[test]
    fn rounding_within_half_a_unit_passes_and_beyond_fails() {
        let mut ours = table();
        set(&mut ours, 1, 1_056, 2);
        assert_eq!(compare_tables(&table(), &ours), Vec::new());
        set(&mut ours, 1, 10_561, 3);
        let diffs = compare_tables(&table(), &ours);
        assert_eq!(fields(&diffs), vec![TableField::Quantity]);
        let shown = diffs[0].to_string();
        assert!(
            shown.starts_with("row 2 (expenses:food) column "),
            "{shown}"
        );
        assert!(
            shown.contains("hledger 10.555 $ | ours 10.561 $ (beyond ±0.005)"),
            "{shown}"
        );
    }

    #[test]
    fn a_sign_flip_fails_and_an_empty_cell_is_zero() {
        let mut ours = table();
        set(&mut ours, 1, -10_555, 3);
        assert_eq!(
            fields(&compare_tables(&table(), &ours)),
            vec![TableField::Sign]
        );

        let mut zero = table();
        set(&mut zero, 0, 0, 2);
        let mut empty = table();
        empty.rows[0].cells[0].value = Mixed::default();
        assert_eq!(compare_tables(&zero, &empty), Vec::new());
        let mut cent = table();
        set(&mut cent, 0, 1, 2);
        assert_eq!(
            fields(&compare_tables(&empty, &cent)),
            vec![TableField::Sign]
        );
    }

    #[test]
    fn row_order_alone_is_reported_distinctly() {
        let mut ours = table();
        ours.rows.reverse();
        let diffs = compare_tables(&table(), &ours);
        assert_eq!(fields(&diffs), vec![TableField::RowOrder]);
        assert!(diffs[0].field.is_order_only());
    }

    #[test]
    fn a_renamed_row_or_column_fails() {
        let mut ours = table();
        ours.rows[1].name = "expenses:dining".to_string();
        assert_eq!(
            fields(&compare_tables(&table(), &ours)),
            vec![TableField::Row]
        );
        let mut ours = table();
        ours.columns[0].label = "Balance".to_string();
        assert_eq!(
            fields(&compare_tables(&table(), &ours)),
            vec![TableField::Columns]
        );
    }
}
