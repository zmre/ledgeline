//! Tables built from every hledger JSON golden (hledger 2 in `v2/`, 1.5x in
//! `v1/`) that `ledgeline-core`'s decoder tests use, over the invented books
//! in `crates/ledgeline-core/tests/fixtures/hledger-json/books/`. Each number
//! asserted below is worked out from `books/all.journal` by hand.

use std::path::PathBuf;

use ledgeline_core::Dec;
use ledgeline_core::hledger::json;
use serde::de::DeserializeOwned;

use super::*;
use crate::spec::{DataSpec, HledgerSpec};

const VERSIONS: [&str; 2] = ["v1", "v2"];

const GOLDENS: [&str; 14] = [
    "areg",
    "bal",
    "bal_budget",
    "bal_count",
    "bal_H",
    "bal_M_pivot",
    "bal_pct",
    "bal_T_A",
    "bs",
    "bse",
    "cf",
    "is",
    "print",
    "reg",
];

fn golden_path(version: &str, name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/ledgeline-core/tests/fixtures/hledger-json")
        .join(version)
        .join(format!("{name}.json"))
}

fn bytes(version: &str, name: &str) -> Vec<u8> {
    std::fs::read(golden_path(version, name)).expect("a captured golden")
}

fn decode<T: DeserializeOwned>(version: &str, name: &str) -> T {
    serde_json::from_slice(&bytes(version, name))
        .unwrap_or_else(|e| panic!("{version}/{name}: {e}"))
}

/// The capture script's command for each golden, as a validated spec.
fn spec_for(name: &str) -> HledgerSpec {
    let source = match name {
        "bal" => "bal",
        "bal_pct" => "bal -% expenses",
        "bal_M_pivot" => "bal -M --pivot color expenses",
        "bal_budget" => "bal -M --budget -b 2026-10 -e 2027-01",
        "bal_count" => "bal -D --count habits -b 2026-12-01 -e 2026-12-04",
        "bal_H" => "bal -M -H body",
        "bal_T_A" => "bal -M -T -A fitness",
        "reg" => "reg fitness",
        "areg" => "areg assets:checking",
        "print" => "print",
        "bs" => "bs -M",
        "bse" => "bse",
        "is" => "is -M",
        "cf" => "cf",
        other => panic!("no command for {other}"),
    };
    let words = shlex::split(source).expect("splits");
    match DataSpec::from_words(&words).expect("valid") {
        DataSpec::Hledger(spec) => spec,
        DataSpec::Native(_) => panic!("{source} is an hledger command"),
    }
}

fn table(version: &str, name: &str) -> DataTable {
    DataTable::from_hledger_json(&spec_for(name), &bytes(version, name))
        .unwrap_or_else(|e| panic!("{version}/{name}: {e}"))
}

fn dec(mantissa: i128, places: u32) -> Dec {
    Dec::new(mantissa, places)
}

fn row<'a>(table: &'a DataTable, name: &str) -> &'a Row {
    table
        .rows
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no row {name}"))
}

/// The grid invariant, on every golden in both versions.
#[test]
fn every_golden_builds_a_rectangular_table() {
    for version in VERSIONS {
        for name in GOLDENS {
            let t = table(version, name);
            let width = t.columns.len();
            assert!(width > 0, "{version}/{name}: no columns");
            let all_rows = t
                .rows
                .iter()
                .chain(t.totals.as_ref())
                .chain(t.sections.iter().map(|s| &s.totals));
            for r in all_rows {
                assert_eq!(r.cells.len(), width, "{version}/{name}: {}", r.name);
            }
            // Sections are contiguous and their rows name them.
            for (index, section) in t.sections.iter().enumerate() {
                assert!(
                    t.rows[section.rows.clone()]
                        .iter()
                        .all(|r| r.section == Some(index)),
                    "{version}/{name}"
                );
            }
            assert!(t.cell_count() <= MAX_CELLS);
            // Writers never panic and agree on the row count.
            let md = t.to_markdown();
            let csv = t.to_csv();
            assert_eq!(
                md.lines().count(),
                csv.lines().count() + 1,
                "{version}/{name}: markdown has one rule line more than CSV"
            );
            assert_eq!(t.to_json()["kind"], t.kind.name());
        }
    }
}

#[test]
fn a_plain_balance_has_one_column_and_tree_depths() {
    for version in VERSIONS {
        let t = table(version, "bal");
        assert_eq!(t.kind, TableKind::Balance);
        assert_eq!(t.columns.len(), 1);
        assert_eq!(t.columns[0].label, "Amount");
        let checking = row(&t, "assets:checking");
        assert_eq!(checking.depth, Some(0));
        assert_eq!(checking.series("$"), [dec(145_790, 2)]);
        let totals = t.totals.as_ref().expect("totals");
        assert_eq!(totals.cells[0].value.get("lb"), dec(1810, 1));
        assert_eq!(totals.cells[0].value.get(""), dec(2, 0));
        assert_eq!(t.column_total(0).map(|m| m.get("mi")), Some(dec(81, 1)));
        // Styles come from the journal: `$1,000.00`, `1.0 mi`.
        let md = t.to_markdown();
        assert!(md.contains("| assets:checking | $1,457.90 |"), "{md}");
        assert!(md.contains("| fitness:run | 8.1 mi |"), "{md}");
        assert!(md.contains("| **Total** |"), "{md}");
    }
}

#[test]
fn percent_is_a_commodity_with_its_own_style() {
    for version in VERSIONS {
        let t = table(version, "bal_pct");
        assert_eq!(t.kind, TableKind::Balance);
        let food = row(&t, "expenses:food");
        assert_eq!(food.cells[0].value.get("%"), dec(100, 0));
        assert_eq!(t.styles.format(&food.cells[0].value), "100.0 %");
    }
}

#[test]
fn a_pivot_is_periodic_and_names_the_row_header() {
    for version in VERSIONS {
        let t = table(version, "bal_M_pivot");
        assert_eq!(t.kind, TableKind::Periodic);
        assert_eq!(t.row_header, "color");
        let labels: Vec<&str> = t.columns.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["2026-10", "2026-11", "2026-12"]);
        assert!(t.is_periodic());
        assert_eq!(
            t.columns[1].period,
            Some(Period {
                start: Some("2026-11-01".into()),
                end: Some("2026-12-01".into())
            })
        );
        assert_eq!(
            row(&t, "blue").series("$"),
            [dec(0, 0), dec(4210, 2), dec(0, 0)]
        );
        assert_eq!((t.last_column(), t.previous_column()), (Some(2), Some(1)));
        assert_eq!(t.default_commodity(), Some("$"));
        assert!(t.to_markdown().starts_with("| color | 2026-10 |"));
    }
}

#[test]
fn budget_cells_carry_actual_and_goal() {
    for version in VERSIONS {
        let t = table(version, "bal_budget");
        assert_eq!(t.kind, TableKind::Budget);
        let food = row(&t, "expenses:food");
        assert_eq!(food.series("$"), [dec(0, 0), dec(4210, 2), dec(0, 0)]);
        assert_eq!(food.goal_series("$"), [Some(dec(300, 0)); 3]);
        let run = row(&t, "fitness:run");
        assert_eq!(run.series("mi"), [dec(0, 0), dec(50, 1), dec(31, 1)]);
        assert_eq!(run.goal_series("mi"), [Some(dec(20, 0)); 3]);
        // `<unbudgeted>` has actuals and no goal.
        assert_eq!(row(&t, "<unbudgeted>").goal_series("$"), [None, None, None]);
        assert!(t.to_markdown().contains(
            r"| expenses:food | 0 \[0% of $300.00\] | $42.10 \[14% of $300.00\] | 0 \[0% of $300.00\] |"
        ));
    }
}

#[test]
fn a_daily_count_has_a_zero_for_an_empty_day() {
    for version in VERSIONS {
        let t = table(version, "bal_count");
        assert_eq!(t.columns.len(), 3);
        assert_eq!(
            row(&t, "habits:meditate").series(""),
            [dec(1, 0), dec(1, 0), dec(0, 0)]
        );
        assert_eq!(t.columns[2].label, "2026-12-03");
    }
}

#[test]
fn a_historical_level_reads_per_period() {
    for version in VERSIONS {
        let t = table(version, "bal_H");
        let weight = row(&t, "body:weight");
        assert_eq!(weight.series("lb"), [dec(0, 0), dec(1824, 1), dec(1810, 1)]);
        assert_eq!(t.styles.format(&weight.cells[2].value), "181.0 lb");
    }
}

#[test]
fn row_total_and_average_columns_follow_the_flags() {
    for version in VERSIONS {
        let t = table(version, "bal_T_A");
        assert!(t.show.row_total && t.show.row_average && t.show.grand_total);
        let md = t.to_markdown();
        assert!(
            md.starts_with("| Account | 2026-10 | 2026-11 | 2026-12 | Total | Average |"),
            "{md}"
        );
        let run = row(&t, "fitness:run");
        assert_eq!(
            run.total.as_ref().map(|c| c.value.get("mi")),
            Some(dec(81, 1))
        );
        // Without -T/-A the same data shows neither column.
        let plain =
            DataTable::from_hledger_json(&spec_for("bal_M_pivot"), &bytes(version, "bal_T_A"))
                .expect("table");
        assert!(!plain.show.row_total && !plain.show.row_average);
    }
}

#[test]
fn register_rows_are_postings_grouped_by_transaction() {
    for version in VERSIONS {
        let t = table(version, "reg");
        assert_eq!(t.kind, TableKind::Register);
        assert!(t.totals.is_none());
        let labels: Vec<&str> = t.columns.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Amount", "Total"]);
        assert_eq!(t.rows.len(), 2);
        let first = &t.rows[0];
        assert_eq!(
            first.label, "(fitness:run)",
            "virtual postings are bracketed"
        );
        let detail = first.detail.as_ref().expect("detail");
        assert_eq!(
            (detail.date.as_str(), detail.description.as_str()),
            ("2026-11-04", "run")
        );
        assert_eq!(t.rows[1].detail.as_ref().map(|d| d.transaction), Some(1));
        assert_eq!(t.rows[1].cells[1].value.get("mi"), dec(81, 1));
        assert!(
            t.to_markdown()
                .starts_with("| Date | Description | Account | Amount | Total |")
        );
    }
}

#[test]
fn aregister_rows_are_transactions_named_by_the_other_accounts() {
    for version in VERSIONS {
        let t = table(version, "areg");
        assert_eq!(t.kind, TableKind::Aregister);
        assert_eq!(t.row_header, "Other accounts");
        let names: Vec<&str> = t.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["equity:opening", "income:sales", "expenses:food"]);
        assert_eq!(t.rows[2].cells[0].value.get("$"), dec(-4210, 2));
        assert_eq!(t.rows[2].cells[1].value.get("$"), dec(145_790, 2));
        assert_eq!(
            t.rows[1].detail.as_ref().map(|d| d.description.as_str()),
            Some("Acme")
        );
    }
}

#[test]
fn print_rows_are_postings_and_keep_the_date_on_each() {
    for version in VERSIONS {
        let t = table(version, "print");
        assert_eq!(t.kind, TableKind::Transactions);
        assert_eq!(t.rows.len(), 12);
        let transactions: Vec<usize> = t
            .rows
            .iter()
            .filter_map(|r| r.detail.as_ref().map(|d| d.transaction))
            .collect();
        assert_eq!(transactions[..4], [0, 0, 1, 1]);
        assert!(
            t.rows
                .iter()
                .all(|r| r.detail.as_ref().is_some_and(|d| !d.date.is_empty()))
        );
        // The markdown shows the date on a transaction's first line only.
        let md = t.to_markdown();
        assert!(
            md.contains("| 2026-10-01 | Opening | assets:checking | $1,000.00 |"),
            "{md}"
        );
        assert!(md.contains("|  |  | equity:opening | $-1,000.00 |"), "{md}");
    }
}

#[test]
fn compound_reports_have_sections_and_a_net_row() {
    for version in VERSIONS {
        let t = table(version, "bs");
        assert_eq!(t.kind, TableKind::Compound);
        assert!(
            t.title
                .as_deref()
                .is_some_and(|s| s.contains("Balance Sheet"))
        );
        let titles: Vec<&str> = t.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Assets", "Liabilities"]);
        assert_eq!(t.section_rows(0).len(), 1);
        assert!(t.section_rows(1).is_empty());
        assert!(t.sections[0].increases_total && !t.sections[1].increases_total);
        assert_eq!(t.totals.as_ref().map(|r| r.name.as_str()), Some("Net"));
        let md = t.to_markdown();
        assert!(md.contains("| **Assets** |"), "{md}");
        assert!(md.contains("| **Net** |"), "{md}");

        let is = table(version, "is");
        let titles: Vec<&str> = is.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Revenues", "Expenses"]);
        assert_eq!(
            is.section_rows(1)[0].series("$"),
            [dec(0, 0), dec(4210, 2), dec(0, 0)]
        );
        let bse = table(version, "bse");
        assert_eq!(bse.sections.len(), 3);
        let cf = table(version, "cf");
        assert_eq!(cf.sections.len(), 1);
    }
}

#[test]
fn json_amounts_are_exact_strings() {
    let t = table("v2", "bal_T_A");
    let json = t.to_json();
    let run = json["rows"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["name"] == "fitness:run"))
        .expect("the run row");
    assert_eq!(run["average"]["value"][0]["quantity"], "2.7");
    assert_eq!(json["styles"]["mi"]["side"], "right");
    assert_eq!(json["styles"]["mi"]["decimalMark"], ".");
    let bal = table("v2", "bal").to_json();
    assert_eq!(bal["styles"]["$"]["digitGroups"]["mark"], ",");
}

#[test]
fn the_decoder_types_and_the_builders_agree() {
    // The per-kind builders take the decoder's types directly.
    let report: json::BalanceReport = decode("v2", "bal");
    assert_eq!(
        DataTable::from_balance(&report, Show::default()).rows.len(),
        report.rows.len()
    );
    let rows: Vec<json::RegisterRow> = decode("v1", "reg");
    assert_eq!(
        DataTable::from_register(&rows, true).columns[1].label,
        "Average"
    );
}

#[test]
fn bad_json_is_an_error_naming_the_shape() {
    let error = DataTable::from_hledger_json(&spec_for("reg"), b"{\"nope\": 1}")
        .expect_err("not a register");
    assert!(error.to_string().contains("register"), "{error}");
}

#[test]
fn cells_count_rows_columns_and_shown_extras() {
    let t = table("v2", "bal_T_A");
    // 1 row + totals, 3 periods + total + average.
    assert_eq!(t.cell_count(), 2 * 5);
}

#[test]
fn markdown_and_csv_escape_what_they_must() {
    let t = DataTable {
        kind: TableKind::Balance,
        title: None,
        row_header: "Account".into(),
        fields: Vec::new(),
        columns: vec![Column {
            label: "Amount".into(),
            period: None,
            unsummed: false,
        }],
        rows: vec![Row {
            name: "a|b, \"c\" <script>".into(),
            label: "a|b, \"c\" <script>".into(),
            depth: Some(1),
            section: None,
            fields: Vec::new(),
            detail: None,
            cells: vec![Cell::amount(Mixed::new([Quantity {
                commodity: "kWh".into(),
                value: dec(15, 1),
            }]))],
            total: None,
            average: None,
        }],
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: Styles::default(),
        converted: None,
    };
    let md = t.to_markdown();
    assert!(
        md.contains("\u{a0}\u{a0}a\\|b, \"c\" \\<script\\> | 1.5 kWh |"),
        "{md}"
    );
    let csv = t.to_csv();
    assert_eq!(csv, "Account,Amount\n\"a|b, \"\"c\"\" <script>\",1.5 kWh\n");
}

#[test]
fn mixed_amounts_merge_repeated_commodities() {
    let m = Mixed::new([
        Quantity {
            commodity: "$".into(),
            value: dec(1, 0),
        },
        Quantity {
            commodity: "$".into(),
            value: dec(25, 1),
        },
    ]);
    assert_eq!(m.quantities().len(), 1);
    assert_eq!(m.get("$"), dec(35, 1));
    assert_eq!(m.single().map(|q| q.value), Some(dec(35, 1)));
    assert!(Mixed::default().is_zero());
    assert_eq!(Styles::default().format(&Mixed::default()), "0");
}

/// The spreadsheet grid is the CSV's cells, with exact quantities beside the
/// amount cells, and as many cells per row as the header has.
#[test]
fn the_grid_matches_the_csv_and_carries_exact_quantities() {
    for version in VERSIONS {
        for name in GOLDENS {
            let t = table(version, name);
            let grid = t.to_grid_json();
            let header = grid["header"].as_array().expect("header");
            let rows = grid["rows"].as_array().expect("rows");
            assert_eq!(
                rows.len() + 1,
                t.to_csv().lines().count(),
                "{version}/{name}"
            );
            for row in rows {
                let cells = row["cells"].as_array().expect("cells");
                assert_eq!(cells.len(), header.len(), "{version}/{name}");
                for cell in cells {
                    assert!(cell["text"].is_string(), "{version}/{name}");
                    if let Some(q) = cell["quantity"].as_str() {
                        assert!(q.parse::<f64>().is_ok(), "{version}/{name}: {q}");
                        assert!(cell["precision"].is_u64(), "{version}/{name}");
                    }
                }
            }
        }
    }
    let grid = table("v2", "bal").to_grid_json();
    assert!(
        grid["rows"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r["cells"].as_array().unwrap())
            .any(|c| c["quantity"].is_string()),
        "a balance report has amounts"
    );
}

// Security finding 14: a cell a spreadsheet would read as a formula gets a
// `'`; a plain number (a negative amount with no commodity) stays a number.
#[test]
fn csv_cells_never_start_a_formula() {
    for (cell, want) in [
        (
            "=HYPERLINK(\"http://x\")",
            "\"'=HYPERLINK(\"\"http://x\"\")\"",
        ),
        ("+cmd", "'+cmd"),
        ("-2+3", "'-2+3"),
        ("@SUM(A1)", "'@SUM(A1)"),
        ("\tx", "'\tx"),
        ("-12.50 kWh", "'-12.50 kWh"),
        ("-12.50", "-12.50"),
        ("+3", "+3"),
        ("-1,234.50", "\"-1,234.50\""),
        ("$-451.90", "$-451.90"),
        ("expenses:food", "expenses:food"),
        ("-", "'-"),
    ] {
        assert_eq!(format::csv_field(cell), want, "{cell:?}");
    }
}

/// `-t` marks a table as a tree (its parents include their children), the
/// last of `-t`/`-l` winning; a flat balance whose names hledger did not
/// shorten is not one.
#[test]
fn tree_mode_comes_from_the_flags_or_shortened_names() {
    let spec = |source: &str| {
        let words = shlex::split(source).expect("splits");
        match DataSpec::from_words(&words).expect("valid") {
            DataSpec::Hledger(spec) => spec,
            other => panic!("not hledger: {other:?}"),
        }
    };
    for version in VERSIONS {
        let json = bytes(version, "bal_M_pivot");
        let periodic = |source: &str| {
            DataTable::from_hledger_json(&spec(source), &json)
                .expect("builds")
                .show
                .tree
        };
        assert!(periodic("bal -M -t expenses"));
        assert!(!periodic("bal -M expenses"));
        assert!(!periodic("bal -M -t -l expenses"));
        assert!(periodic("bal -M -l --tree expenses"));
        let flat =
            DataTable::from_hledger_json(&spec("bal"), &bytes(version, "bal")).expect("builds");
        assert_eq!(
            flat.show.tree,
            flat.rows.iter().any(|r| r.label != r.name),
            "{version}: a plain balance is a tree exactly when its names were shortened"
        );
    }
}

/// The last of `-H`, `--cumulative` and `--change` wins, over the balance
/// sheets' own default.
#[test]
fn a_table_says_whether_its_columns_are_balances() {
    let balances = |source: &str| {
        let words = shlex::split(source).expect("splits");
        let DataSpec::Hledger(spec) = DataSpec::from_words(&words).expect("valid") else {
            panic!("{source} is an hledger command")
        };
        Show::of_spec(&spec).balances
    };
    for source in [
        "bal -M -H",
        "bal -M --cumulative",
        "bs -M",
        "bse -M",
        "is -M -H",
    ] {
        assert!(balances(source), "{source}");
    }
    for source in [
        "bal -M",
        "is -M",
        "cf -M",
        "bs -M --change",
        "bal -H --change",
    ] {
        assert!(!balances(source), "{source}");
    }
}

/// The last calculation flag wins, in the shape of hledger's answer too: a
/// budget report only when that is `--budget` (hledger 2.0.99, 2026-12-27).
#[test]
fn a_calculation_after_budget_is_no_budget_report() {
    let kind = |source: &str, golden: &str| {
        let words = shlex::split(source).expect("splits");
        let DataSpec::Hledger(spec) = DataSpec::from_words(&words).expect("valid") else {
            panic!("{source} is an hledger command")
        };
        DataTable::from_hledger_json(&spec, &bytes("v2", golden)).map(|table| table.kind)
    };
    for other in ["--count", "--sum", "--gain", "--valuechange"] {
        let source = format!("bal -M --budget {other}");
        assert_eq!(kind(&source, "bal_count"), Ok(TableKind::Periodic));
        let source = format!("bal -M {other} --budget");
        assert_eq!(kind(&source, "bal_budget"), Ok(TableKind::Budget));
    }
}
