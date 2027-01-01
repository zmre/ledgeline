//! Net worth over time — port of `web/src/lib/reports/netWorth.ts`.
//!
//! One row per asset/liability account clamped to `depth` (natural signs:
//! liabilities negative), one column per bucket; `totals[i]` = net worth at the
//! end of bucket `i` (summed over every asset/liability account, so it is
//! depth-independent — matching `hledger bal type:AL`, whose total does not move
//! with `--depth`).
//! Every commodity is valued to `value_in ?? prices.base_commodity()` via the
//! latest direct `P` directive ≤ the bucket end — where the price set is the
//! journal's explicit `P` directives PLUS the prices inferred from `@`/`@@` cost
//! annotations (matching hledger `--infer-market-prices`). Commodities still
//! without a direct price at a bucket end are SKIPPED for that period (hledger
//! never looks ahead to a later price).
//!
//! `meta.unpriced` reports only what is genuinely unvalued at the AS-OF (latest)
//! period — a commodity held there with no price ≤ that date. It is deliberately
//! NOT the union across every period: a stock first held/priced late has no price
//! at earlier period ends, but that is not something to warn about once it is
//! fully valued at the period the user is looking at (and a stock not held at a
//! period cannot be "unpriced" there at all).

use super::ReportError;
use super::account_types::{AccountType, is_account_type};
use super::aggregate::{at_depth, roll_up};
use super::conversion::{CommodityTally, Conversion, Converted, Converter, ReportPrices, admit};
use super::mixed_amount::MixedAmount;
use super::periods::{Interval, bucket_as_of, last_n_buckets};
use super::prices::{PriceDb, ValuationMeta, infer_market_prices, value_at};
use super::types::{PeriodReport, PeriodRow, ReportMeta, RowKind};
use crate::model::{Commodity, Transaction};
use crate::price_table::PriceSet;
use crate::scope::Entries;
use std::collections::{BTreeMap, BTreeSet, HashMap};

struct BucketData {
    as_of: String,
    /// Asset/liability accounts clamped to the report depth — the report rows.
    rows: BTreeMap<String, MixedAmount>,
    /// Sum of every asset/liability account's own balance — the (unvalued) net
    /// worth. Summed over the accounts themselves rather than over rolled-up
    /// depth-1 roots, so it is genuinely depth-independent and does not read
    /// zero when the typed accounts sit below depth 1 (RPT-1).
    total: MixedAmount,
}

/// Value `ma` in `target` (identity when `None`), collapsing to a single-target
/// `MixedAmount` (empty when the result is zero). Unvalued commodities are
/// recorded in `meta` when a sink is supplied — callers pass one only for the
/// as-of (latest) bucket so the banner reflects what is genuinely unvalued
/// there, not the union of every period's misses (see [`net_worth`]).
///
/// `pub(crate)` because [`crate::projections`] opens its cash and net-worth
/// series on figures that must be denominated exactly as this report's are, and
/// it had grown a second copy of these six lines. It passes no `meta`: a
/// projection has no unpriced banner to fill.
pub(crate) fn valued(
    ma: &MixedAmount,
    target: Option<&Commodity>,
    prices: &PriceDb,
    as_of: &str,
    meta: Option<&mut ValuationMeta>,
) -> Result<MixedAmount, ReportError> {
    match target {
        None => Ok(ma.clone()),
        // `MixedAmount::single` already drops a zero quantity, so this is the
        // empty amount when the valuation comes out zero — no separate branch.
        Some(t) => Ok(MixedAmount::single(
            t.clone(),
            value_at(ma, t, prices, as_of, meta)?,
        )),
    }
}

/// Inputs to [`net_worth`].
#[derive(Debug, Clone)]
pub struct NetWorthOpts<'a> {
    /// Date whose bucket is the last column (INCLUSIVE).
    pub end: &'a str,
    /// Bucketing interval.
    pub interval: Interval,
    /// How many buckets to report, ending at `end`.
    pub count: usize,
    /// Account-depth clamp for the rows (the total is always depth-1 roots).
    pub depth: usize,
    /// Override the valuation target commodity.
    pub value_in: Option<Commodity>,
    /// Declared account types, so asset/liability membership is decided by
    /// effective type rather than by root name.
    pub declared: &'a BTreeMap<String, AccountType>,
}

/// Index of the first bucket whose as-of date is on or after `date`, i.e. the
/// earliest column a posting dated `date` contributes to. `None` when the
/// posting falls after the last column and so appears in no bucket at all.
///
/// `as_ofs` is strictly ascending (see [`net_worth_with_db`]) and every date here
/// is a zero-padded ISO `YYYY-MM-DD`, whose lexical and chronological orders
/// coincide — the same equivalence `account_totals`' own `date > to` bound
/// relies on.
fn first_bucket(as_ofs: &[String], date: &str) -> Option<usize> {
    let index = as_ofs.partition_point(|as_of| as_of.as_str() < date);
    (index < as_ofs.len()).then_some(index)
}

/// Which side of the balance sheet `account` is on, by EFFECTIVE type — `None`
/// when it is in neither and so is not part of net worth at all. Cash is an
/// asset subtype, so `type: C` lands on the asset side.
fn balance_side(account: &str, declared: &BTreeMap<String, AccountType>) -> Option<RowKind> {
    if is_account_type(account, declared, AccountType::Asset) {
        Some(RowKind::Asset)
    } else if is_account_type(account, declared, AccountType::Liability) {
        Some(RowKind::Liability)
    } else {
        None
    }
}

/// The `kind` of every row a roll-up of `members` can produce: each member's
/// side, merged into the member itself and every ancestor of it. An ancestor
/// whose subtree holds both sides is [`RowKind::Mixed`].
///
/// Computed over the same member set the rows are rolled up from, so a row's
/// kind describes exactly the balances summed into it — a clamped
/// `assets` row over an `assets:receivable ; type: L` child says `Mixed`
/// rather than claiming to be an asset it is not wholly made of.
fn row_kinds<'a>(members: impl Iterator<Item = (&'a str, RowKind)>) -> HashMap<String, RowKind> {
    let mut kinds: HashMap<String, RowKind> = HashMap::new();
    for (account, side) in members {
        let prefixes = account
            .match_indices(':')
            .map(|(cut, _)| &account[..cut])
            .chain(std::iter::once(account));
        for prefix in prefixes {
            kinds
                .entry(prefix.to_string())
                .and_modify(|kind| {
                    if *kind != side {
                        *kind = RowKind::Mixed;
                    }
                })
                .or_insert(side);
        }
    }
    kinds
}

/// Net worth per bucket, valued at market prices, with asset/liability rows
/// clamped to `depth`. `value_in` overrides the default target
/// (`base_commodity()` of the combined explicit + inferred prices); when there
/// is no target at all balances are reported unvalued.
///
/// # Errors
/// Returns [`ReportError`] on decimal overflow or bad bucket math.
pub fn net_worth(
    txns: &[Transaction],
    explicit_prices: &(impl PriceSet + ?Sized),
    opts: &NetWorthOpts,
) -> Result<PeriodReport, ReportError> {
    // Explicit `P` directives PLUS prices inferred from `@`/`@@` costs. Inferred
    // go first so an explicit price wins a same-date tie (hledger's precedence).
    let db = PriceDb::with_inferred(&infer_market_prices(txns)?, explicit_prices);
    net_worth_with_db(txns, &db, opts)
}

/// [`net_worth`] over a [`PriceDb`] the caller has already built from exactly
/// what [`net_worth`] combines — the inferred prices beneath the explicit `P`
/// directives — for a caller that values several boxes from it
/// ([`super::insights`], [`crate::projections`]) and so builds it once rather
/// than per call (PERF-5c).
///
/// # Errors
/// As [`net_worth`].
pub(crate) fn net_worth_with_db(
    txns: &[Transaction],
    prices: &PriceDb,
    opts: &NetWorthOpts,
) -> Result<PeriodReport, ReportError> {
    let &NetWorthOpts {
        end,
        interval,
        count,
        depth,
        ref value_in,
        declared,
    } = opts;
    let value_in = value_in.clone();

    let buckets = last_n_buckets(end, interval, count)?;
    let target: Option<Commodity> = value_in.or_else(|| prices.base_commodity().cloned());
    let mut meta = ValuationMeta::default();

    // Each bucket's inclusive as-of date: the bucket's last day, clamped so the
    // final column never overshoots `end`. `last_n_buckets` returns contiguous
    // buckets oldest → newest and `end` lies inside the last one, so this is
    // STRICTLY ASCENDING — which is what lets a posting be placed by binary
    // search and the balances be carried forward as a running prefix sum.
    let as_ofs: Vec<String> = buckets
        .iter()
        .map(|key| bucket_as_of(key, end))
        .collect::<Result<_, ReportError>>()?;

    // ONE pass over every posting, instead of one `account_totals` re-scan per
    // bucket (PERF-5): each posting is added to the FIRST column it belongs to
    // and the running total below carries it into every later one.
    //
    // This reproduces `account_totals(to: as_of)` bit-for-bit, not merely
    // numerically. `Dec::add` is exact and its result scale is
    // `max(self.places, other.places)`, so for a given account+commodity both
    // the value and the wire `mantissa`/`places` are independent of the order
    // the addends arrive in — regrouping them by bucket cannot move a number.
    let mut deltas: Vec<BTreeMap<&str, MixedAmount>> = vec![BTreeMap::new(); as_ofs.len()];
    // Keep asset/liability accounts by effective TYPE — a liability declared
    // `type: L` under a non-English root still belongs in net worth, and a
    // `type: C` cash account still counts as an asset.
    //
    // Filtered BEFORE the roll-up (RPT-2): rolling up first lets a parent net in
    // children of a different effective type, so an `assets ; type: A` parent of
    // an `assets:receivable ; type: L` child produced a row that was neither.
    // Rolling up the members instead keeps every parent row equal to the sum of
    // the asset/liability accounts beneath it. Membership is a pure function of
    // the account name, so it is resolved once per DISTINCT name (~250) rather
    // than once per posting per bucket (PERF-5e).
    // The side is kept (not just a yes/no) because the row `kind` on the wire is
    // decided here too, from the very same test: see [`row_kinds`].
    let mut membership: HashMap<&str, Option<RowKind>> = HashMap::new();
    for txn in txns {
        for posting in &txn.postings {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            let Some(bucket) = first_bucket(&as_ofs, date) else {
                continue;
            };
            let account = posting.account.0.as_str();
            let side = *membership
                .entry(account)
                .or_insert_with(|| balance_side(account, declared));
            if side.is_none() {
                continue;
            }
            let entry = deltas[bucket].entry(account).or_default();
            for amount in &posting.amounts {
                entry.accumulate(&amount.commodity, amount.quantity)?;
            }
        }
    }

    // Running (cumulative) balances, snapshotted at each bucket end.
    let mut running: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    let mut per_bucket: Vec<BucketData> = Vec::with_capacity(as_ofs.len());
    for (index, as_of) in as_ofs.into_iter().enumerate() {
        for (account, delta) in &deltas[index] {
            let entry = running.entry(account).or_default();
            for (commodity, qty) in delta.iter() {
                entry.accumulate(commodity, *qty)?;
            }
        }
        // `account_totals` prunes zero commodities in ONE final sweep, so the
        // running balances must stay unpruned: a commodity that momentarily nets
        // to zero still carries the scale that later additions align to, and
        // dropping it would silently renormalize the wire representation. The
        // prune therefore happens on each bucket's snapshot instead.
        let members: BTreeMap<String, MixedAmount> = running
            .iter()
            .map(|(account, ma)| {
                let mut snapshot = ma.clone();
                snapshot.drop_zeros();
                ((*account).to_string(), snapshot)
            })
            .collect();
        let total = members
            .values()
            .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?;
        per_bucket.push(BucketData {
            as_of,
            rows: at_depth(&roll_up(&members)?, depth),
            total,
        });
    }

    let accounts: BTreeSet<String> = per_bucket
        .iter()
        .flat_map(|bucket| bucket.rows.keys().cloned())
        .collect();
    let kinds = row_kinds(
        membership
            .iter()
            .filter_map(|(account, side)| side.map(|side| (*account, side))),
    );

    // Only the latest bucket feeds `meta.unpriced` (see the module doc): a sink
    // is passed for the last period and withheld (`None`) for every earlier one,
    // even though all periods are valued identically.
    let last_bucket = per_bucket.len().saturating_sub(1);
    let mut rows: Vec<PeriodRow> = Vec::with_capacity(accounts.len());
    for account in &accounts {
        let mut values: Vec<MixedAmount> = Vec::with_capacity(per_bucket.len());
        for (i, bucket) in per_bucket.iter().enumerate() {
            let ma = bucket.rows.get(account).cloned().unwrap_or_default();
            let sink = if i == last_bucket {
                Some(&mut meta)
            } else {
                None
            };
            values.push(valued(&ma, target.as_ref(), prices, &bucket.as_of, sink)?);
        }
        rows.push(PeriodRow {
            account: account.clone(),
            depth: account.split(':').count(),
            values,
            kind: kinds.get(account).copied(),
            total: None,
        });
    }

    let mut totals: Vec<MixedAmount> = Vec::with_capacity(per_bucket.len());
    for (i, bucket) in per_bucket.iter().enumerate() {
        let sink = if i == last_bucket {
            Some(&mut meta)
        } else {
            None
        };
        totals.push(valued(
            &bucket.total,
            target.as_ref(),
            prices,
            &bucket.as_of,
            sink,
        )?);
    }

    let meta_out = if meta.unpriced.is_empty() {
        None
    } else {
        let mut unpriced = meta.unpriced;
        unpriced.sort();
        unpriced.dedup();
        Some(ReportMeta {
            unpriced,
            from_costs: Vec::new(),
        })
    };

    Ok(PeriodReport {
        buckets,
        rows,
        totals,
        grand_total: None,
        meta: meta_out,
    })
}

/// [`net_worth`] with its amounts filtered and valued as `conversion` says,
/// through `prices` (the `P` directives, the prices costs imply, and unit
/// aliases): the Net worth tab, with the commodities it can be filtered by
/// and shown in.
///
/// Net worth always values ([`Converter::worth`]): as recorded reads as market
/// value, each commodity in the commodity of its own latest price (hledger's
/// `-V`, a purchase price standing in for a missing `P` price); a target is
/// hledger's `-X`; at cost is `-B`. What isn't money and has no price or cost
/// is left out of the figures, so a row never shows a stock symbol.
///
/// Given a [`Scope`](crate::scope::Scope)'s entries it is what the matching
/// assets and liabilities are worth.
///
/// Balances accumulate as written (filtered, at cost when asked) and are
/// valued at each bucket's end. `meta` covers every bucket: what any of them
/// left out, and the cost-implied prices they used. `opts.value_in` is not
/// read; the conversion says what to show.
///
/// # Errors
/// [`ReportError::Unconvertible`] when `conversion` names a target nothing in
/// net worth converts into at any bucket's end; [`ReportError`] on decimal
/// overflow or bad bucket math.
pub fn net_worth_converted<'t>(
    txns: impl Into<Entries<'t>>,
    prices: &ReportPrices,
    conversion: &Conversion,
    opts: &NetWorthOpts,
) -> Result<Converted<PeriodReport>, ReportError> {
    let &NetWorthOpts {
        end,
        interval,
        count,
        depth,
        value_in: _,
        declared,
    } = opts;
    let buckets = last_n_buckets(end, interval, count)?;
    let as_ofs: Vec<String> = buckets
        .iter()
        .map(|key| bucket_as_of(key, end))
        .collect::<Result<_, ReportError>>()?;

    // One pass, as in `net_worth_with_db`: each kept posting into the first
    // column it counts in, as written (or at cost), unvalued.
    let mut tally = CommodityTally::default();
    let accumulate = Converter::new(conversion, prices);
    let mut deltas: Vec<BTreeMap<&str, MixedAmount>> = vec![BTreeMap::new(); as_ofs.len()];
    let mut membership: HashMap<&str, Option<RowKind>> = HashMap::new();
    for entry in txns.into() {
        for posting in entry.postings() {
            let date = posting.date.as_deref().unwrap_or(&entry.txn.date);
            let Some(bucket) = first_bucket(&as_ofs, date) else {
                continue;
            };
            let account = posting.account.0.as_str();
            let side = *membership
                .entry(account)
                .or_insert_with(|| balance_side(account, declared));
            if side.is_none() {
                continue;
            }
            tally.note(posting, conversion)?;
            if accumulate.keeps(posting) {
                accumulate.recorded(posting, deltas[bucket].entry(account).or_default())?;
            }
        }
    }
    let dates: Vec<&str> = as_ofs.iter().map(String::as_str).collect();
    admit(&tally, conversion, prices, &dates)?;

    let mut running: BTreeMap<&str, MixedAmount> = BTreeMap::new();
    let mut per_bucket: Vec<BucketData> = Vec::with_capacity(as_ofs.len());
    for (index, as_of) in as_ofs.iter().enumerate() {
        for (account, delta) in &deltas[index] {
            let entry = running.entry(account).or_default();
            for (commodity, qty) in delta.iter() {
                entry.accumulate(commodity, *qty)?;
            }
        }
        let members: BTreeMap<String, MixedAmount> = running
            .iter()
            .map(|(account, ma)| {
                let mut snapshot = ma.clone();
                snapshot.drop_zeros();
                ((*account).to_string(), snapshot)
            })
            .collect();
        let total = members
            .values()
            .try_fold(MixedAmount::new(), |acc, ma| acc.ma_add(ma))?;
        per_bucket.push(BucketData {
            as_of: as_of.clone(),
            rows: at_depth(&roll_up(&members)?, depth),
            total,
        });
    }

    let accounts: BTreeSet<String> = per_bucket
        .iter()
        .flat_map(|bucket| bucket.rows.keys().cloned())
        .collect();
    let kinds = row_kinds(
        membership
            .iter()
            .filter_map(|(account, side)| side.map(|side| (*account, side))),
    );

    // One converter for every bucket, so `meta` names everything any figure
    // on the screen left out, and every cost it priced from, in any period.
    let mut converter = Converter::new(conversion, prices);
    let empty = MixedAmount::new();
    let mut rows: Vec<PeriodRow> = Vec::with_capacity(accounts.len());
    for account in &accounts {
        let mut values: Vec<MixedAmount> = Vec::with_capacity(per_bucket.len());
        let (mut counted, mut left_out) = (false, false);
        for bucket in &per_bucket {
            let figure =
                converter.worth(bucket.rows.get(account).unwrap_or(&empty), &bucket.as_of)?;
            counted |= figure.counted;
            left_out |= figure.left_out;
            values.push(figure.amount);
        }
        // Everything this account holds is left out, in every period: a row of
        // zeros would read as "worth nothing". The banner names what was left
        // out instead. An account partly valued keeps its row.
        if left_out && !counted {
            continue;
        }
        rows.push(PeriodRow {
            account: account.clone(),
            depth: account.split(':').count(),
            values,
            kind: kinds.get(account).copied(),
            total: None,
        });
    }
    let totals = per_bucket
        .iter()
        .map(|bucket| Ok(converter.worth(&bucket.total, &bucket.as_of)?.amount))
        .collect::<Result<Vec<_>, ReportError>>()?;
    let meta = converter.meta();

    Ok(Converted {
        report: PeriodReport {
            buckets,
            rows,
            totals,
            grand_total: None,
            meta: Some(meta),
        },
        commodities: tally.commodities(prices, &dates)?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{amount, price, txn, usd};
    use super::*;
    use crate::decimal::Dec;
    use crate::model::PriceDirective;

    fn c(s: &str) -> Commodity {
        Commodity(s.into())
    }

    /// `net_worth` with no declared types, so classification falls back to name
    /// inference — which is exactly what these fixtures (standard roots) expect.
    fn net_worth(
        txns: &[Transaction],
        explicit_prices: &[PriceDirective],
        end: &str,
        interval: Interval,
        count: usize,
        depth: usize,
        value_in: Option<Commodity>,
    ) -> Result<PeriodReport, ReportError> {
        super::net_worth(
            txns,
            explicit_prices,
            &NetWorthOpts {
                end,
                interval,
                count,
                depth,
                value_in,
                declared: &BTreeMap::new(),
            },
        )
    }

    fn dollars(mantissa: i128, places: u32) -> MixedAmount {
        MixedAmount::single(c("$"), Dec::new(mantissa, places))
    }

    fn prices() -> Vec<PriceDirective> {
        vec![
            price("2026-01-31", "EUR", amount("$", 110, 2)),
            price("2026-02-28", "EUR", amount("$", 120, 2)),
        ]
    }

    fn sample() -> Vec<Transaction> {
        vec![
            txn(
                1,
                "2026-01-10",
                vec![
                    ("assets:bank:checking", vec![usd(10_000)]),
                    ("equity:opening", vec![usd(-10_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-20",
                vec![
                    ("assets:wise", vec![amount("EUR", 5000, 2)]), // 50.00 EUR
                    ("equity:opening", vec![usd(-5500)]),
                ],
            ),
            txn(
                3,
                "2026-02-15",
                vec![
                    ("liabilities:visa", vec![usd(-2000)]),
                    ("expenses:food", vec![usd(2000)]),
                ],
            ),
        ]
    }

    #[test]
    fn values_cumulative_balances_at_each_bucket_end() {
        let report = net_worth(
            &sample(),
            &prices(),
            "2026-02-28",
            Interval::Monthly,
            2,
            1,
            None,
        )
        .unwrap();
        assert_eq!(report.buckets, ["2026-01", "2026-02"]);
        assert_eq!(
            report
                .rows
                .iter()
                .map(|r| (r.account.as_str(), r.depth))
                .collect::<Vec<_>>(),
            [("assets", 1), ("liabilities", 1)]
        );
        // Jan 31: $100 + 50 EUR × $1.10 = $155; Feb 28: $100 + 50 EUR × $1.20 = $160.
        assert_eq!(
            report.rows[0].values,
            [dollars(1_550_000, 4), dollars(1_600_000, 4)]
        );
        // No liabilities until Feb; natural (negative) sign.
        assert_eq!(
            report.rows[1].values,
            [MixedAmount::new(), dollars(-2000, 2)]
        );
        assert_eq!(
            report.totals,
            [dollars(1_550_000, 4), dollars(1_400_000, 4)]
        );
        assert!(report.meta.is_none());
    }

    #[test]
    fn skips_unpriced_and_reports_meta() {
        let report = net_worth(
            &sample(),
            &prices(),
            "2026-01-25",
            Interval::Monthly,
            1,
            1,
            None,
        )
        .unwrap();
        // EUR held but skipped: first price is 01-31, after asOf 01-25.
        assert_eq!(report.rows[0].values, [dollars(10_000, 2)]);
        assert_eq!(
            report.meta,
            Some(ReportMeta {
                unpriced: vec![c("EUR")],
                from_costs: Vec::new(),
            })
        );
    }

    #[test]
    fn honors_explicit_value_in_target() {
        let report = net_worth(
            &sample(),
            &prices(),
            "2026-01-31",
            Interval::Monthly,
            1,
            1,
            Some(c("EUR")),
        )
        .unwrap();
        // No directive prices $ in EUR, but hledger's price graph reverses the
        // `P 2026-01-31 EUR $1.10` edge, so $100.00 is worth 1/1.10 × 100 =
        // 90.90909091 EUR on top of the 50.00 EUR held. Nothing is unpriced.
        //   $ hledger -f … bal assets --value=end,EUR -e 2026-02-01
        //     EUR 90.90909091  assets:bank:checking
        //     EUR 50.00000000  assets:wise
        //    EUR 140.90909091
        assert_eq!(
            report.rows[0].values,
            [MixedAmount::single(c("EUR"), Dec::new(14_090_909_091, 8))]
        );
        assert_eq!(report.meta, None);
    }

    #[test]
    fn reports_raw_mixed_when_no_target() {
        let report =
            net_worth(&sample(), &[], "2026-02-28", Interval::Monthly, 1, 1, None).unwrap();
        let mut expected = MixedAmount::new();
        expected.accumulate(&c("$"), Dec::new(10_000, 2)).unwrap();
        expected.accumulate(&c("EUR"), Dec::new(5000, 2)).unwrap();
        assert_eq!(report.rows[0].values, [expected]);
        assert!(report.meta.is_none());
    }

    #[test]
    fn values_sub_accounts_at_depth() {
        // Depth 2 surfaces sub-accounts; the total stays the depth-1 net worth.
        let report = net_worth(
            &sample(),
            &prices(),
            "2026-02-28",
            Interval::Monthly,
            1,
            2,
            None,
        )
        .unwrap();
        assert_eq!(report.buckets, ["2026-02"]);
        assert_eq!(
            report
                .rows
                .iter()
                .map(|r| (r.account.as_str(), r.depth))
                .collect::<Vec<_>>(),
            [
                ("assets", 1),
                ("assets:bank", 2),
                ("assets:wise", 2),
                ("liabilities", 1),
                ("liabilities:visa", 2),
            ]
        );
        let by = |name: &str| {
            report
                .rows
                .iter()
                .find(|r| r.account == name)
                .unwrap()
                .values[0]
                .clone()
        };
        // Feb 28 (EUR $1.20): checking $100; wise 50 EUR → $60.
        assert_eq!(by("assets:bank"), dollars(10_000, 2));
        assert_eq!(by("assets:wise"), dollars(600_000, 4));
        assert_eq!(by("assets"), dollars(1_600_000, 4));
        assert_eq!(by("liabilities:visa"), dollars(-2000, 2));
        // Net worth: $160 − $20 = $140.
        assert_eq!(report.totals, [dollars(1_400_000, 4)]);
    }

    // ---- meta.unpriced is as-of-latest, not the union across periods ----

    /// 10 STK held from mid-2024 onward, funded from equity (excluded from the
    /// net-worth rows). No cost annotation, so nothing is inferred.
    fn stock_held_from_2024() -> Vec<Transaction> {
        vec![txn(
            1,
            "2024-06-01",
            vec![
                ("assets:broker:stk", vec![amount("STK", 10, 0)]),
                ("equity:opening", vec![usd(-50_000)]),
            ],
        )]
    }

    #[test]
    fn meta_unpriced_reflects_only_the_latest_period_not_the_union() {
        // STK is unvalued at the 2024 & 2025 period ends (its only price is dated
        // 2026-01-01 and hledger never looks ahead) but fully valued at 2026. The
        // OLD union-across-periods banner flagged STK; the as-of banner does not.
        let prices = vec![price("2026-01-01", "STK", amount("$", 5000, 2))];
        let report = net_worth(
            &stock_held_from_2024(),
            &prices,
            "2026-06-30",
            Interval::Yearly,
            3,
            1,
            None,
        )
        .unwrap();
        assert_eq!(report.buckets, ["2024", "2025", "2026"]);
        assert!(report.meta.is_none(), "STK is valued at the latest period");
        // Per-period: unvalued (empty) early, $500 (= 10 × $50) at the latest.
        assert_eq!(
            report.rows[0].values,
            [MixedAmount::new(), MixedAmount::new(), dollars(50_000, 2)]
        );
    }

    #[test]
    fn meta_unpriced_still_flags_what_is_unvalued_at_the_latest_period() {
        // EUR is priced (setting the $ target and being valued); STK is never
        // priced → genuinely unvalued at the latest period → still flagged.
        let txns = vec![txn(
            1,
            "2024-06-01",
            vec![
                ("assets:broker:stk", vec![amount("STK", 10, 0)]),
                ("assets:wise", vec![amount("EUR", 5000, 2)]),
                ("equity:opening", vec![usd(-60_000)]),
            ],
        )];
        let prices = vec![price("2026-01-01", "EUR", amount("$", 110, 2))];
        let report = net_worth(&txns, &prices, "2026-06-30", Interval::Yearly, 3, 1, None).unwrap();
        assert_eq!(
            report.meta,
            Some(ReportMeta {
                unpriced: vec![c("STK")],
                from_costs: Vec::new(),
            }),
            "STK is genuinely unvalued at the latest period"
        );
    }

    fn kinds_of(report: &PeriodReport) -> Vec<(&str, Option<RowKind>)> {
        report
            .rows
            .iter()
            .map(|row| (row.account.as_str(), row.kind))
            .collect()
    }

    #[test]
    fn tags_each_row_with_its_balance_sheet_side() {
        let report = net_worth(
            &sample(),
            &prices(),
            "2026-02-28",
            Interval::Monthly,
            2,
            2,
            None,
        )
        .unwrap();
        assert_eq!(
            kinds_of(&report),
            [
                ("assets", Some(RowKind::Asset)),
                ("assets:bank", Some(RowKind::Asset)),
                ("assets:wise", Some(RowKind::Asset)),
                ("liabilities", Some(RowKind::Liability)),
                ("liabilities:visa", Some(RowKind::Liability)),
            ]
        );
    }

    /// The side is the account's TYPE, not its sign or its name: an overdrawn
    /// declared asset is still an asset, and a declared liability under a root
    /// no English heuristic recognises is still a liability.
    #[test]
    fn kind_follows_declared_type_not_sign_or_name() {
        let txns = vec![
            txn(
                1,
                "2026-01-10",
                vec![
                    ("activo:banco", vec![usd(-5000)]), // overdrawn
                    ("gastos:comida", vec![usd(5000)]),
                ],
            ),
            txn(
                2,
                "2026-01-11",
                vec![
                    ("pasivo:tarjeta", vec![usd(3000)]), // a refund: positive liability
                    ("gastos:comida", vec![usd(-3000)]),
                ],
            ),
        ];
        let declared = BTreeMap::from([
            ("activo".to_string(), AccountType::Asset),
            ("pasivo".to_string(), AccountType::Liability),
        ]);
        let report = super::net_worth(
            &txns,
            &[],
            &NetWorthOpts {
                end: "2026-01-31",
                interval: Interval::Monthly,
                count: 1,
                depth: 2,
                value_in: None,
                declared: &declared,
            },
        )
        .unwrap();
        assert_eq!(
            kinds_of(&report),
            [
                ("activo", Some(RowKind::Asset)),
                ("activo:banco", Some(RowKind::Asset)),
                ("pasivo", Some(RowKind::Liability)),
                ("pasivo:tarjeta", Some(RowKind::Liability)),
            ]
        );
    }

    /// RPT-2's shape: a liability declared beneath an asset parent. The leaf
    /// rows keep their own sides; the clamped parent that sums both says so.
    #[test]
    fn a_row_summing_both_sides_is_mixed() {
        let txns = vec![
            txn(
                1,
                "2026-01-10",
                vec![
                    ("assets:bank", vec![usd(10_000)]),
                    ("equity:opening", vec![usd(-10_000)]),
                ],
            ),
            txn(
                2,
                "2026-01-11",
                vec![
                    ("assets:receivable", vec![usd(-2000)]),
                    ("income:misc", vec![usd(2000)]),
                ],
            ),
        ];
        let declared = BTreeMap::from([
            ("assets".to_string(), AccountType::Asset),
            ("assets:receivable".to_string(), AccountType::Liability),
        ]);
        let opts = |depth| NetWorthOpts {
            end: "2026-01-31",
            interval: Interval::Monthly,
            count: 1,
            depth,
            value_in: None,
            declared: &declared,
        };
        let deep = super::net_worth(&txns, &[], &opts(2)).unwrap();
        assert_eq!(
            kinds_of(&deep),
            [
                ("assets", Some(RowKind::Mixed)),
                ("assets:bank", Some(RowKind::Asset)),
                ("assets:receivable", Some(RowKind::Liability)),
            ]
        );
        let shallow = super::net_worth(&txns, &[], &opts(1)).unwrap();
        assert_eq!(kinds_of(&shallow), [("assets", Some(RowKind::Mixed))]);
    }
}
