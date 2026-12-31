//! The journal view's insights under a commodity choice: the Commodities
//! control on Home, the journal page's Insights panel.
//!
//! As recorded, the insights keep every commodity apart: one set of big
//! numbers per commodity, a chart of one commodity at a time, never a sum
//! across them. That stays the default. A [`Conversion`] (a filter, at cost,
//! or Show in one commodity) is read the way the reports read it
//! ([`crate::reports::conversion`]):
//!
//! - **Activity**, the big numbers and the charts, is a flow: each posting is
//!   valued at its own date, as hledger's `--value=then` does. What no price
//!   reaches stays in its own commodity, as `hledger -X` keeps it, and is
//!   named in [`ShownInsights::meta`].
//! - **Balances** ([`super::cash`]) are balances, valued at their as-of date.
//!
//! # Signs
//!
//! A revenue or expense amount takes its display sign from the commodity it
//! was RECORDED in ([`super::series`]), before it is converted: a target with
//! no income of its own would otherwise show income as negative. So the shown
//! amounts carry their display sign already, and the view applies none.
//!
//! # Styles
//!
//! A shown amount displays in its commodity's style as recorded (the first
//! amount of it in display order, else in the journal), never in the many
//! decimals a converted quantity has.

use std::collections::HashMap;

use super::filter::JournalFilter;
use super::series::{Categories, JournalView, display_qty};
use super::wire::default_style;
use crate::decimal::DecError;
use crate::model::{Amount, AmountStyle, Commodity, Posting, Transaction};
use crate::reports::conversion::admit;
use crate::reports::{
    CommodityTally, Conversion, Converter, MixedAmount, ReportCommodities, ReportError, ReportMeta,
    ReportPrices, RootCategory, effective_date,
};

/// What each posting's amounts read as under a [`Conversion`]: the table a
/// [`JournalView`] reads in place of the postings' own
/// ([`JournalView::shown`]).
#[derive(Debug, Clone, Default)]
pub struct ShownAmounts {
    /// Position → one list per posting of that transaction, in posting order.
    by_position: HashMap<u32, Vec<Vec<Amount>>>,
    /// Each shown commodity's display style, as recorded.
    styles: HashMap<Commodity, AmountStyle>,
}

impl ShownAmounts {
    /// The amounts shown for the `at`-th posting of the transaction at
    /// `position`.
    pub(super) fn get(&self, position: u32, at: usize) -> Option<&[Amount]> {
        self.by_position
            .get(&position)
            .and_then(|postings| postings.get(at))
            .map(Vec::as_slice)
    }

    /// The style `commodity` displays with.
    pub(super) fn style(&self, commodity: &Commodity) -> Option<&AmountStyle> {
        self.styles.get(commodity)
    }
}

/// One filtered view's insights under a [`Conversion`].
#[derive(Debug, Clone)]
pub struct ShownInsights {
    /// The amounts to read, or `None` when the conversion changes nothing.
    pub amounts: Option<ShownAmounts>,
    /// What the view can be filtered by and shown in: its included postings'
    /// commodities.
    pub commodities: ReportCommodities,
    /// What no price reached, and the costs that stood in for prices.
    pub meta: ReportMeta,
    /// The one commodity the view is shown in, when there is one, which the
    /// summary leads with ([`super::series::Summary::led_by`]).
    pub shown_in: Option<Commodity>,
}

impl ShownInsights {
    /// `view`, reading these amounts.
    #[must_use]
    pub fn view<'a>(&'a self, view: JournalView<'a>) -> JournalView<'a> {
        JournalView {
            shown: self.amounts.as_ref(),
            ..view
        }
    }
}

/// The transactions at `positions` (display order) under `filter`, read as
/// `conversion` asks: see the module doc. The postings `filter` doesn't count
/// are kept as recorded, since no figure reads them.
///
/// # Errors
/// [`ReportError::Unconvertible`] when the Show in target converts nothing
/// the view holds, at its latest date; [`ReportError::Decimal`] on overflow.
pub fn shown_insights(
    view: JournalView<'_>,
    positions: &[u32],
    filter: &JournalFilter,
    prices: &ReportPrices,
    conversion: &Conversion,
) -> Result<ShownInsights, ReportError> {
    let journal = view.journal;
    let identity = conversion.is_identity();
    let mut tally = CommodityTally::default();
    let mut converter = Converter::new(conversion, prices);
    let mut categories = Categories::new(view.classes);
    let mut by_position: HashMap<u32, Vec<Vec<Amount>>> = HashMap::new();
    let mut shown_commodities: Vec<Commodity> = Vec::new();
    let mut latest: Option<&str> = None;
    for &position in positions {
        let txn = &journal.transactions[position as usize];
        let mut shown = Vec::with_capacity(if identity { 0 } else { txn.postings.len() });
        let counted = filter.counted(journal, position);
        for (k, own) in txn.postings.iter().enumerate() {
            let Some(posting) = counted.posting(k) else {
                if !identity {
                    shown.push(own.amounts.clone());
                }
                continue;
            };
            let account = posting.account.0.as_str();
            tally.note(posting, conversion)?;
            let date = effective_date(txn, posting);
            latest = Some(latest.map_or(date, |seen| seen.max(date)));
            if identity {
                continue;
            }
            let figure = if converter.keeps(posting) {
                let category = categories.of(account);
                shown_flow(&mut converter, view, posting, date, category)?
            } else {
                MixedAmount::new()
            };
            let amounts: Vec<Amount> = figure
                .iter()
                .map(|(commodity, quantity)| {
                    if !shown_commodities.contains(commodity) {
                        shown_commodities.push(commodity.clone());
                    }
                    Amount {
                        commodity: commodity.clone(),
                        quantity: *quantity,
                        style: default_style(),
                        cost: None,
                        lot: None,
                        commodity_as_written: None,
                    }
                })
                .collect();
            shown.push(amounts);
        }
        if !identity {
            by_position.insert(position, shown);
        }
    }
    let dates: Vec<&str> = latest.into_iter().collect();
    admit(&tally, conversion, prices, &dates)?;
    let commodities = tally.commodities(prices, &dates)?;
    if identity {
        return Ok(ShownInsights {
            amounts: None,
            commodities,
            meta: ReportMeta::default(),
            shown_in: None,
        });
    }
    let styles = shown_commodities
        .into_iter()
        .map(|commodity| {
            let style = recorded_style(view, positions, &journal.transactions, &commodity);
            (commodity, style)
        })
        .collect();
    Ok(ShownInsights {
        amounts: Some(ShownAmounts {
            by_position,
            styles,
        }),
        commodities,
        meta: converter.meta(),
        shown_in: converter.shown_in(),
    })
}

/// `posting`'s kept amounts as a flow at `date`, with the display sign of
/// the commodity each was recorded in applied first.
fn shown_flow(
    converter: &mut Converter<'_>,
    view: JournalView<'_>,
    posting: &Posting,
    date: &str,
    category: RootCategory,
) -> Result<MixedAmount, DecError> {
    let flips = |amount: &Amount| {
        let signs = view.signs.get(&amount.commodity.0);
        display_qty(amount.quantity, category, signs) != amount.quantity
    };
    let mut figure = MixedAmount::new();
    let Some(first) = posting.amounts.first() else {
        return Ok(figure);
    };
    let flip = flips(first);
    if posting.amounts.iter().all(|amount| flips(amount) == flip) {
        converter.flow(posting, date, &mut figure)?;
        return if flip { figure.ma_neg() } else { Ok(figure) };
    }
    // Commodities with opposite conventions in one posting: each on its own.
    for amount in &posting.amounts {
        let single = Posting {
            amounts: vec![amount.clone()],
            ..posting.clone()
        };
        let mut part = MixedAmount::new();
        converter.flow(&single, date, &mut part)?;
        let part = if flips(amount) { part.ma_neg()? } else { part };
        figure.ma_add_assign(&part)?;
    }
    Ok(figure)
}

/// `commodity`'s display style as recorded: its first amount among
/// `positions` in display order, else in `transactions`, else the default.
fn recorded_style(
    view: JournalView<'_>,
    positions: &[u32],
    transactions: &[Transaction],
    commodity: &Commodity,
) -> AmountStyle {
    let in_view = positions
        .iter()
        .flat_map(|&position| &transactions[position as usize].postings);
    in_view
        .chain(transactions.iter().flat_map(|txn| &txn.postings))
        .flat_map(|posting| &posting.amounts)
        .find(|amount| amount.commodity == *commodity)
        .map_or_else(default_style, |amount| view.declared.display_style(amount))
}
