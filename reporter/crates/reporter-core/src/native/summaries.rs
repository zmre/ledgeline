//! Ledgeline's own reports as tables: `insights`, `saas`, `subscriptions`,
//! `holdings`, `gains` and `unbilled time`. Each is the existing core
//! report, unchanged; this is only the choice of its most useful table.
//!
//! - **`insights`** (business snapshot): the headline metrics, Previous,
//!   Current and Change, over the window split in two halves (default: the
//!   24 months to today, as Ledgeline's Insights page). Revenue and
//!   expenses are the periods' totals, net worth and cash the balances at
//!   each half's end, cost of living the expenses, investment gain the
//!   portfolio's change.
//! - **`saas`**: one column per month of the window (default as insights),
//!   rows MRR, ARR, usage, revenue, customers, net burn, cash, A/R, A/P and
//!   deferred revenue, in the book's base commodity; a figure core can't
//!   compute for the book (no customers tagged, no receivable account) is
//!   left out of its row.
//! - **`subscriptions`**: each detected recurring charge as of the window's
//!   end (core's 24-month look-back): typical charge, cost per year, how
//!   many charges; cadence, last and next date as fields; monthly ones
//!   first.
//! - **`holdings`**: each security held at the window's end: cost basis,
//!   market value, unrealized and realized gain; shares and price as
//!   fields. `gains`: unrealized, realized and total per security, closed
//!   positions included; with `-b`, gains over the window (hledger 2's
//!   `holdings -b`).
//! - **`unbilled time`**: per customer, billable hours with no `invoice:` or
//!   `nobill:` tag through the window's end (from `-b` when given), oldest
//!   and newest date as fields; billable time no customer is linked to
//!   shows as `(needs a customer) ACCOUNT`.

use std::collections::BTreeSet;

use ledgeline_core::Dec;
use ledgeline_core::holdings::{
    HoldingsReport, HoldingsScope, ReturnIncome, ScopeMode, compute_holdings,
};
use ledgeline_core::reports::insights::{InsightsOpts, MetricDelta, insights as core_insights};
use ledgeline_core::reports::periods::{add_days, add_months, bucket_end};
use ledgeline_core::reports::saas::{COVERAGE_MIN_DEFAULT, SaasOpts, TOP_N_DEFAULT, saas_metrics};
use ledgeline_core::reports::subscriptions::{
    Cadence, Subscription, SubscriptionOpts, detect_subscriptions,
};
use ledgeline_core::time::book::TimeConfig;
use ledgeline_core::time::model::{TimeBook, TimeSource};
use ledgeline_core::time::query::unbilled;

use super::{Ctx, add, mixed, single};
use crate::table::{Cell, Column, DataTable, Mixed, Period, Row, Show, TableKind};

fn row(name: &str, cells: Vec<Mixed>) -> Row {
    Row {
        name: name.to_string(),
        label: name.to_string(),
        depth: None,
        section: None,
        detail: None,
        fields: Vec::new(),
        cells: cells.into_iter().map(Cell::amount).collect(),
        total: None,
        average: None,
    }
}

fn named(labels: &[&str]) -> Vec<Column> {
    labels
        .iter()
        .map(|label| Column {
            label: (*label).to_string(),
            period: None,
        })
        .collect()
}

fn table(
    ctx: &Ctx<'_>,
    header: &str,
    fields: &[&str],
    columns: Vec<Column>,
    rows: Vec<Row>,
) -> DataTable {
    DataTable {
        kind: TableKind::Summary,
        title: None,
        row_header: header.to_string(),
        fields: fields.iter().map(|f| (*f).to_string()).collect(),
        columns,
        rows,
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: ctx.styles.clone(),
        converted: None,
    }
}

/// The window's `[start, end]` (inclusive) for the period-over-period
/// reports: `-b` (default: the first of the month 24 months back, as
/// Ledgeline's Insights) through the last day.
fn span(ctx: &Ctx<'_>) -> (String, String) {
    let end = ctx.window.as_of();
    let start = ctx
        .window
        .from
        .clone()
        .unwrap_or_else(|| format!("{}-01", &add_months(&end, -24)[..7]));
    (start, end)
}

/// `insights`.
pub(super) fn insights(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let (start, end) = span(ctx);
    let report = core_insights(
        ctx.journal,
        &InsightsOpts {
            start: &start,
            end: &end,
            cost_exclude: &[],
            change_min: Dec::zero(),
        },
    )
    .map_err(|e| e.to_string())?;
    let p = &report.period;
    let columns = vec![
        Column {
            label: format!("{}..{}", p.prev_start, p.prev_end),
            period: Some(Period {
                start: Some(p.prev_start.clone()),
                end: Some(add_days(&p.prev_end, 1)),
            }),
        },
        Column {
            label: format!("{}..{}", p.curr_start, p.curr_end),
            period: Some(Period {
                start: Some(p.curr_start.clone()),
                end: Some(add_days(&p.curr_end, 1)),
            }),
        },
        Column {
            label: "Change".to_string(),
            period: None,
        },
    ];
    let delta = |name: &str, m: &MetricDelta| {
        row(
            name,
            vec![mixed(&m.previous), mixed(&m.current), mixed(&m.delta)],
        )
    };
    let diff = |name: &str, previous: Mixed, current: Mixed| {
        let change = super::nonzero(add(&current, &super::negate(&previous)));
        row(name, vec![previous, current, change])
    };
    let base = &report.base;
    let perf = |point: &ledgeline_core::reports::insights::PerfPoint| {
        point
            .gain
            .map_or_else(Mixed::default, |gain| single(base, gain))
    };
    let mut rows = vec![
        delta("Revenue", &report.revenue),
        delta("Expenses", &report.expenses),
        delta("Net worth", &report.net_worth),
        delta("Cash", &report.cash_balance),
        diff(
            "Cost of living",
            mixed(&report.cost_of_living.previous_total),
            mixed(&report.cost_of_living.current_total),
        ),
    ];
    if report.has_holdings {
        rows.push(diff(
            "Investment gain",
            perf(&report.investment.previous),
            perf(&report.investment.current),
        ));
    }
    let mut out = table(ctx, "Metric", &[], columns, rows);
    out.show.grand_total = false;
    out.title = Some(format!("Insights {start}..{end}"));
    Ok(out)
}

/// `saas`.
pub(super) fn saas(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let (start, end) = span(ctx);
    let today = ctx.window.today.clone();
    let report = saas_metrics(
        ctx.journal,
        &SaasOpts {
            start: &start,
            end: &end,
            dims: &[],
            coverage_min: COVERAGE_MIN_DEFAULT,
            top_n: TOP_N_DEFAULT,
            with_customer_matrix: false,
            as_of: Some(&today),
        },
    )
    .map_err(|e| e.to_string())?;
    let base = report.base.as_str();
    let columns: Vec<Column> = report
        .months
        .iter()
        .map(|m| {
            let first = format!("{}-01", m.month);
            Column {
                label: if m.partial {
                    format!("{} (partial)", m.month)
                } else {
                    m.month.clone()
                },
                period: Some(Period {
                    start: Some(first),
                    end: bucket_end(&m.month).ok().map(|last| add_days(&last, 1)),
                }),
            }
        })
        .collect();
    let money = |value: Dec| single(base, value);
    let optional = |value: Option<Dec>| value.map_or_else(Mixed::default, money);
    type Metric = (
        &'static str,
        fn(&ledgeline_core::reports::saas::SaasMonth) -> Option<Dec>,
    );
    let metrics: [Metric; 10] = [
        ("MRR", |m| Some(m.mrr)),
        ("ARR", |m| m.mrr.mul(Dec::new(12, 0)).ok()),
        ("Usage revenue", |m| Some(m.usage)),
        ("Revenue", |m| Some(m.revenue)),
        ("Net burn", |m| Some(m.net_burn)),
        ("Cash", |m| Some(m.cash_end)),
        ("Receivables", |m| m.ar_end),
        ("Payables", |m| m.ap_end),
        ("Deferred revenue", |m| m.deferred_end),
        ("Cost of revenue", |m| m.cogs),
    ];
    let mut rows: Vec<Row> = metrics
        .iter()
        .filter(|(_, get)| report.months.iter().any(|m| get(m).is_some()))
        .map(|(name, get)| {
            row(
                name,
                report.months.iter().map(|m| optional(get(m))).collect(),
            )
        })
        .collect();
    if report.months.iter().any(|m| m.customers.is_some()) {
        rows.insert(
            2,
            row(
                "Customers",
                report
                    .months
                    .iter()
                    .map(|m| {
                        m.customers
                            .map_or_else(Mixed::default, |n| single("", Dec::new(i128::from(n), 0)))
                    })
                    .collect(),
            ),
        );
    }
    let mut out = table(ctx, "Metric", &[], columns, rows);
    out.kind = TableKind::Periodic;
    out.show.grand_total = false;
    out.title = Some(format!("SaaS metrics {start}..{end}"));
    Ok(out)
}

/// `subscriptions`.
pub(super) fn subscriptions(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let as_of = ctx.window.as_of();
    let report = detect_subscriptions(
        ctx.journal,
        &SubscriptionOpts {
            as_of: &as_of,
            ..SubscriptionOpts::default()
        },
    )
    .map_err(|e| e.to_string())?;
    // Each charge in its own commodity; the total sums per commodity.
    let line = |s: &Subscription| Row {
        fields: vec![
            match s.cadence {
                Cadence::Monthly => "monthly",
                Cadence::Annual => "annual",
            }
            .to_string(),
            s.last_seen.clone(),
            s.next_expected.clone(),
        ],
        ..row(
            &s.payee,
            vec![
                single(&s.commodity.0, s.typical_amount),
                single(&s.commodity.0, s.annualized_cost),
                single(
                    "",
                    Dec::new(i128::try_from(s.occurrences).unwrap_or(i128::MAX), 0),
                ),
            ],
        )
    };
    let rows: Vec<Row> = report
        .monthly
        .iter()
        .chain(&report.annual)
        .map(line)
        .collect();
    let per_year = rows
        .iter()
        .fold(Mixed::default(), |s, r| add(&s, &r.cells[1].value));
    let mut out = table(
        ctx,
        "Payee",
        &["Cadence", "Last charge", "Next charge"],
        named(&["Typical charge", "Per year", "Charges"]),
        rows,
    );
    out.totals = Some(Row {
        fields: vec![String::new(); 3],
        ..row("Total", vec![Mixed::default(), per_year, Mixed::default()])
    });
    out.title = Some(format!("Subscriptions as of {as_of}"));
    Ok(out)
}

/// The holdings report at the window's end (gains since `-b` when given).
fn holdings_report(ctx: &Ctx<'_>) -> Result<HoldingsReport, String> {
    let journal = ctx.journal;
    compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &HoldingsScope {
            accounts: BTreeSet::new(),
            mode: ScopeMode::Include,
            as_of: ctx.window.as_of(),
            gain_since: ctx.window.from.clone(),
            value_in: journal.default_commodity.clone(),
            selection: BTreeSet::new(),
            return_income: ReturnIncome::default(),
        },
    )
    .map_err(|e| e.to_string())
}

/// `holdings`.
pub(super) fn holdings(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let report = holdings_report(ctx)?;
    let base = report.base.as_str();
    let money = |value: Option<Dec>| value.map_or_else(Mixed::default, |v| single(base, v));
    let rows: Vec<Row> = report
        .holdings
        .iter()
        .map(|h| {
            let shares = ctx.styles.format(&single(&h.symbol, h.shares));
            let price = h
                .price
                .as_ref()
                .map(|p| ctx.styles.format(&single(base, p.qty)))
                .unwrap_or_default();
            Row {
                fields: vec![shares, price],
                ..row(
                    &h.name,
                    vec![
                        money(h.basis),
                        money(h.market_value),
                        money(h.gain),
                        money(h.realised),
                    ],
                )
            }
        })
        .collect();
    let mut out = table(
        ctx,
        "Security",
        &["Shares", "Price"],
        named(&[
            "Cost basis",
            "Market value",
            "Unrealized gain",
            "Realized gain",
        ]),
        rows,
    );
    let t = &report.totals;
    out.totals = Some(Row {
        fields: vec![String::new(); 2],
        ..row(
            "Total",
            vec![
                money(t.basis),
                money(Some(t.market_value)),
                money(t.gain),
                money(t.realised),
            ],
        )
    });
    out.title = Some(format!("Holdings as of {}", report.as_of));
    Ok(out)
}

/// `gains`.
pub(super) fn gains(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let report = holdings_report(ctx)?;
    let base = report.base.as_str();
    let money = |value: Option<Dec>| value.map_or_else(Mixed::default, |v| single(base, v));
    let total = |a: Option<Dec>, b: Option<Dec>| add(&money(a), &money(b));
    let held = report.holdings.iter().map(|h| {
        row(
            &h.name,
            vec![money(h.gain), money(h.realised), total(h.gain, h.realised)],
        )
    });
    let closed = report.closed.iter().map(|c| {
        row(
            &c.name,
            vec![Mixed::default(), money(c.realised), money(c.realised)],
        )
    });
    let rows: Vec<Row> = held.chain(closed).collect();
    let mut out = table(
        ctx,
        "Security",
        &[],
        named(&["Unrealized", "Realized", "Total"]),
        rows,
    );
    let t = &report.totals;
    out.totals = Some(row(
        "Total",
        vec![money(t.gain), money(t.realised), total(t.gain, t.realised)],
    ));
    out.title = Some(match &ctx.window.from {
        Some(from) => format!("Gains {from}..{}", report.as_of),
        None => format!("Gains through {}", report.as_of),
    });
    Ok(out)
}

/// `unbilled time`.
pub(super) fn unbilled_time(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let sources: Vec<TimeSource> = ctx
        .parsed
        .iter()
        .flat_map(|p| &p.sources)
        .filter_map(|source| {
            let format = source.time_format?;
            let (text, revision) = source.read.clone()?;
            Some(TimeSource::new(
                source.path.clone(),
                source.path.to_string(),
                format,
                text,
                Some(revision),
            ))
        })
        .collect();
    if sources.is_empty() {
        return Err(
            "these books include no timedot or timeclock file, so there is no time to bill"
                .to_string(),
        );
    }
    let mut book = TimeBook::build(sources, &ctx.journal.accounts, &TimeConfig::default(), None);
    if let Some(from) = &ctx.window.from {
        book.entries
            .retain(|entry| entry.date.as_str() >= from.as_str());
    }
    let through = ctx.window.as_of();
    let report = unbilled(&book, Some(&through));
    let hours = |q: ledgeline_core::time::TimeQty| single("", q.hours());
    let line = |name: String, batch: &ledgeline_core::time::query::Batch| Row {
        fields: vec![batch.oldest.clone(), batch.newest.clone()],
        ..row(&name, vec![hours(batch.quantity)])
    };
    let rows: Vec<Row> = report
        .customers
        .iter()
        .map(|(customer, batch)| line(customer.clone(), batch))
        .chain(
            report
                .needs_customer
                .iter()
                .map(|(account, batch)| line(format!("(needs a customer) {account}"), batch)),
        )
        .collect();
    let total = rows
        .iter()
        .fold(Mixed::default(), |s, r| add(&s, &r.cells[0].value));
    let mut out = table(
        ctx,
        "Customer",
        &["Oldest", "Newest"],
        named(&["Hours"]),
        rows,
    );
    out.totals = Some(Row {
        fields: vec![String::new(); 2],
        ..row("Total", vec![total])
    });
    out.title = Some(format!("Unbilled time through {through}"));
    Ok(out)
}
