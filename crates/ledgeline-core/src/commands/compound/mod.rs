//! hledger's compound statements, `balancesheet` (`bs`),
//! `balancesheetequity` (`bse`), `incomestatement` (`is`) and `cashflow`
//! (`cf`), as hledger 2.0.99 computes them (its `compoundBalanceReport`):
//! one balance report per section, each over the postings to the section's
//! account type, stacked, with a net row.
//!
//! What they do, checked on hledger 2.0.99, 2026-12-20:
//!
//! - **Sections**, in this order, each the postings whose account is of the
//!   section's type or a subtype of it (Cash is an Asset, Gain a Revenue,
//!   Conversion an Equity), as `type:` reads types
//!   ([`super::load::account_types`]). Under `--pivot` a posting counts when
//!   its pivoted name is of that type, or its own account is.
//!
//!   | Command | Sections |
//!   | --- | --- |
//!   | `bs` | Assets, Liabilities |
//!   | `bse` | Assets, Liabilities, Equity |
//!   | `is` | Revenues, Expenses |
//!   | `cf` | Cash flows (Cash accounts only) |
//!
//! - **Each section is a balance report** ([`super::balance`]) with the
//!   report's options: its columns, depth, list (the default) or tree,
//!   `-E`, `--drop`, `--declared` (the declared accounts of the section's
//!   type), `-S`, and `-%` of the section's own column totals.
//! - **Signs:** liabilities, equity and revenues are negated, so every
//!   section shows its usual balances as positive; `-S` sorts what is shown,
//!   largest first. A `--count` is never negated.
//! - **The net row** adds the sections' totals rows, taking those of
//!   liabilities, equity and expenses away (with `--count`, adding all).
//! - **Accumulation:** `bs` and `bse` show balances (`-H`) by default, `is`
//!   and `cf` changes.
//! - **Retained earnings:** `bse` (adding amounts, not counting postings)
//!   copies each revenue and expense posting into `equity:retained
//!   earnings`, as if they had been closed to equity, so the sheet balances.
//!   A copy keeps its posting's date, status, amounts and tags (those it
//!   inherits from its account too), and the query sees it as a posting to
//!   `equity:retained earnings`.
//! - **Unrealised gains:** `bse` valued at anything but posting dates
//!   (adding amounts) gives each posting with a cost a copy in the
//!   unrealised gain account, of its cost basis less its amount
//!   ([`add_unrealised_gains`]). Valued with the rest, the copies offset what
//!   valuation adds, so the sheet still balances.
//! - **The title** ([`title`]) names the interval and the dates, and the
//!   accumulation when a flag chose it.
//! - `-T`, `-A`, `-N` and `--summary-only` only change hledger's text
//!   output, so they change nothing here. hledger refuses `--invert`, `-r`,
//!   `--transpose` and `--budget` for these commands.

use std::collections::HashMap;

use crate::hledger::json;
use crate::lots::config::{AcctType, Config};
use crate::model::{AccountName, Amount, Commodity, Journal, Posting};
use crate::report_options::{
    Accumulation, Calculation, Command, CostMode, DateSpan, JournalDates, PivotField,
    ReportInterval, ReportOptions, ValuationDate,
};
use crate::reports::periods::{Interval, add_days, bucket_key, days_between, parts, weekday_of};

use super::balance::{self, Styles};
use super::{Answer, CommandError};

/// Where `bse` closes revenues and expenses to (hledger's
/// `defaultRetainedEarningsAccount`, not configurable).
const RETAINED_EARNINGS: &str = "equity:retained earnings";

/// Where a valued `bse` shows unrealised gains when no account has the
/// `U` (UnrealisedGain) type (hledger's `defaultUnrealisedGainAccount`).
const UNREALISED_GAIN: &str = "equity:unrealised gain";

/// The account types a section takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Asset,
    Liability,
    Equity,
    Revenue,
    Expense,
    Cash,
}

impl Kind {
    /// Whether an account of type `ty` belongs in the section: the type or
    /// a subtype of it (hledger's `isAccountSubtypeOf`).
    fn admits(self, ty: AcctType) -> bool {
        match self {
            Self::Asset => ty.is_asset(),
            Self::Liability => ty.is_liability(),
            Self::Equity => ty.is_equity(),
            Self::Revenue => matches!(ty, AcctType::Revenue | AcctType::Gain),
            Self::Expense => ty == AcctType::Expense,
            Self::Cash => ty == AcctType::Cash,
        }
    }
}

/// One section of a compound report (hledger's `CBCSubreportSpec`).
#[derive(Debug, Clone, Copy)]
struct Section {
    title: &'static str,
    kind: Kind,
    /// Its accounts' balances are usually negative, so it shows them
    /// negated.
    negated: bool,
    /// Its total adds to the net row; else it is taken away.
    adds: bool,
}

const ASSETS: Section = Section {
    title: "Assets",
    kind: Kind::Asset,
    negated: false,
    adds: true,
};

const LIABILITIES: Section = Section {
    title: "Liabilities",
    kind: Kind::Liability,
    negated: true,
    adds: false,
};

const EQUITY: Section = Section {
    title: "Equity",
    kind: Kind::Equity,
    negated: true,
    adds: false,
};

const REVENUES: Section = Section {
    title: "Revenues",
    kind: Kind::Revenue,
    negated: true,
    adds: true,
};

const EXPENSES: Section = Section {
    title: "Expenses",
    kind: Kind::Expense,
    negated: false,
    adds: false,
};

const CASH_FLOWS: Section = Section {
    title: "Cash flows",
    kind: Kind::Cash,
    negated: false,
    adds: true,
};

/// A compound command's sections and the name its title uses.
fn statement(command: Command) -> Result<(&'static [Section], &'static str), CommandError> {
    Ok(match command {
        Command::BalanceSheet => (&[ASSETS, LIABILITIES], "Balance Sheet"),
        Command::BalanceSheetEquity => {
            (&[ASSETS, LIABILITIES, EQUITY], "Balance Sheet With Equity")
        }
        Command::IncomeStatement => (&[REVENUES, EXPENSES], "Income Statement"),
        Command::Cashflow => (&[CASH_FLOWS], "Cashflow Statement"),
        other => return Err(super::unsupported_command(other)),
    })
}

/// `hledger balancesheet`, `balancesheetequity`, `incomestatement` or
/// `cashflow` (as `options` names) over `files` (one per `-f`, in order).
///
/// # Errors
/// [`CommandError::Unsupported`] for an option this engine doesn't compute
/// for these commands yet (see [`refuse_options`]); [`CommandError::Invalid`]
/// where hledger refuses too (a flag these commands don't take, `-%` over
/// several commodities); otherwise what [`super::load`] refuses.
pub fn compound(files: &[&Journal], options: &ReportOptions) -> Result<Answer, CommandError> {
    refuse_options(options)?;
    let (sections, name) = statement(options.command)?;
    let mut journal = super::load(files, options)?;
    let span = options.span(&JournalDates::of_journal(
        &journal,
        options.date2,
        &options.today,
    ))?;
    let columns = span.columns();
    let styles = Styles::of_report(&journal, options);
    let types = super::load::account_types(&journal);
    if sections.iter().any(|s| s.kind == Kind::Equity) && options.calculation == Calculation::Sum {
        add_retained_earnings(&mut journal, &types, options)?;
        if options
            .valuation
            .as_ref()
            .is_some_and(|valuation| valuation.date != ValuationDate::Then)
        {
            add_unrealised_gains(&mut journal, &types, sections, options)?;
        }
    }
    let valuer = balance::valuer(&journal, options, columns);
    let selected = balance::select(&journal, options, columns, valuer.as_ref())?;
    let mut type_of = TypeCache::new(&types);
    let kinds: Vec<(Option<AcctType>, Option<AcctType>)> = selected
        .iter()
        .map(|posting| {
            (
                type_of.get(&posting.account),
                posting.own.as_deref().and_then(|own| type_of.get(own)),
            )
        })
        .collect();
    let counting = options.calculation == Calculation::Count;
    let mut reports = Vec::with_capacity(sections.len());
    for section in sections {
        let admits = |ty: Option<AcctType>| ty.is_some_and(|ty| section.kind.admits(ty));
        let members = selected
            .iter()
            .zip(&kinds)
            .filter(|(_, (ty, own))| admits(*ty) || admits(*own))
            .map(|(posting, _)| posting);
        let declared = balance::declared_accounts(&journal, options, &admits);
        let negate = section.negated && !counting;
        let (rows, totals) = balance::report(
            &journal,
            options,
            columns,
            members,
            &declared,
            negate,
            valuer.as_ref(),
        )?;
        reports.push((section, rows, totals));
    }
    let parts: Vec<_> = reports
        .iter()
        .map(|(section, _, totals)| (totals, section.adds || counting))
        .collect();
    let net = balance::net(&parts, columns, options)?;
    Ok(Answer::Compound(json::CompoundReport {
        title: title(name, options, columns),
        dates: balance::dates(columns),
        subreports: reports
            .iter()
            .map(|(section, rows, totals)| json::Subreport {
                title: section.title.to_string(),
                report: balance::periodic_report(columns, rows, totals, &styles),
                increases_total: section.adds,
            })
            .collect(),
        totals: balance::periodic_row(&net, None, &styles),
    }))
}

/// What a compound command would show differently, or refuse, and this
/// engine doesn't compute.
pub(super) fn refuse_options(options: &ReportOptions) -> Result<(), CommandError> {
    let command = options.command.name();
    // Flags hledger's compound commands don't take: it answers "Unknown
    // flag". Checked on hledger 2.0.99, 2026-12-20.
    let unknown = [
        (
            matches!(options.calculation, Calculation::Budget(_)),
            "--budget",
        ),
        (options.invert, "--invert"),
        (options.related, "--related"),
        (options.transpose, "--transpose"),
    ];
    if let Some((_, flag)) = unknown.iter().find(|(set, _)| *set) {
        return Err(CommandError::Invalid(format!("Unknown flag: {flag}")));
    }
    let pivot = options
        .pivot
        .iter()
        .flatten()
        .find_map(|field| match field {
            PivotField::Amount => Some("--pivot on amt"),
            PivotField::Cost => Some("--pivot on cost"),
            PivotField::Tag(name) if name == "type" => Some("--pivot on the type tag"),
            _ => None,
        });
    let refused = [
        (options.infer_costs, "--infer-costs".to_string()),
        (options.infer_equity, "--infer-equity".to_string()),
        (options.lots, format!("{command} --lots")),
        (
            pivot.is_some(),
            format!("{command} {}", pivot.unwrap_or_default()),
        ),
        // Retained earnings are copied after hledger pivots, so the copies
        // keep their own account while the postings they copy are renamed.
        (
            options.command == Command::BalanceSheetEquity
                && options.pivot.is_some()
                && options.calculation == Calculation::Sum,
            format!("{command} --pivot"),
        ),
        (
            options.depth.rules.iter().any(|rule| rule.depth == 0),
            "a per-account depth of 0".to_string(),
        ),
        // As in `balance`, a `date2:` term leaves the query for the period.
        (
            options.query.has_date2(),
            format!("{command} with a date2: query"),
        ),
    ];
    if let Some((_, what)) = refused.into_iter().find(|(set, _)| *set) {
        return Err(CommandError::Unsupported(what));
    }
    match options.query.unsupported() {
        Some(why) => Err(CommandError::Unsupported(why.to_string())),
        None => Ok(()),
    }
}

/// Each account name's type, looked up once.
struct TypeCache<'a> {
    types: &'a Config,
    known: HashMap<String, Option<AcctType>>,
}

impl<'a> TypeCache<'a> {
    fn new(types: &'a Config) -> Self {
        Self {
            types,
            known: HashMap::new(),
        }
    }

    fn get(&mut self, account: &str) -> Option<AcctType> {
        if let Some(ty) = self.known.get(account) {
            return *ty;
        }
        let ty = self.types.account_type(account);
        self.known.insert(account.to_string(), ty);
        ty
    }
}

/// `journal` with each revenue and expense posting (by `types`, the
/// journal's own) copied into [`RETAINED_EARNINGS`], after its
/// transaction's postings (hledger's `journalAddRetainedEarningsPostings`).
/// A copy has no balance assertion, and keeps the tags it inherited from
/// its account as its own, since the query sees them on it.
///
/// # Errors
/// [`CommandError::Unsupported`] for a `tag:` query when
/// [`RETAINED_EARNINGS`] or `equity` declares tags: a report would see them
/// on the copies too, and hledger's copies don't have them (checked on
/// hledger 2.0.99, 2026-12-20).
fn add_retained_earnings(
    journal: &mut Journal,
    types: &Config,
    options: &ReportOptions,
) -> Result<(), CommandError> {
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let retained = AccountName(RETAINED_EARNINGS.to_string());
    if options.query.has_tag()
        && !crate::wire::inherited_account_tags(&retained, &account_tags).is_empty()
    {
        return Err(CommandError::Unsupported(format!(
            "balancesheetequity with a tag: query, when {RETAINED_EARNINGS} or equity \
             declares tags"
        )));
    }
    for txn in &mut journal.transactions {
        let copies: Vec<Posting> = txn
            .postings
            .iter()
            .filter(|posting| {
                !crate::lots::is_assertion_carrier(posting)
                    && types
                        .account_type(&posting.account.0)
                        .is_some_and(AcctType::is_income_statement)
            })
            .map(|posting| {
                let mut copy = posting.clone();
                copy.tags.extend(crate::wire::inherited_account_tags(
                    &posting.account,
                    &account_tags,
                ));
                copy.account = retained.clone();
                copy.account_as_written = None;
                copy.balance_assertion = None;
                copy
            })
            .collect();
        txn.postings.extend(copies);
    }
    Ok(())
}

/// `journal` with a copy of each posting with a cost, in a `sections`
/// account, in the unrealised gain account ([`unrealised_gain_account`]),
/// after its transaction's postings (hledger's
/// `journalAddUnrealisedGainPostings`, which runs after the retained
/// earnings are added, so their copies get one too). A copy's amounts are
/// the posting's cost basis less its amounts ([`balance::amounts::less_basis`],
/// negated), plain; it has no balance assertion and keeps the posting's
/// tags, those its account gives it included, as a retained earnings copy
/// does. A posting whose cost equity conversion postings stand for needs
/// none (its transaction balances in each commodity), nor does one whose
/// copy would be zero.
///
/// # Errors
/// [`CommandError::Unsupported`] for a `tag:` query when the unrealised gain
/// account declares or inherits tags, as for [`add_retained_earnings`].
fn add_unrealised_gains(
    journal: &mut Journal,
    types: &Config,
    sections: &[Section],
    options: &ReportOptions,
) -> Result<(), CommandError> {
    let account_tags = crate::wire::account_tag_map(&journal.accounts);
    let gain = AccountName(unrealised_gain_account(journal, types));
    if options.query.has_tag()
        && !crate::wire::inherited_account_tags(&gain, &account_tags).is_empty()
    {
        return Err(CommandError::Unsupported(format!(
            "balancesheetequity with a tag: query, when {} declares tags",
            gain.0
        )));
    }
    let in_report = |posting: &Posting| {
        types
            .account_type(&posting.account.0)
            .is_some_and(|ty| sections.iter().any(|section| section.kind.admits(ty)))
    };
    for txn in &mut journal.transactions {
        let mut copies = Vec::new();
        for posting in &txn.postings {
            if crate::lots::is_assertion_carrier(posting)
                || posting.lot_marks.cost_posting
                || !in_report(posting)
            {
                continue;
            }
            let Some(amounts) = unrealised_gain(posting)? else {
                continue;
            };
            let mut copy = posting.clone();
            copy.tags.extend(crate::wire::inherited_account_tags(
                &posting.account,
                &account_tags,
            ));
            copy.account = gain.clone();
            copy.account_as_written = None;
            copy.balance_assertion = None;
            copy.amounts = amounts;
            copy.lot = None;
            copy.lot_marks = crate::model::LotMarks::default();
            copies.push(copy);
        }
        txn.postings.extend(copies);
    }
    Ok(())
}

/// `posting`'s cost basis less its amounts, as plain amounts, each in the
/// style of the amount or price it came from; `None` when that is zero.
fn unrealised_gain(posting: &Posting) -> Result<Option<Vec<Amount>>, CommandError> {
    let all: Vec<&Amount> = posting.amounts.iter().collect();
    let (less, precisions) = balance::amounts::less_basis(posting, &all)?;
    let offset = balance::amounts::negate(&less)?;
    if offset.is_zero() {
        return Ok(None);
    }
    let sources: Vec<&Amount> = posting
        .amounts
        .iter()
        .chain(posting.amounts_at_cost())
        .flat_map(|amount| {
            [
                Some(amount),
                amount.cost.as_deref().map(|cost| &cost.amount),
                amount.lot_cost().map(|lot| &lot.basis),
            ]
        })
        .flatten()
        .collect();
    let style_of = |commodity: &Commodity, precision: u32| {
        sources
            .iter()
            .find(|source| &source.commodity == commodity)
            .map_or_else(
                || balance::amounts::plain_style(precision),
                |source| crate::model::AmountStyle {
                    precision,
                    ..source.style.clone()
                },
            )
    };
    Ok(Some(
        offset
            .iter()
            .filter(|(_, quantity)| !quantity.is_zero())
            .map(|(commodity, quantity)| {
                let precision = precisions.get(commodity).unwrap_or_default();
                Amount {
                    commodity: commodity.clone(),
                    quantity: *quantity,
                    style: style_of(commodity, precision),
                    cost: None,
                    lot: None,
                    commodity_as_written: None,
                }
            })
            .collect(),
    ))
}

/// The account a valued `bse` shows unrealised gains in (hledger's
/// `journalUnrealisedGainAccount`): the first account declared with the
/// `U` (UnrealisedGain) type, else the first by name whose type is that
/// (named like `equity:unrealised gains`), else [`UNREALISED_GAIN`].
fn unrealised_gain_account(journal: &Journal, types: &Config) -> String {
    let declared = journal.accounts.iter().find(|declaration| {
        declaration
            .tags
            .iter()
            .find(|(name, _)| name == "type")
            .and_then(|(_, value)| AcctType::parse(value))
            == Some(AcctType::UnrealisedGain)
    });
    if let Some(declaration) = declared {
        return declaration.name.0.clone();
    }
    journal
        .accounts
        .iter()
        .map(|declaration| declaration.name.0.as_str())
        .chain(journal.transactions.iter().flat_map(|txn| {
            txn.postings
                .iter()
                .map(|posting| posting.account.0.as_str())
        }))
        .filter(|name| types.account_type(name) == Some(AcctType::UnrealisedGain))
        .min()
        .map_or_else(|| UNREALISED_GAIN.to_string(), str::to_string)
}

/// The report's title (hledger's `compoundBalanceReportTitle`): `name`
/// after the interval's word ("Monthly", "Quarterly", …), then the dates,
/// then the accumulation when a flag chose it, or what `--valuechange` and
/// `--gain` compute (`(Period-End Value Changes)`, `(Historical Gain)`, …).
///
/// The dates, checked on hledger 2.0.99, 2026-12-20: with balances (`-H`,
/// the default of `bs` and `bse`), the last day of the first and last
/// column (`2026-01-31..2026-03-31`, or one date); else the days the
/// columns cover, shown as hledger shows a period ([`shown_period`]). A
/// report with no columns has none (`Balance Sheet `, `Income Statement
/// ..`). `-B` adds `, converted to cost`; `--value=transacted` nothing.
/// Market values add `, valued at posting date` (`then`), `, valued at
/// period ends` (`end`, but not on a change in value, which says so),
/// `, current value` (`now`) or `, valued at DATE`.
fn title(name: &str, options: &ReportOptions, columns: &[DateSpan]) -> String {
    let report = match interval_word(options.interval) {
        Some(word) => format!("{word} {name}"),
        None => name.to_string(),
    };
    let dates = match (options.accumulation, columns.first(), columns.last()) {
        (Accumulation::Historical, Some(first), Some(last)) if columns.len() > 1 => {
            format!("{}..{}", add_days(&first.end, -1), add_days(&last.end, -1))
        }
        (Accumulation::Historical, Some(only), _) => add_days(&only.end, -1),
        (Accumulation::Historical, None, _) => String::new(),
        (_, Some(first), Some(last)) => shown_period(&first.start, &last.end),
        (_, _, _) => "..".to_string(),
    };
    let clarification = match (
        &options.calculation,
        options.accumulation,
        options.accumulation_given,
    ) {
        (Calculation::ValueChange, Accumulation::Change, _) => " (Period-End Value Changes)",
        (Calculation::ValueChange, Accumulation::Cumulative, _) => {
            " (Cumulative Period-End Value Changes)"
        }
        (Calculation::Gain, Accumulation::Change, _) => " (Incremental Gain)",
        (Calculation::Gain, Accumulation::Cumulative, _) => " (Cumulative Gain)",
        (Calculation::Gain, Accumulation::Historical, _) => " (Historical Gain)",
        (_, _, false) => "",
        (_, Accumulation::Change, true) => " (Balance Changes)",
        (_, Accumulation::Cumulative, true) => " (Cumulative Ending Balances)",
        (_, Accumulation::Historical, true) => " (Historical Ending Balances)",
    };
    // A change in value's own title says it is at period ends.
    let changing_value = options.calculation == Calculation::ValueChange
        && options.accumulation != Accumulation::Historical;
    let conversion = if options.cost == Some(CostMode::Cost) {
        ", converted to cost"
    } else {
        ""
    };
    let valuation = match options.valuation.as_ref().map(|valuation| &valuation.date) {
        None => String::new(),
        Some(ValuationDate::Then) => ", valued at posting date".to_string(),
        Some(ValuationDate::End) if changing_value => String::new(),
        Some(ValuationDate::End) => ", valued at period ends".to_string(),
        Some(ValuationDate::Now) => ", current value".to_string(),
        Some(ValuationDate::At(date)) => format!(", valued at {date}"),
    };
    format!("{report} {dates}{clarification}{conversion}{valuation}")
}

/// The word a title gives `interval` (hledger's `cbctitle` after
/// `titleInterval`: twelve months are a year, one quarter three months,
/// two quarters six); `Periodic` for any other.
fn interval_word(interval: Option<ReportInterval>) -> Option<&'static str> {
    let interval = interval?;
    Some(match (interval.unit, interval.every) {
        (Interval::Daily, 1) => "Daily",
        (Interval::Weekly, 1) => "Weekly",
        (Interval::Weekly, 2) => "Biweekly",
        (Interval::Monthly, 1) => "Monthly",
        (Interval::Monthly, 2) => "Bimonthly",
        (Interval::Monthly, 3) | (Interval::Quarterly, 1) => "Quarterly",
        (Interval::Monthly, 6) | (Interval::Quarterly, 2) => "Half-yearly",
        (Interval::Yearly, 1) | (Interval::Monthly, 12) => "Yearly",
        (Interval::Yearly, 2) => "Biennial",
        _ => "Periodic",
    })
}

/// The days `[start, end)` as hledger shows a period (`showDateSpan`): a
/// calendar year (`2026`), quarter (`2026Q1`), month (`2026-03`), ISO week
/// starting on a Monday (`2026-W10`) or one day (`2026-03-02`), else
/// `START..LAST DAY`.
fn shown_period(start: &str, end: &str) -> String {
    let (by, bm, bd) = parts(start);
    let (ey, em, ed) = parts(end);
    let next_year = by + 1 == ey;
    if bd == 1 && ed == 1 {
        if bm == 1 && em == 1 && next_year {
            return format!("{by:04}");
        }
        let quarter = matches!((bm, em), (1, 4) | (4, 7) | (7, 10)) && by == ey
            || (bm, em) == (10, 1) && next_year;
        if quarter {
            return format!("{by:04}Q{}", (bm - 1) / 3 + 1);
        }
        if by == ey && bm + 1 == em || (bm, em) == (12, 1) && next_year {
            return format!("{by:04}-{bm:02}");
        }
    }
    if weekday_of(start) == 1 && days_between(start, end) == 7 {
        return bucket_key(start, Interval::Weekly);
    }
    if add_days(start, 1) == end {
        return start.to_string();
    }
    format!("{start}..{}", add_days(end, -1))
}

#[cfg(test)]
mod tests;
