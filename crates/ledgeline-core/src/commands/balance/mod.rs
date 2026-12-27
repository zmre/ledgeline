//! `hledger balance`: each account's change (or balance) over the report's
//! columns, as hledger 2.0.99 computes it (its `MultiBalanceReport`, which
//! the one-column report shares).
//!
//! What it does, checked on hledger 2.0.99, 2026-12-19:
//!
//! - **Postings, one at a time.** The query selects postings
//!   ([`Query::matches_as`](crate::query::Query::matches_as)), dated by
//!   their own date (a posting's `date:` tag, else its transaction's; with
//!   `--date2` the secondary dates), and `-C`/`-P`/`-U` read a posting's
//!   own mark, else its transaction's. Positive `cur:` and `amt:` terms
//!   also keep only the matching amounts of a posting
//!   ([`Query::keeps_amount`](crate::query::Query::keeps_amount)); an
//!   amountless posting counts as a zero. `type:` reads hledger's account
//!   types ([`super::load::account_types`]). A `date2:` term isn't in the
//!   query: hledger moves it into the report period with `--date2`, and
//!   drops it without (see [`ReportOptions::begin`]).
//! - **Columns** come from [`ReportOptions::span`]. A posting after `-e`
//!   but inside the last column (which always runs to a whole interval)
//!   counts. `-H` starts each account from everything before the first
//!   column, `--cumulative` from the first column.
//! - **The shape:** with an interval, hledger's periodic report
//!   ([`json::PeriodicReport`]); without one (whatever else is given:
//!   `-H`, `--pivot`, `-T`, `-A`) the one-column [`json::BalanceReport`],
//!   whose amount is the row total. `--transpose` and `--summary-only`
//!   change only how hledger lays the table out as text: its JSON is the
//!   same, so they change nothing here.
//! - **Row totals** add the columns, or with `-H`/`--cumulative` are the
//!   last column; **averages** divide that sum by the number of columns.
//!   The totals row adds every selected posting, shown or not.
//! - **`--pivot F[:G…]`** names each posting by its fields' values joined
//!   with `:`, an empty value as `-`; `status` is the transaction's mark.
//!   Account and `type:` terms match the pivoted name or the posting's own
//!   account.
//! - **`--depth`** folds deeper accounts into their parent at the limit
//!   (with 0, into one `...` row); `--drop N` drops the first N components
//!   from the names shown (`...` when none are left).
//! - **`-%`** shows each cell as a percentage of its column's total.
//!
//! The account tree, which accounts are shown and their order: [`tree`].
//! `--budget`: [`budget`].

pub(super) mod amounts;
mod budget;
mod tree;

use std::collections::BTreeMap;

use crate::hledger::json;
use crate::lots::config::AcctType;
use crate::model::{
    Amount, AmountStyle, Commodity, CostKind, Journal, Posting, PostingType, Status, Transaction,
};
use crate::report_options::{
    Accumulation, Calculation, DateSpan, JournalDates, Layout, PivotField, ReportOptions,
};
use crate::reports::mixed_amount::MixedAmount;
use crate::reports::periods::add_days;

use super::value::{Periods, Valuer, changes_in_value, from_the_start, values_after_sum};
use super::{Answer, CommandError};
use amounts::Precisions;
pub(super) use amounts::Styles;
use tree::{Node, Row, Shape};

/// `hledger balance` over `files` (one per `-f`, in order): an
/// [`Answer::Balance`] without an interval, else an
/// [`Answer::PeriodicBalance`]; with `--budget`, an [`Answer::Budget`].
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for `balance` yet (see [`refuse_options`]); [`CommandError::Invalid`]
/// where hledger refuses too (`-%` over several commodities); otherwise
/// what [`super::load`] refuses.
pub fn balance(files: &[&Journal], options: &ReportOptions) -> Result<Answer, CommandError> {
    refuse_options(options)?;
    if let Calculation::Budget(pattern) = &options.calculation {
        if options.related {
            return Err(CommandError::Unsupported(
                "balance --budget with --related (-r)".to_string(),
            ));
        }
        return budget::budget(files, options, pattern.as_deref());
    }
    let journal = super::load(files, options)?;
    let span = options.span(&JournalDates::of_journal(
        &journal,
        options.date2,
        &options.today,
    ))?;
    let columns = span.columns();
    let styles = Styles::of_report(&journal, options);
    let valuer = valuer(&journal, options, columns);
    let selected = select(&journal, options, columns, valuer.as_ref(), None)?;
    let declared = declared_accounts(&journal, options, &|_| true);
    let (rows, totals) = report(
        &journal,
        options,
        columns,
        &selected,
        &declared,
        false,
        valuer.as_ref(),
    )?;
    Ok(answer(options, columns, &rows, &totals, &styles))
}

/// How a balance report with `options` over `journal`'s `columns` values
/// amounts, if it does: `end` at the columns' ends.
pub(super) fn valuer<'a>(
    journal: &Journal,
    options: &'a ReportOptions,
    columns: &[DateSpan],
) -> Option<Valuer<'a>> {
    Valuer::of(
        journal,
        options,
        Periods::new(columns, options.interval.is_some()),
    )
}

/// `root`'s column balances valued on each column's last day, when
/// `valuer` values amounts and the report values after adding up
/// ([`values_after_sum`]), and for a change in value the balance before
/// the report too; call it once they are accumulated.
fn value_after_sum(
    root: &mut Node,
    columns: &[DateSpan],
    options: &ReportOptions,
    valuer: Option<&Valuer<'_>>,
) -> Result<(), CommandError> {
    let Some(valuer) = valuer.filter(|_| values_after_sum(options)) else {
        return Ok(());
    };
    let last_days: Vec<String> = columns
        .iter()
        .map(|column| add_days(&column.end, -1))
        .collect();
    root.value_columns(&|amount, precisions, k| match last_days.get(k) {
        Some(day) => valuer.cell(amount, precisions, day),
        None => Ok((amount.clone(), precisions.clone())),
    })?;
    // A change in value starts from the balance before the report, valued
    // the day before it (hledger's `pdpre`).
    match columns.first() {
        Some(first) if changes_in_value(options) => {
            let day_before = add_days(&first.start, -1);
            root.value_pre(&|amount, precisions| valuer.cell(amount, precisions, &day_before))
        }
        _ => Ok(()),
    }
}

/// A posting's `kept` amounts (see [`amounts::kept`]) valued as it is read,
/// when `valuer` values amounts and the report doesn't value after adding
/// up; `date` is the date the report places it on.
fn value_posting(
    valuer: Option<&Valuer<'_>>,
    options: &ReportOptions,
    txn: &Transaction,
    posting: &Posting,
    date: &str,
    kept: (MixedAmount, Precisions),
) -> Result<(MixedAmount, Precisions), CommandError> {
    match valuer.filter(|_| !values_after_sum(options)) {
        Some(valuer) => {
            let primary = posting_date(txn, posting, false);
            valuer.posting(&kept.0, &kept.1, primary, date)
        }
        None => Ok(kept),
    }
}

/// The rows and totals row of a balance report with `columns`, over the
/// `selected` postings, `declared` accounts added (what
/// [`declared_accounts`] lists for `--declared -E`). With `negate`, every
/// amount is negated after `--invert`, before rows are chosen and sorted:
/// a compound report's sign normalisation. With `valuer`, a report that
/// values after adding up ([`values_after_sum`]) values each column's
/// balances on its last day.
pub(super) fn report<'a>(
    journal: &Journal,
    options: &ReportOptions,
    columns: &[DateSpan],
    selected: impl IntoIterator<Item = &'a Selected>,
    declared: &[String],
    negate: bool,
    valuer: Option<&Valuer<'_>>,
) -> Result<(Vec<Totalled>, Totalled), CommandError> {
    // A span with no days still has one column, with no dates and no
    // postings, where `--declared -E` lists the declared accounts.
    let width = columns.len().max(1);
    let shape = Shape {
        tree: options.layout == Layout::Tree,
        empty: options.empty,
        drop: options.drop,
        depth: &options.depth,
        // hledger lists what a `balance:` term matched only by postings
        // before the report, but not with --cumulative, whose balances start
        // at zero (2.0.99, 2026-12-27).
        dormant: options.query.rows().has_balance()
            && options.accumulation != Accumulation::Cumulative,
    };
    let selected = matching_rows(selected, options, columns, valuer)?;
    let mut root = Node::root(width);
    for selected in selected {
        let node = root.account_mut(&clip(&selected.account, options));
        let balances = match selected.column {
            Some(k) => &mut node.cols[k],
            None => &mut node.pre,
        };
        amounts::add(&mut balances.excl, &selected.amount)?;
        balances.excl_precisions.merge(&selected.precisions);
        balances.postings += 1;
    }
    root.sum_inclusive()?;
    if changes_in_value(options) {
        // hledger's `calculateReportAccount`: the valued balances, then
        // (unless -H shows them) each column's change from the one before,
        // made cumulative from the report's start with --cumulative.
        root.accumulate(Accumulation::Historical)?;
        value_after_sum(&mut root, columns, options, valuer)?;
        if options.accumulation != Accumulation::Historical {
            root.period_changes()?;
            root.accumulate(options.accumulation)?;
        }
    } else {
        root.accumulate(options.accumulation)?;
        value_after_sum(&mut root, columns, options, valuer)?;
    }
    if options.invert != negate {
        root.invert()?;
    }
    root.mark_boring(&shape);
    // A declared account has no postings: its change and balance are
    // zero, which the row terms may not accept.
    let zero = MixedAmount::new();
    if options.declared && options.empty && options.query.rows().matches(&zero, &zero) {
        root.add_declared(declared);
    }
    root.set_declarations(&journal.accounts);
    let mut rows = match (options.sort_amount, shape.tree) {
        (true, true) => {
            root.sort_by_amount(options.accumulation)?;
            report_rows(&root, &shape, options)?
        }
        (true, false) => {
            let mut rows = report_rows(&root, &shape, options)?;
            rows.sort_by(|a, b| {
                amounts::compare(&b.total, &a.total).then_with(|| a.row.name.cmp(&b.row.name))
            });
            rows
        }
        (false, _) => {
            root.sort_by_declaration();
            report_rows(&root, &shape, options)?
        }
    };
    let mut totals = totalled(
        Row {
            name: String::new(),
            display: String::new(),
            indent: 0,
            cells: root.cols.iter().map(|col| col.incl.clone()).collect(),
        },
        options,
    )?;
    if options.percent {
        for row in &mut rows {
            row.percent_of(&totals)?;
        }
        let whole = totals.clone();
        totals.percent_of(&whole)?;
    }
    Ok((rows, totals))
}

/// The `selected` postings of the accounts (clipped to the depth) whose own
/// change over the report and own balance at its end pass the query's
/// `change:` and `balance:` terms (hledger's `applyRowQuery`), every one
/// when it has none. Postings before the first column count in the
/// balance only; a report that values after adding up values both on its
/// last day. Tested before `--invert` or a compound report's signs.
fn matching_rows<'a>(
    selected: impl IntoIterator<Item = &'a Selected>,
    options: &ReportOptions,
    columns: &[DateSpan],
    valuer: Option<&Valuer<'_>>,
) -> Result<Vec<&'a Selected>, CommandError> {
    let selected: Vec<&Selected> = selected.into_iter().collect();
    let rows = options.query.rows();
    if rows.is_empty() {
        return Ok(selected);
    }
    let sums = row_amounts(
        selected.iter().map(|posting| {
            (
                posting.account.as_str(),
                posting.column.is_some(),
                &posting.amount,
            )
        }),
        options,
        columns,
        valuer,
    )?;
    let matching: std::collections::HashSet<String> = sums
        .into_iter()
        .filter(|(_, (change, balance))| rows.matches(change, balance))
        .map(|(account, _)| account)
        .collect();
    Ok(selected
        .into_iter()
        .filter(|posting| matching.contains(&clip(&posting.account, options)))
        .collect())
}

/// Each account's own change over the report and own balance at its end
/// (hledger's `accountRowAmounts`), from `postings`: each one's account,
/// clipped to the depth here, whether it falls in the report's columns
/// (else it is before them, and counts in the balance only) and its
/// amount. A report that values after adding up values both on its last
/// day.
pub(super) fn row_amounts<'a>(
    postings: impl IntoIterator<Item = (&'a str, bool, &'a MixedAmount)>,
    options: &ReportOptions,
    columns: &[DateSpan],
    valuer: Option<&Valuer<'_>>,
) -> Result<BTreeMap<String, (MixedAmount, MixedAmount)>, CommandError> {
    let mut sums: BTreeMap<String, (MixedAmount, MixedAmount)> = BTreeMap::new();
    for (account, in_report, amount) in postings {
        let (change, before) = sums.entry(clip(account, options)).or_default();
        amounts::add(if in_report { change } else { before }, amount)?;
    }
    let last_day = columns
        .last()
        .map(|column| add_days(&column.end, -1))
        .filter(|_| values_after_sum(options));
    let valued = |amount: MixedAmount| match (valuer, &last_day) {
        (Some(valuer), Some(day)) => valuer
            .cell(&amount, &Precisions::default(), day)
            .map(|(valued, _)| valued),
        _ => Ok(amount),
    };
    sums.into_iter()
        .map(|(account, (change, before))| {
            let balance = change.ma_add(&before).map_err(amounts::overflow)?;
            Ok((account, (valued(change)?, valued(balance)?)))
        })
        .collect()
}

/// What `balance` would show differently and this engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// One selected posting: the account it counts in, its column (`None`
/// before the first), and the amounts it adds, with their precisions.
pub(super) struct Selected {
    pub(super) account: String,
    /// The posting's own account, when `--pivot` counts it under another
    /// name.
    pub(super) own: Option<String>,
    column: Option<usize>,
    amount: MixedAmount,
    precisions: Precisions,
}

/// The postings the report adds up, in journal order, each valued as it
/// is read when `valuer` values amounts and the report doesn't value after
/// adding up ([`values_after_sum`]). With `--related`, those are the
/// postings that don't match, in each entry where one does; a match takes
/// the report's dates, statuses and `--real` as well as its query, so a
/// sibling dated outside the report still counts, as in hledger.
///
/// `own`, when given, is how many of each transaction's postings are its
/// own: the ones after them are copies a statement added after hledger
/// would have pivoted, so `--pivot` leaves their accounts as they are, and
/// after it gave postings their accounts' and commodities' tags, so the
/// query sees a copy's tags as they are.
pub(super) fn select(
    journal: &Journal,
    options: &ReportOptions,
    columns: &[DateSpan],
    valuer: Option<&Valuer<'_>>,
    own: Option<&[usize]>,
) -> Result<Vec<Selected>, CommandError> {
    let (Some(first), Some(last)) = (columns.first(), columns.last()) else {
        return Ok(Vec::new());
    };
    // A `balance:` term tests each account's balance from the start.
    let start = (!from_the_start(options) && !options.query.rows().has_balance())
        .then_some(first.start.as_str());
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let commodity_tags = crate::wire::commodity_tag_map(&journal.commodity_tags);
    let tags_of = |posting: &Posting| {
        crate::wire::posting_tags_for_query(posting, &account_tags, &commodity_tags)
    };
    let types = super::load::account_types(journal);
    let pivot = Pivot::of(journal, options);
    let find_styles = options
        .query
        .finds()
        .then(|| crate::lots::config::canonical_styles(journal));
    // How `any:` and `all:` read a posting's siblings.
    let sibling_names = |txn: &Transaction, posting: &Posting| match &pivot {
        None => vec![posting.account.0.clone()],
        Some(pivot) => vec![
            pivot.name(txn, posting, &tags_of),
            posting.account.0.clone(),
        ],
    };
    let sight = crate::query::Sight {
        inherited: &tags_of,
        names: &sibling_names,
        type_of: &|name, _| types.account_type(name),
        styles: find_styles.as_ref(),
    };
    // The report's dates, statuses and `--real`, which hledger folds into
    // the query.
    let passes = |txn: &Transaction, posting: &Posting, date: &str| {
        let status = if posting.status == Status::Unmarked {
            txn.status
        } else {
            posting.status
        };
        !(start.is_some_and(|start| date < start) || date >= last.end.as_str())
            && (options.statuses.is_empty() || options.statuses.contains(&status))
            && !(options.real && posting.ptype != PostingType::Regular)
    };
    // The account `posting` counts in, its own when pivoted, and whether
    // the query matches it. A `copy` isn't pivoted, and already holds every
    // tag the query sees on it.
    let named = |txn: &Transaction, posting: &Posting, copy: bool| {
        let tags = if copy { Vec::new() } else { tags_of(posting) };
        match pivot.as_ref().filter(|_| !copy) {
            None => (
                posting.account.0.clone(),
                None,
                options
                    .query
                    .matches_as(txn, posting, &tags, &[&posting.account.0], &sight),
            ),
            Some(pivot) => {
                let pivoted = pivot.name(txn, posting, &tags_of);
                let matched = options.query.matches_as(
                    txn,
                    posting,
                    &tags,
                    &[&pivoted, &posting.account.0],
                    &sight,
                );
                (pivoted, Some(posting.account.0.clone()), matched)
            }
        }
    };
    // `posting` as the report adds it up under `account`, in the column
    // its `date` falls in (the last for a date after the report, as in
    // hledger); `None` when the query's `cur:` and `amt:` terms keep none
    // of it.
    let selection = |txn: &Transaction,
                     posting: &Posting,
                     date: &str,
                     account: String,
                     own: Option<String>|
     -> Result<Option<Selected>, CommandError> {
        let kept = if options.calculation == Calculation::Gain {
            amounts::gain(posting, options)?
        } else {
            amounts::kept(posting, options)?
        };
        let Some(kept) = kept else {
            return Ok(None);
        };
        let (amount, precisions) = if options.calculation == Calculation::Count {
            (amounts::count_one(), Precisions::default())
        } else {
            value_posting(valuer, options, txn, posting, date, kept)?
        };
        let column = columns
            .partition_point(|column| column.start.as_str() <= date)
            .checked_sub(1);
        Ok(Some(Selected {
            account,
            own,
            column,
            amount,
            precisions,
        }))
    };
    let mut selected = Vec::new();
    for (at, txn) in journal.transactions.iter().enumerate() {
        let copies_from = own.map_or(usize::MAX, |own| own[at]);
        let postings = txn
            .postings
            .iter()
            .enumerate()
            .filter(|(_, posting)| !crate::lots::is_assertion_carrier(posting))
            .map(|(k, posting)| (posting, k >= copies_from));
        if options.related {
            let looked: Vec<_> = postings
                .map(|(posting, copy)| {
                    let date = posting_date(txn, posting, options.date2);
                    let (account, own, matched) = named(txn, posting, copy);
                    (
                        posting,
                        date,
                        account,
                        own,
                        matched && passes(txn, posting, date),
                    )
                })
                .collect();
            if !looked.iter().any(|(.., matched)| *matched) {
                continue;
            }
            for (posting, date, account, own, _) in
                looked.into_iter().filter(|(.., matched)| !matched)
            {
                selected.extend(selection(txn, posting, date, account, own)?);
            }
        } else {
            for (posting, copy) in postings {
                let date = posting_date(txn, posting, options.date2);
                if !passes(txn, posting, date) {
                    continue;
                }
                let (account, own, matched) = named(txn, posting, copy);
                if matched {
                    selected.extend(selection(txn, posting, date, account, own)?);
                }
            }
        }
    }
    Ok(selected)
}

/// The date a report places `posting` on: its own, else its transaction's;
/// with `--date2` the secondary dates first.
pub(super) fn posting_date<'a>(txn: &'a Transaction, posting: &'a Posting, date2: bool) -> &'a str {
    let primary = posting.date.as_deref().unwrap_or(&txn.date);
    if date2 {
        posting
            .date2
            .as_deref()
            .or(txn.date2.as_deref())
            .unwrap_or(primary)
    } else {
        primary
    }
}

/// `account` clipped to the report's depth: its first N components, or
/// `...` for a depth of 0.
pub(super) fn clip(account: &str, options: &ReportOptions) -> String {
    match options.depth.depth_for(account) {
        None => account.to_string(),
        Some(0) => "...".to_string(),
        Some(depth) => account.split(':').take(depth).collect::<Vec<_>>().join(":"),
    }
}

/// The declared accounts `--declared -E` adds (none without both flags):
/// those the query's account, `type:` and `tag:` terms accept, and whose
/// type `keep` accepts, clipped to the depth.
pub(super) fn declared_accounts(
    journal: &Journal,
    options: &ReportOptions,
    keep: &dyn Fn(Option<AcctType>) -> bool,
) -> Vec<String> {
    if !(options.declared && options.empty) {
        return Vec::new();
    }
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let types = super::load::account_types(journal);
    journal
        .accounts
        .iter()
        .filter(|declaration| {
            let tags = crate::wire::inherited_account_tags(&declaration.name, &account_tags);
            let ty = types.account_type(&declaration.name.0);
            keep(ty)
                && options
                    .query
                    .matches_account(&declaration.name.0, &tags, ty)
        })
        .map(|declaration| clip(&declaration.name.0, options))
        .collect()
}

/// A report's `--pivot`: its fields, and the commodity styles a `cost` field
/// shows costs in. Built once per report.
pub(super) struct Pivot<'a> {
    fields: &'a [PivotField],
    /// Each commodity's display style; empty unless a field is `cost`.
    styles: BTreeMap<Commodity, AmountStyle>,
}

impl<'a> Pivot<'a> {
    /// `options`' pivot over `journal`, if it has one.
    pub(super) fn of(journal: &Journal, options: &'a ReportOptions) -> Option<Self> {
        let fields = options.pivot.as_deref()?;
        let styles = if fields.contains(&PivotField::Cost) {
            crate::lots::config::canonical_styles(journal)
        } else {
            BTreeMap::new()
        };
        Some(Self { fields, styles })
    }

    /// `posting`'s name (hledger's `pivotAccount`): each field's value, `-`
    /// when empty, joined with `:`. `tags_of` gives a posting's tags beyond
    /// its transaction's.
    pub(super) fn name(
        &self,
        txn: &Transaction,
        posting: &Posting,
        tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
    ) -> String {
        self.fields
            .iter()
            .map(|field| {
                let value = self.value(txn, posting, field, tags_of);
                if value.is_empty() {
                    "-".to_string()
                } else {
                    value
                }
            })
            .collect::<Vec<_>>()
            .join(":")
    }

    /// One field's value for `posting` (hledger's `pivotComponent`), empty
    /// when it has none. `amt`, `comm` and `cost` need a posting with one
    /// amount. A tag's first value is its own, then its account's, then its
    /// transaction's; a `type` tag's value reads as its one-letter code.
    fn value(
        &self,
        txn: &Transaction,
        posting: &Posting,
        field: &PivotField,
        tags_of: &dyn Fn(&Posting) -> Vec<(String, String)>,
    ) -> String {
        let (payee, note) = txn.description.split_once('|').map_or(
            (txn.description.as_str(), txn.description.as_str()),
            |(payee, note)| (payee.trim(), note.trim()),
        );
        let only = match posting.amounts.as_slice() {
            [only] => Some(only),
            _ => None,
        };
        match field {
            PivotField::Status => match txn.status {
                Status::Unmarked => String::new(),
                Status::Pending => "!".to_string(),
                Status::Cleared => "*".to_string(),
            },
            PivotField::Code => txn.code.clone(),
            PivotField::Description => txn.description.clone(),
            PivotField::Payee => payee.to_string(),
            PivotField::Note => note.to_string(),
            PivotField::Account => posting.account.0.clone(),
            PivotField::Commodity => only.map(|a| a.commodity.0.clone()).unwrap_or_default(),
            PivotField::Amount => only.map(|a| a.quantity.plain()).unwrap_or_default(),
            PivotField::Cost => only.and_then(|a| self.cost(a)).unwrap_or_default(),
            PivotField::Tag(name) => tags_of(posting)
                .into_iter()
                .chain(txn.tags.iter().cloned())
                .find(|(tag, _)| tag == name)
                .map(|(_, value)| match AcctType::parse(&value) {
                    Some(kind) if name == "type" => kind.code().to_string(),
                    _ => value,
                })
                .unwrap_or_default(),
        }
    }

    /// `amount`'s cost as hledger shows it (`@ $1,250.5`, `@@ $165`): in
    /// the commodity's style, with the digits and sign it was written with.
    fn cost(&self, amount: &Amount) -> Option<String> {
        let cost = amount.cost.as_deref()?;
        let price = &cost.amount;
        let style = AmountStyle {
            precision: price.quantity.places,
            ..self
                .styles
                .get(&price.commodity)
                .unwrap_or(&price.style)
                .clone()
        };
        let shown = crate::display::format_amount(
            &price.commodity.0,
            price.quantity,
            &style,
            price.quantity.places,
        );
        Some(match cost.kind {
            CostKind::Unit => format!("@ {shown}"),
            CostKind::Total => format!("@@ {shown}"),
        })
    }
}

/// A report row with its total and average.
#[derive(Debug, Clone)]
pub(super) struct Totalled {
    row: Row,
    total: MixedAmount,
    average: MixedAmount,
}

impl Totalled {
    /// Every amount as a percentage of `whole`'s.
    fn percent_of(&mut self, whole: &Self) -> Result<(), CommandError> {
        for (cell, of) in self.row.cells.iter_mut().zip(&whole.row.cells) {
            *cell = amounts::percent(cell, of)?;
        }
        self.total = amounts::percent(&self.total, &whole.total)?;
        self.average = amounts::percent(&self.average, &whole.average)?;
        Ok(())
    }
}

/// The sum of `parts`, each a totals row of a report with `columns`
/// and whether it adds to the sum (else it is taken from it), column by
/// column, totals and averages too: a compound report's net row.
///
/// hledger adds the parts' averages, which it keeps unrounded; the average
/// of the sum's cells is the same number, so that is what this gives,
/// rounded once. With `-%` every part's total and average is exactly
/// `100`, `-100` or `0` (a percentage of itself), and are added as they
/// are.
pub(super) fn net(
    parts: &[(&Totalled, bool)],
    columns: &[DateSpan],
    options: &ReportOptions,
) -> Result<Totalled, CommandError> {
    let mut sum = Totalled {
        row: Row {
            name: String::new(),
            display: String::new(),
            indent: 0,
            cells: vec![MixedAmount::new(); columns.len().max(1)],
        },
        total: MixedAmount::new(),
        average: MixedAmount::new(),
    };
    for (part, adds) in parts {
        let signed = |amount: &MixedAmount| {
            if *adds {
                Ok(amount.clone())
            } else {
                amounts::negate(amount)
            }
        };
        for (cell, part_cell) in sum.row.cells.iter_mut().zip(&part.row.cells) {
            amounts::add(cell, &signed(part_cell)?)?;
        }
        amounts::add(&mut sum.total, &signed(&part.total)?)?;
        amounts::add(&mut sum.average, &signed(&part.average)?)?;
    }
    if !options.percent {
        sum.average = amounts::divide(&amounts::sum(&sum.row.cells)?, sum.row.cells.len())?;
    }
    Ok(sum)
}

/// The tree's rows, each with its total and average.
fn report_rows(
    root: &Node,
    shape: &Shape<'_>,
    options: &ReportOptions,
) -> Result<Vec<Totalled>, CommandError> {
    root.rows(shape)
        .into_iter()
        .map(|row| totalled(row, options))
        .collect()
}

/// `row` with its total (the sum of its cells, or with `-H` or
/// `--cumulative` the last one) and average (the sum over the columns).
fn totalled(row: Row, options: &ReportOptions) -> Result<Totalled, CommandError> {
    let sum = amounts::sum(&row.cells)?;
    let average = amounts::divide(&sum, row.cells.len())?;
    let total = match options.accumulation {
        Accumulation::Change => sum,
        Accumulation::Cumulative | Accumulation::Historical => {
            row.cells.last().cloned().unwrap_or_default()
        }
    };
    Ok(Totalled {
        row,
        total,
        average,
    })
}

/// The report in hledger's JSON shape for `options`: with an interval, one
/// date span per column (a span with no days has one, with no dates).
fn answer(
    options: &ReportOptions,
    columns: &[DateSpan],
    rows: &[Totalled],
    totals: &Totalled,
    styles: &Styles,
) -> Answer {
    if options.interval.is_none() {
        return Answer::Balance(json::BalanceReport {
            rows: rows
                .iter()
                .map(|row| json::BalanceRow {
                    name: row.row.name.clone(),
                    display_name: row.row.display.clone(),
                    indent: u32::try_from(row.row.indent).unwrap_or(u32::MAX),
                    amounts: styles.json(&row.total),
                })
                .collect(),
            total: styles.json(&totals.total),
        });
    }
    Answer::PeriodicBalance(periodic_report(columns, rows, totals, styles))
}

/// Rows and totals as hledger's periodic report.
pub(super) fn periodic_report(
    columns: &[DateSpan],
    rows: &[Totalled],
    totals: &Totalled,
    styles: &Styles,
) -> json::PeriodicReport {
    json::PeriodicReport {
        dates: dates(columns),
        rows: rows
            .iter()
            .map(|row| periodic_row(row, Some(row.row.name.clone()), styles))
            .collect(),
        totals: periodic_row(totals, None, styles),
    }
}

/// The report's date spans, one per column (a span with no days has one,
/// with no dates).
pub(super) fn dates(columns: &[DateSpan]) -> Vec<json::Span> {
    if columns.is_empty() {
        return vec![json::Span::default()];
    }
    columns
        .iter()
        .map(|column| json::Span {
            start: Some(column.start.clone()),
            end: Some(column.end.clone()),
        })
        .collect()
}

/// One row of hledger's periodic report.
pub(super) fn periodic_row(
    row: &Totalled,
    name: Option<String>,
    styles: &Styles,
) -> json::PeriodicRow {
    json::PeriodicRow {
        name,
        amounts: row.row.cells.iter().map(|cell| styles.json(cell)).collect(),
        total: styles.json(&row.total),
        average: styles.json_average(&row.average),
    }
}

#[cfg(test)]
mod tests;
