//! `totals` with no hledger to run (the iOS app): the same sums, from core's
//! report engine, as the desktop gets.

use std::path::PathBuf;
use std::sync::Arc;

use ledgeline_core::import::engine::EnginePreference;
use serde_json::{Value as Json, json};

use super::Totals;
use crate::datasets::{self, Cell};
use crate::testing::{books_host, session};
use crate::tools::{Budget, Tool, ToolContext, ToolOutput};

const BOOKS: &str = "\
account expenses:food  ; essential: yes

2026-01-05 Whole Harvest | weekly shop
    expenses:food:groceries   $120.50
    assets:checking

2026-02-07 Corner Market
    expenses:food:groceries    $80.25
    assets:checking

2026-02-09 Cafe
    expenses:food:dining       $14.00
    liabilities:card

2026-04-01 Cinema
    expenses:fun               $20.00
    assets:checking
";

/// `books` as `main.journal` in a new folder.
fn folder(books: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let main = dir.path().join("main.journal");
    std::fs::write(&main, books).expect("writes");
    (dir, main)
}

/// The tool's answer to `arguments` over `books`, with no hledger, and the
/// dataset it kept.
async fn run_on(books: &str, arguments: Json) -> (ToolOutput, Arc<datasets::Dataset>) {
    let (_dir, main) = folder(books);
    let ctx = ToolContext {
        state: books_host(&main, None, EnginePreference::Native),
        session: session(),
        budget: Budget::for_window(32_768),
    };
    let output = Totals.call(&ctx, arguments).await.expect("answers");
    let dataset = ctx.session.datasets.get("d1").expect("a dataset");
    (output, dataset)
}

async fn run(arguments: Json) -> (ToolOutput, Arc<datasets::Dataset>) {
    run_on(BOOKS, arguments).await
}

fn text(cells: &[Cell]) -> Vec<String> {
    cells
        .iter()
        .map(|cell| match cell {
            Cell::Text(text) => text.clone(),
            Cell::Empty => String::new(),
            Cell::Amount(mixed) => mixed
                .0
                .iter()
                .map(|(c, q)| format!("{c}{}", q.floating_point()))
                .collect::<Vec<_>>()
                .join("+"),
            other => format!("{other:?}"),
        })
        .collect()
}

fn names(dataset: &datasets::Dataset) -> Vec<&str> {
    dataset.columns.iter().map(|c| c.name.as_str()).collect()
}

fn rows(dataset: &datasets::Dataset) -> Vec<Vec<String>> {
    dataset.rows.iter().map(|row| text(row)).collect()
}

/// A posting dated with `date:` lands in ITS month, as hledger buckets it,
/// not the transaction's. The columns still start at the transaction's
/// date, as hledger's do (checked on hledger 2.0.99, 2026-12-20).
#[tokio::test]
async fn a_posting_date_decides_the_bucket() {
    let books = "\
2026-01-30 Card payment
    liabilities:card           $50.00  ; date: 2026-02-02
    assets:checking
";
    let (_, dataset) = run_on(
        books,
        json!({"accounts": ["liabilities"], "interval": "monthly"}),
    )
    .await;
    assert_eq!(names(&dataset), ["account", "2026-01", "2026-02", "total"]);
    assert_eq!(rows(&dataset)[0], ["liabilities:card", "", "$50", "$50"]);
}

/// Every month from the journal's first date to its last gets a column, as
/// in hledger's `balance -M` (checked on hledger 2.0.99, 2026-12-20), even
/// where the accounts asked for have no postings.
#[tokio::test]
async fn monthly_totals_fill_every_month_and_end_with_a_total_row() {
    let (output, dataset) = run(json!({"accounts": ["food"], "interval": "monthly"})).await;
    assert_eq!(
        names(&dataset),
        [
            "account", "2026-01", "2026-02", "2026-03", "2026-04", "total"
        ]
    );
    assert_eq!(
        rows(&dataset),
        [
            vec!["expenses:food:dining", "", "$14", "", "", "$14"],
            vec![
                "expenses:food:groceries",
                "$120.5",
                "$80.25",
                "",
                "",
                "$200.75"
            ],
            vec!["total", "$120.5", "$94.25", "", "", "$214.75"],
        ]
    );
    assert!(output.summary.contains("grand total 214.75"), "{output:?}");
    assert_eq!(
        dataset
            .command
            .as_deref()
            .map(|c| c.starts_with("hledger balance")),
        Some(true),
        "labelled as the hledger request it answers"
    );
}

#[tokio::test]
async fn a_period_without_postings_still_gets_its_column() {
    let (_, dataset) = run(json!({
        "accounts": ["expenses"], "period": "2026q1", "interval": "monthly", "depth": 1
    }))
    .await;
    assert_eq!(
        names(&dataset),
        ["account", "2026-01", "2026-02", "2026-03", "total"]
    );
}

#[tokio::test]
async fn depth_payees_tags_and_largest_first() {
    let (_, dataset) = run(json!({"accounts": ["expenses"], "depth": 1})).await;
    assert_eq!(dataset.columns.len(), 2);
    assert_eq!(rows(&dataset), [vec!["expenses", "$234.75"]]);

    let (_, dataset) = run(json!({
        "accounts": ["expenses"], "by": "payee", "sort_by_amount": true
    }))
    .await;
    assert_eq!(dataset.columns[0].name, "payee");
    let payees: Vec<String> = rows(&dataset).into_iter().map(|r| r[0].clone()).collect();
    assert_eq!(payees, ["Whole Harvest", "Corner Market", "Cinema", "Cafe"]);

    let (output, dataset) = run(json!({"tag": "essential"})).await;
    assert_eq!(
        dataset.rows.len(),
        2,
        "only the food postings inherit the tag"
    );
    assert!(output.summary.contains("grand total 214.75"), "{output:?}");
}

#[tokio::test]
async fn quarters_and_years_are_labelled_as_hledger_labels_them() {
    let (_, dataset) = run(json!({"interval": "quarterly", "accounts": ["expenses"]})).await;
    assert_eq!(names(&dataset), ["account", "2026Q1", "2026Q2", "total"]);
    let (_, dataset) = run(json!({"interval": "yearly", "accounts": ["expenses"]})).await;
    assert_eq!(names(&dataset), ["account", "2026"]);
}
