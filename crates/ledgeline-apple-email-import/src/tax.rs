//! Splitting a receipt's one tax figure over its items.
//!
//! Proportional with largest-remainder rounding: each item gets
//! `tax × price / subtotal`, floored to the cent, and the cents left over go
//! one each to the items with the largest remainders (the earlier item on a
//! tie). The shares always add up to the tax exactly, none is negative, and
//! the same receipt always splits the same way.

use crate::receipt::Cents;

/// Each price's share of `tax`, in the same order.
///
/// A zero subtotal (all items free) gives every item a zero share; a receipt
/// with tax on a zero subtotal is rejected before this is called.
#[must_use]
pub fn apportion(tax: Cents, prices: &[Cents]) -> Vec<Cents> {
    let subtotal: i128 = prices.iter().map(|p| i128::from(p.0.max(0))).sum();
    if subtotal == 0 || tax.0 <= 0 {
        return vec![Cents::ZERO; prices.len()];
    }
    let tax = i128::from(tax.0);
    let exact: Vec<(i128, i128)> = prices
        .iter()
        .map(|p| {
            let scaled = tax * i128::from(p.0.max(0));
            (scaled / subtotal, scaled % subtotal)
        })
        .collect();
    let floored: i128 = exact.iter().map(|(share, _)| share).sum();
    let leftover = usize::try_from(tax - floored).unwrap_or(0);
    let mut by_remainder: Vec<usize> = (0..prices.len()).collect();
    by_remainder.sort_by(|a, b| exact[*b].1.cmp(&exact[*a].1).then(a.cmp(b)));
    let bumped: Vec<usize> = by_remainder.into_iter().take(leftover).collect();
    exact
        .iter()
        .enumerate()
        .map(|(i, (share, _))| {
            let bump = i128::from(bumped.contains(&i));
            Cents(i64::try_from(share + bump).unwrap_or(i64::MAX))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn c(values: &[i64]) -> Vec<Cents> {
        values.iter().copied().map(Cents).collect()
    }

    #[test]
    fn a_four_item_receipt_splits_by_price() {
        // $14.99 + $2.99 + $6.99 + $3.49, $1.49 tax.
        let shares = apportion(Cents(149), &c(&[1499, 299, 699, 349]));
        // Floors 78/15/36/18 leave 2¢, which go to the .654 and .596
        // remainders.
        assert_eq!(shares, c(&[78, 16, 37, 18]));
        assert_eq!(shares.iter().sum::<Cents>(), Cents(149));
    }

    #[test]
    fn leftover_cents_go_to_the_largest_remainders_then_the_first() {
        assert_eq!(apportion(Cents(10), &c(&[100, 100, 100])), c(&[4, 3, 3]));
        assert_eq!(apportion(Cents(16), &c(&[199, 199])), c(&[8, 8]));
        assert_eq!(apportion(Cents(1), &c(&[100, 300])), c(&[0, 1]));
    }

    #[test]
    fn free_items_and_no_tax_get_nothing() {
        assert_eq!(apportion(Cents(0), &c(&[100, 200])), c(&[0, 0]));
        assert_eq!(apportion(Cents(8), &c(&[0, 199])), c(&[0, 8]));
        assert_eq!(apportion(Cents(8), &c(&[0, 0])), c(&[0, 0]));
        assert_eq!(apportion(Cents(8), &[]), vec![]);
    }

    proptest! {
        #[test]
        fn shares_add_up_exactly_and_are_never_negative(
            prices in proptest::collection::vec(0i64..1_000_000, 1..12),
            tax in 0i64..500_000,
        ) {
            let prices = c(&prices);
            let shares = apportion(Cents(tax), &prices);
            prop_assert_eq!(shares.len(), prices.len());
            prop_assert!(shares.iter().all(|s| s.0 >= 0));
            let subtotal: i64 = prices.iter().map(|p| p.0).sum();
            if subtotal > 0 {
                prop_assert_eq!(shares.iter().sum::<Cents>(), Cents(tax));
            }
            // Each share is within a cent of its exact proportion.
            for (share, price) in shares.iter().zip(&prices) {
                if subtotal > 0 {
                    let exact = i128::from(tax) * i128::from(price.0);
                    let lo = exact / i128::from(subtotal);
                    prop_assert!(i128::from(share.0) == lo || i128::from(share.0) == lo + 1);
                }
            }
        }

        #[test]
        fn a_free_item_never_takes_tax(
            prices in proptest::collection::vec(1i64..100_000, 1..6),
            tax in 0i64..10_000,
        ) {
            let with_free: Vec<Cents> = std::iter::once(Cents(0)).chain(c(&prices)).collect();
            prop_assert_eq!(apportion(Cents(tax), &with_free)[0], Cents(0));
        }
    }
}
