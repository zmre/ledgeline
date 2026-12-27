//! `aging` and `balances`: open items as of the window's last day, from
//! core's [`Receivables`] (the engine Invoicer settles with), matched as
//! `[reporter] aging-match` says.
//!
//! - **Accounts.** The receivable (payable) accounts are core's accrual
//!   roles: a declared `kpi: receivable` (`payable`), else an asset
//!   (liability) whose last segment says `receivable` (`payable`), the
//!   documented name fallback.
//! - **Items.** Each document (an invoice debiting a receivable, a bill
//!   crediting a payable) with something still open, and each payment or
//!   credit memo left unapplied, as a negative item.
//! - **Signs.** Positive is owed: to you on the receivable side, by you on
//!   the payable side. So a payable aging's total is minus hledger's `bal`
//!   of the payable accounts.
//! - **Buckets.** Days past due as of the last day: a document's due date
//!   is its `due:` tag, else its date plus 30 days; an unapplied credit is
//!   never past due, so it sits in Current (its date is in the detail). `--buckets 30,60,90` makes Current (not yet due),
//!   1–30, 31–60, 61–90 and 91+.
//! - **Reconciled.** With no query, the items always add up to the accounts'
//!   balance: the postings the open-item engine can't itemise (several
//!   commodities in one posting, a cost, a virtual posting) show as one
//!   "(not itemised)" current item. A query picks items, each still net of
//!   every payment, and those postings.
//! - **Party.** `--by customer` (vendor) reads the `customer:` (`vendor:`)
//!   tag of the item's posting, its transaction, then any posting of it,
//!   else the payee; `--pivot` replaces it.

use std::collections::BTreeMap;

use ledgeline_core::Dec;
use ledgeline_core::accrual::receivables::{
    DocumentStatus, Matching, Receivables, ReceivablesOptions, Unapplied, match_number,
};
use ledgeline_core::accrual::{AccrualRole, AccrualRoles, tag_value};
use ledgeline_core::model::{Posting, Transaction};
use ledgeline_core::projections::is_generated;
use ledgeline_core::reports::periods::days_between;

use super::{Ctx, add, negate, nonzero, payee, single};
use crate::spec::{Party, Side};
use crate::table::{Cell, Column, DataTable, Detail, Mixed, Row, Section, Show, TableKind};

/// Label of the item carrying what the engine couldn't itemise.
const NOT_ITEMISED: &str = "(not itemised)";

/// One open item.
#[derive(Debug, Clone)]
struct Item {
    party: String,
    date: String,
    due: Option<String>,
    number: Option<String>,
    description: String,
    code: String,
    /// Transaction position (rows of one share it).
    position: usize,
    /// The original amount, signed (credits negative).
    amount: Mixed,
    /// What is open, signed.
    open: Mixed,
    /// Days past due (a credit: 0).
    days: i64,
}

/// Every open item of `side` as of the window's last day, in no order.
fn items(ctx: &Ctx<'_>, side: Side, by: Party, matching: Matching) -> Result<Vec<Item>, String> {
    let journal = ctx.journal;
    let role = match side {
        Side::Receivable => AccrualRole::Receivable,
        Side::Payable => AccrualRole::Payable,
    };
    let roles = AccrualRoles::of(journal);
    if !roles.iter().any(|(_, r, _)| r == role) {
        let (kpi, kind, word) = match side {
            Side::Receivable => ("receivable", "an asset", "receivable"),
            Side::Payable => ("payable", "a liability", "payable"),
        };
        return Err(format!(
            "these books have no {kpi} account: declare one with `kpi: {kpi}`, or name {kind} \
             account with `{word}` in its last segment (`account assets:accounts {word}  ; type: \
             A`)"
        ));
    }
    let as_of = ctx.window.as_of();
    let options = ReceivablesOptions {
        matching,
        as_of: Some(as_of.clone()),
        ..ReceivablesOptions::default()
    };
    let receivables = Receivables::build(journal, &roles, &options);
    let sign = |value: Dec| match side {
        Side::Receivable => value,
        Side::Payable => value.neg().unwrap_or(value),
    };
    let posting_of = |position: usize, at: usize| {
        let txn = &journal.transactions[position];
        (txn, &txn.postings[at])
    };
    let party = |txn: &Transaction, posting: &Posting| {
        ctx.pivot_of(txn, posting)
            .unwrap_or_else(|| party_name(txn, posting, by))
    };
    let documents = receivables
        .documents()
        .iter()
        .filter(|d| d.role == role && !d.outstanding.is_zero())
        .filter_map(|d: &DocumentStatus| {
            let (txn, posting) = posting_of(d.at.position, d.at.posting);
            ctx.picks(txn, posting).then(|| Item {
                party: party(txn, posting),
                date: d.date.clone(),
                due: Some(d.due.clone()),
                number: match_number(role, txn, posting).map(str::to_string),
                description: txn.description.clone(),
                code: txn.code.clone(),
                position: d.at.position,
                amount: single(&d.commodity, d.amount),
                open: single(&d.commodity, d.outstanding),
                days: days_between(&d.due, &as_of),
            })
        });
    let credits = receivables
        .unapplied()
        .iter()
        .filter(|u| u.role == role)
        .filter_map(|u: &Unapplied| {
            let (txn, posting) = posting_of(u.at.position, u.at.posting);
            let written = posting
                .amounts
                .first()
                .map_or(u.amount, |a| a.quantity.abs().unwrap_or(u.amount));
            ctx.picks(txn, posting).then(|| Item {
                party: party(txn, posting),
                date: u.date.clone(),
                due: None,
                number: match_number(role, txn, posting).map(str::to_string),
                description: txn.description.clone(),
                code: txn.code.clone(),
                position: u.at.position,
                amount: negate(&single(&u.commodity, written)),
                open: negate(&single(&u.commodity, u.amount)),
                // A credit is never past due: it sits in Current.
                days: 0,
            })
        });
    let mut items: Vec<Item> = documents.chain(credits).collect();
    // What the engine couldn't itemise, of what the query picks. Not the
    // picked balance less the items: an item is net of its payments, picked
    // or not. The engine skips transactions tagged as a forecast's, which
    // hledger counts when a file holds them.
    let unread = journal
        .transactions
        .iter()
        .filter(|txn| is_generated(txn))
        .flat_map(|txn| txn.postings.iter().map(move |p| (txn, p)))
        .filter(|(txn, p)| {
            roles.role(&p.account.0) == Some(role)
                && p.date.as_deref().unwrap_or(&txn.date) <= as_of.as_str()
                && ctx.picks(txn, p)
        })
        .flat_map(|(_, p)| &p.amounts)
        .map(|a| single(&a.commodity.0, sign(a.quantity)));
    let rest = receivables
        .not_itemised()
        .iter()
        .filter(|n| n.role == role)
        .filter(|n| {
            let (txn, posting) = posting_of(n.at.position, n.at.posting);
            ctx.picks(txn, posting)
        })
        .map(|n| single(&n.commodity, n.amount))
        .chain(unread)
        .fold(Mixed::default(), |sum, amount| add(&sum, &amount));
    let rest = nonzero(rest);
    if !rest.is_zero() {
        items.push(Item {
            party: NOT_ITEMISED.to_string(),
            date: as_of.clone(),
            due: Some(as_of.clone()),
            number: None,
            description: "Balance the open-item engine can't itemise (several commodities in \
                          one posting, a cost, or a virtual posting)"
                .to_string(),
            code: String::new(),
            position: usize::MAX,
            amount: rest.clone(),
            open: rest,
            days: 0,
        });
    }
    Ok(items)
}

/// The party an item is grouped under: `customer:`/`vendor:` on the
/// posting, its transaction, then any posting of it; else the payee.
fn party_name(txn: &Transaction, posting: &Posting, by: Party) -> String {
    let tag = match by {
        Party::Customer => "customer",
        Party::Vendor => "vendor",
    };
    tag_value(&posting.tags, tag)
        .or_else(|| tag_value(&txn.tags, tag))
        .or_else(|| txn.postings.iter().find_map(|p| tag_value(&p.tags, tag)))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| payee(&txn.description))
        .to_string()
}

fn party_header(ctx: &Ctx<'_>, by: Party) -> String {
    ctx.pivot.clone().unwrap_or_else(|| {
        match by {
            Party::Customer => "Customer",
            Party::Vendor => "Vendor",
        }
        .to_string()
    })
}

/// Sort key for parties: case-insensitive, then as written.
fn party_key(party: &str) -> (String, String) {
    (party.to_lowercase(), party.to_string())
}

/// The bucket labels for `buckets` (`[30, 60, 90]` → Current, 1–30, 31–60,
/// 61–90, 91+).
fn bucket_labels(buckets: &[u32]) -> Vec<String> {
    let mut labels = vec!["Current".to_string()];
    let mut low = 1u32;
    for &high in buckets {
        labels.push(format!("{low}–{high}"));
        low = high.saturating_add(1);
    }
    labels.push(format!("{low}+"));
    labels
}

/// Which bucket `days` past due falls in.
fn bucket_of(days: i64, buckets: &[u32]) -> usize {
    if days <= 0 {
        return 0;
    }
    buckets
        .iter()
        .position(|&high| days <= i64::from(high))
        .map_or(buckets.len() + 1, |i| i + 1)
}

fn named(labels: &[String]) -> Vec<Column> {
    labels
        .iter()
        .map(|label| Column {
            label: label.clone(),
            period: None,
        })
        .collect()
}

fn amounts(cells: Vec<Mixed>) -> Vec<Cell> {
    cells.into_iter().map(Cell::amount).collect()
}

fn row(name: &str, label: &str, cells: Vec<Mixed>) -> Row {
    Row {
        name: name.to_string(),
        label: label.to_string(),
        depth: None,
        section: None,
        detail: None,
        fields: Vec::new(),
        cells: amounts(cells),
        total: None,
        average: None,
    }
}

fn sum<'i>(values: impl IntoIterator<Item = &'i Mixed>) -> Mixed {
    values
        .into_iter()
        .fold(Mixed::default(), |total, value| add(&total, value))
}

/// A table of `kind` with no rows yet.
fn table(
    ctx: &Ctx<'_>,
    kind: TableKind,
    header: String,
    fields: &[&str],
    columns: Vec<Column>,
) -> DataTable {
    DataTable {
        kind,
        title: None,
        row_header: header,
        fields: fields.iter().map(|f| (*f).to_string()).collect(),
        columns,
        rows: Vec::new(),
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: ctx.styles.clone(),
        converted: None,
    }
}

/// `aging receivable|payable`.
pub(super) fn aging(
    ctx: &Ctx<'_>,
    side: Side,
    by: Party,
    buckets: &[u32],
    detail: bool,
    matching: Matching,
) -> Result<DataTable, String> {
    let items = items(ctx, side, by, matching)?;
    let labels = bucket_labels(buckets);
    if detail {
        return Ok(aging_detail(ctx, by, items, buckets, &labels));
    }
    let mut parties: BTreeMap<(String, String), Vec<Mixed>> = BTreeMap::new();
    for item in &items {
        let cells = parties
            .entry(party_key(&item.party))
            .or_insert_with(|| vec![Mixed::default(); labels.len()]);
        let slot = bucket_of(item.days, buckets);
        cells[slot] = add(&cells[slot], &item.open);
    }
    let mut out = table(
        ctx,
        TableKind::Summary,
        party_header(ctx, by),
        &[],
        named(&labels),
    );
    out.show.row_total = true;
    out.rows = parties
        .into_iter()
        .map(|((_, party), cells)| {
            let total = sum(&cells);
            Row {
                total: Some(Cell::amount(total)),
                ..row(&party, &party, cells)
            }
        })
        .collect();
    let columns: Vec<Mixed> = (0..labels.len())
        .map(|i| sum(out.rows.iter().map(|r| &r.cells[i].value)))
        .collect();
    let total = sum(&columns);
    out.totals = Some(Row {
        total: Some(Cell::amount(total)),
        ..row("Total", "Total", columns)
    });
    Ok(out)
}

/// One open item as a detail row.
fn item_row(item: &Item, fields: Vec<String>, cells: Vec<Mixed>) -> Row {
    Row {
        detail: (item.position != usize::MAX).then(|| Detail {
            date: item.date.clone(),
            description: item.description.clone(),
            code: item.code.clone(),
            transaction: item.position,
        }),
        fields,
        ..row(&item.party, &item.party, cells)
    }
}

/// A not-itemised item has no transaction: its description goes in its
/// label so the detail grid shows it.
fn label_untransacted(mut row: Row, item: &Item) -> Row {
    if item.position == usize::MAX {
        row.label = format!("{} — {}", item.party, item.description);
    }
    row
}

fn aging_detail(
    ctx: &Ctx<'_>,
    by: Party,
    mut items: Vec<Item>,
    buckets: &[u32],
    labels: &[String],
) -> DataTable {
    items.sort_by(|a, b| {
        (
            bucket_of(a.days, buckets),
            a.due.as_ref().unwrap_or(&a.date),
            party_key(&a.party),
            a.position,
        )
            .cmp(&(
                bucket_of(b.days, buckets),
                b.due.as_ref().unwrap_or(&b.date),
                party_key(&b.party),
                b.position,
            ))
    });
    let mut out = table(
        ctx,
        TableKind::OpenItems,
        party_header(ctx, by),
        &["Number", "Due", "Days"],
        named(&["Amount".to_string(), "Open balance".to_string()]),
    );
    for (slot, label) in labels.iter().enumerate() {
        let start = out.rows.len();
        out.rows.extend(
            items
                .iter()
                .filter(|item| bucket_of(item.days, buckets) == slot)
                .map(|item| {
                    let fields = vec![
                        item.number.clone().unwrap_or_default(),
                        item.due.clone().unwrap_or_default(),
                        if item.days > 0 {
                            item.days.to_string()
                        } else {
                            String::new()
                        },
                    ];
                    let row = item_row(item, fields, vec![item.amount.clone(), item.open.clone()]);
                    Row {
                        section: Some(out.sections.len()),
                        ..label_untransacted(row, item)
                    }
                }),
        );
        if out.rows.len() == start {
            continue;
        }
        let rows = start..out.rows.len();
        let totals = section_totals(&out.rows[rows.clone()], &format!("Total {label}"), 2);
        out.sections.push(Section {
            title: label.clone(),
            rows,
            totals,
            increases_total: true,
        });
    }
    out.totals = Some(section_totals(&out.rows, "Total", 2));
    out
}

/// A totals row over `rows`: each of the first `width` columns summed.
fn section_totals(rows: &[Row], label: &str, width: usize) -> Row {
    let cells = (0..width)
        .map(|i| sum(rows.iter().map(|r| &r.cells[i].value)))
        .collect();
    row(label, label, cells)
}

/// `balances receivable|payable`.
pub(super) fn balances(
    ctx: &Ctx<'_>,
    side: Side,
    by: Party,
    detail: bool,
    matching: Matching,
) -> Result<DataTable, String> {
    let items = items(ctx, side, by, matching)?;
    let mut parties: BTreeMap<(String, String), Vec<Item>> = BTreeMap::new();
    for item in items {
        parties
            .entry(party_key(&item.party))
            .or_default()
            .push(item);
    }
    if !detail {
        let mut out = table(
            ctx,
            TableKind::Summary,
            party_header(ctx, by),
            &[],
            named(&["Balance".to_string()]),
        );
        out.rows = parties
            .iter()
            .map(|((_, party), items)| row(party, party, vec![sum(items.iter().map(|i| &i.open))]))
            .collect();
        let total = sum(out.rows.iter().map(|r| &r.cells[0].value));
        out.totals = Some(row("Total", "Total", vec![total]));
        return Ok(out);
    }
    let mut out = table(
        ctx,
        TableKind::OpenItems,
        party_header(ctx, by),
        &["Number", "Due"],
        named(&[
            "Amount".to_string(),
            "Open balance".to_string(),
            "Balance".to_string(),
        ]),
    );
    for ((_, party), mut items) in parties {
        items.sort_by(|a, b| (&a.date, a.position).cmp(&(&b.date, b.position)));
        let start = out.rows.len();
        let mut running = Mixed::default();
        for item in &items {
            running = nonzero(add(&running, &item.open));
            let fields = vec![
                item.number.clone().unwrap_or_default(),
                item.due.clone().unwrap_or_default(),
            ];
            let row = item_row(
                item,
                fields,
                vec![item.amount.clone(), item.open.clone(), running.clone()],
            );
            out.rows.push(Row {
                section: Some(out.sections.len()),
                ..label_untransacted(row, item)
            });
        }
        let rows = start..out.rows.len();
        let mut totals = section_totals(&out.rows[rows.clone()], &format!("Total {party}"), 2);
        totals.cells.push(Cell::amount(running));
        out.sections.push(Section {
            title: party,
            rows,
            totals,
            increases_total: true,
        });
    }
    let mut totals = section_totals(&out.rows, "Total", 2);
    let open = totals.cells[1].value.clone();
    totals.cells.push(Cell::amount(open));
    out.totals = Some(totals);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_label_and_place_days() {
        assert_eq!(
            bucket_labels(&[30, 60, 90]),
            ["Current", "1–30", "31–60", "61–90", "91+"]
        );
        assert_eq!(bucket_labels(&[15]), ["Current", "1–15", "16+"]);
        let b = [30, 60, 90];
        assert_eq!(
            [-5, 0, 1, 30, 31, 90, 91, 400].map(|d| bucket_of(d, &b)),
            [0, 0, 1, 1, 2, 3, 4, 4]
        );
    }
}
