//! Datasets: tool results kept server-side as typed tables with
//! exact amounts, so the numbers a user is shown never pass through the
//! model. The model gets an id, the columns, the row count and a preview; it
//! asks for transforms and views by id, and Rust does the arithmetic.
//!
//! Amounts come from hledger's JSON (`decimalMantissa` / `decimalPlaces`) or
//! from Ledgeline's own [`Dec`]s — never from parsing display text.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::Dec;
use ledgeline_core::commands::Answer;
use ledgeline_core::hledger::json as hj;
use ledgeline_core::model::{Amount, AmountStyle, Commodity, Journal};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// The most datasets a session keeps; the oldest go first.
const MAX_DATASETS: usize = 64;
/// The most rows one dataset holds.
pub(crate) const MAX_ROWS: usize = 20_000;

/// A dataset id: `d1`, `d2`, … per session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub(crate) struct DatasetId(pub(crate) String);

/// A column's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Text,
    Date,
    Account,
    Amount,
    Int,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Column {
    pub(crate) name: String,
    pub(crate) kind: Kind,
}

/// An exact amount in one or more commodities (hledger's mixed amount),
/// commodities in order of first appearance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Mixed(pub(crate) Vec<(String, Dec)>);

impl Mixed {
    pub(crate) fn single(commodity: &str, quantity: Dec) -> Self {
        Self(vec![(commodity.to_string(), quantity)])
    }

    /// `self + other`, commodity by commodity.
    pub(crate) fn add(&self, other: &Self) -> Option<Self> {
        other
            .0
            .iter()
            .try_fold(self.clone(), |mut sum, (commodity, quantity)| {
                match sum.0.iter_mut().find(|(c, _)| c == commodity) {
                    Some((_, total)) => *total = total.add(*quantity).ok()?,
                    None => sum.0.push((commodity.clone(), *quantity)),
                }
                Some(sum)
            })
    }

    pub(crate) fn neg(&self) -> Option<Self> {
        self.0
            .iter()
            .map(|(c, q)| q.neg().ok().map(|q| (c.clone(), q)))
            .collect::<Option<Vec<_>>>()
            .map(Self)
    }

    /// Without zero quantities.
    pub(crate) fn nonzero(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(_, q)| q.mantissa != 0)
                .cloned()
                .collect(),
        )
    }
}

/// One cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    Empty,
    Text(String),
    /// `YYYY-MM-DD`.
    Date(String),
    Amount(Mixed),
    Int(i64),
}

/// How a dataset can be made again without the model: the
/// read tool call that produced the source table, with its arguments as the
/// tool parsed them (so a relative period such as `thisyear` stays as
/// written), then each `transform` pipeline applied since, in order, as
/// parsed steps. A transform's dataset carries its parent's whole chain, so
/// a saved report never depends on the parent still being kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub(crate) tool: String,
    pub(crate) arguments: Json,
    #[serde(default)]
    pub(crate) transforms: Vec<Vec<Json>>,
}

impl Origin {
    /// A tool call with the arguments it validated (`arguments` serializes
    /// to the canonical object).
    pub(crate) fn call(tool: &str, arguments: &impl Serialize) -> Option<Self> {
        Some(Self {
            tool: tool.to_string(),
            arguments: without_nulls(serde_json::to_value(arguments).ok()?),
            transforms: Vec::new(),
        })
    }

    /// This origin followed by one more transform pipeline.
    pub(crate) fn then(&self, steps: Vec<Json>) -> Self {
        let mut next = self.clone();
        next.transforms.push(steps);
        next
    }
}

/// `value` with every `null` member and element dropped (TOML has no null,
/// and an absent optional argument means the same thing).
pub(crate) fn without_nulls(value: Json) -> Json {
    match value {
        Json::Object(map) => Json::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, without_nulls(v)))
                .collect(),
        ),
        Json::Array(items) => Json::Array(
            items
                .into_iter()
                .filter(|v| !v.is_null())
                .map(without_nulls)
                .collect(),
        ),
        other => other,
    }
}

/// A table with its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dataset {
    pub(crate) id: DatasetId,
    pub(crate) title: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Vec<Cell>>,
    /// How it was made, one step per line: the tool call, then each
    /// transform. Shown under every view, and copied into exports.
    pub(crate) provenance: Vec<String>,
    /// The hledger command line that reproduces the source, when there is one.
    pub(crate) command: Option<String>,
    /// How to make it again, for a saved report; `None` for a table no
    /// recipe can replay.
    pub(crate) origin: Option<Origin>,
    /// Rows were cut at [`MAX_ROWS`].
    pub(crate) truncated: bool,
}

/// A dataset before it has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    pub(crate) title: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Vec<Cell>>,
    pub(crate) provenance: Vec<String>,
    pub(crate) command: Option<String>,
    pub(crate) origin: Option<Origin>,
}

/// A session's datasets.
#[derive(Default)]
pub(crate) struct DatasetStore {
    inner: Mutex<(u64, BTreeMap<u64, Arc<Dataset>>)>,
}

impl DatasetStore {
    /// Keep `table` and give it an id.
    pub(crate) fn add(&self, table: Table) -> Arc<Dataset> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.0 += 1;
        let number = inner.0;
        let truncated = table.rows.len() > MAX_ROWS;
        let mut rows = table.rows;
        rows.truncate(MAX_ROWS);
        let dataset = Arc::new(Dataset {
            id: DatasetId(format!("d{number}")),
            title: table.title,
            columns: table.columns,
            rows,
            provenance: table.provenance,
            command: table.command,
            origin: table.origin,
            truncated,
        });
        inner.1.insert(number, dataset.clone());
        while inner.1.len() > MAX_DATASETS {
            inner.1.pop_first();
        }
        dataset
    }

    /// Every dataset kept, oldest first.
    pub(crate) fn all(&self) -> Vec<Arc<Dataset>> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .values()
            .cloned()
            .collect()
    }

    pub(crate) fn get(&self, id: &str) -> Option<Arc<Dataset>> {
        let number: u64 = id.trim().strip_prefix('d')?.parse().ok()?;
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .get(&number)
            .cloned()
    }
}

/// How amounts are written for people and for the model: the journal's own
/// commodity styles.
pub(crate) struct Styles(BTreeMap<String, AmountStyle>);

impl Styles {
    pub(crate) fn of(journal: &Journal) -> Self {
        Self(
            journal
                .commodity_styles
                .iter()
                .map(|(commodity, style)| (commodity.0.clone(), style.clone()))
                .collect(),
        )
    }

    /// No styles: every amount as plain digits and its commodity.
    pub(crate) fn none() -> Self {
        Self(BTreeMap::new())
    }

    pub(crate) fn amount(&self, commodity: &str, quantity: Dec) -> String {
        match self.0.get(commodity) {
            Some(style) => ledgeline_core::edit::render_amount(&Amount {
                commodity_as_written: None,
                commodity: Commodity(commodity.to_string()),
                quantity,
                style: style.clone(),
                cost: None,
                lot: None,
            }),
            None if commodity.is_empty() => plain(quantity),
            None => format!("{} {commodity}", plain(quantity)),
        }
    }

    pub(crate) fn mixed(&self, mixed: &Mixed) -> String {
        if mixed.0.is_empty() {
            return "0".to_string();
        }
        mixed
            .0
            .iter()
            .map(|(c, q)| self.amount(c, *q))
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(crate) fn cell(&self, cell: &Cell) -> String {
        match cell {
            Cell::Empty => String::new(),
            Cell::Text(text) | Cell::Date(text) => text.clone(),
            Cell::Amount(mixed) => self.mixed(mixed),
            Cell::Int(n) => n.to_string(),
        }
    }
}

/// A decimal as plain digits: `-1234.50`.
pub(crate) fn plain(quantity: Dec) -> String {
    let negative = quantity.mantissa < 0;
    let digits = quantity.mantissa.unsigned_abs().to_string();
    let places = usize::try_from(quantity.places).unwrap_or(0);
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
    if negative { format!("-{body}") } else { body }
}

/// What the model is told about a dataset: id, shape, and the first rows as
/// a Markdown table, within `max_rows` and `max_bytes`.
pub(crate) fn preview(
    dataset: &Dataset,
    styles: &Styles,
    max_rows: usize,
    max_bytes: usize,
) -> String {
    let header = dataset
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>();
    let mut out = format!(
        "dataset {} \"{}\": {} rows; columns: {}\n\n| {} |\n|{}|\n",
        dataset.id.0,
        dataset.title,
        dataset.rows.len(),
        dataset
            .columns
            .iter()
            .map(|c| format!("{} ({:?})", c.name, c.kind).to_lowercase())
            .collect::<Vec<_>>()
            .join(", "),
        header.join(" | "),
        header.iter().map(|_| "---").collect::<Vec<_>>().join("|"),
    );
    let mut shown = 0;
    for row in dataset.rows.iter().take(max_rows) {
        let line = format!(
            "| {} |\n",
            row.iter()
                .map(|cell| styles.cell(cell).replace('|', "\\|"))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        if out.len() + line.len() > max_bytes {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if shown < dataset.rows.len() {
        out.push_str(&format!(
            "\n({} more rows not shown. Use transform on {} to filter, group or sort; use show_table to show it all.)\n",
            dataset.rows.len() - shown,
            dataset.id.0
        ));
    }
    if dataset.truncated {
        out.push_str(&format!(
            "(The source had more than {MAX_ROWS} rows; the rest were dropped.)\n"
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// hledger JSON
// ---------------------------------------------------------------------------

// The shapes, and the exact-amount rule, are `ledgeline_core::hledger::json`'s
// (shared with Reporter); this section only lays them out as tables.

/// One hledger JSON amount as `(commodity, exact quantity)`: what the decoder
/// reads per amount, as the tests pin it.
#[cfg(test)]
fn amount(json: &Json) -> Option<(String, Dec)> {
    let amount = hj::Amount::deserialize(json).ok()?;
    Some((amount.commodity, amount.quantity))
}

/// hledger's amounts as one mixed amount, same commodities added together.
fn merged(amounts: &[hj::Amount]) -> Mixed {
    amounts.iter().fold(Mixed::default(), |sum, amount| {
        sum.add(&Mixed::single(&amount.commodity, amount.quantity))
            .unwrap_or(sum)
    })
}

/// A JSON array of amounts as one mixed amount.
fn mixed(json: &Json) -> Option<Mixed> {
    Vec::<hj::Amount>::deserialize(json)
        .ok()
        .map(|amounts| merged(&amounts))
}

fn column(name: &str, kind: Kind) -> Column {
    Column {
        name: name.to_string(),
        kind,
    }
}

/// A period's label from hledger's `prDates` pair ([`hj::Span::label`]):
/// `2026-01` for a month, `2026` for a year, else the start date. A missing
/// date reads as empty. The tables call [`hj::Span::label`] directly; this
/// is the raw-JSON view of it the tests pin.
#[cfg(test)]
fn period_label(pair: &Json) -> String {
    let date = |index: usize| {
        pair.get(index)
            .and_then(|d| d.get("contents"))
            .and_then(Json::as_str)
            .map(str::to_string)
    };
    hj::Span {
        start: date(0),
        end: date(1),
    }
    .label()
}

/// `balance` without an interval: one row per account (the total is left out).
fn balance_table(report: &hj::BalanceReport) -> (Vec<Column>, Vec<Vec<Cell>>) {
    let rows = report
        .rows
        .iter()
        .map(|row| {
            vec![
                Cell::Text(row.name.clone()),
                Cell::Amount(merged(&row.amounts)),
            ]
        })
        .collect();
    (
        vec![
            column("account", Kind::Account),
            column("amount", Kind::Amount),
        ],
        rows,
    )
}

/// hledger's JSON for `balance` without an interval: `[rows, total]`.
fn simple_balance(json: &Json) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    Some(balance_table(&hj::BalanceReport::deserialize(json).ok()?))
}

/// One periodic row's cells after its name: a cell per period, then the row
/// total when there is more than one period.
fn period_cells(row: &hj::PeriodicRow, periods: usize) -> impl Iterator<Item = Cell> + '_ {
    row.amounts
        .iter()
        .map(|cell| Cell::Amount(merged(cell)))
        .chain((periods > 1).then(|| Cell::Amount(merged(&row.total))))
}

/// A periodic report: a column per period (and a total), a row per account,
/// then the totals row.
fn periodic_table(report: &hj::PeriodicReport, label: &str) -> (Vec<Column>, Vec<Vec<Cell>>) {
    let periods: Vec<String> = report.dates.iter().map(hj::Span::label).collect();
    let columns = std::iter::once(column(label, Kind::Account))
        .chain(periods.iter().map(|p| column(p, Kind::Amount)))
        .chain((periods.len() > 1).then(|| column("total", Kind::Amount)))
        .collect();
    let row = |row: &hj::PeriodicRow, name: String| {
        std::iter::once(Cell::Text(name))
            .chain(period_cells(row, periods.len()))
            .collect::<Vec<_>>()
    };
    let rows = report
        .rows
        .iter()
        .map(|r| row(r, r.name.clone().unwrap_or_default()))
        .chain(std::iter::once(row(&report.totals, "total".to_string())))
        .collect();
    (columns, rows)
}

/// A `PeriodicReport`: `{prDates, prRows: [{prrName, prrAmounts, prrTotal}], prTotals}`.
fn periodic(json: &Json, label: &str) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    let report = hj::PeriodicReport::deserialize(json).ok()?;
    Some(periodic_table(&report, label))
}

/// `register`: a row per posting, with the running total.
fn register_table(report: &[hj::RegisterRow]) -> (Vec<Column>, Vec<Vec<Cell>>) {
    let rows = report
        .iter()
        .map(|row| {
            vec![
                row.date.clone().map_or(Cell::Empty, Cell::Date),
                row.description.clone().map_or(Cell::Empty, Cell::Text),
                Cell::Text(row.posting.account.clone()),
                Cell::Amount(merged(&row.posting.amount)),
                Cell::Amount(merged(&row.running)),
            ]
        })
        .collect();
    (
        vec![
            column("date", Kind::Date),
            column("description", Kind::Text),
            column("account", Kind::Account),
            column("amount", Kind::Amount),
            column("running total", Kind::Amount),
        ],
        rows,
    )
}

/// hledger's JSON for `register`: `[[date, date2, description, posting, total], …]`.
fn register(json: &Json) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    Some(register_table(
        &Vec::<hj::RegisterRow>::deserialize(json).ok()?,
    ))
}

/// `aregister`: one row per transaction, seen from the account, so its
/// columns differ from `register`'s (which was used here before and failed
/// on every `aregister` answer).
fn aregister_table(report: &[hj::AregisterRow]) -> (Vec<Column>, Vec<Vec<Cell>>) {
    let rows = report
        .iter()
        .map(|row| {
            vec![
                Cell::Date(row.transaction.date.clone()),
                Cell::Text(row.transaction.description.clone()),
                Cell::Text(row.other_accounts.join(", ")),
                Cell::Amount(merged(&row.change)),
                Cell::Amount(merged(&row.balance)),
            ]
        })
        .collect();
    (
        vec![
            column("date", Kind::Date),
            column("description", Kind::Text),
            column("other accounts", Kind::Text),
            column("change", Kind::Amount),
            column("balance", Kind::Amount),
        ],
        rows,
    )
}

/// hledger's JSON for `aregister`: `[[txn as written, txn as seen, split?,
/// other accounts, change, balance], …]`.
fn aregister(json: &Json) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    Some(aregister_table(
        &Vec::<hj::AregisterRow>::deserialize(json).ok()?,
    ))
}

/// hledger's JSON for a compound report.
fn compound(json: &Json) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    compound_table(&hj::CompoundReport::deserialize(json).ok()?)
}

/// A compound report (`balancesheet`, `incomestatement`, `cashflow`):
/// subreports stacked with a `section` column, then the net row. `None`
/// with no subreport (no columns to lay out).
fn compound_table(report: &hj::CompoundReport) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    let mut columns = None;
    let mut rows = Vec::new();
    for sub in &report.subreports {
        let (cols, sub_rows) = periodic_table(&sub.report, "account");
        columns.get_or_insert(cols);
        rows.extend(sub_rows.into_iter().map(|row| {
            std::iter::once(Cell::Text(sub.title.clone()))
                .chain(row)
                .collect::<Vec<_>>()
        }));
    }
    rows.push(
        [
            Cell::Text("total".to_string()),
            Cell::Text("net".to_string()),
        ]
        .into_iter()
        .chain(period_cells(&report.totals, report.dates.len()))
        .collect(),
    );
    let columns = std::iter::once(column("section", Kind::Text))
        .chain(columns?)
        .collect();
    Some((columns, rows))
}

/// A native answer ([`ledgeline_core::commands`]) as columns and rows: the
/// same layout hledger's JSON for the command gets, from the same values,
/// since [`from_hledger_json`] decodes that JSON into these types first.
/// `None` for `print`, which the `hledger` tool answers as text, and for
/// `balance --budget`, which the tool never asks for.
pub(crate) fn from_answer(answer: &Answer) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    match answer {
        Answer::Balance(report) => Some(balance_table(report)),
        Answer::PeriodicBalance(report) => Some(periodic_table(report, "account")),
        Answer::Register(rows) => Some(register_table(rows)),
        Answer::Aregister(rows) => Some(aregister_table(rows)),
        Answer::Transactions(_) | Answer::Budget(_) => None,
        Answer::Compound(report) => compound_table(report),
    }
}

/// Parse hledger's JSON output for `command` into columns and rows.
pub(crate) fn from_hledger_json(
    command: &str,
    json: &Json,
) -> Option<(Vec<Column>, Vec<Vec<Cell>>)> {
    match command {
        "balance" if json.get("prRows").is_some() => periodic(json, "account"),
        "balance" => simple_balance(json),
        "register" => register(json),
        "aregister" => aregister(json),
        "balancesheet" | "balancesheetequity" | "incomestatement" | "cashflow" => compound(json),
        _ => None,
    }
}

/// The grand total of an `hledger balance` JSON answer: the last element of
/// a plain balance report, or a periodic report's `prTotals` total.
pub(crate) fn balance_total(json: &Json) -> Option<Mixed> {
    match json.get("prTotals") {
        Some(totals) => mixed(totals.get("prrTotal")?),
        None => mixed(json.get(1)?),
    }
}

/// The grand total of core's `balance` answer, as [`balance_total`] reads
/// hledger's: a plain report's total, or a periodic report's `prTotals`
/// total. `None` for any other answer.
pub(crate) fn answer_total(answer: &Answer) -> Option<Mixed> {
    match answer {
        Answer::Balance(report) => Some(merged(&report.total)),
        Answer::PeriodicBalance(report) => Some(merged(&report.totals.total)),
        _ => None,
    }
}

/// How many differing rows [`differences`] lists before it stops.
const MAX_DIFFERENCES: usize = 10;

/// Where two tables of the same request differ, as lines a developer reads:
/// the columns, the row count, then each differing row (up to
/// [`MAX_DIFFERENCES`]), `ours` first. Empty when they are the same.
pub(crate) fn differences(
    (our_columns, our_rows): &(Vec<Column>, Vec<Vec<Cell>>),
    (their_columns, their_rows): &(Vec<Column>, Vec<Vec<Cell>>),
) -> Vec<String> {
    let names = |columns: &[Column]| {
        columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let shown = |row: Option<&Vec<Cell>>| {
        row.map_or_else(
            || "(no row)".to_string(),
            |row| {
                row.iter()
                    .map(|cell| Styles::none().cell(cell))
                    .collect::<Vec<_>>()
                    .join(" | ")
            },
        )
    };
    let columns = (our_columns != their_columns).then(|| {
        format!(
            "columns: native [{}], hledger [{}]",
            names(our_columns),
            names(their_columns)
        )
    });
    let count = (our_rows.len() != their_rows.len()).then(|| {
        format!(
            "rows: native {}, hledger {}",
            our_rows.len(),
            their_rows.len()
        )
    });
    let rows = (0..our_rows.len().max(their_rows.len()))
        .filter(|&index| our_rows.get(index) != their_rows.get(index))
        .take(MAX_DIFFERENCES)
        .map(|index| {
            format!(
                "row {}: native {}, hledger {}",
                index + 1,
                shown(our_rows.get(index)),
                shown(their_rows.get(index))
            )
        });
    columns.into_iter().chain(count).chain(rows).collect()
}

/// One text column from hledger's plain line output (`accounts`, `payees`, …).
pub(crate) fn from_lines(name: &str, text: &str) -> (Vec<Column>, Vec<Vec<Cell>>) {
    (
        vec![column(
            name,
            if name == "account" {
                Kind::Account
            } else {
                Kind::Text
            },
        )],
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| vec![Cell::Text(line.trim_end().to_string())])
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usd(mantissa: i64, places: u64) -> Json {
        json!({"acommodity": "$", "aquantity": {"decimalMantissa": mantissa, "decimalPlaces": places, "floatingPoint": 0}})
    }

    /// `aregister` used to be decoded as `register` and failed on every
    /// answer. Real hledger 2.0 and 1.52 output, from core's goldens.
    #[test]
    fn aregister_answers_decode() {
        for golden in [
            include_str!("../../ledgeline-core/tests/fixtures/hledger-json/v2/areg.json"),
            include_str!("../../ledgeline-core/tests/fixtures/hledger-json/v1/areg.json"),
        ] {
            let json: Json = serde_json::from_str(golden).expect("golden is JSON");
            let (cols, rows) = from_hledger_json("aregister", &json).expect("aregister decodes");
            let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(
                names,
                ["date", "description", "other accounts", "change", "balance"]
            );
            assert!(!rows.is_empty());
            assert!(rows.iter().all(|row| row.len() == cols.len()));
        }
    }

    /// hledger's JSON for `command` as the native answer that carries the
    /// same values. Each command core answers has its arm here, as in
    /// [`from_answer`].
    fn golden_answer(command: &str, json: &Json) -> Option<Answer> {
        match command {
            "balance" if json.get("prRows").is_some() => hj::PeriodicReport::deserialize(json)
                .ok()
                .map(Answer::PeriodicBalance),
            "balance" => hj::BalanceReport::deserialize(json)
                .ok()
                .map(Answer::Balance),
            "register" => Vec::<hj::RegisterRow>::deserialize(json)
                .ok()
                .map(Answer::Register),
            "aregister" => Vec::<hj::AregisterRow>::deserialize(json)
                .ok()
                .map(Answer::Aregister),
            "balancesheet" | "balancesheetequity" | "incomestatement" | "cashflow" => {
                hj::CompoundReport::deserialize(json)
                    .ok()
                    .map(Answer::Compound)
            }
            _ => None,
        }
    }

    /// Every report-oracle golden of a command the `hledger` tool reads as
    /// JSON decodes to a table, and where core answers that command, its
    /// answer type lays out the same table as hledger's JSON: what the tool
    /// shows is the same whichever engine answered.
    #[test]
    fn native_answers_lay_out_as_hledger_goldens() {
        let corpus =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/oracle/reports");
        let cases = std::fs::read_to_string(corpus.join("cases.toml")).expect("cases.toml");
        let quoted = |line: &str, key: &str| {
            line.strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')?
                .trim()
                .strip_prefix('"')?
                .strip_suffix('"')
                .map(str::to_string)
        };
        let mut name = None;
        let mut sources = Vec::new();
        for line in cases.lines().map(str::trim) {
            if let Some(value) = quoted(line, "name") {
                name = Some(value);
            } else if let Some(value) = quoted(line, "source")
                && let Some(case) = name.take()
            {
                sources.push((case, value));
            }
        }
        let (mut decoded, mut compared) = (0, 0);
        for (case, source) in &sources {
            let Some(command) = source
                .split_whitespace()
                .next()
                .and_then(ledgeline_core::report_options::Command::from_word)
                .map(ledgeline_core::report_options::Command::name)
            else {
                continue;
            };
            // `print` is text in the tool, and it never asks for a budget.
            if command == "print" || source.contains("--budget") {
                continue;
            }
            let path = corpus.join("golden").join(format!("{case}.json"));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let json: Json = serde_json::from_str(&text).expect("a golden is JSON");
            let table = from_hledger_json(command, &json)
                .unwrap_or_else(|| panic!("{case} ({source}) decodes"));
            decoded += 1;
            if let Some(answer) = golden_answer(command, &json) {
                assert_eq!(
                    from_answer(&answer),
                    Some(table),
                    "{case} ({source}): the native answer's table"
                );
                compared += 1;
            }
        }
        assert!(decoded >= 350, "{decoded} goldens decoded");
        assert!(compared >= 200, "{compared} goldens compared");
    }

    #[test]
    fn plain_decimals() {
        assert_eq!(plain(Dec::new(123_450, 2)), "1234.50");
        assert_eq!(plain(Dec::new(-5, 2)), "-0.05");
        assert_eq!(plain(Dec::new(7, 0)), "7");
    }

    #[test]
    fn amounts_are_exact_not_floats() {
        let parsed = amount(
            &json!({"acommodity": "$", "aquantity": {"decimalMantissa": 1, "decimalPlaces": 2, "floatingPoint": 0.0100000001}}),
        );
        assert_eq!(parsed, Some(("$".to_string(), Dec::new(1, 2))));
    }

    #[test]
    fn simple_and_periodic_balances() {
        let simple = json!([
            [["expenses:food", "food", 1, [usd(12_345, 2)]]],
            [usd(12_345, 2)]
        ]);
        let (cols, rows) = from_hledger_json("balance", &simple).expect("parsed");
        assert_eq!(cols.len(), 2);
        assert_eq!(
            rows[0][1],
            Cell::Amount(Mixed::single("$", Dec::new(12_345, 2)))
        );

        let monthly = json!({
            "prDates": [[{"contents": "2026-01-01", "tag": "Exact"}, {"contents": "2026-02-01", "tag": "Exact"}],
                        [{"contents": "2026-02-01", "tag": "Exact"}, {"contents": "2026-03-01", "tag": "Exact"}]],
            "prRows": [{"prrName": "expenses:food", "prrAmounts": [[usd(100, 0)], []], "prrTotal": [usd(100, 0)], "prrAverage": []}],
            "prTotals": {"prrName": [], "prrAmounts": [[usd(100, 0)], []], "prrTotal": [usd(100, 0)], "prrAverage": []}
        });
        let (cols, rows) = from_hledger_json("balance", &monthly).expect("parsed");
        let names: Vec<_> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["account", "2026-01", "2026-02", "total"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0][2],
            Cell::Amount(Mixed::default()),
            "an empty period is zero"
        );
        assert_eq!(rows[1][0], Cell::Text("total".into()));
    }

    #[test]
    fn period_labels() {
        let pair = |a: &str, b: &str| json!([{"contents": a}, {"contents": b}]);
        assert_eq!(period_label(&pair("2026-03-01", "2026-04-01")), "2026-03");
        assert_eq!(period_label(&pair("2026-01-01", "2027-01-01")), "2026");
        assert_eq!(period_label(&pair("2026-04-01", "2026-07-01")), "2026Q2");
        assert_eq!(
            period_label(&pair("2026-03-02", "2026-03-09")),
            "2026-03-02"
        );
    }

    #[test]
    fn mixed_amounts_add_by_commodity() {
        let a = Mixed(vec![
            ("$".into(), Dec::new(150, 2)),
            ("EUR".into(), Dec::new(1, 0)),
        ]);
        let b = Mixed::single("$", Dec::new(25, 1));
        assert_eq!(
            a.add(&b),
            Some(Mixed(vec![
                ("$".into(), Dec::new(400, 2)),
                ("EUR".into(), Dec::new(1, 0))
            ]))
        );
    }

    #[test]
    fn previews_are_bounded() {
        let store = DatasetStore::default();
        let dataset = store.add(Table {
            title: "t".into(),
            columns: vec![
                column("account", Kind::Account),
                column("amount", Kind::Amount),
            ],
            rows: (0..100)
                .map(|i| {
                    vec![
                        Cell::Text(format!("a{i}")),
                        Cell::Amount(Mixed::single("$", Dec::new(i, 0))),
                    ]
                })
                .collect(),
            provenance: vec![],
            command: None,
            origin: None,
        });
        assert_eq!(dataset.id.0, "d1");
        let text = preview(&dataset, &Styles::none(), 5, 10_000);
        assert!(text.contains("100 rows"));
        assert!(text.contains("95 more rows"));
        assert!(text.contains("| a4 | 4 $ |"), "{text}");
        assert!(store.get("d1").is_some());
        assert!(store.get("d2").is_none());
    }
}
