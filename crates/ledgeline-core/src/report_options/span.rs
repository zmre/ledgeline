//! The report span: which days a report covers and the columns it splits
//! them into, from the requested period, the interval and the journal's own
//! dates. Every rule here was read off hledger 2.0.99's `-O json`
//! (`prDates`, `cbrDates`); see `tests::the_report_span_follows_hledger`.
//!
//! 1. **The requested period** is the flags' bounds intersected with every
//!    `date:` query ([`super::ReportOptions::period`]). When it has both
//!    bounds and they don't leave a day between them, the report is empty
//!    (hledger shows one column with no dates).
//! 2. **A missing bound comes from the journal**: the first day it has a
//!    transaction or posting date on, or the day after the last. With
//!    `--date2` secondary dates count instead of primary ones. The journal is
//!    all of it, not just what the query matches. `P` price dates count only
//!    when amounts are valued at period end (`-V`, `-X`, `--value=end`,
//!    `--market`), and then only for the end: the day after the latest `P`
//!    directive dated today or earlier, if that is later (a future price
//!    never moves it). Prices inferred from `@` costs never count.
//! 3. **No interval:** one column over those days, or empty when they don't
//!    leave a day (a start after the journal's end, or no journal dates).
//! 4. **With an interval:** a start given explicitly is kept as it is
//!    (`-M -b 2026-02-10` gives columns from the 10th to the 10th). An
//!    inferred start is the journal's first day, or the requested end if
//!    that is earlier, moved back to its unit's start (the Monday, the 1st
//!    of the month, quarter or year). Columns then follow one another until
//!    one reaches the end, so the last column always runs to a whole
//!    interval, past an explicit `-e` if need be. There is always at least
//!    one column: a period wholly outside the journal still shows its first
//!    interval. With no start at all (a journal of prices only), the end
//!    stands in for the journal's first day.

use super::OptionsError;
use super::dates::{DateSpan, ReportInterval, align, step};
use crate::model::{Journal, Transaction};
use crate::reports::periods::{MAX_BUCKETS, add_days};

/// The days a journal has dates on, inclusive at both ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRange {
    /// The earliest date.
    pub first: String,
    /// The latest date.
    pub last: String,
}

impl DataRange {
    /// The range of `journal`'s transaction and posting dates (secondary
    /// dates, falling back to primary ones, when `date2`), or `None` when it
    /// has no transactions. Timedot and timeclock entries count, as hledger
    /// reads them as transactions. Pass the journal a report reads: after auto
    /// postings and forecast transactions are added, since hledger's span
    /// includes forecast transactions.
    #[must_use]
    pub fn of_journal(journal: &Journal, date2: bool) -> Option<Self> {
        Self::of_transactions(
            journal
                .transactions
                .iter()
                .chain(&journal.time_transactions),
            date2,
        )
    }

    /// The range of `txns`' transaction and posting dates, as
    /// [`Self::of_journal`] reads a journal's.
    #[must_use]
    pub fn of_transactions<'a>(
        txns: impl IntoIterator<Item = &'a Transaction>,
        date2: bool,
    ) -> Option<Self> {
        let dates = txns.into_iter().flat_map(|txn| {
            let txn_date = if date2 {
                txn.date2.as_deref().unwrap_or(&txn.date)
            } else {
                &txn.date
            };
            std::iter::once(txn_date).chain(txn.postings.iter().filter_map(move |posting| {
                if date2 {
                    posting.date2.as_deref().or(posting.date.as_deref())
                } else {
                    posting.date.as_deref()
                }
            }))
        });
        Self::of_dates(dates)
    }

    /// The range of `txns`' primary and secondary dates, their postings'
    /// too, whether or not the report uses secondary dates: what hledger's
    /// `register` fills a report's open ends from, and splits a report
    /// with an interval over when it values amounts
    /// (`journalDateSpanBothDates`).
    #[must_use]
    pub fn of_both_dates<'a>(txns: impl IntoIterator<Item = &'a Transaction>) -> Option<Self> {
        Self::of_dates(txns.into_iter().flat_map(|txn| {
            [Some(txn.date.as_str()), txn.date2.as_deref()]
                .into_iter()
                .chain(
                    txn.postings
                        .iter()
                        .flat_map(|posting| [posting.date.as_deref(), posting.date2.as_deref()]),
                )
                .flatten()
        }))
    }

    fn of_dates<'a>(mut dates: impl Iterator<Item = &'a str>) -> Option<Self> {
        let first = dates.next()?;
        let (first, last) = dates.fold((first, first), |(lo, hi), date| {
            (lo.min(date), hi.max(date))
        });
        Some(Self {
            first: first.to_string(),
            last: last.to_string(),
        })
    }
}

/// What a journal (or several, merged) contributes to a report's span: its
/// [`DataRange`] and its latest `P` directive date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalDates {
    /// The transaction and posting dates, if there are any.
    pub range: Option<DataRange>,
    /// The latest date of a `P` directive dated today or earlier, if there
    /// is one.
    pub last_price: Option<String>,
}

impl JournalDates {
    /// `journal`'s dates: see [`DataRange::of_journal`] (pass this report's
    /// `date2`), and [`Self::last_price_of`] on `today`.
    #[must_use]
    pub fn of_journal(journal: &Journal, date2: bool, today: &str) -> Self {
        Self {
            range: DataRange::of_journal(journal, date2),
            last_price: Self::last_price_of(journal, today),
        }
    }

    /// The latest date of `journal`'s `P` directives dated `today` or
    /// earlier: they count with their own date, `--date2` or not, and a
    /// future one never moves a report's end (hledger's #2445).
    #[must_use]
    pub fn last_price_of(journal: &Journal, today: &str) -> Option<String> {
        journal
            .prices
            .iter()
            .map(|p| p.date())
            .filter(|date| *date <= today)
            .max()
            .map(str::to_string)
    }

    /// Both journals' dates, as one report over both sees them.
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        let range = match (self.range, other.range) {
            (Some(a), Some(b)) => Some(DataRange {
                first: a.first.min(b.first),
                last: a.last.max(b.last),
            }),
            (a, b) => a.or(b),
        };
        Self {
            range,
            last_price: self.last_price.max(other.last_price),
        }
    }
}

/// What a report covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportSpan {
    /// Nothing: the requested period leaves no day, or there is no journal
    /// date to fill a missing bound from.
    Empty,
    /// These columns, in order, each `[start, end)`; one for a report with
    /// no interval. They are contiguous: the report covers the first
    /// column's start to the last column's end.
    Columns(Vec<DateSpan>),
}

impl ReportSpan {
    /// The columns (none when empty).
    #[must_use]
    pub fn columns(&self) -> &[DateSpan] {
        match self {
            Self::Empty => &[],
            Self::Columns(columns) => columns,
        }
    }
}

/// The span of a report asking for `[begin, end)` (either bound optional)
/// split by `interval`, over a journal whose dates are `data`. `last_price`
/// is the latest `P` directive date when the report values at period end
/// (`None` otherwise): it can only push an inferred end later.
///
/// # Errors
/// [`OptionsError::Unsupported`] when the report would have more than
/// [`MAX_BUCKETS`] columns.
pub fn report_span(
    begin: Option<&str>,
    end: Option<&str>,
    interval: Option<ReportInterval>,
    data: Option<&DataRange>,
    last_price: Option<&str>,
) -> Result<ReportSpan, OptionsError> {
    if let (Some(begin), Some(end)) = (begin, end)
        && begin >= end
    {
        return Ok(ReportSpan::Empty);
    }
    let data_end = data
        .map(|d| d.last.as_str())
        .max(last_price)
        .map(|last| add_days(last, 1));
    let Some(interval) = interval else {
        let start = begin.or(data.map(|d| d.first.as_str()));
        let stop = end.or(data_end.as_deref());
        return Ok(match (start, stop) {
            (Some(start), Some(stop)) if start < stop => ReportSpan::Columns(vec![DateSpan {
                start: start.to_string(),
                end: stop.to_string(),
            }]),
            _ => ReportSpan::Empty,
        });
    };
    let start = match begin {
        Some(begin) => begin.to_string(),
        None => {
            let first = match (data, end.or(data_end.as_deref())) {
                (Some(d), Some(end)) => d.first.as_str().min(end),
                (Some(d), None) => d.first.as_str(),
                (None, Some(end)) => end,
                (None, None) => return Ok(ReportSpan::Empty),
            };
            align(first, interval)
        }
    };
    let stop = match (end, data_end) {
        (Some(end), _) => end.to_string(),
        (None, Some(data_end)) => data_end.max(start.clone()),
        (None, None) => start.clone(),
    };
    let mut columns = Vec::new();
    for n in 0.. {
        if columns.len() >= MAX_BUCKETS {
            return Err(OptionsError::Unsupported(format!(
                "a report with more than {MAX_BUCKETS} columns"
            )));
        }
        let column = DateSpan {
            start: step(&start, interval, n),
            end: step(&start, interval, n + 1),
        };
        let done = column.end >= stop;
        columns.push(column);
        if done {
            break;
        }
    }
    Ok(ReportSpan::Columns(columns))
}
