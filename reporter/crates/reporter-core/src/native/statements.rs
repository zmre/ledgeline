//! `statement cashflow`, `ledger` and `trial-balance`.
//!
//! - **`statement cashflow`** is core's indirect-method statement
//!   ([`cash_flow_statement`], plan 27) as a compound table: Operating
//!   (net income first), Investing, Financing, the effect of exchange rates
//!   when there is one, and Cash (beginning, then ending as its total); the
//!   net row is the net change in cash. The window defaults to the book's
//!   first transaction through today; an interval makes a column per
//!   period. Lines roll up to two account segments unless a `cfgroup:` tag
//!   names them, as on Ledgeline's Cash flow tab.
//! - **`ledger [QUERY]`** is the general ledger: a section per account (or
//!   `--pivot` value), opening with the balance before `-b` when there is a
//!   `-b`, then each posting in the window in hledger's register order
//!   ([`posting_order`]: posting date, then file order) with its amount as
//!   written and the running balance (`hledger aregister -H`'s figures);
//!   the section's totals are the change in the window and the closing
//!   balance (`hledger bal ACCT -e END`).
//! - **`trial-balance`** is every account's balance at the end of the
//!   window's last day, at cost (`-B`, so buying a share for dollars still
//!   balances), split into Debit and Credit, ordered Assets, Liabilities,
//!   Equity, Revenue, Expenses (by declared type), each by name. With `-b`,
//!   revenue and expense accounts show only what moved from that date, and
//!   their earlier net is one "Retained earnings" row, as an accountant's
//!   trial balance for a fiscal year reads. Debits equal credits whenever
//!   the book balances at cost.

use std::collections::BTreeMap;

use ledgeline_core::assertions::posting_order;
use ledgeline_core::reports::account_report::AccountSection;
use ledgeline_core::reports::cash_flow_statement::{CfOpts, CfTags, cash_flow_statement};
use ledgeline_core::reports::income_statement::Columns;
use ledgeline_core::reports::periods::add_days;
use ledgeline_core::reports::{AccountTypes, account_decls};

use super::{Ctx, add, mixed, negate, nonzero, single};
use crate::table::{
    Cell, Column, DataTable, Detail, Mixed, Period, Quantity, Row, Section, Show, TableKind,
};

/// Account lines without a `cfgroup:` roll up to this many segments (as
/// Ledgeline's Cash flow tab does by default).
const CF_DEPTH: usize = 2;

fn row(name: &str, label: &str, cells: Vec<Mixed>) -> Row {
    Row {
        name: name.to_string(),
        label: label.to_string(),
        depth: None,
        section: None,
        detail: None,
        fields: Vec::new(),
        cells: cells.into_iter().map(Cell::amount).collect(),
        total: None,
        average: None,
    }
}

fn empty(ctx: &Ctx<'_>, kind: TableKind, header: &str, columns: Vec<Column>) -> DataTable {
    DataTable {
        kind,
        title: None,
        row_header: header.to_string(),
        fields: Vec::new(),
        columns,
        rows: Vec::new(),
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: ctx.styles.clone(),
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

/// `statement cashflow`.
pub(super) fn cashflow(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let journal = ctx.journal;
    let to = ctx.window.as_of();
    let from = ctx.window.from.clone().unwrap_or_else(|| {
        journal
            .transactions
            .iter()
            .map(|t| t.date.as_str())
            .min()
            .unwrap_or(to.as_str())
            .to_string()
    });
    if from > to {
        return Err(format!(
            "the window starts ({from}) after it ends ({to}); check -b and -e"
        ));
    }
    let statement = cash_flow_statement(
        &journal.transactions,
        &CfOpts {
            from: &from,
            to: &to,
            interval: ctx.window.interval,
            depth: CF_DEPTH,
        },
        &CfTags::from_journal(journal),
    )
    .map_err(|e| e.to_string())?;
    let columns: Vec<Column> = statement
        .buckets
        .iter()
        .map(|b| Column {
            label: if statement.buckets.len() == 1 {
                format!("{}..{}", b.from, b.to)
            } else {
                b.key.clone()
            },
            period: Some(Period {
                start: Some(b.from.clone()),
                end: Some(add_days(&b.to, 1)),
            }),
        })
        .collect();
    // `cur:` terms keep the statement to those commodities (plan 58: the
    // builder's Commodity step); the statement itself is computed whole.
    let shown = |amount: &_| {
        let all = mixed(amount);
        match &ctx.query {
            None => all,
            Some(query) => Mixed::new(
                all.quantities()
                    .iter()
                    .filter(|q| query.admits_commodity(&q.commodity))
                    .cloned(),
            ),
        }
    };
    let line = |name: &str, label: &str, columns: &Columns| Row {
        total: Some(Cell::amount(shown(&columns.total))),
        ..row(name, label, columns.values.iter().map(shown).collect())
    };
    let mut out = empty(ctx, TableKind::Compound, "Line", columns);
    out.title = Some(format!("Statement of cash flows {from}..{to}"));
    out.show.row_total = statement.buckets.len() > 1;
    let push_section =
        |out: &mut DataTable, title: &str, rows: Vec<Row>, totals: Row, increases: bool| {
            let index = out.sections.len();
            let start = out.rows.len();
            out.rows.extend(rows.into_iter().map(|r| Row {
                section: Some(index),
                ..r
            }));
            out.sections.push(Section {
                title: title.to_string(),
                rows: start..out.rows.len(),
                totals,
                increases_total: increases,
            });
        };
    for section in &statement.sections {
        let mut rows = Vec::new();
        if section.kind.code() == "operating" {
            rows.push(line("Net income", "Net income", &statement.net_income));
        }
        rows.extend(
            section
                .lines
                .iter()
                .map(|l| line(&l.name, &l.label, &l.total)),
        );
        let totals = line(
            &format!("Net cash from {}", section.title.to_lowercase()),
            &format!("Net cash from {}", section.title.to_lowercase()),
            &section.total,
        );
        push_section(&mut out, &section.title, rows, totals, true);
    }
    if !statement.exchange.total.is_zero() || statement.exchange.values.iter().any(|v| !v.is_zero())
    {
        let effect = line(
            "Effect of exchange rates",
            "Effect of exchange rates",
            &statement.exchange,
        );
        push_section(
            &mut out,
            "Exchange rates",
            vec![effect.clone()],
            effect,
            true,
        );
    }
    push_section(
        &mut out,
        "Cash",
        vec![line(
            "Beginning cash",
            "Beginning cash",
            &statement.beginning_cash,
        )],
        line("Ending cash", "Ending cash", &statement.ending_cash),
        false,
    );
    out.totals = Some(line(
        "Net change in cash",
        "Net change in cash",
        &statement.net_change,
    ));
    Ok(out)
}

/// The amounts of a posting as written (costs ignored, as `hledger reg`).
fn written(posting: &ledgeline_core::model::Posting) -> Mixed {
    Mixed::new(posting.amounts.iter().map(|a| Quantity {
        commodity: a.commodity.to_string(),
        value: a.quantity,
    }))
}

/// `ledger [QUERY]`.
pub(super) fn ledger(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let journal = ctx.journal;
    let window = &ctx.window;
    struct Account {
        opening: Mixed,
        rows: Vec<Row>,
        running: Mixed,
    }
    let mut accounts: BTreeMap<String, Account> = BTreeMap::new();
    let mut ordinal: BTreeMap<u32, usize> = BTreeMap::new();
    for at in posting_order(journal) {
        let (txn, posting) = at.resolve(journal);
        if !ctx.picks(txn, posting) {
            continue;
        }
        let date = at.date(journal);
        if window.to.as_deref().is_some_and(|to| date >= to) {
            continue;
        }
        let key = ctx
            .pivot_of(txn, posting)
            .unwrap_or_else(|| posting.account.to_string());
        let account = accounts.entry(key.clone()).or_insert_with(|| Account {
            opening: Mixed::default(),
            rows: Vec::new(),
            running: Mixed::default(),
        });
        let amount = written(posting);
        account.running = nonzero(add(&account.running, &amount));
        if window.from.as_deref().is_some_and(|from| date < from) {
            account.opening = account.running.clone();
            continue;
        }
        let next = ordinal.len();
        let transaction = *ordinal.entry(at.position).or_insert(next);
        let mut others: Vec<&str> = txn
            .postings
            .iter()
            .filter(|p| !std::ptr::eq(*p, posting) && p.account != posting.account)
            .map(|p| p.account.as_str())
            .collect();
        others.dedup();
        account.rows.push(Row {
            detail: Some(Detail {
                date: date.to_string(),
                description: txn.description.clone(),
                code: txn.code.clone(),
                transaction,
            }),
            ..row(
                &key,
                &others.join(", "),
                vec![amount, account.running.clone()],
            )
        });
    }
    let header = ctx.pivot.clone().map_or_else(
        || "Other accounts".to_string(),
        |field| format!("Other accounts ({field})"),
    );
    let mut out = empty(
        ctx,
        TableKind::Ledger,
        &header,
        named(&["Amount", "Balance"]),
    );
    let (mut change, mut closing) = (Mixed::default(), Mixed::default());
    for (name, account) in accounts {
        if account.rows.is_empty() && account.running.is_zero() {
            continue;
        }
        let index = out.sections.len();
        let start = out.rows.len();
        if window.from.is_some() {
            out.rows.push(Row {
                section: Some(index),
                ..row(
                    &name,
                    "Opening balance",
                    vec![Mixed::default(), account.opening.clone()],
                )
            });
        }
        out.rows.extend(account.rows.into_iter().map(|r| Row {
            section: Some(index),
            ..r
        }));
        let moved = nonzero(add(&account.running, &negate(&account.opening)));
        change = add(&change, &moved);
        closing = add(&closing, &account.running);
        out.sections.push(Section {
            title: name.clone(),
            rows: start..out.rows.len(),
            totals: row(
                &name,
                &format!("Total {name}"),
                vec![moved, account.running],
            ),
            increases_total: true,
        });
    }
    out.totals = Some(row(
        "Total",
        "Total",
        vec![nonzero(change), nonzero(closing)],
    ));
    Ok(out)
}

/// `trial-balance`.
pub(super) fn trial_balance(ctx: &Ctx<'_>) -> Result<DataTable, String> {
    let journal = ctx.journal;
    let as_of = ctx.window.as_of();
    let begin = ctx.window.from.as_deref();
    let types = AccountTypes::new(&account_decls(journal));
    let mut balances: BTreeMap<(AccountSection, String), Mixed> = BTreeMap::new();
    let mut retained = Mixed::default();
    for txn in &journal.transactions {
        for posting in &txn.postings {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            if date > as_of.as_str() || !ctx.picks(txn, posting) {
                continue;
            }
            let at_cost = posting
                .amounts
                .iter()
                .map(|a| {
                    a.at_cost()
                        .map(|(commodity, value)| single(commodity.as_str(), value))
                        .map_err(|e| e.to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let amount = at_cost.iter().fold(Mixed::default(), |s, a| add(&s, a));
            let section = AccountSection::of(posting.account.as_str(), &types);
            let pnl = matches!(section, AccountSection::Revenue | AccountSection::Expenses);
            if pnl && begin.is_some_and(|begin| date < begin) {
                retained = add(&retained, &amount);
                continue;
            }
            let key = match ctx.pivot_of(txn, posting) {
                Some(value) => (AccountSection::Other, value),
                None => (section, posting.account.to_string()),
            };
            let entry = balances.entry(key).or_default();
            *entry = add(entry, &amount);
        }
    }
    if let Some(begin) = begin.filter(|_| !nonzero(retained.clone()).is_zero()) {
        let label = format!("Retained earnings (before {begin})");
        let entry = balances.entry((AccountSection::Equity, label)).or_default();
        *entry = add(entry, &retained);
    }
    let header = ctx.pivot.clone().unwrap_or_else(|| "Account".to_string());
    let mut out = empty(
        ctx,
        TableKind::Summary,
        &header,
        named(&["Debit", "Credit"]),
    );
    out.title = Some(format!("Trial balance as of {as_of}"));
    out.rows = balances
        .into_iter()
        .filter_map(|((_, name), balance)| {
            let balance = nonzero(balance);
            if balance.is_zero() {
                return None;
            }
            let (debit, credit) = split(&balance);
            Some(row(&name, &name, vec![debit, credit]))
        })
        .collect();
    let debits = out
        .rows
        .iter()
        .fold(Mixed::default(), |s, r| add(&s, &r.cells[0].value));
    let credits = out
        .rows
        .iter()
        .fold(Mixed::default(), |s, r| add(&s, &r.cells[1].value));
    out.totals = Some(row("Total", "Total", vec![debits, credits]));
    Ok(out)
}

/// A balance as (debits, credits): each commodity's positive figure on the
/// debit side, a negative one's magnitude on the credit side.
fn split(balance: &Mixed) -> (Mixed, Mixed) {
    let side = |debit: bool| {
        Mixed::new(
            balance
                .quantities()
                .iter()
                .filter(|q| (q.value.mantissa > 0) == debit)
                .map(|q| Quantity {
                    commodity: q.commodity.clone(),
                    value: q.value.abs().unwrap_or(q.value),
                }),
        )
    };
    (side(true), side(false))
}
