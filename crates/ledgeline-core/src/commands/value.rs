//! Reports at market value: `-V`, `-X COMM`, `--value=then|end|now|DATE`
//! and `--value=…,COMM`, as hledger 2.0.99 values an amount
//! (`amountApplyValuation`, `amountValueAtDate`, `priceLookup`).
//!
//! Checked on hledger 2.0.99, 2026-12-20:
//!
//! - **Prices** are the journal's `P` directives and commodity alias rates,
//!   read as [`PriceDb`] reads them: on a date, each pair's latest price on
//!   or before it, a later-declared one winning a tie; the shortest chain of
//!   prices as written, else one that may also read some backwards; alias
//!   rates only where no market price connects the two. Prices inferred
//!   from costs count only with `--infer-market-prices`, which reports
//!   don't take.
//! - **The commodity.** `-X COMM` (and `--value=…,COMM`) values in COMM.
//!   `-V` values each commodity in the commodity of its own latest price on
//!   or before the date; when nothing at all is priced by then, of its
//!   latest price at any date. An alias rate never picks it.
//! - **Unpriced** amounts, and amounts already in the commodity, are left
//!   as they are.
//! - **The date.** `then` values a posting on its own date (its primary
//!   date, even with `--date2`), `now` on today, `--value=DATE` on DATE.
//!   `end` values it on the last day of its period ([`Periods`]): the
//!   report's last day, or with an interval the last day of the period its
//!   date falls in. A report adding up balances from before its start
//!   (`-H`) values each column's balance on the column's last day instead,
//!   after adding up ([`values_after_sum`]).
//! - **The value** is the quantity times each price on the chain, divided
//!   by those read backwards, so a backwards rate loses nothing to rounding
//!   (hledger's reciprocal has 255 places). It is exact, without trailing
//!   zeros, in the commodity's style showing every place it has, at least
//!   the style's in a report that styles its amounts (`print` shows only
//!   its own); one that doesn't end shows 8 places
//!   (`amountSetFullPrecisionUpTo`). hledger shows 8 places for any value
//!   through a rate that doesn't end, a whole one too: `3000 $` at
//!   `P € $1.20` prints `€2,500.00000000` there, `€2500` here.
//! - **Costs first:** with `-B` too, amounts are converted to cost, then
//!   valued.

use std::collections::BTreeMap;

use crate::Dec;
use crate::model::{Amount, AmountStyle, Commodity, CommoditySide, Journal, Transaction};
use crate::report_options::{
    Accumulation, Calculation, DataRange, DateSpan, JournalDates, ReportOptions, Valuation,
    ValuationDate,
};
use crate::reports::mixed_amount::MixedAmount;
use crate::reports::periods::add_days;
use crate::reports::prices::PriceDb;

use super::CommandError;
use super::balance::amounts::{Precisions, overflow};

/// A day after every date a journal can hold: a price lookup "at any date".
const ANY_DATE: &str = "9999-12-31";

/// The places a value that doesn't end (a price read backwards, `1/1.20`)
/// is worked out to: far finer than it shows.
const VALUE_PLACES: u32 = 12;

/// The places hledger shows a value that doesn't end at
/// (`defaultMaxDisplayPrecision`).
const MAX_DISPLAY_PLACES: u32 = 8;

/// Whether a report with `options` values its balances after adding them
/// up, each column on its last day, rather than each posting as it is
/// read (hledger's `valuationAfterSum`): valued at period end, and adding
/// up from the journal's start ([`from_the_start`]).
pub(super) fn values_after_sum(options: &ReportOptions) -> bool {
    options.values_at_period_end() && from_the_start(options)
}

/// Whether a balance report with `options` adds up everything before its
/// start too (hledger's `requiresHistorical`): `-H`, or a change in value
/// (`--valuechange`, `--gain`), which is worked out from balances.
pub(super) fn from_the_start(options: &ReportOptions) -> bool {
    options.accumulation == Accumulation::Historical || changes_in_value(options)
}

/// Whether each column of a balance report with `options` is a change in
/// value, worked out from the balances at each column's end
/// (`--valuechange`, `--gain`), rather than a sum of postings.
pub(super) fn changes_in_value(options: &ReportOptions) -> bool {
    matches!(
        options.calculation,
        Calculation::ValueChange | Calculation::Gain
    )
}

/// The periods whose last days `end` values postings on (hledger's
/// `postingperiodend`).
pub(super) struct Periods {
    /// Contiguous, in date order.
    spans: Vec<DateSpan>,
    /// Whether the report has an interval.
    interval: bool,
}

impl Periods {
    /// `spans` (contiguous, in date order), split by an interval or not.
    pub(super) fn new(spans: &[DateSpan], interval: bool) -> Self {
        Self {
            spans: spans.to_vec(),
            interval,
        }
    }

    /// The last day of the period `date` is in. Without an interval, the
    /// last span's last day; with one, the last day of the span holding
    /// `date`, of the last span for a later date, or the day before the
    /// first span for an earlier one. `date` itself when there are no
    /// spans (then no posting is reported).
    fn last_day(&self, date: &str) -> String {
        let (Some(first), Some(last)) = (self.spans.first(), self.spans.last()) else {
            return date.to_string();
        };
        if !self.interval {
            return add_days(&last.end, -1);
        }
        match self
            .spans
            .partition_point(|span| span.start.as_str() <= date)
            .checked_sub(1)
        {
            None => add_days(&first.start, -1),
            Some(k) => add_days(&self.spans[k].end, -1),
        }
    }
}

/// How a report values amounts, over one journal's prices.
pub(super) struct Valuer<'a> {
    db: PriceDb,
    valuation: &'a Valuation,
    today: &'a str,
    /// The earliest `P` directive's date.
    first_price: Option<String>,
    styles: BTreeMap<Commodity, AmountStyle>,
    periods: Periods,
}

impl<'a> Valuer<'a> {
    /// The valuer `options` ask for over `journal`, `end` valuing at the
    /// ends of `periods`; `None` when they don't value amounts.
    pub(super) fn of(
        journal: &Journal,
        options: &'a ReportOptions,
        periods: Periods,
    ) -> Option<Self> {
        let valuation = options.valuation.as_ref()?;
        Some(Self {
            db: PriceDb::from_source(&journal.prices),
            valuation,
            today: &options.today,
            first_price: journal
                .prices
                .iter()
                .map(|price| price.date())
                .min()
                .map(str::to_string),
            styles: crate::lots::config::canonical_styles(journal),
            periods,
        })
    }

    /// The valuer of a report showing `txns`, as hledger values `print`'s
    /// and `aregister`'s transactions: over the report's own span, the
    /// requested period with its open ends filled from `txns`' dates (both
    /// dates, with an interval) and, for `end`, the latest `P` date on or
    /// before today. `None` when `options` don't value amounts.
    ///
    /// # Errors
    /// What [`ReportOptions::span`] refuses.
    pub(super) fn over<'t>(
        journal: &Journal,
        options: &'a ReportOptions,
        txns: impl IntoIterator<Item = &'t Transaction>,
    ) -> Result<Option<Self>, CommandError> {
        if options.valuation.is_none() {
            return Ok(None);
        }
        let interval = options.interval.is_some();
        let dates = JournalDates {
            range: if interval {
                DataRange::of_both_dates(txns)
            } else {
                DataRange::of_transactions(txns, options.date2)
            },
            last_price: JournalDates::last_price_of(journal, &options.today),
        };
        let span = options.span(&dates)?;
        Ok(Self::of(
            journal,
            options,
            Periods::new(span.columns(), interval),
        ))
    }

    /// The day a posting is valued on: `primary` is its own date (else its
    /// transaction's), `reported` the date the report places it on (with
    /// `--date2`, its secondary date).
    pub(super) fn day(&self, primary: &str, reported: &str) -> String {
        match &self.valuation.date {
            ValuationDate::Then => primary.to_string(),
            ValuationDate::End => self.periods.last_day(reported),
            ValuationDate::Now => self.today.to_string(),
            ValuationDate::At(date) => date.clone(),
        }
    }

    /// The commodity `from` is valued in on `date`; `None` when it is left
    /// as it is.
    fn target(&self, from: &Commodity, date: &str) -> Option<Commodity> {
        let to = match &self.valuation.commodity {
            Some(to) => Commodity(to.clone()),
            None => {
                let as_of = match &self.first_price {
                    Some(first) if first.as_str() <= date => date,
                    _ => ANY_DATE,
                };
                self.db.lookup(from, as_of)?.commodity.clone()
            }
        };
        (&to != from).then_some(to)
    }

    /// What `quantity` of `from` is worth on `date`; `None` when it is left
    /// as it is.
    fn value(
        &self,
        from: &Commodity,
        quantity: Dec,
        date: &str,
    ) -> Result<Option<Value>, CommandError> {
        let Some(to) = self.target(from, date) else {
            return Ok(None);
        };
        let converted = self
            .db
            .graph_at(date)
            .value(quantity, from, &to, VALUE_PLACES)
            .map_err(overflow)?;
        Ok(converted.map(|converted| Value {
            places: if converted.exact {
                let style = self.styles.get(&to).map_or(0, |style| style.precision);
                style.max(converted.quantity.places)
            } else {
                MAX_DISPLAY_PLACES
            },
            own_places: if converted.exact {
                converted.quantity.normalized().places
            } else {
                MAX_DISPLAY_PLACES
            },
            commodity: to,
            quantity: converted.quantity,
        }))
    }

    /// `cell` valued on `date`, with the precisions its amounts look zero
    /// at: a valued amount's are the places it shows, the rest's
    /// `precisions`'.
    pub(super) fn cell(
        &self,
        cell: &MixedAmount,
        precisions: &Precisions,
        date: &str,
    ) -> Result<(MixedAmount, Precisions), CommandError> {
        let mut valued = MixedAmount::new();
        let mut valued_precisions = Precisions::default();
        for (commodity, quantity) in cell.iter() {
            match self.value(commodity, *quantity, date)? {
                Some(value) => {
                    valued
                        .accumulate(&value.commodity, value.quantity)
                        .map_err(overflow)?;
                    valued_precisions.raise(&value.commodity, value.places);
                }
                None => {
                    valued.accumulate(commodity, *quantity).map_err(overflow)?;
                    valued_precisions.raise_from(precisions, commodity);
                }
            }
        }
        Ok((valued, valued_precisions))
    }

    /// A posting's amounts valued (see [`Self::day`] for `primary` and
    /// `reported`).
    pub(super) fn posting(
        &self,
        amount: &MixedAmount,
        precisions: &Precisions,
        primary: &str,
        reported: &str,
    ) -> Result<(MixedAmount, Precisions), CommandError> {
        self.cell(amount, precisions, &self.day(primary, reported))
    }

    /// `amount` valued on `date`, as `print` writes it: in the commodity's
    /// style but at the value's own places, as hledger values with its
    /// styles unrounded and `print` never rounds them (checked on hledger
    /// 2.0.99, 2026-12-21: `€100` at `P € $1.25` prints `$125` beside
    /// `commodity $1,000.00`); unchanged when it is left as it is.
    pub(super) fn amount(&self, amount: &Amount, date: &str) -> Result<Amount, CommandError> {
        let Some(value) = self.value(&amount.commodity, amount.quantity, date)? else {
            return Ok(amount.clone());
        };
        let style = self
            .styles
            .get(&value.commodity)
            .cloned()
            .unwrap_or(AmountStyle {
                side: CommoditySide::Left,
                spaced: false,
                decimal_mark: Some('.'),
                digit_groups: None,
                precision: 0,
            });
        Ok(Amount {
            commodity: value.commodity,
            quantity: value.quantity,
            style: AmountStyle {
                precision: value.own_places,
                ..style
            },
            cost: None,
            lot: None,
            commodity_as_written: None,
        })
    }
}

/// An amount's value.
struct Value {
    /// What it is valued in.
    commodity: Commodity,
    quantity: Dec,
    /// The places it shows in a report that styles its amounts (hledger's
    /// `amountSetFullPrecisionUpTo`, then the styles rounded): all it has,
    /// and at least its commodity's style's; [`MAX_DISPLAY_PLACES`] when it
    /// doesn't end.
    places: u32,
    /// The places of its own digits, normalised, as `print` shows it;
    /// [`MAX_DISPLAY_PLACES`] when it doesn't end.
    own_places: u32,
}

#[cfg(test)]
mod tests;
