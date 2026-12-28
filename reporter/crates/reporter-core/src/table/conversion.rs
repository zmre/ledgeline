//! What a report at cost or market value converted its amounts to, so a
//! chart of it can tell a second currency from amounts that had nothing to
//! convert with.
//!
//! `bal expenses -B` prints `$120.00` and `3 GBP` alike when the pounds were
//! written with no cost. The table alone doesn't say which of the two is the
//! answer and which is left over; the journals do. A commodity counts as
//! converted to when:
//!
//! - `-X COMM` (or `--value=…,COMM`) names it;
//! - at cost (`-B`, `--value=cost`), it is what a posting the query matches
//!   cost: a written `@`, `@@` or `{}`, or the cost hledger infers for an
//!   entry balanced by two commodities;
//! - at market value (`-V`, `--value=…`, `--gain`), a `P` directive prices
//!   one of the matched commodities (or, with `-B` too, their costs) in it.
//!
//! The report's dates aren't considered: what an account's amounts convert to
//! doesn't depend on the period, and an interval widens the period anyway.

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::implied_costs::infer_transaction;
use ledgeline_core::model::{Journal, Posting, Transaction};
use ledgeline_core::report_options::{Command, ReportOptions, Valuation};
use ledgeline_core::wire::{account_tag_map, inherited_account_tags};

use super::DataTable;
use crate::root::Inputs;
use crate::spec::HledgerSpec;

/// How a report converted its amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conversion {
    /// To what they cost (`-B`).
    Cost,
    /// To their market value (`-V`, `-X`, `--value`, `--gain`).
    Value,
    /// To cost, then market value (`-B -V`).
    CostThenValue,
}

/// A report's conversion, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// How.
    pub by: Conversion,
    /// The commodity the report asked for by name (`-X COMM`).
    pub target: Option<String>,
    /// The table's commodities that amounts were converted to, in the
    /// table's order. The table's others are amounts with no cost or price.
    /// Empty only when a named [`target`](Self::target) is nowhere in the
    /// table.
    pub into: Vec<String>,
}

impl DataTable {
    /// This table of `spec`'s, knowing what its amounts were converted to
    /// ([`DataTable::converted`]). `today` as for
    /// [`HledgerSpec::report_options`].
    ///
    /// Only a table of several commodities is worked out: with one there is
    /// nothing to tell apart, and reading the journals again isn't free.
    #[must_use]
    pub fn with_conversion(self, spec: &HledgerSpec, inputs: &Inputs, today: &str) -> Self {
        let converted = self.conversion_of(spec, inputs, today);
        Self { converted, ..self }
    }

    fn conversion_of(&self, spec: &HledgerSpec, inputs: &Inputs, today: &str) -> Option<Converted> {
        let commodities = self.commodities();
        if commodities.len() < 2 {
            return None;
        }
        // hledger can answer a query this reading refuses: then nothing is
        // known about the conversion.
        let options = spec.report_options(today).ok()?;
        let by = match (options.cost, &options.valuation) {
            (None, None) => return None,
            (Some(_), None) => Conversion::Cost,
            (None, Some(_)) => Conversion::Value,
            (Some(_), Some(_)) => Conversion::CostThenValue,
        };
        let target = options.valuation.as_ref().and_then(|v| v.commodity.clone());
        let wanted = match &target {
            Some(target) => BTreeSet::from([target.clone()]),
            None => converted_to(inputs, &options),
        };
        let into: Vec<String> = commodities
            .into_iter()
            .filter(|c| wanted.contains(*c))
            .map(str::to_string)
            .collect();
        (target.is_some() || !into.is_empty()).then_some(Converted { by, target, into })
    }

    /// The commodities amounts were converted to, when the report converted
    /// any (see [`Converted::into`]).
    fn converted_into(&self) -> Option<&[String]> {
        self.converted
            .as_ref()
            .map(|c| c.into.as_slice())
            .filter(|into| !into.is_empty())
    }

    /// Whether a display of one commodity may show `commodity`: any of the
    /// table's, but in a report that converted its amounts only what they
    /// were converted to.
    #[must_use]
    pub fn is_shown_commodity(&self, commodity: &str) -> bool {
        self.converted_into()
            .is_none_or(|into| into.iter().any(|c| c == commodity))
    }

    /// The commodities of amounts with no cost or price, left as they were in
    /// a report that converted the rest.
    #[must_use]
    pub fn unconverted(&self) -> Vec<&str> {
        self.commodities()
            .into_iter()
            .filter(|c| !self.is_shown_commodity(c))
            .collect()
    }
}

/// What a report with `options` over `inputs` converts amounts to, when it
/// doesn't name a commodity.
fn converted_to(inputs: &Inputs, options: &ReportOptions) -> BTreeSet<String> {
    let mut from = BTreeSet::new();
    let mut into = BTreeSet::new();
    for parsed in inputs.parsed() {
        for (commodity, cost) in matched_amounts(&parsed.journal, options) {
            from.insert(commodity);
            if options.cost.is_some() {
                into.extend(cost);
            }
        }
    }
    if !matches!(
        options.valuation,
        Some(Valuation {
            commodity: None,
            ..
        })
    ) {
        return into;
    }
    from.extend(into.iter().cloned());
    for parsed in inputs.parsed() {
        into.extend(
            parsed
                .journal
                .prices
                .iter()
                .filter(|price| from.contains(&price.commodity().0))
                .map(|price| price.target().0.clone())
                .collect::<BTreeSet<_>>(),
        );
    }
    into
}

/// The commodities of the amounts a report with `options` reads from
/// `journal`, each with what it cost, when it cost something else.
fn matched_amounts(
    journal: &Journal,
    options: &ReportOptions,
) -> BTreeMap<String, BTreeSet<String>> {
    let account_tags = account_tag_map(&journal.accounts);
    let inherited = |posting: &Posting| inherited_account_tags(&posting.account, &account_tags);
    // `--pivot` and `--alias` match account terms on names the journal
    // doesn't hold: then every posting counts.
    let by_account = options.pivot.is_none() && options.aliases.is_empty();
    // `print` and `aregister` show a transaction whole when one posting
    // matches, and `--related` shows the others.
    let whole = options.related || matches!(options.command, Command::Print | Command::Aregister);
    let matches = |txn: &Transaction, posting: &Posting| {
        !by_account || options.query.matches(txn, posting, &inherited)
    };
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for txn in &journal.transactions {
        // hledger infers these costs on every read.
        let costed = infer_transaction(txn);
        let txn = costed.as_ref().unwrap_or(txn);
        let any = whole && txn.postings.iter().any(|p| matches(txn, p));
        for amount in txn
            .postings
            .iter()
            .filter(|posting| any || (!whole && matches(txn, posting)))
            .flat_map(|posting| &posting.amounts)
            .filter(|amount| whole || options.query.keeps_amount(amount))
        {
            let costs = found.entry(amount.commodity.0.clone()).or_default();
            if let Ok((cost, _)) = amount.at_cost_basis()
                && *cost != amount.commodity
            {
                costs.insert(cost.0.clone());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
