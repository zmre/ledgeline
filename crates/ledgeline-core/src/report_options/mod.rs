//! The report-options interpreter: an hledger report command line, already
//! split into flags and query terms, turned into a typed
//! [`ReportOptions`] with the meaning hledger gives it, so a native engine can
//! run the report without asking hledger what the words mean.
//!
//! Reporter's block validator (which checks the words against
//! [`flags::FLAGS`]) feeds it today; the assistant's `hledger` tool and the
//! import flags are meant to share it. It reads no clock: "today" is the
//! caller's, or `--today`.
//!
//! # What it reads, and how
//!
//! Every rule was checked against hledger 2.0.99 on small journals; the
//! `tests` module records each observation, and the flags oracle
//! (`fixtures/oracle/flags/`) compares the resolved columns with hledger's
//! own JSON.
//!
//! - **Dates** ([`dates`]): `-b`/`-e` set one bound each; `-p` sets the
//!   bounds it names and keeps the other (`-e 2026-04 -p "from 2026-02"`
//!   keeps the end), plus an interval if it has one. For each bound the last
//!   flag that sets it wins. `date:` query terms intersect with the flags'
//!   period wherever they are written. `date2:` terms narrow the span only
//!   for `register` or with `--date2`, as in hledger (`balance date2:2026-02`
//!   is all of `balance`). Each kind is also kept apart ([`DateTerms`]), for
//!   `print` and `aregister`, which match each term on its own kind of date,
//!   and `register`, whose kind of term picks the date it selects by.
//! - **Interval:** the last of `-D/-W/-M/-Q/-Y` and an interval inside `-p`
//!   wins; a `-p` without one keeps the earlier interval. An interval in a
//!   `date:` term beats every flag, wherever it is written, and the last such
//!   term wins.
//! - **Accumulation:** the last of `-H`, `--cumulative`, `--change` wins;
//!   `bs` and `bse` default to historical.
//! - **Calculation:** the last of `--sum`, `--budget[=DESC]`, `--count`,
//!   `--valuechange`, `--gain` wins.
//! - **Cost and value are two axes.** `-B`, `--value=cost` and
//!   `--value=transacted` convert to cost, and a later valuation flag doesn't
//!   undo it (`-B -V` and `-V -B` both convert to cost and then value it).
//!   `-V`, `-X COMM` and `--value=then|end|now|DATE[,COMM]` choose the
//!   valuation, the last one winning.
//! - **Depth** ([`depth`]): see that module.
//! - **Layout:** the last of `--flat`/`-l` and `--tree`/`-t` wins; every
//!   command defaults to flat in hledger 2.
//! - **Statuses:** `-C`, `-P`, `-U` combine (cleared or pending, …); a
//!   `status:` term narrows further.
//! - **Repeated flags:** `--alias` accumulates in order; `--pivot`,
//!   `--drop`, `--today`, `--forecast` and `--budget` values: the last wins.
//! - **`--today`** applies wherever it is written, before any date is read.
//!
//! The report's columns come from [`span::report_span`], given the journal's
//! date range.
//!
//! # What it refuses
//!
//! Anything it can't read exactly is an [`OptionsError::Unsupported`],
//! never a guess: a date with a year over four digits, and the queries
//! core's [`Query`] refuses (`inacct:`, `inacctonly:`, a `date:`, `date2:`
//! or `depth:` inside `expr:`, `any:` or `all:`, and `change:` or
//! `balance:` anywhere but an AND).

pub mod dates;
pub mod depth;
pub mod flags;
pub mod span;

#[cfg(test)]
mod tests;

use thiserror::Error;

pub use dates::{DateSpan, PeriodParts, ReportInterval};
pub use depth::{DepthRule, DepthSpec};
pub use flags::{Command, FlagUse};
pub use span::{DataRange, JournalDates, ReportSpan, report_span};

use crate::model::Status;
use crate::query::Query;
use depth::{DepthValue, depth_value};

/// Why a command line can't be turned into [`ReportOptions`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OptionsError {
    /// hledger would refuse it too.
    #[error("{0}")]
    Invalid(String),
    /// hledger reads it, but this interpreter doesn't (yet).
    #[error("not supported by the native engine yet: {0}")]
    Unsupported(String),
}

/// Changes, cumulative changes, or balances including everything before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accumulation {
    /// `--change`: each column's own change (the default but for `bs`/`bse`).
    Change,
    /// `--cumulative`: changes accumulated from the report's start.
    Cumulative,
    /// `-H`: balances including everything before the report's start.
    Historical,
}

/// What each cell adds up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Calculation {
    /// `--sum`, the default: posting amounts.
    Sum,
    /// `--budget[=DESC]`: actuals against the periodic rules (those whose
    /// description contains `DESC`, when given).
    Budget(Option<String>),
    /// `--count`: how many postings.
    Count,
    /// `--valuechange`: the change in period-end value.
    ValueChange,
    /// `--gain`: the unrealised gain.
    Gain,
}

/// Conversion to cost (`-B`, `--value=cost`, `--value=transacted`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostMode {
    /// `-B`, `--value=cost`: the cost basis (`{}`), else the transacted cost.
    Cost,
    /// `--value=transacted`: the transacted cost (`@`/`@@`) only.
    Transacted,
}

/// When amounts are valued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValuationDate {
    /// `then`: on each posting's date.
    Then,
    /// `end` (`-V`, `-X`): at each column's end.
    End,
    /// `now`: today.
    Now,
    /// A fixed date.
    At(String),
}

/// Valuation at market prices (`-V`, `-X`, `--value=…`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Valuation {
    /// When.
    pub date: ValuationDate,
    /// Into this commodity (`""` is the no-symbol commodity), else each
    /// commodity's default valuation commodity.
    pub commodity: Option<String>,
}

/// Account names in a list or a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `--flat`/`-l`: full names, one per row (hledger 2's default).
    Flat,
    /// `--tree`/`-t`: indented under their parents.
    Tree,
}

/// One part of a `--pivot` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PivotField {
    /// `status`.
    Status,
    /// `code`.
    Code,
    /// `desc`, `description`.
    Description,
    /// `payee`.
    Payee,
    /// `note`.
    Note,
    /// `acct`, `account`.
    Account,
    /// `comm`, `cur`.
    Commodity,
    /// `amt`.
    Amount,
    /// `cost`.
    Cost,
    /// Any other word: a tag's value.
    Tag(String),
}

/// `--forecast[=PERIOD]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forecast {
    /// The period forecast transactions are generated in, when given; else
    /// hledger's default (after the last transaction until six months after
    /// today).
    pub begin: Option<String>,
    /// Its exclusive end.
    pub end: Option<String>,
    /// Whether a period was given at all.
    pub explicit: bool,
}

/// A period's bounds: an inclusive first day and an exclusive end, either
/// open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bounds {
    /// The first day.
    pub begin: Option<String>,
    /// The day after the last.
    pub end: Option<String>,
}

impl Bounds {
    /// `Some` when at least one bound is given.
    fn of(begin: Option<String>, end: Option<String>) -> Option<Self> {
        (begin.is_some() || end.is_some()).then_some(Self { begin, end })
    }

    /// Whether `date` falls within.
    #[must_use]
    pub fn contains(&self, date: &str) -> bool {
        self.begin.as_deref().is_none_or(|begin| date >= begin)
            && self.end.as_deref().is_none_or(|end| date < end)
    }

    /// The days both bounds hold.
    fn intersect(self, other: Self) -> Self {
        Self {
            begin: max_opt(self.begin, other.begin),
            end: min_opt(self.end, other.end),
        }
    }

    /// As a period expression [`Query`] reads: `from B to E`.
    fn as_period(&self) -> String {
        match (&self.begin, &self.end) {
            (Some(b), Some(e)) => format!("from {b} to {e}"),
            (Some(b), None) => format!("from {b}"),
            (None, Some(e)) => format!("to {e}"),
            (None, None) => String::new(),
        }
    }
}

/// A report's date terms by kind, as hledger keeps them apart in its
/// query. Each command combines them its own way; [`ReportOptions::begin`]
/// and [`ReportOptions::end`] hold the span they request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DateTerms {
    /// `-b`/`-e`/`-p`, when they bound the period: matched against
    /// secondary dates with `--date2`, else primary ones.
    pub period: Option<Bounds>,
    /// The `date:` terms, intersected (hledger merges them), when there are
    /// any: matched against primary dates.
    pub date: Option<Bounds>,
    /// Each positive `date2:` term, matched against secondary dates. hledger
    /// doesn't merge these, and a negated one stays in the query.
    pub date2: Vec<Bounds>,
}

/// A report command line, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportOptions {
    /// The command.
    pub command: Command,
    /// `aregister`'s account argument (its first query term).
    pub account: Option<String>,
    /// The query terms that filter postings (everything but `date:`,
    /// `date2:` and `depth:`, which are in [`Self::dates`],
    /// [`Self::begin`]/[`Self::end`]/[`Self::interval`] and
    /// [`Self::depth`]; a negated `date2:` stays).
    pub query: Query,
    /// The requested start: the flags' bounds intersected with the `date:`
    /// terms and, for `register` or with `--date2`, the `date2:` terms
    /// (hledger's `reportSpan`; `register`'s reads every kind). Missing
    /// bounds come from the journal ([`report_span`]).
    pub begin: Option<String>,
    /// The requested exclusive end.
    pub end: Option<String>,
    /// The date terms by kind, for the commands that match each kind on
    /// its own kind of date.
    pub dates: DateTerms,
    /// The report interval.
    pub interval: Option<ReportInterval>,
    /// How deep accounts are shown.
    pub depth: DepthSpec,
    /// Changes or balances.
    pub accumulation: Accumulation,
    /// Whether a flag (`-H`, `--cumulative`, `--change`) chose
    /// [`Self::accumulation`], even the command's default: a compound
    /// report's title says so.
    pub accumulation_given: bool,
    /// What cells add up.
    pub calculation: Calculation,
    /// Conversion to cost.
    pub cost: Option<CostMode>,
    /// Valuation at market prices.
    pub valuation: Option<Valuation>,
    /// List or tree.
    pub layout: Layout,
    /// `-T`: a row total column.
    pub row_total: bool,
    /// `-A`: a row average column.
    pub average: bool,
    /// `-N`: no totals row.
    pub no_total: bool,
    /// `-S`: rows sorted by amount.
    pub sort_amount: bool,
    /// `-%`: amounts as percentages of the column total.
    pub percent: bool,
    /// `-E`: zero rows and columns kept.
    pub empty: bool,
    /// `--invert`: signs flipped.
    pub invert: bool,
    /// `-r`: the other postings of the matched transactions instead.
    pub related: bool,
    /// `--transpose`: rows and columns swapped.
    pub transpose: bool,
    /// `--summary-only`: only the total and average columns.
    pub summary_only: bool,
    /// `--declared`: declared accounts with no postings too.
    pub declared: bool,
    /// `--drop N`: leading account name components dropped.
    pub drop: usize,
    /// `--pivot`: another field (or several, colon-joined) as the account
    /// name.
    pub pivot: Option<Vec<PivotField>>,
    /// `--alias` values, in order.
    pub aliases: Vec<String>,
    /// `--auto`: auto posting rules applied.
    pub auto: bool,
    /// `--forecast`.
    pub forecast: Option<Forecast>,
    /// `--lots`: lot subaccounts shown.
    pub lots: bool,
    /// `--infer-costs`.
    pub infer_costs: bool,
    /// `--infer-equity`.
    pub infer_equity: bool,
    /// `--date2`: secondary dates used and matched instead of primary ones
    /// (for the span too: see [`DataRange::of_journal`]).
    pub date2: bool,
    /// `-C`/`-P`/`-U`: only these statuses (any when empty).
    pub statuses: Vec<Status>,
    /// `-R`: real postings only.
    pub real: bool,
    /// Today: `--today`, else the caller's.
    pub today: String,
}

impl ReportOptions {
    /// The report's columns over a journal whose dates are `dates` (see
    /// [`JournalDates::of_journal`]; pass it with this report's
    /// [`Self::date2`]).
    ///
    /// # Errors
    /// [`OptionsError::Unsupported`] for more columns than a report may have.
    pub fn span(&self, dates: &JournalDates) -> Result<ReportSpan, OptionsError> {
        report_span(
            self.begin.as_deref(),
            self.end.as_deref(),
            self.interval,
            dates.range.as_ref(),
            if self.values_at_period_end() {
                dates.last_price.as_deref()
            } else {
                None
            },
        )
    }

    /// Whether amounts are valued at each period's end (`-V`, `-X`,
    /// `--value=end`, `--market`): then `P` directive dates can extend the
    /// report's end, as hledger extends it.
    #[must_use]
    pub fn values_at_period_end(&self) -> bool {
        matches!(
            self.valuation,
            Some(Valuation {
                date: ValuationDate::End,
                ..
            })
        )
    }
}

/// Interpret `flags` (in the order written) and `query` terms for `command`,
/// `today` being the caller's (ISO `YYYY-MM-DD`).
///
/// # Errors
/// [`OptionsError`] naming the first thing that can't be read exactly.
pub fn interpret<S: AsRef<str>>(
    command: Command,
    flags: &[FlagUse],
    query: &[S],
    today: &str,
) -> Result<ReportOptions, OptionsError> {
    let value = |used: &FlagUse| used.value.clone().unwrap_or_default();
    let today = match flags.iter().rev().find(|f| f.flag.long == "today") {
        Some(used) => dates::smart_date_start(&value(used), today)?,
        None => today.to_string(),
    };
    let mut o = ReportOptions {
        command,
        account: None,
        query: Query::from_terms::<&str>(&[]),
        begin: None,
        end: None,
        dates: DateTerms::default(),
        interval: None,
        depth: DepthSpec::default(),
        accumulation: match command {
            Command::BalanceSheet | Command::BalanceSheetEquity => Accumulation::Historical,
            _ => Accumulation::Change,
        },
        accumulation_given: false,
        calculation: Calculation::Sum,
        cost: None,
        valuation: None,
        layout: Layout::Flat,
        row_total: false,
        average: false,
        no_total: false,
        sort_amount: false,
        percent: false,
        empty: false,
        invert: false,
        related: false,
        transpose: false,
        summary_only: false,
        declared: false,
        drop: 0,
        pivot: None,
        aliases: Vec::new(),
        auto: false,
        forecast: None,
        lots: false,
        infer_costs: false,
        infer_equity: false,
        date2: false,
        statuses: Vec::new(),
        real: false,
        today,
    };
    let mut flag_rules = Vec::new();
    for used in flags {
        apply_flag(&mut o, used, &mut flag_rules)?;
    }
    settle_calculation(&mut o)?;
    apply_query(&mut o, query, flag_rules)?;
    Ok(o)
}

/// What `--valuechange` and `--gain` imply, once every flag is read
/// (hledger's `valuationTypeFromRawOpts`, `conversionOpFromRawOpts` and
/// `balanceAccumulationOverride`): both value at period end unless a
/// valuation is given; `--valuechange` takes no other valuation and shows
/// each period's change unless `-H` or `--cumulative` says otherwise;
/// `--gain` refuses a conversion to cost.
fn settle_calculation(o: &mut ReportOptions) -> Result<(), OptionsError> {
    let at_end = Valuation {
        date: ValuationDate::End,
        commodity: None,
    };
    match o.calculation {
        Calculation::ValueChange => {
            match &o.valuation {
                None => o.valuation = Some(at_end),
                Some(valuation) if valuation.date == ValuationDate::End => {}
                Some(_) => {
                    return Err(OptionsError::Invalid(
                        "--valuechange only produces sensible results with --value=end".to_string(),
                    ));
                }
            }
            if !o.accumulation_given {
                o.accumulation = Accumulation::Change;
            }
        }
        Calculation::Gain => {
            if o.cost.is_some() {
                return Err(OptionsError::Invalid(
                    "--gain cannot be combined with --cost".to_string(),
                ));
            }
            o.valuation.get_or_insert(at_end);
        }
        _ => {}
    }
    Ok(())
}

fn set_status(o: &mut ReportOptions, status: Status) {
    if !o.statuses.contains(&status) {
        o.statuses.push(status);
    }
}

/// `-B`, `--value=cost` and `--value=transacted`: the last of them wins
/// (hledger's `conversionOpFromRawOpts`; `-B --value=transacted` reports
/// at transacted cost, `--value=transacted -B` at cost basis).
fn set_cost(o: &mut ReportOptions, mode: CostMode) {
    o.cost = Some(mode);
}

fn apply_flag(
    o: &mut ReportOptions,
    used: &FlagUse,
    flag_rules: &mut Vec<DepthRule>,
) -> Result<(), OptionsError> {
    let value = used.value.as_deref().unwrap_or_default();
    let one = |unit| Some(ReportInterval::one(unit));
    use crate::reports::periods::Interval;
    match used.flag.long {
        "period" => {
            let parts = dates::period_expression(value, &o.today)?;
            if parts.begin.is_some() {
                o.begin = parts.begin;
            }
            if parts.end.is_some() {
                o.end = parts.end;
            }
            if parts.interval.is_some() {
                o.interval = parts.interval;
            }
        }
        "begin" => o.begin = Some(dates::smart_date_start(value, &o.today)?),
        "end" => o.end = Some(dates::smart_date_start(value, &o.today)?),
        "daily" => o.interval = one(Interval::Daily),
        "weekly" => o.interval = one(Interval::Weekly),
        "monthly" => o.interval = one(Interval::Monthly),
        "quarterly" => o.interval = one(Interval::Quarterly),
        "yearly" => o.interval = one(Interval::Yearly),
        "today" => {}
        "historical" | "cumulative" | "change" => {
            o.accumulation = match used.flag.long {
                "historical" => Accumulation::Historical,
                "cumulative" => Accumulation::Cumulative,
                _ => Accumulation::Change,
            };
            o.accumulation_given = true;
        }
        "sum" => o.calculation = Calculation::Sum,
        "count" => o.calculation = Calculation::Count,
        "valuechange" => o.calculation = Calculation::ValueChange,
        "gain" => o.calculation = Calculation::Gain,
        "budget" => o.calculation = Calculation::Budget(used.value.clone()),
        "cost" => set_cost(o, CostMode::Cost),
        "market" => {
            o.valuation = Some(Valuation {
                date: ValuationDate::End,
                commodity: None,
            });
        }
        "exchange" => {
            o.valuation = Some(Valuation {
                date: ValuationDate::End,
                commodity: Some(unquote(value).to_string()),
            });
        }
        "value" => apply_value(o, value)?,
        "infer-costs" => o.infer_costs = true,
        "infer-equity" => o.infer_equity = true,
        "flat" => o.layout = Layout::Flat,
        "tree" => o.layout = Layout::Tree,
        "depth" => match depth_value(value)? {
            DepthValue::Flat(n) => o.depth.flat = Some(n),
            DepthValue::Rule(rule) => flag_rules.push(rule),
        },
        "drop" => {
            o.drop = value.parse().map_err(|_| {
                OptionsError::Invalid(format!("--drop `{}` is not a number", value.escape_debug()))
            })?;
        }
        "sort-amount" => o.sort_amount = true,
        "percent" => o.percent = true,
        "invert" => o.invert = true,
        "row-total" => o.row_total = true,
        "average" => o.average = true,
        "no-total" => o.no_total = true,
        "empty" => o.empty = true,
        "pivot" => o.pivot = Some(pivot(value)?),
        "alias" => o.aliases.push(value.to_string()),
        "auto" => o.auto = true,
        "forecast" => o.forecast = Some(forecast(used.value.as_deref(), &o.today)?),
        "related" => o.related = true,
        "transpose" => o.transpose = true,
        "summary-only" => o.summary_only = true,
        "declared" => o.declared = true,
        "lots" => o.lots = true,
        "cleared" => set_status(o, Status::Cleared),
        "pending" => set_status(o, Status::Pending),
        "unmarked" => set_status(o, Status::Unmarked),
        "real" => o.real = true,
        "date2" => o.date2 = true,
        other => {
            return Err(OptionsError::Unsupported(format!(
                "the flag --{other} in an hledger report"
            )));
        }
    }
    Ok(())
}

/// `"COMM"` → `COMM`: hledger lets a commodity be written in double quotes.
fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(text)
}

/// `--value=WHEN[,COMM]`. WHEN is case-sensitive, as in hledger:
/// `cost`/`c`, `transacted`, `then`/`t`, `end`/`e`, `now`/`n`, or an exact
/// date (two-digit month and day, or eight digits). `cost,COMM` (or
/// `transacted,COMM`) is cost then `-X COMM`, as hledger still reads it;
/// a bare `cost` leaves any valuation already given.
fn apply_value(o: &mut ReportOptions, value: &str) -> Result<(), OptionsError> {
    let (when, commodity) = match value.split_once(',') {
        Some((when, commodity)) => (when, Some(unquote(commodity).to_string())),
        None => (value, None),
    };
    let date = match when {
        "cost" | "c" | "transacted" => {
            set_cost(
                o,
                if when == "transacted" {
                    CostMode::Transacted
                } else {
                    CostMode::Cost
                },
            );
            if commodity.is_some() {
                o.valuation = Some(Valuation {
                    date: ValuationDate::End,
                    commodity,
                });
            }
            return Ok(());
        }
        "then" | "t" => ValuationDate::Then,
        "end" | "e" => ValuationDate::End,
        "now" | "n" => ValuationDate::Now,
        other => ValuationDate::At(exact_date(other).ok_or_else(|| {
            OptionsError::Invalid(format!(
                "could not parse \"{}\" as valuation type, should be: \
                 cost|transacted|then|end|now|c|t|e|n|YYYY-MM-DD",
                other.escape_debug()
            ))
        })?),
    };
    o.valuation = Some(Valuation { date, commodity });
    Ok(())
}

/// `YYYY-MM-DD` (or `/`, `.`) with two-digit month and day, or `YYYYMMDD`:
/// the dates `--value` takes (it refuses `2026-5-1` and `2026-04`).
fn exact_date(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let digits =
        if bytes.len() == 10 && matches!(bytes[4], b'-' | b'/' | b'.') && bytes[7] == bytes[4] {
            [&text[..4], &text[5..7], &text[8..]].concat()
        } else if bytes.len() == 8 {
            text.to_string()
        } else {
            return None;
        };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let iso = format!("{}-{}-{}", &digits[..4], &digits[4..6], &digits[6..]);
    crate::parse::absolute_date_span(&iso).map(|(start, _)| start)
}

fn pivot(value: &str) -> Result<Vec<PivotField>, OptionsError> {
    value
        .split(':')
        .map(|part| {
            Ok(match part {
                "" => {
                    return Err(OptionsError::Unsupported(format!(
                        "--pivot `{}` (an empty field)",
                        value.escape_debug()
                    )));
                }
                "status" => PivotField::Status,
                "code" => PivotField::Code,
                "desc" | "description" => PivotField::Description,
                "payee" => PivotField::Payee,
                "note" => PivotField::Note,
                "acct" | "account" => PivotField::Account,
                "comm" | "cur" => PivotField::Commodity,
                "amt" => PivotField::Amount,
                "cost" => PivotField::Cost,
                tag => PivotField::Tag(tag.to_string()),
            })
        })
        .collect()
}

fn forecast(value: Option<&str>, today: &str) -> Result<Forecast, OptionsError> {
    let Some(value) = value else {
        return Ok(Forecast {
            begin: None,
            end: None,
            explicit: false,
        });
    };
    let parts = dates::period_expression(value, today)?;
    if parts.interval.is_some() {
        return Err(OptionsError::Unsupported(format!(
            "--forecast={} (an interval in the forecast period)",
            value.escape_debug()
        )));
    }
    Ok(Forecast {
        begin: parts.begin,
        end: parts.end,
        explicit: true,
    })
}

/// Split the query terms: `date:` into the period and interval, `depth:` into
/// the depth, the account argument off `aregister`, the rest into a [`Query`].
fn apply_query<S: AsRef<str>>(
    o: &mut ReportOptions,
    terms: &[S],
    flag_rules: Vec<DepthRule>,
) -> Result<(), OptionsError> {
    let mut terms = terms.iter().map(AsRef::as_ref);
    if o.command == Command::Aregister {
        o.account = terms.next().map(str::to_string);
    }
    let mut filters: Vec<String> = Vec::new();
    let mut query_flat: Option<usize> = None;
    let mut query_rules = Vec::new();
    let mut query_interval = None;
    let period = Bounds::of(o.begin.clone(), o.end.clone());
    let mut date_terms: Option<Bounds> = None;
    let mut date2_terms: Vec<Bounds> = Vec::new();
    for term in terms {
        let positive = term.trim_start_matches("not:");
        let negated = positive.len() != term.len();
        let (prefix, value) = positive.split_once(':').unwrap_or(("", positive));
        match prefix {
            // hledger reads a negated depth as no limit at all (its depth
            // comes from the positive terms only), in every command.
            "depth" if negated => {}
            // A negated period narrows the postings, not the report span.
            "date" if negated => {
                let parts = dates::period_expression(value, &o.today)?;
                if let Some(bounds) = Bounds::of(parts.begin, parts.end) {
                    let not = &term[..term.len() - positive.len()];
                    filters.push(format!("{not}date:{}", bounds.as_period()));
                }
            }
            "date" => {
                let parts = dates::period_expression(value, &o.today)?;
                if let Some(bounds) = Bounds::of(parts.begin, parts.end) {
                    o.begin = max_opt(o.begin.take(), bounds.begin.clone());
                    o.end = min_opt(o.end.take(), bounds.end.clone());
                    date_terms = Some(match date_terms {
                        None => bounds,
                        Some(seen) => seen.intersect(bounds),
                    });
                }
                if parts.interval.is_some() {
                    query_interval = parts.interval;
                }
            }
            "date2" => {
                // Resolved here, where today is known; an interval in it is
                // ignored, as hledger ignores it.
                let parts = dates::period_expression(value, &o.today)?;
                let Some(bounds) = Bounds::of(parts.begin, parts.end) else {
                    continue;
                };
                if negated {
                    let not = &term[..term.len() - positive.len()];
                    filters.push(format!("{not}date2:{}", bounds.as_period()));
                } else {
                    date2_terms.push(bounds);
                }
            }
            "depth" => match depth_value(value)? {
                DepthValue::Flat(n) => {
                    query_flat = Some(query_flat.map_or(n, |m| m.min(n)));
                }
                DepthValue::Rule(rule) => query_rules.push(rule),
            },
            _ => filters.push(term.to_string()),
        }
    }
    if query_interval.is_some() {
        o.interval = query_interval;
    }
    // hledger's report span reads `date2:` terms only with `--date2`, but
    // `register`'s reads both kinds of date term always.
    if o.command == Command::Register || o.date2 {
        for bounds in &date2_terms {
            o.begin = max_opt(o.begin.take(), bounds.begin.clone());
            o.end = min_opt(o.end.take(), bounds.end.clone());
        }
    }
    o.dates = DateTerms {
        period,
        date: date_terms,
        date2: date2_terms,
    };
    if let Some(n) = query_flat {
        o.depth.flat = Some(o.depth.flat.map_or(n, |m| m.min(n)));
    }
    if o.command == Command::Aregister {
        // aregister ignores every depth limit, flag or query, and lists the
        // other accounts at full depth (hledger #1448).
        o.depth = DepthSpec::default();
    } else {
        apply_depth_rules(o, flag_rules, query_rules);
    }
    let query = Query::from_terms_on(&filters, &o.today);
    if let Some(reason) = query.unsupported() {
        return Err(OptionsError::Unsupported(reason.to_string()));
    }
    o.query = query;
    Ok(())
}

/// Set the per-account depth rules: the flags', then the query's, as
/// hledger puts its flags' query before the arguments', so of two equally
/// specific rules the query's wins (as the later of two flags does).
fn apply_depth_rules(
    o: &mut ReportOptions,
    flag_rules: Vec<DepthRule>,
    query_rules: Vec<DepthRule>,
) {
    o.depth.rules = flag_rules.into_iter().chain(query_rules).collect();
}

fn max_opt(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn min_opt(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}
