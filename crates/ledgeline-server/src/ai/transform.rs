//! Dataset transforms (plan 49 §6.1): deterministic operations computed in
//! Rust with exact decimals. The model picks the operations; it never
//! supplies a number.
//!
//! A pipeline is a list of steps applied in order to one dataset, giving a
//! new dataset whose provenance lists the source and every step.

use std::collections::{BTreeMap, HashMap};

use ledgeline_core::Dec;
use serde::{Deserialize, Serialize};

use super::datasets::{Cell, Column, Dataset, Kind, Mixed, Table, plain};

/// Why a step can't run. Goes back to the model.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct TransformError(pub(crate) String);

fn fail<T>(message: impl Into<String>) -> Result<T, TransformError> {
    Err(TransformError(message.into()))
}

/// One step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Step {
    Filter {
        column: String,
        test: Test,
        value: String,
    },
    Select {
        columns: Vec<String>,
    },
    GroupBy {
        by: Vec<String>,
        aggregates: Vec<Aggregate>,
    },
    Pivot {
        row: String,
        column: String,
        value: String,
    },
    Sort {
        column: String,
        #[serde(default)]
        descending: bool,
    },
    TopN {
        column: String,
        n: usize,
        #[serde(default)]
        other: bool,
    },
    BucketDates {
        column: String,
        unit: Unit,
    },
    RunningTotal {
        column: String,
    },
    Compare {
        key: String,
        before: String,
        after: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Test {
    Eq,
    Ne,
    Contains,
    StartsWith,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Func {
    Sum,
    Count,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Aggregate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    column: Option<String>,
    func: Func,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unit {
    Week,
    Month,
    Quarter,
    Year,
}

impl Step {
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Filter {
                column,
                test,
                value,
            } => format!("filter {column} {test:?} \"{value}\"").to_lowercase(),
            Self::Select { columns } => format!("select {}", columns.join(", ")),
            Self::GroupBy { by, aggregates } => format!(
                "group by {} → {}",
                by.join(", "),
                aggregates
                    .iter()
                    .map(
                        |a| format!("{:?}({})", a.func, a.column.as_deref().unwrap_or("*"))
                            .to_lowercase()
                    )
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Pivot { row, column, value } => format!("pivot {row} × {column} of {value}"),
            Self::Sort { column, descending } => {
                format!(
                    "sort by {column}{}",
                    if *descending { " descending" } else { "" }
                )
            }
            Self::TopN { column, n, other } => {
                format!(
                    "top {n} by {column}{}",
                    if *other { " + other" } else { "" }
                )
            }
            Self::BucketDates { column, unit } => format!("{column} by {unit:?}").to_lowercase(),
            Self::RunningTotal { column } => format!("running total of {column}"),
            Self::Compare { key, before, after } => format!("compare {before} → {after} by {key}"),
        }
    }
}

type Rows = Vec<Vec<Cell>>;

fn index(columns: &[Column], name: &str) -> Result<usize, TransformError> {
    columns.iter().position(|c| c.name == name).ok_or_else(|| {
        TransformError(format!(
            "no column \"{name}\"; the columns are {}",
            columns
                .iter()
                .map(|c| format!("\"{}\"", c.name))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

/// Compare two decimals exactly.
fn cmp_dec(a: Dec, b: Dec) -> std::cmp::Ordering {
    match a.sub(b) {
        Ok(diff) => diff.mantissa.cmp(&0),
        Err(_) => a.floating_point().total_cmp(&b.floating_point()),
    }
}

/// A single-commodity amount's quantity, for ordering and tests; zero for an
/// empty amount.
fn quantity(cell: &Cell) -> Result<Option<Dec>, TransformError> {
    match cell {
        Cell::Amount(mixed) => match mixed.nonzero().0.as_slice() {
            [] => Ok(Some(Dec::new(0, 0))),
            [(_, q)] => Ok(Some(*q)),
            _ => fail(
                "that column mixes commodities, so it can't be ordered or compared; filter to one commodity first",
            ),
        },
        Cell::Int(n) => Ok(Some(Dec::new(i128::from(*n), 0))),
        _ => Ok(None),
    }
}

fn cell_cmp(a: &Cell, b: &Cell) -> Result<std::cmp::Ordering, TransformError> {
    Ok(match (quantity(a)?, quantity(b)?) {
        (Some(a), Some(b)) => cmp_dec(a, b),
        _ => text(a).cmp(&text(b)),
    })
}

fn text(cell: &Cell) -> String {
    match cell {
        Cell::Empty => String::new(),
        Cell::Text(t) | Cell::Date(t) => t.clone(),
        Cell::Int(n) => n.to_string(),
        Cell::Amount(mixed) => mixed
            .0
            .iter()
            .map(|(c, q)| format!("{} {c}", plain(*q)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn parse_value(text: &str) -> Option<Dec> {
    let cleaned: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    Dec::parse(&cleaned, '.').ok()
}

fn filter(
    columns: &[Column],
    rows: Rows,
    column: &str,
    test: Test,
    value: &str,
) -> Result<Rows, TransformError> {
    let at = index(columns, column)?;
    let numeric = matches!(columns[at].kind, Kind::Amount | Kind::Int);
    let wanted = if numeric && !matches!(test, Test::Contains | Test::StartsWith) {
        Some(
            parse_value(value)
                .ok_or_else(|| TransformError(format!("\"{value}\" is not a number")))?,
        )
    } else {
        None
    };
    let lower = value.to_lowercase();
    rows.into_iter()
        .filter_map(|row| {
            let keep = (|| -> Result<bool, TransformError> {
                let cell = &row[at];
                if let Some(wanted) = wanted {
                    let Some(have) = quantity(cell)? else {
                        return Ok(false);
                    };
                    let order = cmp_dec(have, wanted);
                    return Ok(match test {
                        Test::Eq => order.is_eq(),
                        Test::Ne => !order.is_eq(),
                        Test::Gt => order.is_gt(),
                        Test::Ge => order.is_ge(),
                        Test::Lt => order.is_lt(),
                        Test::Le => order.is_le(),
                        Test::Contains | Test::StartsWith => false,
                    });
                }
                let have = text(cell).to_lowercase();
                Ok(match test {
                    Test::Eq => have == lower,
                    Test::Ne => have != lower,
                    Test::Contains => have.contains(&lower),
                    Test::StartsWith => have.starts_with(&lower),
                    Test::Gt => have > lower,
                    Test::Ge => have >= lower,
                    Test::Lt => have < lower,
                    Test::Le => have <= lower,
                })
            })();
            match keep {
                Ok(true) => Some(Ok(row)),
                Ok(false) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect()
}

fn add_cells(a: &Cell, b: &Cell) -> Result<Cell, TransformError> {
    Ok(match (a, b) {
        (Cell::Empty, other) | (other, Cell::Empty) => other.clone(),
        (Cell::Amount(a), Cell::Amount(b)) => Cell::Amount(
            a.add(b)
                .ok_or_else(|| TransformError("an amount overflowed".into()))?,
        ),
        (Cell::Int(a), Cell::Int(b)) => Cell::Int(
            a.checked_add(*b)
                .ok_or_else(|| TransformError("a count overflowed".into()))?,
        ),
        _ => return fail("only amounts and whole numbers can be added"),
    })
}

fn group_by(
    columns: &[Column],
    rows: Rows,
    by: &[String],
    aggregates: &[Aggregate],
) -> Result<(Vec<Column>, Rows), TransformError> {
    let keys: Vec<usize> = by
        .iter()
        .map(|name| index(columns, name))
        .collect::<Result<_, _>>()?;
    let targets: Vec<(Func, Option<usize>)> = aggregates
        .iter()
        .map(|a| match (&a.column, a.func) {
            (None, Func::Count) => Ok((Func::Count, None)),
            (None, _) => fail("sum, avg, min and max need a column"),
            (Some(name), func) => {
                let at = index(columns, name)?;
                if func != Func::Count && !matches!(columns[at].kind, Kind::Amount | Kind::Int) {
                    return fail(format!("\"{name}\" is not an amount column"));
                }
                Ok((func, Some(at)))
            }
        })
        .collect::<Result<_, _>>()?;
    let mut groups: Vec<(Vec<Cell>, Vec<Vec<Cell>>)> = Vec::new();
    let mut positions: HashMap<Vec<String>, usize> = HashMap::new();
    for row in rows {
        let key: Vec<Cell> = keys.iter().map(|&k| row[k].clone()).collect();
        let text_key: Vec<String> = key.iter().map(text).collect();
        let slot = *positions.entry(text_key).or_insert_with(|| {
            groups.push((key, Vec::new()));
            groups.len() - 1
        });
        groups[slot].1.push(row);
    }
    let out_columns: Vec<Column> = keys
        .iter()
        .map(|&k| columns[k].clone())
        .chain(targets.iter().map(|(func, at)| Column {
            name: match at {
                Some(at) => format!(
                    "{} {}",
                    format!("{func:?}").to_lowercase(),
                    columns[*at].name
                ),
                None => "count".to_string(),
            },
            kind: match (func, at) {
                (Func::Count, _) => Kind::Int,
                (_, Some(at)) => columns[*at].kind,
                (_, None) => Kind::Int,
            },
        }))
        .collect();
    let out_rows = groups
        .into_iter()
        .map(|(key, members)| {
            let values = targets
                .iter()
                .map(|(func, at)| aggregate(*func, *at, &members))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(key.into_iter().chain(values).collect())
        })
        .collect::<Result<Rows, TransformError>>()?;
    Ok((out_columns, out_rows))
}

fn aggregate(func: Func, at: Option<usize>, members: &[Vec<Cell>]) -> Result<Cell, TransformError> {
    let count = i64::try_from(members.len()).unwrap_or(i64::MAX);
    let Some(at) = at else {
        return Ok(Cell::Int(count));
    };
    let mut cells = members.iter().map(|row| &row[at]);
    match func {
        Func::Count => Ok(Cell::Int(count)),
        Func::Sum => cells.try_fold(Cell::Empty, |sum, cell| add_cells(&sum, cell)),
        Func::Avg => {
            let sum = cells.try_fold(Cell::Empty, |sum, cell| add_cells(&sum, cell))?;
            let divisor = u32::try_from(members.len().max(1)).unwrap_or(u32::MAX);
            match sum {
                Cell::Amount(mixed) => Ok(Cell::Amount(Mixed(
                    mixed
                        .0
                        .into_iter()
                        .map(|(c, q)| {
                            // Two more places than the inputs, then the Dec
                            // division rounds half-even.
                            let scaled = q.rounded(q.places + 2).unwrap_or(q);
                            scaled.div_int(divisor).map(|q| (c, q))
                        })
                        .collect::<Result<_, _>>()
                        .map_err(|_| TransformError("an average overflowed".into()))?,
                ))),
                Cell::Int(n) => Ok(Cell::Amount(Mixed::single(
                    "",
                    Dec::new(i128::from(n) * 100, 2)
                        .div_int(divisor)
                        .map_err(|_| TransformError("an average overflowed".into()))?,
                ))),
                other => Ok(other),
            }
        }
        Func::Min | Func::Max => {
            let mut best: Option<&Cell> = None;
            for cell in cells {
                best = Some(match best {
                    None => cell,
                    Some(current) => {
                        let order = cell_cmp(cell, current)?;
                        if (func == Func::Min && order.is_lt())
                            || (func == Func::Max && order.is_gt())
                        {
                            cell
                        } else {
                            current
                        }
                    }
                });
            }
            Ok(best.cloned().unwrap_or(Cell::Empty))
        }
    }
}

fn pivot(
    columns: &[Column],
    rows: Rows,
    row: &str,
    column: &str,
    value: &str,
) -> Result<(Vec<Column>, Rows), TransformError> {
    let (r, c, v) = (
        index(columns, row)?,
        index(columns, column)?,
        index(columns, value)?,
    );
    if !matches!(columns[v].kind, Kind::Amount | Kind::Int) {
        return fail(format!("\"{value}\" is not an amount column"));
    }
    let mut column_keys: Vec<String> = Vec::new();
    let mut table: BTreeMap<String, (Cell, HashMap<String, Cell>)> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for source in rows {
        let row_key = text(&source[r]);
        let col_key = text(&source[c]);
        if !column_keys.contains(&col_key) {
            column_keys.push(col_key.clone());
        }
        let entry = table.entry(row_key.clone()).or_insert_with(|| {
            order.push(row_key.clone());
            (source[r].clone(), HashMap::new())
        });
        let current = entry.1.remove(&col_key).unwrap_or(Cell::Empty);
        entry.1.insert(col_key, add_cells(&current, &source[v])?);
    }
    if column_keys.len() > 60 {
        return fail("that pivot would have more than 60 columns; bucket or filter first");
    }
    if columns[c].kind == Kind::Date {
        column_keys.sort();
    }
    let out_columns = std::iter::once(columns[r].clone())
        .chain(column_keys.iter().map(|key| Column {
            name: key.clone(),
            kind: columns[v].kind,
        }))
        .collect();
    let out_rows = order
        .into_iter()
        .filter_map(|key| table.remove(&key))
        .map(|(label, mut cells)| {
            std::iter::once(label)
                .chain(
                    column_keys
                        .iter()
                        .map(|key| cells.remove(key).unwrap_or(Cell::Empty)),
                )
                .collect()
        })
        .collect();
    Ok((out_columns, out_rows))
}

fn bucket(date: &str, unit: Unit) -> Option<String> {
    let year: i32 = date.get(0..4)?.parse().ok()?;
    let month: u32 = date.get(5..7)?.parse().ok()?;
    let day: u32 = date.get(8..10)?.parse().ok()?;
    Some(match unit {
        Unit::Year => format!("{year}"),
        Unit::Quarter => format!("{year}Q{}", (month - 1) / 3 + 1),
        Unit::Month => format!("{year}-{month:02}"),
        Unit::Week => {
            let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
            let monday = date
                - chrono::Days::new(u64::from(
                    chrono::Datelike::weekday(&date).num_days_from_monday(),
                ));
            monday.format("%Y-%m-%d").to_string()
        }
    })
}

fn top_n(
    columns: &[Column],
    mut rows: Rows,
    column: &str,
    n: usize,
    other: bool,
) -> Result<Rows, TransformError> {
    let at = index(columns, column)?;
    let mut failure = None;
    rows.sort_by(|a, b| {
        cell_cmp(&b[at], &a[at]).unwrap_or_else(|error| {
            failure.get_or_insert(error);
            std::cmp::Ordering::Equal
        })
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if !other || rows.len() <= n {
        rows.truncate(n);
        return Ok(rows);
    }
    let rest = rows.split_off(n);
    let label = columns
        .iter()
        .position(|c| matches!(c.kind, Kind::Text | Kind::Account));
    let summed: Vec<Cell> = (0..columns.len())
        .map(|i| {
            if Some(i) == label {
                Ok(Cell::Text("(other)".to_string()))
            } else if matches!(columns[i].kind, Kind::Amount | Kind::Int) {
                rest.iter()
                    .try_fold(Cell::Empty, |sum, row| add_cells(&sum, &row[i]))
            } else {
                Ok(Cell::Empty)
            }
        })
        .collect::<Result<_, _>>()?;
    rows.push(summed);
    Ok(rows)
}

/// `(after - before) / before`, in percent with one decimal, exact integer
/// arithmetic; `None` when `before` is zero or the commodities differ.
fn percent_change(before: &Cell, after: &Cell) -> Option<Dec> {
    let b = quantity(before).ok()??;
    let a = quantity(after).ok()??;
    let places = b.places.max(a.places);
    let scale = |d: Dec| {
        d.mantissa
            .checked_mul(10i128.checked_pow(places - d.places)?)
    };
    let (bm, am) = (scale(b)?, scale(a)?);
    if bm == 0 {
        return None;
    }
    // Tenths of a percent, rounded half away from zero.
    let numerator = (am - bm).checked_mul(2000)?;
    let tenths = numerator / bm.abs();
    let rounded = (tenths + tenths.signum()) / 2;
    Some(Dec::new(rounded, 1))
}

fn compare(
    columns: &[Column],
    rows: Rows,
    key: &str,
    before: &str,
    after: &str,
) -> Result<(Vec<Column>, Rows), TransformError> {
    let (k, b, a) = (
        index(columns, key)?,
        index(columns, before)?,
        index(columns, after)?,
    );
    let out_columns = vec![
        columns[k].clone(),
        columns[b].clone(),
        columns[a].clone(),
        Column {
            name: "change".to_string(),
            kind: Kind::Amount,
        },
        Column {
            name: "change %".to_string(),
            kind: Kind::Amount,
        },
    ];
    let out_rows = rows
        .into_iter()
        .map(|row| {
            let negated = match &row[b] {
                Cell::Amount(m) => {
                    Cell::Amount(m.neg().ok_or_else(|| TransformError("overflow".into()))?)
                }
                Cell::Int(n) => Cell::Int(-n),
                Cell::Empty => Cell::Empty,
                _ => return fail(format!("\"{before}\" is not an amount column")),
            };
            let change = add_cells(&row[a], &negated)?;
            let percent = percent_change(&row[b], &row[a])
                .map_or(Cell::Empty, |p| Cell::Amount(Mixed::single("%", p)));
            Ok(vec![
                row[k].clone(),
                row[b].clone(),
                row[a].clone(),
                change,
                percent,
            ])
        })
        .collect::<Result<_, _>>()?;
    Ok((out_columns, out_rows))
}

/// Apply `steps` to `source`, giving a new table (not yet stored).
pub(crate) fn run(source: &Dataset, steps: &[Step]) -> Result<Table, TransformError> {
    if steps.is_empty() {
        return fail("give at least one step");
    }
    if steps.len() > 12 {
        return fail("at most 12 steps at once");
    }
    let mut columns = source.columns.clone();
    let mut rows = source.rows.clone();
    for step in steps {
        match step {
            Step::Filter {
                column,
                test,
                value,
            } => rows = filter(&columns, rows, column, *test, value)?,
            Step::Select { columns: names } => {
                let picks: Vec<usize> = names
                    .iter()
                    .map(|n| index(&columns, n))
                    .collect::<Result<_, _>>()?;
                rows = rows
                    .into_iter()
                    .map(|row| picks.iter().map(|&i| row[i].clone()).collect())
                    .collect();
                columns = picks.iter().map(|&i| columns[i].clone()).collect();
            }
            Step::GroupBy { by, aggregates } => {
                (columns, rows) = group_by(&columns, rows, by, aggregates)?
            }
            Step::Pivot { row, column, value } => {
                (columns, rows) = pivot(&columns, rows, row, column, value)?
            }
            Step::Sort { column, descending } => {
                let at = index(&columns, column)?;
                let mut failure = None;
                rows.sort_by(|a, b| {
                    let order = cell_cmp(&a[at], &b[at]).unwrap_or_else(|error| {
                        failure.get_or_insert(error);
                        std::cmp::Ordering::Equal
                    });
                    if *descending { order.reverse() } else { order }
                });
                if let Some(error) = failure {
                    return Err(error);
                }
            }
            Step::TopN { column, n, other } => {
                rows = top_n(&columns, rows, column, (*n).clamp(1, 1000), *other)?
            }
            Step::BucketDates { column, unit } => {
                let at = index(&columns, column)?;
                if columns[at].kind != Kind::Date {
                    return fail(format!("\"{column}\" is not a date column"));
                }
                rows = rows
                    .into_iter()
                    .map(|mut row| {
                        if let Cell::Date(date) = &row[at] {
                            row[at] =
                                Cell::Text(bucket(date, *unit).unwrap_or_else(|| date.clone()));
                        }
                        row
                    })
                    .collect();
                columns[at] = Column {
                    name: columns[at].name.clone(),
                    kind: Kind::Text,
                };
            }
            Step::RunningTotal { column } => {
                let at = index(&columns, column)?;
                let mut running = Cell::Empty;
                rows = rows
                    .into_iter()
                    .map(|mut row| {
                        running = add_cells(&running, &row[at])?;
                        row.push(running.clone());
                        Ok(row)
                    })
                    .collect::<Result<_, TransformError>>()?;
                columns.push(Column {
                    name: format!("running {column}"),
                    kind: columns[at].kind,
                });
            }
            Step::Compare { key, before, after } => {
                (columns, rows) = compare(&columns, rows, key, before, after)?
            }
        }
    }
    let provenance = source
        .provenance
        .iter()
        .cloned()
        .chain(steps.iter().map(Step::describe))
        .collect();
    Ok(Table {
        title: format!("{} (transformed)", source.title),
        columns,
        rows,
        provenance,
        command: source.command.clone(),
        // The parsed steps, so a saved report replays what was checked.
        origin: source.origin.as_ref().map(|origin| {
            origin.then(
                steps
                    .iter()
                    .filter_map(|step| serde_json::to_value(step).ok())
                    .collect(),
            )
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::datasets::{DatasetId, DatasetStore};
    use serde_json::{Value as Json, json};

    fn usd(cents: i128) -> Cell {
        Cell::Amount(Mixed::single("$", Dec::new(cents, 2)))
    }

    fn register() -> Dataset {
        let row = |date: &str, payee: &str, account: &str, cents: i128| {
            vec![
                Cell::Date(date.into()),
                Cell::Text(payee.into()),
                Cell::Text(account.into()),
                usd(cents),
            ]
        };
        Dataset {
            id: DatasetId("d1".into()),
            title: "register".into(),
            columns: vec![
                Column {
                    name: "date".into(),
                    kind: Kind::Date,
                },
                Column {
                    name: "payee".into(),
                    kind: Kind::Text,
                },
                Column {
                    name: "account".into(),
                    kind: Kind::Account,
                },
                Column {
                    name: "amount".into(),
                    kind: Kind::Amount,
                },
            ],
            rows: vec![
                row("2026-01-03", "Grocer", "expenses:food", 12_050),
                row("2026-01-20", "Cafe", "expenses:dining", 1_400),
                row("2026-02-07", "Grocer", "expenses:food", 8_025),
                row("2026-02-09", "Cafe", "expenses:dining", 1_000),
                row("2026-02-11", "Hardware", "expenses:home", 333),
            ],
            provenance: vec!["hledger register expenses".into()],
            command: Some("hledger register expenses".into()),
            origin: crate::ai::datasets::Origin::call(
                "hledger",
                &json!({"command": "register", "query": ["expenses"], "period": null}),
            ),
            truncated: false,
        }
    }

    #[test]
    fn a_transform_extends_its_sources_origin_with_parsed_steps() {
        let steps: Vec<Step> = serde_json::from_value(json!([
            {"op": "group_by", "by": ["account"], "aggregates": [{"column": "amount", "func": "sum"}]},
            {"op": "sort", "column": "sum amount", "descending": true}
        ]))
        .expect("steps");
        let table = run(&register(), &steps).expect("ran");
        let origin = table.origin.expect("an origin");
        assert_eq!(origin.tool, "hledger");
        assert_eq!(
            origin.arguments,
            json!({"command": "register", "query": ["expenses"]}),
            "nulls are dropped"
        );
        assert_eq!(origin.transforms.len(), 1);
        let again: Vec<Step> =
            serde_json::from_value(Json::Array(origin.transforms[0].clone())).expect("round trip");
        assert_eq!(again, steps, "the kept steps parse back to the same steps");
    }

    fn steps(value: serde_json::Value) -> Vec<Step> {
        serde_json::from_value(value).expect("steps")
    }

    #[test]
    fn group_and_sum_exactly() {
        let table = run(&register(), &steps(json!([
            {"op": "group_by", "by": ["payee"], "aggregates": [{"column": "amount", "func": "sum"}, {"func": "count"}]},
            {"op": "sort", "column": "sum amount", "descending": true}
        ])))
        .expect("ran");
        assert_eq!(
            table.rows[0],
            vec![Cell::Text("Grocer".into()), usd(20_075), Cell::Int(2)]
        );
        assert_eq!(
            table.rows[1],
            vec![Cell::Text("Cafe".into()), usd(2_400), Cell::Int(2)]
        );
        assert_eq!(table.provenance.len(), 3);
    }

    #[test]
    fn pivot_payees_by_month() {
        let table = run(
            &register(),
            &steps(json!([
                {"op": "bucket_dates", "column": "date", "unit": "month"},
                {"op": "pivot", "row": "payee", "column": "date", "value": "amount"}
            ])),
        )
        .expect("ran");
        let names: Vec<_> = table.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["payee", "2026-01", "2026-02"]);
        assert_eq!(
            table.rows[2],
            vec![Cell::Text("Hardware".into()), Cell::Empty, usd(333)]
        );
    }

    #[test]
    fn top_n_with_other_keeps_the_total() {
        let table = run(
            &register(),
            &steps(json!([
                {"op": "top_n", "column": "amount", "n": 2, "other": true}
            ])),
        )
        .expect("ran");
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[2][1], Cell::Text("(other)".into()));
        assert_eq!(table.rows[2][3], usd(1_400 + 1_000 + 333));
    }

    #[test]
    fn averages_keep_two_extra_places() {
        let table = run(&register(), &steps(json!([
            {"op": "filter", "column": "payee", "test": "eq", "value": "grocer"},
            {"op": "group_by", "by": ["account"], "aggregates": [{"column": "amount", "func": "avg"}]}
        ])))
        .expect("ran");
        // (120.50 + 80.25) / 2 = 100.375
        assert_eq!(
            table.rows[0][1],
            Cell::Amount(Mixed::single("$", Dec::new(1_003_750, 4)))
        );
    }

    #[test]
    fn numeric_filters_compare_exactly() {
        let table = run(
            &register(),
            &steps(json!([
                {"op": "filter", "column": "amount", "test": "gt", "value": "$14.00"}
            ])),
        )
        .expect("ran");
        assert_eq!(table.rows.len(), 2, "14.00 itself is not greater");
    }

    #[test]
    fn compare_periods_with_percent() {
        let table = run(
            &register(),
            &steps(json!([
                {"op": "bucket_dates", "column": "date", "unit": "month"},
                {"op": "pivot", "row": "payee", "column": "date", "value": "amount"},
                {"op": "compare", "key": "payee", "before": "2026-01", "after": "2026-02"}
            ])),
        )
        .expect("ran");
        assert_eq!(table.rows[0][3], usd(8_025 - 12_050));
        // (80.25 - 120.50) / 120.50 = -33.40…%
        assert_eq!(
            table.rows[0][4],
            Cell::Amount(Mixed::single("%", Dec::new(-334, 1)))
        );
        assert_eq!(table.rows[2][4], Cell::Empty, "no January base");
    }

    #[test]
    fn running_totals_and_weeks() {
        let table = run(
            &register(),
            &steps(json!([
                {"op": "running_total", "column": "amount"},
                {"op": "bucket_dates", "column": "date", "unit": "week"}
            ])),
        )
        .expect("ran");
        assert_eq!(table.rows[4][4], usd(12_050 + 1_400 + 8_025 + 1_000 + 333));
        assert_eq!(
            table.rows[0][0],
            Cell::Text("2025-12-29".into()),
            "the Monday of 2026-01-03's week"
        );
    }

    #[test]
    fn mistakes_name_the_columns() {
        let error = run(
            &register(),
            &steps(json!([{"op": "sort", "column": "amt"}])),
        )
        .expect_err("bad column");
        assert!(error.0.contains("\"amount\""), "{error}");
        assert!(
            serde_json::from_value::<Vec<Step>>(json!([{"op": "eval", "code": "1+1"}])).is_err()
        );
        assert!(run(&register(), &[]).is_err());
    }

    #[test]
    fn mixed_commodities_refuse_ordering() {
        let mut data = register();
        data.rows[0][3] = Cell::Amount(Mixed(vec![
            ("$".into(), Dec::new(1, 0)),
            ("EUR".into(), Dec::new(1, 0)),
        ]));
        let error =
            run(&data, &steps(json!([{"op": "sort", "column": "amount"}]))).expect_err("mixed");
        assert!(error.0.contains("commodities"));
        let store = DatasetStore::default();
        assert!(store.get("d1").is_none());
    }
}
