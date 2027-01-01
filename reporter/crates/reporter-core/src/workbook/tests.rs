//! Workbooks read back: cells through `calamine`, formats and charts through
//! the file's own XML. Every chart is followed to the cells it points at.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

use calamine::{Data, Reader, Xlsx};
use ledgeline_core::vault::{MemVault, VaultPath};
use proptest::prelude::*;

use super::{Cover, Sheet};
use crate::engine::Engine;
use crate::native::NativeEngine;
use crate::render::tests::{budget_of, cell, money, row};
use crate::root::ReportRoot;
use crate::show::{Export, ExportError, Exported, Selector, Show, Sizes};
use crate::{DataSpec, DataTable, Inputs, Report};

const TODAY: &str = "2026-12-07";

/// Dollars and euros, a payee and an account that look like a formula and a
/// reference, and two postings on one day.
const BOOKS: &str = "\
commodity $1,000.00
commodity 1.000,00 EUR
commodity 1000. steps

2026-10-02 =1+1
    expenses:food          $120.50
    assets:bank
2026-10-09 @SUM(A1)
    expenses:Rent!A1       $900.00
    assets:bank
2026-11-03 Greenmarket
    expenses:food           $80.00
    assets:bank
2026-11-03 Corner Shop
    expenses:snacks          $5.25
    assets:bank
2026-11-20 Café Aurore
    expenses:food        61,40 EUR
    assets:wallet
2026-11-28 Client
    assets:bank          $1,500.00
    income:studio
2026-12-01 a walk
    (health:steps)      8000 steps
2026-12-03 a longer walk
    (health:steps)     12000 steps
";

fn inputs() -> Arc<Inputs> {
    Arc::new(
        ReportRoot::new(Box::new(MemVault::new().with_file("a.journal", BOOKS)))
            .preflight(&[VaultPath::new("a.journal").expect("path")])
            .expect("pre-flight"),
    )
}

/// A report of `body`, exported with its charts.
fn try_export(body: &str, selector: &Selector) -> Result<Exported, ExportError> {
    export_with(body, selector, true)
}

fn export_with(body: &str, selector: &Selector, charts: bool) -> Result<Exported, ExportError> {
    let text = format!("---\ntype: report\ntitle: Test\njournal: a.journal\n---\n\n{body}\n");
    let root = ReportRoot::new(Box::new(MemVault::new().with_file("a.journal", BOOKS)));
    let path = VaultPath::new("r.md").expect("path");
    let report = Report::parse(&text);
    let engine = NativeEngine::fixed(TODAY);
    let run =
        |spec: &DataSpec, inputs: &Inputs| engine.run(spec, inputs).map_err(|e| e.to_string());
    Show {
        root: &root,
        path: &path,
        report: &report,
        run: &run,
        today: TODAY,
        width: None,
        sizes: &Sizes::default(),
    }
    .workbook(
        selector,
        || Ok(inputs()),
        Export {
            file: "reports/r.md",
            now: "2026-12-07 09:30",
            charts,
        },
    )
}

fn export(body: &str) -> Book {
    let exported = try_export(body, &Selector::All).expect("a workbook");
    assert_eq!(exported.failed, Vec::new());
    Book::open(&exported.bytes)
}

/// One block under the heading `T`.
fn block(source: &str) -> String {
    format!("## T\n\n```ledgeline-report\n{source}\n```\n")
}

fn cover() -> Cover {
    Cover {
        title: "Test".to_string(),
        report: "reports/r.md".to_string(),
        journals: Vec::new(),
        exported: "2026-12-07 09:30".to_string(),
        notes: Vec::new(),
    }
}

fn sheet<'t>(title: &str, table: &'t DataTable) -> Sheet<'t> {
    Sheet {
        title: title.to_string(),
        table,
        charts: Vec::new(),
    }
}

/// A workbook read back.
struct Book {
    names: Vec<String>,
    cells: HashMap<String, HashMap<(u32, u32), Data>>,
    parts: HashMap<String, String>,
}

/// One `<c:ser>`: the cells it names, and what is in them.
#[derive(Debug)]
struct Drawn {
    xml: String,
    name: Option<String>,
    categories: Vec<Data>,
    values: Vec<f64>,
    color: Option<String>,
}

impl Book {
    fn open(bytes: &[u8]) -> Self {
        let mut book: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).expect("an xlsx");
        let names = book.sheet_names();
        let cells = names
            .iter()
            .map(|name| {
                let range = book.worksheet_range(name).expect("a sheet");
                let (top, left) = range.start().unwrap_or_default();
                let cells = range
                    .used_cells()
                    .map(|(r, c, data)| {
                        let at = |n: usize| u32::try_from(n).expect("small");
                        ((top + at(r), left + at(c)), data.clone())
                    })
                    .collect();
                (name.clone(), cells)
            })
            .collect();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip");
        let parts = (0..zip.len())
            .map(|i| {
                let mut file = zip.by_index(i).expect("a part");
                let name = file.name().expect("a name").into_owned();
                let mut text = String::new();
                file.read_to_string(&mut text).expect("text");
                (name, text)
            })
            .collect();
        Self {
            names,
            cells,
            parts,
        }
    }

    fn at(&self, sheet: &str, cell: &str) -> Data {
        self.cells[sheet]
            .get(&place(cell))
            .cloned()
            .unwrap_or(Data::Empty)
    }

    fn text(&self, sheet: &str, cell: &str) -> String {
        match self.at(sheet, cell) {
            Data::String(text) => text,
            other => panic!("{sheet}!{cell} is {other:?}"),
        }
    }

    fn number(&self, sheet: &str, cell: &str) -> f64 {
        match self.at(sheet, cell) {
            Data::Float(n) => n,
            other => panic!("{sheet}!{cell} is {other:?}"),
        }
    }

    fn day(&self, sheet: &str, cell: &str) -> String {
        iso(&self.at(sheet, cell))
    }

    fn part(&self, name: &str) -> &str {
        &self.parts[name]
    }

    fn sheet_xml(&self, sheet: &str) -> &str {
        let n = self.names.iter().position(|n| n == sheet).expect("a sheet") + 1;
        self.part(&format!("xl/worksheets/sheet{n}.xml"))
    }

    /// The style record of a cell.
    fn style(&self, sheet: &str, cell: &str) -> String {
        let xml = self.sheet_xml(sheet);
        let cell = between(xml, &format!("<c r=\"{cell}\""), ">").expect("a cell");
        let index: usize = between(cell, " s=\"", "\"").map_or(0, |s| s.parse().expect("a number"));
        let styles = between(self.part("xl/styles.xml"), "<cellXfs", "</cellXfs>").expect("styles");
        styles
            .split("<xf ")
            .nth(index + 1)
            .expect("a style")
            .to_string()
    }

    /// The number format a cell is shown through.
    fn format(&self, sheet: &str, cell: &str) -> String {
        let style = self.style(sheet, cell);
        let id = between(&style, "numFmtId=\"", "\"").expect("a format");
        between(
            self.part("xl/styles.xml"),
            &format!("numFmtId=\"{id}\" formatCode=\""),
            "\"",
        )
        .map_or_else(|| format!("built in {id}"), unescape)
    }

    fn charts(&self) -> Vec<&str> {
        (1..)
            .map_while(|n| self.parts.get(&format!("xl/charts/chart{n}.xml")))
            .map(String::as_str)
            .collect()
    }

    /// Chart `n`'s series, each followed to its cells.
    fn series(&self, n: usize) -> Vec<Drawn> {
        self.charts()[n]
            .split("<c:ser>")
            .skip(1)
            .map(|ser| {
                let ser = ser.split("</c:ser>").next().expect("a series");
                let reference = |tag: &str| {
                    let part = between(ser, &format!("<c:{tag}>"), &format!("</c:{tag}>"))?;
                    between(part, "<c:f>", "</c:f>").map(unescape)
                };
                Drawn {
                    name: reference("tx").map(|r| match self.range(&r).remove(0) {
                        Data::String(text) => text,
                        other => panic!("{r} is {other:?}"),
                    }),
                    categories: self.range(&reference("cat").expect("categories")),
                    values: self
                        .range(&reference("val").expect("values"))
                        .into_iter()
                        .map(|data| match data {
                            Data::Float(n) => n,
                            other => panic!("a chart points at {other:?}"),
                        })
                        .collect(),
                    color: between(ser, "srgbClr val=\"", "\"").map(str::to_string),
                    xml: ser.to_string(),
                }
            })
            .collect()
    }

    /// The cells of `'Sheet'!$A$1:$B$2`, in order.
    fn range(&self, reference: &str) -> Vec<Data> {
        let (sheet, cells) = reference.rsplit_once('!').expect("a sheet");
        let sheet = sheet.trim_matches('\'').replace("''", "'");
        let cells = cells.replace('$', "");
        let (from, to) = cells.split_once(':').unwrap_or((&cells, &cells));
        let ((r1, c1), (r2, c2)) = (place(from), place(to));
        (r1..=r2)
            .flat_map(|r| (c1..=c2).map(move |c| (r, c)))
            .map(|at| self.cells[&sheet].get(&at).cloned().unwrap_or(Data::Empty))
            .collect()
    }
}

/// `B12` as row and column from 0.
fn place(cell: &str) -> (u32, u32) {
    let split = cell.find(|c: char| c.is_ascii_digit()).expect("a row");
    let col = cell[..split]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    (cell[split..].parse::<u32>().expect("a row") - 1, col - 1)
}

fn between<'t>(text: &'t str, start: &str, end: &str) -> Option<&'t str> {
    let from = text.find(start)? + start.len();
    let len = text[from..].find(end)?;
    Some(&text[from..from + len])
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn iso(data: &Data) -> String {
    match data {
        Data::DateTime(at) => {
            let at = at.as_datetime().expect("a date").to_string();
            at.split([' ', 'T']).next().expect("a day").to_string()
        }
        other => panic!("{other:?} is not a date"),
    }
}

fn texts(cells: &[Data]) -> Vec<String> {
    cells.iter().map(ToString::to_string).collect()
}

// --- the table ---------------------------------------------------------

#[test]
fn the_cover_says_what_the_workbook_is() {
    let book = export(&block("bal expenses cur:\\$"));
    assert_eq!(book.names, ["Cover", "T"]);
    assert_eq!(book.text("Cover", "A1"), "Test");
    assert_eq!(book.text("Cover", "B3"), "reports/r.md");
    assert_eq!(book.text("Cover", "B4"), "a.journal");
    assert_eq!(book.day("Cover", "B5"), "2026-12-07");
    assert_eq!(book.format("Cover", "B5"), "yyyy-mm-dd hh:mm");
}

#[test]
fn amounts_are_numbers_in_their_commoditys_own_format() {
    let book = export(&block("bal expenses:food -M -p 2026-10..2026-12"));
    assert_eq!(book.number("T", "B2"), 120.5);
    assert_eq!(book.format("T", "B2"), "\"$\"#,##0.00");
    // Two commodities in one cell have no one number.
    let mixed = book.text("T", "C2");
    assert!(
        mixed.contains("$80.00") && mixed.contains("61,40 EUR"),
        "{mixed}"
    );
    let euros = export(&block("bal expenses cur:EUR"));
    assert_eq!(euros.number("T", "B2"), 61.4);
    assert_eq!(euros.format("T", "B2"), "#,##0.00\" EUR\"");
}

#[test]
fn a_periods_heading_is_its_first_day_shown_as_the_table_names_it() {
    let book = export(&block("bal expenses -M -p 2026-10..2026-12"));
    assert_eq!(book.day("T", "B1"), "2026-10-01");
    assert_eq!(book.day("T", "C1"), "2026-11-01");
    assert_eq!(book.format("T", "B1"), "yyyy-mm");
    let quarters = export(&block("bal expenses -Q -p 2026"));
    assert!(matches!(quarters.at("T", "B1"), Data::String(_)));
}

#[test]
fn a_registers_dates_are_dates_and_its_text_stays_text() {
    let book = export(&block("reg expenses:food cur:\\$"));
    assert_eq!(book.day("T", "A2"), "2026-10-02");
    assert_eq!(book.format("T", "A2"), "yyyy-mm-dd");
    assert_eq!(book.text("T", "B2"), "=1+1");
}

#[test]
fn text_from_the_journal_is_never_a_formula() {
    let book = export(&block(
        "bal expenses cur:\\$ --pivot payee\n\nTop\n  others=yes",
    ));
    let payees: Vec<String> = (2..6).map(|r| book.text("T", &format!("A{r}"))).collect();
    assert!(payees.contains(&"=1+1".to_string()), "{payees:?}");
    assert!(payees.contains(&"@SUM(A1)".to_string()), "{payees:?}");
    for (name, xml) in &book.parts {
        assert!(!xml.contains("<f>") && !xml.contains("<f "), "{name}");
    }
    let row = payees.iter().position(|p| p == "=1+1").expect("the payee") + 2;
    let style = book.style("T", &format!("A{row}"));
    assert!(style.contains("quotePrefix=\"1\""), "{style}");
}

#[test]
fn a_budgets_actual_and_goal_are_a_number_each() {
    let table = budget_of(&[("expenses:food", 9000, 10_000)]);
    let book = Book::open(&super::write(&cover(), &[sheet("T", &table)]).expect("a workbook"));
    let month = book.day("T", "B1");
    assert_eq!(book.text("T", "C1"), format!("{} goal", &month[..7]));
    assert_eq!(book.number("T", "B2"), 90.0);
    assert_eq!(book.number("T", "C2"), 100.0);
}

#[test]
fn a_total_nobody_added_up_is_blank_and_one_that_is_zero_is_zero() {
    let book = export(&block(
        "bal assets:bank income:studio cur:\\$ -p 2026-11-28",
    ));
    assert_eq!(book.text("T", "A4"), "Total");
    assert_eq!(book.number("T", "B4"), 0.0);
    // A month with no income beside one with only spending: its total is 0.
    let book = export(&block("is -M cur:\\$ -b 2026-10-01 -e 2026-12-01"));
    let total = (1..20)
        .find(|n| {
            book.at("T", &format!("A{n}"))
                .to_string()
                .starts_with("Total")
        })
        .expect("the first section's total");
    assert_eq!(book.number("T", &format!("B{total}")), 0.0);
    assert_eq!(book.number("T", &format!("C{total}")), 1500.0);

    let mut table = money(&[("a", &[500, 700]), ("b", &[200, 100])]);
    table.totals = Some(row("Total", vec![cell(&[]), cell(&[("$", 800, 2)])]));
    table.columns[0].unsummed = true;
    table.show.grand_total = true;
    let book = Book::open(&super::write(&cover(), &[sheet("T", &table)]).expect("a workbook"));
    assert_eq!(book.at("T", "B4"), Data::Empty);
    assert_eq!(book.number("T", "C4"), 8.0);
}

#[test]
fn sheets_print_across_one_page_with_their_header() {
    let book = export(&block("bal expenses cur:\\$"));
    for sheet in ["Cover", "T"] {
        let xml = book.sheet_xml(sheet);
        assert!(xml.contains("orientation=\"landscape\""), "{sheet}");
        assert!(xml.contains("fitToHeight=\"0\""), "{sheet}");
    }
    assert!(book.part("xl/workbook.xml").contains("T!$1:$1"));
    assert!(book.sheet_xml("T").contains("state=\"frozen\""));
}

// --- charts --------------------------------------------------------------

#[test]
fn a_chart_points_at_the_tables_own_cells_when_they_hold_what_it_draws() {
    let book = export(&block(
        "bal expenses cur:\\$ -M -p 2026-10..2026-12\n\nBar\n  stacked",
    ));
    let chart = book.charts()[0];
    assert!(chart.contains("<c:barDir val=\"col\"/>"));
    assert!(chart.contains("<c:grouping val=\"stacked\"/>"));
    assert!(chart.contains("T!$B$1:$C$1"), "the headings");
    let series = book.series(0);
    assert_eq!(series.len(), 3);
    for (row, drawn) in (2..).zip(&series) {
        let account = book.text("T", &format!("A{row}"));
        let short = account.rsplit(":").next().expect("a name");
        assert!(
            drawn.name.as_deref().is_none_or(|n| n == short),
            "{drawn:?}"
        );
        assert_eq!(
            drawn.values,
            [
                book.number("T", &format!("B{row}")),
                book.number("T", &format!("C{row}")),
            ],
            "{account}"
        );
        assert_eq!(iso(&drawn.categories[0]), "2026-10-01");
    }
    // No second copy of the numbers.
    assert!(
        !book.cells["T"]
            .values()
            .any(|c| c.to_string().starts_with("In the chart"))
    );
    // The account that reads like a reference is a name, not one.
    assert!(!chart.contains("<c:f>Rent!A1</c:f>") && !chart.contains("<c:f>Rent!$A$1</c:f>"));
    // Each series its own colour.
    let colors: std::collections::HashSet<_> = series.iter().map(|s| &s.color).collect();
    assert_eq!(colors.len(), 3);
}

#[test]
fn folded_rows_are_written_under_the_chart_and_drawn_from_there() {
    let book = export(&block(
        "bal expenses cur:\\$ --pivot payee\n\nTop\n  count=2\n  others=yes",
    ));
    let [drawn] = &book.series(0)[..] else {
        panic!("one series")
    };
    assert_eq!(drawn.name.as_deref(), Some("Total"));
    assert_eq!(texts(&drawn.categories), ["@SUM(A1)", "=1+1", "(other)"]);
    assert_eq!(drawn.values, [900.0, 120.5, 85.25]);
}

#[test]
fn a_registers_largest_transactions_are_drawn_beside_its_rows() {
    let book = export(&block("reg expenses cur:\\$\n\nTop\n  count=2"));
    assert_eq!(book.day("T", "A2"), "2026-10-02", "the register itself");
    let drawn = &book.series(0)[0];
    assert_eq!(texts(&drawn.categories), ["Oct 9 @SUM(A1)", "Oct 2 =1+1"]);
    assert_eq!(drawn.values, [900.0, 120.5]);
}

#[test]
fn ranked_bars_run_right_from_their_names_with_the_largest_on_top() {
    let book = export(&block("bal expenses cur:\\$\n\nTop"));
    let chart = book.charts()[0];
    assert!(chart.contains("<c:barDir val=\"bar\"/>"));
    let categories = between(chart, "<c:catAx>", "</c:catAx>").expect("the names' axis");
    let values = between(chart, "<c:valAx>", "</c:valAx>").expect("the values' axis");
    assert!(categories.contains("<c:orientation val=\"maxMin\"/>"));
    assert!(!categories.contains("<c:delete val=\"1\"/>"), "names show");
    assert!(values.contains("<c:orientation val=\"minMax\"/>"));
    assert!(values.contains("<c:crosses val=\"max\"/>"), "at the bottom");
    assert!(values.contains("#,##0"), "in the commodity's format");
    let drawn = &book.series(0)[0].values;
    assert!(drawn.is_sorted_by(|a, b| a >= b), "{drawn:?}");
}

#[test]
fn a_pie_is_sorted_and_coloured_by_slice() {
    let book = export(&block("bal expenses cur:\\$\n\nPie\n  donut"));
    assert!(book.charts()[0].contains("<c:doughnutChart>"));
    let drawn = &book.series(0)[0];
    assert_eq!(drawn.values, [900.0, 200.5, 5.25]);
    assert_eq!(drawn.xml.matches("<c:dPt>").count(), 3);
    let plain = export(&block("bal expenses cur:\\$\n\nPie"));
    assert!(plain.charts()[0].contains("<c:pieChart>"));
}

#[test]
fn lines_and_areas_are_lines_and_areas() {
    let line = export(&block(
        "bal expenses:food cur:\\$ -M -p 2026-10..2026-12\n\nLine",
    ));
    assert!(line.charts()[0].contains("<c:lineChart>"));
    assert_eq!(line.series(0)[0].values, [120.5, 80.0]);
    let area = export(&block(
        "bal expenses:food cur:\\$ -M -p 2026-10..2026-12\n\nLine\n  area",
    ));
    assert!(area.charts()[0].contains("<c:areaChart>"));
}

#[test]
fn readings_stand_on_a_date_axis() {
    let book = export(&block("reg health:steps\n\nLine"));
    assert!(book.charts()[0].contains("<c:dateAx>"));
    let days: Vec<String> = book.series(0)[0].categories.iter().map(iso).collect();
    assert_eq!(days, ["2026-12-01", "2026-12-03"]);
}

#[test]
fn two_commodities_are_never_added_and_the_cover_says_what_is_left_out() {
    let book = export(&block("bal expenses:food -M -p 2026-10..2026-12\n\nBar"));
    assert_eq!(book.series(0)[0].values, [120.5, 80.0]);
    let values = between(book.charts()[0], "<c:valAx>", "</c:valAx>").expect("an axis");
    assert!(unescape(values).contains("\"$\"#,##0"));
    assert_eq!(book.text("Cover", "A6"), "T");
    let said = book.text("Cover", "B6");
    assert!(said.contains("EUR"), "{said}");
}

#[test]
fn a_goal_line_is_drawn_from_its_own_column() {
    let book = export(&block(
        "bal expenses:food cur:\\$ -M -p 2026-10..2026-12\n\nBar\n  goal-line=100",
    ));
    let chart = book.charts()[0];
    assert!(chart.contains("<c:barChart>") && chart.contains("<c:lineChart>"));
    let series = book.series(0);
    let goal = series.last().expect("the goal");
    assert_eq!(goal.values, [100.0, 100.0]);
    assert!(goal.xml.contains("prstDash val=\"dash\""));
}

#[test]
fn income_is_drawn_the_way_up_the_report_draws_it() {
    let book = export(&block("bal income -M -p 2026-11\n\nBar\n  invert"));
    assert_eq!(book.series(0)[0].values, [1500.0]);
}

#[test]
fn displays_excel_has_no_chart_for_stay_as_tables() {
    let book = export(&block("reg health:steps -D\n\nCalendar"));
    assert_eq!(book.charts().len(), 0);
    assert_eq!(book.number("T", "D2"), 8000.0);
}

#[test]
fn without_charts_the_sheets_hold_the_tables_alone() {
    // Folded rows, and a commodity the chart would leave out.
    let body = block("bal expenses --pivot payee\n\nTop\n  count=2\n  others=yes");
    let with = export(&body);
    let without = export_with(&body, &Selector::All, false).expect("a workbook");
    let without = Book::open(&without.bytes);
    assert_eq!(with.charts().len(), 1);
    assert_eq!(without.charts().len(), 0);
    assert!(!without.parts.keys().any(|name| name.contains("drawing")));
    // The same table, and nothing about a chart anywhere.
    assert!(without.cells["T"].len() < with.cells["T"].len());
    for (at, data) in &without.cells["T"] {
        assert_eq!(with.cells["T"].get(at), Some(data), "{at:?}");
    }
    assert!(without.cells["T"].keys().all(|(_, col)| *col < 2));
    assert_eq!(without.at("Cover", "A6"), Data::Empty);
    assert_ne!(with.at("Cover", "A6"), Data::Empty);
}

// --- which blocks ----------------------------------------------------------

#[test]
fn a_block_that_fails_is_named_on_the_cover() {
    let body = format!("{}\n{}", block("bal expenses"), block("nonsense expenses"));
    let exported = try_export(&body, &Selector::All).expect("a workbook");
    assert_eq!(exported.sheets, 1);
    assert_eq!(exported.failed.len(), 1);
    assert_eq!(exported.failed[0].0, "T (2)");
    let book = Book::open(&exported.bytes);
    assert_eq!(book.text("Cover", "A6"), "T (2)");
    assert!(book.text("Cover", "B6").starts_with("not exported: "));
}

#[test]
fn one_block_is_exported_under_its_own_title() {
    let body = format!("{}\n{}", block("bal expenses"), block("bal assets"));
    let exported = try_export(&body, &Selector::Ordinal(1)).expect("a workbook");
    let book = Book::open(&exported.bytes);
    assert_eq!(book.names, ["Cover", "T (2)"]);
    assert_eq!(book.text("Cover", "A1"), "T (2)");
    assert_eq!(book.text("Cover", "B3"), "Test (reports/r.md)");
    let missing = Selector::Id("lr-000000".to_string());
    assert!(matches!(
        try_export(&body, &missing),
        Err(ExportError::Missing(_))
    ));
}

#[test]
fn sheets_with_awkward_titles_get_names_excel_takes() {
    let titles = [
        "Cover",
        "history",
        "A/B: [really]? * long enough to be cut off somewhere",
        "A/B: [really]? * long enough to be cut off elsewhere",
        "'quoted'",
    ];
    let body: String = titles
        .iter()
        .map(|t| format!("## {t}\n\n```ledgeline-report\nbal expenses cur:\\$\n\nTop\n```\n\n"))
        .collect();
    let book = export(&body);
    assert_eq!(book.names.len(), titles.len() + 1);
    // Every chart still finds its cells through the quoted name.
    for n in 0..titles.len() {
        assert_eq!(book.series(n)[0].values, [900.0, 200.5, 5.25]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Any payee comes back as it went in, and never as a formula.
    #[test]
    fn any_text_comes_back_as_text(text in "[=+@'!:$A-Z0-9(){}<>&\"é€ -]{1,40}") {
        let mut table = money(&[("a", &[500])]);
        table.rows[0].name.clone_from(&text);
        table.rows[0].label.clone_from(&text);
        let charts = crate::render::sheet_charts(
            &crate::grammar::BlockBody::parse("bal a\n\nTop\n"),
            &table,
            &crate::RenderContext::new("lr-test"),
        );
        let cover = Cover { title: text.clone(), ..cover() };
        let sheet = Sheet { charts, ..sheet(&text, &table) };
        let book = Book::open(&super::write(&cover, &[sheet]).expect("a workbook"));
        prop_assert_eq!(book.text("Cover", "A1"), text.clone());
        let name = book.names[1].clone();
        prop_assert_eq!(book.text(&name, "A2"), text);
        prop_assert!(!book.parts.values().any(|xml| xml.contains("<f>")));
        prop_assert_eq!(book.series(0)[0].values.clone(), vec![5.0]);
    }
}
