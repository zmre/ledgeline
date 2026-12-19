//! `MixedAmount` — a multi-commodity amount (`commodity → exact quantity`).
//!
//! Port of the `MixedAmount = Map<string, Dec>` operations in
//! `web/src/lib/domain/money.ts` (`maAdd`/`maNeg`/`maIsZero`). Backed by a
//! `BTreeMap<Commodity, Dec>` so iteration is deterministic (lexical by
//! commodity). Following the TS contract, a commodity that nets to exactly zero
//! is dropped from results — the empty map is the additive identity.
//!
//! `Dec` equality/ordering is by numeric value, so two `MixedAmount`s comparing
//! equal may still carry different `mantissa`/`places` representations; the
//! golden tests canonicalize (strip trailing zeros) before comparing wire
//! numbers.

use crate::decimal::{Dec, DecError};
use crate::model::Commodity;
use std::collections::BTreeMap;

/// A commodity-keyed bag of exact quantities, zero commodities dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MixedAmount(BTreeMap<Commodity, Dec>);

impl MixedAmount {
    /// The empty (zero) mixed amount.
    #[must_use]
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// A single-commodity amount. A zero quantity yields the empty map (matching
    /// the zero-dropping contract).
    #[must_use]
    pub fn single(commodity: Commodity, qty: Dec) -> Self {
        let mut map = BTreeMap::new();
        if !qty.is_zero() {
            map.insert(commodity, qty);
        }
        Self(map)
    }

    /// True when no commodity is present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// True when every commodity is exactly zero (`maIsZero`). Because results
    /// drop zeros, an empty map is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.0.values().all(Dec::is_zero)
    }

    /// This commodity's quantity, if present.
    #[must_use]
    pub fn get(&self, commodity: &Commodity) -> Option<Dec> {
        self.0.get(commodity).copied()
    }

    /// Iterate `(commodity, quantity)` pairs in lexical commodity order.
    pub fn iter(&self) -> impl Iterator<Item = (&Commodity, &Dec)> {
        self.0.iter()
    }

    /// Add `qty` into `commodity` in place, **without** pruning zeros — callers
    /// prune once at the end, matching `accountTotals`' single final sweep.
    ///
    /// The already-present case — every call after the first for a commodity,
    /// which on a real journal is nearly all of them — costs ONE tree descent
    /// and no allocation. A `get` followed by an `insert` walked the tree twice
    /// and cloned the key's `String` for a slot that already held it; only a
    /// genuinely new commodity pays for the key now.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn accumulate(&mut self, commodity: &Commodity, qty: Dec) -> Result<(), DecError> {
        match self.0.get_mut(commodity) {
            Some(prev) => *prev = prev.add(qty)?,
            None => {
                self.0.insert(commodity.clone(), qty);
            }
        }
        Ok(())
    }

    /// Drop every commodity whose quantity is exactly zero.
    pub fn drop_zeros(&mut self) {
        self.0.retain(|_, qty| !qty.is_zero());
    }

    /// Add `other` into `self` commodity-wise, dropping the commodities that net
    /// to zero — [`MixedAmount::ma_add`] without its clone of the accumulator.
    ///
    /// The zero-pruning is what separates this from a bare
    /// [`MixedAmount::accumulate`] loop, and it has to happen HERE rather than
    /// once at the end: a commodity that nets to zero and is later re-added must
    /// come back at the new addend's scale, exactly as `maAdd` gives it.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn ma_add_assign(&mut self, other: &MixedAmount) -> Result<(), DecError> {
        for (commodity, qty) in &other.0 {
            self.accumulate(commodity, *qty)?;
        }
        self.drop_zeros();
        Ok(())
    }

    /// Commodity-wise sum; zero commodities dropped from the result (`maAdd`).
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn ma_add(&self, other: &MixedAmount) -> Result<MixedAmount, DecError> {
        let mut out = self.clone();
        out.ma_add_assign(other)?;
        Ok(out)
    }

    /// Multiply every commodity by `factor`, dropping the commodities that
    /// become zero.
    ///
    /// The `MixedAmount`-level companion to [`Dec::mul`], added for the
    /// projection engine's stepwise growth: a scenario line's amount is scaled by
    /// `1 + rate` once per completed growth unit, and doing that a commodity at a
    /// time in the caller is how a second, subtly different scaling loop gets
    /// written the next time something needs one.
    ///
    /// **This is not [`MixedAmount::ma_neg`] with a factor.** `ma_neg` does not
    /// prune and does not renormalize, because its callers feed it balances whose
    /// wire representation must not move. [`Dec::mul`] normalizes (it strips
    /// trailing zeros, as hledger's products show), so a scaled amount's `places`
    /// is the product's own natural scale and NOT the input's — `$4200.00 × 1.02`
    /// is `4284`, scale 0, not `4284.00`. A caller that needs the input's
    /// precision back asks for it explicitly with [`Dec::rounded`]; the
    /// projection engine does exactly that at every growth step, which is what
    /// makes a stepped figure a number a user could have typed.
    ///
    /// Scaling the empty amount yields the empty amount, and so does scaling by
    /// zero — the additive identity is preserved in both directions.
    ///
    /// # Errors
    /// Returns [`DecError`] on decimal overflow.
    pub fn ma_scale(&self, factor: Dec) -> Result<MixedAmount, DecError> {
        let mut out = BTreeMap::new();
        for (commodity, qty) in &self.0 {
            let scaled = qty.mul(factor)?;
            if !scaled.is_zero() {
                out.insert(commodity.clone(), scaled);
            }
        }
        Ok(MixedAmount(out))
    }

    /// Negate every commodity (`maNeg`). Does not prune (inputs are already
    /// zero-free in practice).
    ///
    /// # Errors
    /// Returns [`DecError`] if a mantissa is `i128::MIN`.
    pub fn ma_neg(&self) -> Result<MixedAmount, DecError> {
        let mut out = BTreeMap::new();
        for (commodity, qty) in &self.0 {
            out.insert(commodity.clone(), qty.neg()?);
        }
        Ok(MixedAmount(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(symbol: &str) -> Commodity {
        Commodity(symbol.into())
    }

    fn ma(entries: &[(&str, Dec)]) -> MixedAmount {
        let mut out = MixedAmount::new();
        for (symbol, qty) in entries {
            out.accumulate(&c(symbol), *qty).unwrap();
        }
        out
    }

    /// `ma_add` is now `clone` + [`MixedAmount::ma_add_assign`], so the two must
    /// agree exactly — including on the REPRESENTATION, not just the value.
    #[test]
    fn ma_add_assign_matches_ma_add_including_scale() {
        let cases = [
            (
                vec![("$", Dec::new(1000, 2))],
                vec![("$", Dec::new(250, 2))],
            ),
            // Nets to zero: the commodity has to be dropped, not kept at zero.
            (
                vec![("$", Dec::new(500, 2))],
                vec![("$", Dec::new(-500, 2))],
            ),
            // Disjoint commodities merge.
            (
                vec![("$", Dec::new(1, 0))],
                vec![("EUR", Dec::new(2, 0)), ("AAPL", Dec::new(3, 0))],
            ),
            // Adding into the empty accumulator keeps the addend's scale.
            (vec![], vec![("$", Dec::new(3000, 3))]),
            (vec![("$", Dec::new(0, 4))], vec![("$", Dec::new(30, 1))]),
        ];
        for (left, right) in cases {
            let (a, b) = (ma(&left), ma(&right));
            let mut in_place = a.clone();
            in_place.ma_add_assign(&b).unwrap();
            let cloned = a.ma_add(&b).unwrap();
            assert_eq!(in_place, cloned, "{left:?} + {right:?}");
            let representations = |m: &MixedAmount| {
                m.iter()
                    .map(|(commodity, qty)| (commodity.clone(), qty.mantissa, qty.places))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                representations(&in_place),
                representations(&cloned),
                "{left:?} + {right:?} representation"
            );
        }
    }

    /// `ma_scale` is exact and per-commodity, and it normalizes exactly as
    /// [`Dec::mul`] does — which is the surprise worth pinning, since a money
    /// amount scaled by a rate does NOT keep the money's scale.
    #[test]
    fn ma_scale_is_exact_per_commodity_and_normalizes_like_dec_mul() {
        // $4200.00 × 1.02 = $4284, and `mul` strips the trailing zeros.
        let scaled = ma(&[("$", Dec::new(420_000, 2))])
            .ma_scale(Dec::new(102, 2))
            .unwrap();
        let (_, qty) = scaled.iter().next().unwrap();
        assert_eq!((qty.mantissa, qty.places), (4284, 0));
        // …and `rounded` is how the projection engine gets the cents back.
        assert_eq!(
            (
                qty.rounded(2).unwrap().mantissa,
                qty.rounded(2).unwrap().places
            ),
            (428_400, 2)
        );

        // Every commodity is scaled, independently and exactly.
        let mixed = ma(&[("$", Dec::new(1000, 2)), ("EUR", Dec::new(333, 2))]);
        let doubled = mixed.ma_scale(Dec::new(2, 0)).unwrap();
        assert_eq!(
            doubled,
            ma(&[("$", Dec::new(2000, 2)), ("EUR", Dec::new(666, 2))])
        );

        // A fractional factor keeps every digit the product has: 3.33 × 1.035
        // is 3.44655 exactly, NOT a rounded 3.45.
        let grown = ma(&[("EUR", Dec::new(333, 2))])
            .ma_scale(Dec::new(1035, 3))
            .unwrap();
        let (_, qty) = grown.iter().next().unwrap();
        assert_eq!((qty.mantissa, qty.places), (344_655, 5));
    }

    /// Scaling cannot invent a commodity, in either direction: the empty amount
    /// stays empty, and a factor of zero empties a non-empty one rather than
    /// leaving zeros behind (the additive-identity contract).
    #[test]
    fn ma_scale_preserves_emptiness_and_drops_zeros() {
        assert!(
            MixedAmount::new()
                .ma_scale(Dec::new(103, 2))
                .unwrap()
                .is_empty()
        );
        assert!(
            MixedAmount::new()
                .ma_scale(Dec::new(0, 0))
                .unwrap()
                .is_empty()
        );
        let zeroed = ma(&[("$", Dec::new(1000, 2)), ("EUR", Dec::new(5, 0))])
            .ma_scale(Dec::new(0, 0))
            .unwrap();
        assert!(zeroed.is_empty(), "a zero factor drops every commodity");
        // Scaling by one is the identity on value (though `mul` normalizes).
        let once = ma(&[("$", Dec::new(1050, 2))])
            .ma_scale(Dec::new(1, 0))
            .unwrap();
        assert_eq!(once, ma(&[("$", Dec::new(1050, 2))]));
    }

    /// Pruning has to happen per addition: a commodity that nets to zero and is
    /// then re-added comes back at the NEW addend's scale. Deferring the sweep to
    /// the end would leave the stale scale behind and change the wire output.
    #[test]
    fn a_commodity_that_nets_to_zero_returns_at_the_new_scale() {
        let mut acc = ma(&[("$", Dec::new(500, 3))]);
        acc.ma_add_assign(&ma(&[("$", Dec::new(-500, 3))])).unwrap();
        assert!(acc.is_empty());
        acc.ma_add_assign(&ma(&[("$", Dec::new(30, 1))])).unwrap();
        let (_, qty) = acc.iter().next().unwrap();
        assert_eq!((qty.mantissa, qty.places), (30, 1));
    }
}
