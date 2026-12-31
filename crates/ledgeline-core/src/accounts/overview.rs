//! What the accounts editor shows about each account before it is opened: its
//! effective type and where that comes from, how much it is used, one figure
//! with a 12-month sparkline, and the evidence the editor's suggestions and
//! tracker inference read.
//!
//! Pure: one pass over the journal's postings, nothing read from disk. "Today"
//! is the caller's, so the client's calendar decides "this year" and "this
//! month", never the server's.

use super::closed::{declared_closed, effective_closed};
use crate::decimal::Dec;
use crate::display::{MAX_DISPLAY_DECIMALS, format_amount};
use crate::holdings::Currencies;
use crate::journal_meta::report_styles;
use crate::model::{AmountStyle, Journal, Posting, PostingType, Transaction};
use crate::projections::is_generated;
use crate::reconcile::checkpoint::is_checkpoint;
use crate::reports::account_types::{infer_account_type, listed_account_type};
use crate::reports::aggregate::slot_mut;
use crate::reports::periods::add_months;
use crate::reports::{
    AccountType, AccountTypes, NameHint, account_decls, declared_types, name_hint,
};
use crate::suggest::is_app_tag;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// How many of an account's latest postings its recent tags are counted over.
const RECENT_POSTINGS: usize = 50;
/// The most recent tags reported per account.
const MAX_RECENT_TAGS: usize = 12;
/// Months in the sparkline, ending with today's.
const SPARK_MONTHS: i64 = 12;

/// Tags that are bookkeeping, not something a person tags entries with.
const HIDDEN_TAGS: &[&str] = &[
    "generated-transaction",
    "_generated-transaction",
    "generated-posting",
    "_generated-posting",
    "modified",
    "_modified",
    "match",
    "type",
    "date",
    "date2",
];

/// Where an account's effective type comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeSource {
    /// Its own `type:` tag.
    Own,
    /// The nearest declared ancestor's `type:` tag.
    Inherited,
    /// Guessed from the name (hledger's convention).
    Name,
    /// Its declared subaccounts all agree on one (a parent with no postings
    /// of its own).
    Children,
    /// No type at all.
    None,
}

impl TypeSource {
    /// The wire spelling.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Inherited => "inherited",
            Self::Name => "name",
            Self::Children => "children",
            Self::None => "none",
        }
    }
}

/// One figure, already formatted, and short however many commodities the
/// account holds ([`render`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    /// `Balance`, `This year` or `This month`.
    pub label: &'static str,
    pub value: String,
}

/// How the sparkline is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SparkKind {
    /// A running balance: asset, liability and equity accounts.
    Line,
    /// A monthly total: everything else.
    Bar,
}

impl SparkKind {
    /// The wire spelling.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Bar => "bar",
        }
    }
}

/// One account, as the accounts editor's table and summary show it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountOverview {
    pub name: String,
    /// The effective type's single-letter code (`A L E R X C V G`).
    pub type_code: Option<&'static str>,
    pub type_source: TypeSource,
    /// The declaring ancestor, for [`TypeSource::Inherited`].
    pub type_from: Option<String>,
    /// Postings the files write to exactly this account (time files included,
    /// forecast transactions and `=` rule postings not).
    pub postings: usize,
    pub first: Option<String>,
    pub last: Option<String>,
    /// The account's figure, subaccounts included; `None` with no postings in
    /// the subtree (or, untyped, unless every posting is virtual).
    pub figure: Option<Figure>,
    /// 12 monthly values ending with today's month, when the subtree posts in
    /// one commodity.
    pub spark: Option<Vec<f64>>,
    pub spark_kind: SparkKind,
    /// Every posting is an unbalanced virtual `(account)` one.
    pub virtual_only: bool,
    /// Every posting is exactly 1.
    pub all_ones: bool,
    /// A posting has a balance assertion or assignment.
    pub assertions: bool,
    /// A posting came from a timedot or timeclock file.
    pub time_source: bool,
    /// Distinct commodities posted, in first-seen order.
    pub commodities: Vec<String>,
    /// A posting, or its transaction, carries `invoice:`.
    pub invoice_tagged: bool,
    /// A posting, or its transaction, carries `bill:`.
    pub bill_tagged: bool,
    /// Two or more postings, summing to zero in every commodity.
    pub net_zero: bool,
    /// The effective `closed:` date.
    pub closed: Option<String>,
    /// Tag names on the latest postings, with how many of them carry each.
    pub recent_tags: Vec<(String, usize)>,
    /// The first `~` rule posting to exactly this account, as one line.
    pub goal: Option<String>,
    /// The type the name points to in another language ([`name_hint`]),
    /// whatever the journal declares: the editor weighs it.
    pub name_hint: Option<NameHint>,
}

/// Per exact account, gathered in one pass.
#[derive(Default)]
struct Usage<'j> {
    postings: usize,
    first: Option<&'j str>,
    last: Option<&'j str>,
    virtual_only: bool,
    all_ones: bool,
    assertions: bool,
    time_source: bool,
    commodities: Vec<&'j str>,
    invoice: bool,
    bill: bool,
    /// All-time sum per commodity.
    total: BTreeMap<&'j str, Dec>,
    /// `(date, sum)` per posting amount, for the windowed figures.
    dated: Vec<(&'j str, &'j str, Dec)>,
    /// `(date, tag names)` per posting, for the recent tags.
    tags: Vec<(&'j str, BTreeSet<&'j str>)>,
}

pub(crate) fn single_letter(ty: AccountType) -> &'static str {
    match ty {
        AccountType::Asset => "A",
        AccountType::Liability => "L",
        AccountType::Equity => "E",
        AccountType::Revenue => "R",
        AccountType::Expense => "X",
        AccountType::Cash => "C",
        AccountType::Conversion => "V",
        AccountType::Gain => "G",
    }
}

fn is_balance_sheet(ty: AccountType) -> bool {
    matches!(
        ty,
        AccountType::Asset
            | AccountType::Liability
            | AccountType::Equity
            | AccountType::Cash
            | AccountType::Conversion
    )
}

fn is_revenue(ty: AccountType) -> bool {
    matches!(ty, AccountType::Revenue | AccountType::Gain)
}

fn add(into: &mut Dec, by: Dec) {
    // An overflow keeps the old sum: a figure on screen, never a record.
    if let Ok(sum) = into.add(by) {
        *into = sum;
    }
}

/// Every account the journal knows (posted to, time files included, declared,
/// and implied ancestors), sorted by name, as of `today` (`YYYY-MM-DD`).
#[must_use]
pub fn overview(journal: &Journal, today: &str) -> Vec<AccountOverview> {
    let declared = declared_types(&account_decls(journal));
    let closed = declared_closed(&journal.accounts);
    let mut styles: BTreeMap<String, AmountStyle> = report_styles(journal)
        .into_iter()
        .map(|(commodity, style)| (commodity.0, style))
        .collect();

    let mut usage: BTreeMap<&str, Usage<'_>> = BTreeMap::new();
    let txns = journal
        .transactions
        .iter()
        .filter(|txn| !is_generated(txn))
        .map(|txn| (txn, false))
        .chain(journal.time_transactions.iter().map(|txn| (txn, true)));
    for (txn, from_time) in txns {
        for posting in txn.postings.iter().filter(|p| p.generated.is_none()) {
            let entry = usage
                .entry(posting.account.0.as_str())
                .or_insert_with(|| Usage {
                    virtual_only: true,
                    all_ones: true,
                    ..Usage::default()
                });
            record(entry, txn, posting, from_time);
            for amount in &posting.amounts {
                slot_mut(&mut styles, &amount.commodity.0, || amount.style.clone());
            }
        }
    }

    let mut names: BTreeSet<String> = crate::wire::journal_to_accountnames(journal)
        .into_iter()
        .collect();
    for name in usage.keys() {
        let mut cut = name.len();
        loop {
            names.insert(name[..cut].to_string());
            match name[..cut].rfind(':') {
                Some(at) => cut = at,
                None => break,
            }
        }
    }

    let types = AccountTypes::from_declared(declared.clone());
    let currencies =
        Currencies::from_journal(&journal.transactions, |account| types.resolve(account))
            .with_currency_tags(&journal.commodity_tags);
    let ranks = Ranks {
        currencies: &currencies,
        uses: usage.values().flat_map(|u| &u.dated).fold(
            HashMap::new(),
            |mut uses, (_, commodity, _)| {
                *uses.entry(*commodity).or_default() += 1;
                uses
            },
        ),
    };

    let month = &today[..7.min(today.len())];
    let first_month = add_months(&format!("{month}-01"), -(SPARK_MONTHS - 1));
    let months: Vec<String> = (0..SPARK_MONTHS)
        .map(|k| add_months(&first_month, k)[..7].to_string())
        .collect();
    let year_start = format!("{}-01-01", &today[..4.min(today.len())]);

    names
        .into_iter()
        .map(|name| {
            let own = usage.get(name.as_str());
            let (ty, type_source, type_from) = effective_type(&name, own.is_some(), &declared);
            let subtree: Vec<&Usage<'_>> = usage
                .range::<str, _>((
                    std::ops::Bound::Included(name.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .take_while(|(account, _)| account.starts_with(name.as_str()))
                .filter(|(account, _)| crate::accounts::rename::under(account, &name))
                .map(|(_, u)| u)
                .collect();
            let virtual_only = own.is_some_and(|u| u.postings > 0 && u.virtual_only);
            let (figure, spark) = figures(
                ty,
                virtual_only,
                &subtree,
                &styles,
                &ranks,
                (today, &year_start, month, &months),
            );
            AccountOverview {
                type_code: ty.map(single_letter),
                type_source,
                type_from,
                postings: own.map_or(0, |u| u.postings),
                first: own.and_then(|u| u.first).map(str::to_string),
                last: own.and_then(|u| u.last).map(str::to_string),
                figure,
                spark,
                spark_kind: if ty.is_some_and(is_balance_sheet) {
                    SparkKind::Line
                } else {
                    SparkKind::Bar
                },
                virtual_only,
                all_ones: own.is_some_and(|u| u.postings > 0 && u.all_ones),
                assertions: own.is_some_and(|u| u.assertions),
                time_source: own.is_some_and(|u| u.time_source),
                commodities: own.map_or_else(Vec::new, |u| {
                    u.commodities.iter().map(|c| (*c).to_string()).collect()
                }),
                invoice_tagged: own.is_some_and(|u| u.invoice),
                bill_tagged: own.is_some_and(|u| u.bill),
                net_zero: own
                    .is_some_and(|u| u.postings >= 2 && u.total.values().all(Dec::is_zero)),
                closed: effective_closed(&closed, &name).map(str::to_string),
                recent_tags: own.map_or_else(Vec::new, recent_tags),
                goal: goal(journal, &name),
                name_hint: name_hint(&name),
                name,
            }
        })
        .collect()
}

/// The effective type, its source, and the declaring ancestor when inherited:
/// [`listed_account_type`]'s answer, so an account with postings of its own is
/// typed as the statements type them, and only a parent nothing posts to takes
/// the type its declared subaccounts agree on.
fn effective_type(
    name: &str,
    has_postings: bool,
    declared: &BTreeMap<String, AccountType>,
) -> (Option<AccountType>, TypeSource, Option<String>) {
    if let Some(ty) = declared.get(name) {
        return (Some(*ty), TypeSource::Own, None);
    }
    let mut ancestor = name;
    while let Some(cut) = ancestor.rfind(':') {
        ancestor = &ancestor[..cut];
        if let Some(ty) = declared.get(ancestor) {
            return (Some(*ty), TypeSource::Inherited, Some(ancestor.to_string()));
        }
    }
    if let Some(ty) = infer_account_type(name) {
        return (Some(ty), TypeSource::Name, None);
    }
    match listed_account_type(name, has_postings, declared) {
        Some(ty) => (Some(ty), TypeSource::Children, None),
        None => (None, TypeSource::None, None),
    }
}

/// Fold one posting into its account's usage.
fn record<'j>(entry: &mut Usage<'j>, txn: &'j Transaction, posting: &'j Posting, from_time: bool) {
    let date = posting.date.as_deref().unwrap_or(txn.date.as_str());
    entry.postings += 1;
    if entry.first.is_none_or(|first| date < first) {
        entry.first = Some(date);
    }
    if entry.last.is_none_or(|last| date > last) {
        entry.last = Some(date);
    }
    entry.virtual_only &= posting.ptype == PostingType::Virtual;
    let one = Dec::new(1, 0);
    entry.all_ones &= posting.amounts.len() == 1 && posting.amounts[0].quantity == one;
    entry.assertions |= posting.balance_assertion.is_some();
    entry.time_source |= from_time;
    let has_tag = |wanted: &str| {
        posting
            .tags
            .iter()
            .chain(txn.tags.iter())
            .any(|(name, _)| name == wanted)
    };
    entry.invoice |= has_tag("invoice");
    entry.bill |= has_tag("bill");
    for amount in &posting.amounts {
        let commodity = amount.commodity.0.as_str();
        if !entry.commodities.contains(&commodity) {
            entry.commodities.push(commodity);
        }
        add(
            entry.total.entry(commodity).or_insert_with(Dec::zero),
            amount.quantity,
        );
        entry.dated.push((date, commodity, amount.quantity));
    }
    // What closes a statement says so in tags, and nobody writes those by hand.
    if is_checkpoint(txn) {
        return;
    }
    let names: BTreeSet<&str> = posting
        .tags
        .iter()
        .chain(txn.tags.iter())
        .map(|(name, _)| name.as_str())
        .filter(|name| !name.starts_with('_'))
        .filter(|name| !HIDDEN_TAGS.contains(name) && !is_app_tag(name))
        .collect();
    entry.tags.push((date, names));
}

/// The figure and sparkline for an account whose subtree's usage is `subtree`.
fn figures(
    ty: Option<AccountType>,
    virtual_only: bool,
    subtree: &[&Usage<'_>],
    styles: &BTreeMap<String, AmountStyle>,
    ranks: &Ranks<'_>,
    (today, year_start, month, months): (&str, &str, &str, &[String]),
) -> (Option<Figure>, Option<Vec<f64>>) {
    if subtree.iter().all(|u| u.postings == 0) {
        return (None, None);
    }
    let dated = || subtree.iter().flat_map(|u| u.dated.iter());
    let sum_where = |keep: &dyn Fn(&str) -> bool| {
        let mut sums: Vec<(&str, Dec)> = Vec::new();
        for (date, commodity, quantity) in dated() {
            if !keep(date) {
                continue;
            }
            match sums.iter_mut().find(|(c, _)| c == commodity) {
                Some((_, sum)) => add(sum, *quantity),
                None => sums.push((commodity, *quantity)),
            }
        }
        sums
    };
    let (label, sums) = match ty {
        Some(ty) if is_balance_sheet(ty) => ("Balance", sum_where(&|date| date <= today)),
        Some(_) => (
            "This year",
            sum_where(&|date| date >= year_start && date <= today),
        ),
        None if virtual_only => (
            "This month",
            sum_where(&|date| date.starts_with(month) && date <= today),
        ),
        None => return (None, None),
    };
    let figure = Figure {
        label,
        value: render(sums, styles, ranks),
    };

    let commodities: BTreeSet<&str> = dated().map(|(_, commodity, _)| *commodity).collect();
    let spark = (commodities.len() == 1).then(|| {
        let negate = ty.is_some_and(is_revenue);
        let running = ty.is_some_and(is_balance_sheet);
        // One pass: each posting into its month's bucket, or (for a running
        // balance) into the opening sum before the window.
        let mut opening = Dec::zero();
        let mut buckets = vec![Dec::zero(); months.len()];
        for (date, _, quantity) in dated() {
            if *date > today {
                continue;
            }
            let month = &date[..7.min(date.len())];
            match months.binary_search_by(|m| m.as_str().cmp(month)) {
                Ok(at) => add(&mut buckets[at], *quantity),
                Err(0) if running => add(&mut opening, *quantity),
                Err(_) => {}
            }
        }
        let monthly: Vec<f64> = if running {
            buckets
                .iter()
                .scan(opening, |total, delta| {
                    add(total, *delta);
                    Some(total.floating_point())
                })
                .collect()
        } else {
            buckets.iter().map(Dec::floating_point).collect()
        };
        if negate {
            // From zero, so an empty month is 0 and not -0.
            monthly.into_iter().map(|value| 0.0 - value).collect()
        } else {
            monthly
        }
    });
    (Some(figure), spark)
}

/// What decides which commodity a figure leads with.
struct Ranks<'a> {
    currencies: &'a Currencies,
    /// How many amounts the journal writes in each commodity.
    uses: HashMap<&'a str, usize>,
}

/// `sums` in the journal's styles: money first, the most used first, then how
/// many more commodities there are (`$1,200.00 and 60 more`). A second one is
/// spelled out, being no longer. `0` when empty.
fn render(
    mut sums: Vec<(&str, Dec)>,
    styles: &BTreeMap<String, AmountStyle>,
    ranks: &Ranks<'_>,
) -> String {
    if sums.iter().any(|(_, sum)| !sum.is_zero()) {
        sums.retain(|(_, sum)| !sum.is_zero());
    }
    sums.sort_by_key(|&(commodity, _)| {
        let uses = ranks.uses.get(commodity).copied().unwrap_or(0);
        (
            !ranks.currencies.is_currency(commodity),
            Reverse(uses),
            commodity,
        )
    });
    let one = |(commodity, quantity): &(&str, Dec)| match styles.get(*commodity) {
        Some(style) => format_amount(commodity, *quantity, style, MAX_DISPLAY_DECIMALS),
        None => format!("{commodity}{}", quantity.normalized().floating_point()),
    };
    match sums.as_slice() {
        [] => "0".to_string(),
        [only] => one(only),
        [first, second] => format!("{}, {}", one(first), one(second)),
        [first, rest @ ..] => format!("{} and {} more", one(first), rest.len()),
    }
}

/// Tag names on the latest [`RECENT_POSTINGS`] postings, most common first.
fn recent_tags(usage: &Usage<'_>) -> Vec<(String, usize)> {
    let mut by_date: Vec<&(&str, BTreeSet<&str>)> = usage.tags.iter().collect();
    // Stable: postings on one date keep file order, the later ones last.
    by_date.sort_by(|a, b| a.0.cmp(b.0));
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, names) in by_date.iter().rev().take(RECENT_POSTINGS) {
        for name in names {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(name, count)| (name.to_string(), count))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(MAX_RECENT_TAGS);
    ranked
}

/// The first `~` rule posting to exactly `name`, as one line:
/// `~ weekly  (fitness:run)  20 mi`.
fn goal(journal: &Journal, name: &str) -> Option<String> {
    journal.periodic_transactions.iter().find_map(|rule| {
        let posting = rule.postings.iter().find(|p| p.account.0 == name)?;
        let account = match posting.ptype {
            PostingType::Virtual => format!("({name})"),
            PostingType::BalancedVirtual => format!("[{name}]"),
            PostingType::Regular => name.to_string(),
        };
        let amounts: Vec<String> = posting
            .amounts
            .iter()
            .map(crate::edit::render_amount)
            .collect();
        Some(if amounts.is_empty() {
            format!("~ {}  {account}", rule.period.raw)
        } else {
            format!("~ {}  {account}  {}", rule.period.raw, amounts.join(", "))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    const BOOK: &str = "\
account assets  ; type: A
account assets:receivable  ; type: A, closed: 2026-11-30
account fitness:run  ; track: sum
commodity $1,000.00

~ weekly
    (fitness:run)  20 mi

2026-01-05 consulting  ; invoice: 7
    assets:receivable:alder  $100.00
    income:consulting

2026-02-05 paid
    assets:bank:checking  $100.00
    assets:receivable:alder  ; shoes: blue

2026-12-01 run  ; route: river
    (fitness:run)  3.1 mi

2026-12-03 run
    (fitness:run)  2 mi  ; shoes: red

2026-12-04 meditate
    (habits:meditate)  1

2026-12-05 meditate
    (habits:meditate)  1
";

    fn by_name<'a>(all: &'a [AccountOverview], name: &str) -> &'a AccountOverview {
        all.iter().find(|a| a.name == name).expect(name)
    }

    #[test]
    fn types_come_with_their_source() {
        let journal = parse_journal(BOOK, "t").expect("parses");
        let all = overview(&journal, "2026-12-07");
        let alder = by_name(&all, "assets:receivable:alder");
        assert_eq!(alder.type_code, Some("A"));
        assert_eq!(alder.type_source, TypeSource::Inherited);
        assert_eq!(alder.type_from.as_deref(), Some("assets:receivable"));
        assert_eq!(by_name(&all, "assets").type_source, TypeSource::Own);
        assert_eq!(
            by_name(&all, "income:consulting").type_source,
            TypeSource::Name
        );
        assert_eq!(by_name(&all, "fitness:run").type_source, TypeSource::None);
        // Implied ancestors are listed too.
        assert!(all.iter().any(|a| a.name == "habits"));
    }

    #[test]
    fn what_a_statement_is_recorded_with_is_not_a_recent_tag() {
        let journal = parse_journal(
            "2026-01-02 Pay  ; trip: rome\n    assets:bank  $5  ; outstanding:2026-01-31\n    equity\n\n\
             2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:0.00, from-import:\n    \
             assets:bank  $0 = $5\n",
            "t",
        )
        .expect("parses");
        let all = overview(&journal, "2026-02-01");
        let recent = &by_name(&all, "assets:bank").recent_tags;
        assert_eq!(*recent, [("trip".to_string(), 1)]);
    }

    #[test]
    fn usage_figures_and_evidence() {
        let journal = parse_journal(BOOK, "t").expect("parses");
        let all = overview(&journal, "2026-12-07");

        let alder = by_name(&all, "assets:receivable:alder");
        assert_eq!(alder.postings, 2);
        assert_eq!(alder.first.as_deref(), Some("2026-01-05"));
        assert_eq!(alder.last.as_deref(), Some("2026-02-05"));
        assert!(alder.invoice_tagged && !alder.bill_tagged);
        assert!(alder.net_zero);
        assert_eq!(alder.closed.as_deref(), Some("2026-11-30"));
        assert_eq!(
            alder.figure,
            Some(Figure {
                label: "Balance",
                value: "$0.00".to_string()
            })
        );
        assert_eq!(alder.spark_kind, SparkKind::Line);

        let receivable = by_name(&all, "assets:receivable");
        assert_eq!(receivable.postings, 0);
        assert!(receivable.figure.is_some(), "the subtree's balance");

        let income = by_name(&all, "income:consulting");
        assert_eq!(income.figure.as_ref().map(|f| f.label), Some("This year"));
        let spark = income.spark.as_ref().expect("one commodity");
        assert_eq!(spark.len(), 12);
        assert_eq!(
            spark[0], 100.0,
            "January (the first of twelve), as a positive bar"
        );

        let run = by_name(&all, "fitness:run");
        assert!(run.virtual_only && !run.all_ones);
        assert_eq!(run.commodities, vec!["mi".to_string()]);
        assert_eq!(run.figure.as_ref().map(|f| f.label), Some("This month"));
        assert_eq!(run.goal.as_deref(), Some("~ weekly  (fitness:run)  20 mi"));
        assert_eq!(
            run.recent_tags,
            vec![("route".to_string(), 1), ("shoes".to_string(), 1)]
        );

        let meditate = by_name(&all, "habits:meditate");
        assert!(meditate.virtual_only && meditate.all_ones);
        assert_eq!(meditate.type_code, None);
    }

    #[test]
    fn a_figure_is_one_line_however_much_an_account_holds() {
        let journal = parse_journal(
            "2026-01-02 buy\n    assets:broker  3 AAA @ $10\n    assets:bank:usd\n\n\
             2026-01-03 buy\n    assets:broker  4 BBB @ $10\n    assets:bank:usd\n\n\
             2026-01-04 trip\n    assets:bank:eur  €40\n    assets:bank:usd  $-44\n\n\
             2026-01-05 swap\n    assets:broker  1 CCC @ $10\n    assets:bank:usd\n\n\
             2026-01-06 swap\n    assets:broker  -1 CCC @ $10\n    assets:bank:usd\n",
            "t",
        )
        .expect("parses");
        let all = overview(&journal, "2026-12-07");
        let figure = |name: &str| by_name(&all, name).figure.clone().expect(name).value;
        assert_eq!(figure("assets"), "$-114 and 3 more", "money first");
        assert_eq!(figure("assets:bank"), "$-114, €40");
        assert_eq!(
            figure("assets:broker"),
            "3 AAA, 4 BBB",
            "nothing left of CCC"
        );
        assert_eq!(figure("assets:bank:eur"), "€40");
    }

    #[test]
    fn a_statement_s_own_tags_are_not_the_account_s() {
        let journal = parse_journal(
            "2026-01-05 A  ; trip:paris\n    assets:bank  $-1  ; outstanding:2026-01-31\n    \
             expenses:food\n\n\
             2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:0, \
             only-tagged:, from-import:\n    assets:bank  $0 = $-1\n",
            "t",
        )
        .expect("parses");
        let all = overview(&journal, "2026-02-07");
        let bank = by_name(&all, "assets:bank");
        assert_eq!(bank.recent_tags, vec![("trip".to_string(), 1)]);
    }

    #[test]
    fn a_month_of_refunds_is_a_negative_income_bar() {
        let journal = parse_journal(
            "2026-01-05 sale\n    assets:bank  $100\n    income:sales\n\n\
             2026-02-05 refund\n    assets:bank  $-30\n    income:sales\n",
            "t",
        )
        .expect("parses");
        let all = overview(&journal, "2026-12-07");
        let income = by_name(&all, "income:sales");
        let spark = income.spark.as_ref().expect("one commodity");
        assert_eq!(spark[..3], [100.0, -30.0, 0.0]);
        assert!(spark[2].is_sign_positive(), "no -0 for an empty month");
    }
}
