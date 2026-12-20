//! Lot posting classification: hledger 2.0's `transactionAutoSplitFeeOutflows`
//! and `transactionClassifyLotPostings` (`Hledger.Data.Lots`), rule for rule.
//! See hledger's `doc/SPEC-lots.md`, "Lot postings".

use super::config::{Config, Direction};
use super::work::{Work, WorkTxn, with_quantity};
use crate::decimal::Dec;
use crate::model::{Amount, Commodity, LotRole};
use std::collections::{BTreeMap, BTreeSet};

/// Split a lot transfer whose sending side exceeds what asset accounts
/// receive, by a fee recorded in the same commodity elsewhere: the fee
/// portion(s) become disposals (generated), the rest stays the transfer.
pub(crate) fn autosplit_fees(cfg: &Config, t: &mut WorkTxn) {
    let snapshot = t.postings.clone();
    let mut out: Vec<Work> = Vec::with_capacity(t.postings.len());
    for work in std::mem::take(&mut t.postings) {
        match split(cfg, &snapshot, &work) {
            Some(parts) => out.extend(parts),
            None => out.push(work),
        }
    }
    t.postings = out;
}

fn opted_out(cfg: &Config, work: &Work) -> bool {
    cfg.uses_no_lots(work.account()) && !work.has_cost_basis()
}

fn split(cfg: &Config, all: &[Work], work: &Work) -> Option<Vec<Work>> {
    if work.feesplit || !cfg.is_asset(work.account()) || opted_out(cfg, work) {
        return None;
    }
    let [amount] = work.amounts() else {
        return None;
    };
    if !(amount.quantity.mantissa < 0
        && (cfg.is_lotful(&amount.commodity) || amount.lot.is_some())
        && amount.cost.is_none())
    {
        return None;
    }
    let commodity = &amount.commodity;
    let from = amount.quantity.neg().ok()?;
    let to = all
        .iter()
        .filter(|q| cfg.is_asset(q.account()) && !opted_out(cfg, q))
        .flat_map(|q| q.amounts())
        .filter(|a| &a.commodity == commodity && a.quantity.mantissa > 0 && a.cost.is_none())
        .try_fold(Dec::zero(), |sum, a| sum.add(a.quantity))
        .ok()?;
    let fee = from.sub(to).ok()?;
    if !(to.mantissa > 0 && fee.mantissa > 0) {
        return None;
    }
    let fees = fee_counterparts(cfg, all, commodity, fee)?;
    let mut parts: Vec<Work> = fees
        .iter()
        .map(|fee_amount| {
            let mut part = work.clone();
            let quantity = fee_amount.quantity.neg().unwrap_or(fee_amount.quantity);
            part.posting.amounts = vec![Amount {
                cost: fee_amount.cost.clone(),
                ..with_quantity(amount, quantity)
            }];
            part.posting.balance_assertion = None;
            part.feesplit = true;
            part.generated = true;
            part
        })
        .collect();
    let mut transfer = work.clone();
    transfer.posting.amounts = vec![with_quantity(amount, to.neg().ok()?)];
    parts.push(transfer);
    Some(parts)
}

/// The non-lot-account amounts that account for `fee`: one equal to it, or
/// else all the positive ones, if they sum to it exactly.
fn fee_counterparts(
    cfg: &Config,
    all: &[Work],
    commodity: &Commodity,
    fee: Dec,
) -> Option<Vec<Amount>> {
    let candidates: Vec<Amount> = all
        .iter()
        .filter(|q| cfg.direction(q.account()).is_none())
        .flat_map(|q| q.amounts())
        .filter(|a| &a.commodity == commodity && a.quantity.mantissa > 0)
        .cloned()
        .collect();
    if let Some(single) = candidates.iter().find(|a| a.quantity == fee) {
        return Some(vec![single.clone()]);
    }
    let total = candidates
        .iter()
        .try_fold(Dec::zero(), |sum, a| sum.add(a.quantity))
        .ok()?;
    (!candidates.is_empty() && total == fee).then_some(candidates)
}

/// Counterpart maps keyed by commodity and absolute quantity.
type Accounts = BTreeMap<(Commodity, Dec), Vec<String>>;

/// Classify the entry's lot postings.
pub(crate) fn classify(cfg: &Config, t: &mut WorkTxn) {
    autosplit_fees(cfg, t);
    let c = Classifier::new(cfg, &t.postings);
    if !t.postings.iter().any(|w| c.lot_relevant(w)) {
        return;
    }
    let roles: Vec<Option<LotRole>> = (0..t.postings.len()).map(|at| c.classify_at(at)).collect();
    for (work, role) in t.postings.iter_mut().zip(roles) {
        if role.is_some() {
            work.role = role;
        }
    }
}

struct Classifier<'a> {
    cfg: &'a Config,
    ps: &'a [Work],
    same_account: BTreeSet<usize>,
    neg_cb: Accounts,
    pos_cb: Accounts,
    pos_no_cb: Accounts,
    neg_sums: BTreeMap<Commodity, (Dec, Vec<String>)>,
    pos_sums: BTreeMap<Commodity, (Dec, Vec<String>)>,
    equity_counterpart: bool,
}

fn add_account(map: &mut Accounts, key: (Commodity, Dec), account: &str) {
    let entry = map.entry(key).or_default();
    if !entry.iter().any(|a| a == account) {
        entry.push(account.to_string());
    }
}

fn abs(q: Dec) -> Dec {
    q.abs().unwrap_or(q)
}

impl<'a> Classifier<'a> {
    fn new(cfg: &'a Config, ps: &'a [Work]) -> Self {
        let mut this = Self {
            cfg,
            ps,
            same_account: BTreeSet::new(),
            neg_cb: Accounts::new(),
            pos_cb: Accounts::new(),
            pos_no_cb: Accounts::new(),
            neg_sums: BTreeMap::new(),
            pos_sums: BTreeMap::new(),
            equity_counterpart: false,
        };
        this.same_account = this.same_account_pairs();
        this.collect_counterparts();
        this.collect_sums();
        this.equity_counterpart = ps.iter().any(|q| {
            cfg.is_equity(q.account()) && (q.has_balancer_copied_basis() || !q.has_cost_basis())
        });
        this
    }

    fn opted_out(&self, w: &Work) -> bool {
        opted_out(self.cfg, w)
    }

    fn is_short(&self, w: &Work) -> bool {
        self.cfg.direction(w.account()) == Some(Direction::Short)
    }

    fn lotful(&self, amounts: &[Amount]) -> bool {
        amounts.iter().any(|a| self.cfg.is_lotful(&a.commodity))
    }

    /// Equity conversion postings record a trade; they never hold or move
    /// lots, so two of them with opposite, equal amounts of a lot commodity
    /// are not a lot transfer.
    fn lot_relevant(&self, w: &Work) -> bool {
        w.is_real()
            && !w.has_balancer_copied_basis()
            && !self.opted_out(w)
            && !w.posting.lot_marks.conversion_posting
            && (w.has_cost_basis() || self.negative_lotful(w) || self.positive_lotful(w))
    }

    fn negative_lotful(&self, w: &Work) -> bool {
        let amounts = w.amounts();
        !w.has_cost_basis()
            && amounts.iter().any(|a| a.quantity.mantissa < 0)
            && self.lotful(amounts)
    }

    fn positive_lotful(&self, w: &Work) -> bool {
        let amounts = w.amounts();
        !w.has_cost_basis()
            && !amounts.iter().any(|a| a.quantity.mantissa < 0)
            && amounts.iter().any(|a| a.quantity.mantissa > 0)
            && self.lotful(amounts)
    }

    fn same_account_pairs(&self) -> BTreeSet<usize> {
        // (account, commodity, |quantity|) → (negative, positive) postings
        type Sides = (Vec<usize>, Vec<usize>);
        let mut grouped: BTreeMap<(String, Commodity, Dec), Sides> = BTreeMap::new();
        for (at, w) in self.ps.iter().enumerate() {
            if !w.is_real() || !self.lot_relevant(w) || self.is_short(w) {
                continue;
            }
            for a in w.amounts() {
                if a.cost.is_some() || a.quantity.is_zero() {
                    continue;
                }
                let key = (
                    w.account().to_string(),
                    a.commodity.clone(),
                    abs(a.quantity).normalized(),
                );
                let entry = grouped.entry(key).or_default();
                if a.quantity.mantissa < 0 {
                    entry.0.push(at);
                } else {
                    entry.1.push(at);
                }
            }
        }
        grouped
            .into_values()
            .flat_map(|(negs, poss)| {
                let n = negs.len().min(poss.len());
                negs.into_iter()
                    .take(n)
                    .chain(poss.into_iter().take(n))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn mirrored_transfer_candidate(&self, w: &Work) -> bool {
        self.cfg.is_asset(w.account())
            && !self.cfg.uses_no_lots(w.account())
            && w.amounts().iter().any(|a| !a.quantity.is_zero())
            && !w.amounts().iter().any(|a| a.cost.is_some())
    }

    fn collect_counterparts(&mut self) {
        for (at, w) in self.ps.iter().enumerate() {
            if !w.is_real()
                || (w.has_balancer_copied_basis() && !self.mirrored_transfer_candidate(w))
                || self.same_account.contains(&at)
                || self.opted_out(w)
                || self.is_short(w)
            {
                continue;
            }
            let account = w.account();
            let is_asset = self.cfg.is_asset(account);
            let amounts = w.amounts();
            let negative = amounts.iter().any(|a| a.quantity.mantissa < 0);
            let has_cb = w.has_cost_basis();
            let lotful = self.lotful(amounts);
            let cb_keys: Vec<(Commodity, Dec)> = amounts
                .iter()
                .filter(|a| a.lot.is_some())
                .map(|a| (a.commodity.clone(), abs(a.quantity).normalized()))
                .collect();
            let all_keys: Vec<(Commodity, Dec)> = amounts
                .iter()
                .map(|a| (a.commodity.clone(), abs(a.quantity).normalized()))
                .collect();
            if negative && (has_cb || (lotful && is_asset)) {
                for key in if has_cb { &cb_keys } else { &all_keys } {
                    add_account(&mut self.neg_cb, key.clone(), account);
                }
            }
            if !negative && has_cb {
                for key in &cb_keys {
                    add_account(&mut self.pos_cb, key.clone(), account);
                }
            }
            if !negative && is_asset && !has_cb {
                for key in &all_keys {
                    add_account(&mut self.pos_no_cb, key.clone(), account);
                }
            }
        }
    }

    fn collect_sums(&mut self) {
        for (at, w) in self.ps.iter().enumerate() {
            if !w.is_real()
                || w.has_balancer_copied_basis()
                || self.same_account.contains(&at)
                || w.feesplit
                || self.opted_out(w)
                || self.is_short(w)
            {
                continue;
            }
            let account = w.account().to_string();
            let is_asset = self.cfg.is_asset(&account);
            let lotful = self.lotful(w.amounts());
            for a in w.amounts() {
                if a.cost.is_some() {
                    continue;
                }
                let has_cb = a.lot.is_some();
                let (map, q) = if a.quantity.mantissa < 0 && (has_cb || (lotful && is_asset)) {
                    (&mut self.neg_sums, a.quantity.neg().unwrap_or(a.quantity))
                } else if a.quantity.mantissa > 0 && (has_cb || is_asset) {
                    (&mut self.pos_sums, a.quantity)
                } else {
                    continue;
                };
                let entry = map
                    .entry(a.commodity.clone())
                    .or_insert_with(|| (Dec::zero(), Vec::new()));
                entry.0 = entry.0.add(q).unwrap_or(entry.0);
                if !entry.1.contains(&account) {
                    entry.1.push(account.clone());
                }
            }
        }
    }

    fn has_counterpart(&self, account: &str, negative: bool, c: &Commodity, q: Dec) -> bool {
        let key = (c.clone(), abs(q).normalized());
        let other = |map: &Accounts| {
            map.get(&key)
                .is_some_and(|accts| accts.iter().any(|a| a != account))
        };
        if negative {
            other(&self.pos_cb) || other(&self.pos_no_cb)
        } else {
            other(&self.neg_cb)
        }
    }

    fn has_transfer_from_counterpart(&self, account: &str, c: &Commodity, q: Dec) -> bool {
        self.neg_cb
            .get(&(c.clone(), abs(q).normalized()))
            .is_some_and(|accts| accts.iter().any(|a| a != account))
    }

    fn has_transfer_from_commodity(&self, account: &str, c: &Commodity) -> bool {
        self.neg_cb
            .iter()
            .any(|((commodity, _), accts)| commodity == c && accts.iter().any(|a| a != account))
    }

    fn has_sum_counterpart(&self, account: &str, negative: bool, c: &Commodity) -> bool {
        match (self.neg_sums.get(c), self.pos_sums.get(c)) {
            (Some((nq, naccts)), Some((pq, paccts))) => {
                nq == pq
                    && (if negative { paccts } else { naccts })
                        .iter()
                        .any(|a| a != account)
            }
            _ => false,
        }
    }

    fn classify_at(&self, at: usize) -> Option<LotRole> {
        let w = &self.ps[at];
        if !w.is_real() || w.role.is_some() {
            return None;
        }
        if w.has_balancer_copied_basis() {
            let negative = w.amounts().iter().any(|a| a.quantity.mantissa < 0);
            let account = w.account();
            let matched = w.amounts().iter().filter(|a| a.lot.is_some()).any(|a| {
                if negative {
                    self.has_counterpart(account, true, &a.commodity, a.quantity)
                } else {
                    self.has_transfer_from_counterpart(account, &a.commodity, a.quantity)
                }
            });
            return (self.mirrored_transfer_candidate(w) && matched).then_some(if negative {
                LotRole::TransferFrom
            } else {
                LotRole::TransferTo
            });
        }
        if self.same_account.contains(&at) {
            return Some(if w.amounts().iter().any(|a| a.quantity.mantissa < 0) {
                LotRole::TransferFrom
            } else {
                LotRole::TransferTo
            });
        }
        self.should_classify(w)
    }

    fn should_classify(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        if !amounts.iter().any(|a| !a.quantity.is_zero()) || self.opted_out(w) {
            return None;
        }
        if self.is_short(w) {
            return self.short(w);
        }
        if w.has_cost_basis() {
            return self.with_cost_basis(w);
        }
        if !self.cfg.is_asset(w.account()) {
            return None;
        }
        self.negative_lotful_role(w)
            .or_else(|| self.lotful_transfer_to(w))
            .or_else(|| self.bare_transfer_to(w))
            .or_else(|| self.positive_lotful_role(w))
    }

    fn with_cost_basis(&self, w: &Work) -> Option<LotRole> {
        let account = w.account();
        let amounts = w.amounts();
        let negative = amounts.iter().any(|a| a.quantity.mantissa < 0);
        let priced = amounts.iter().any(|a| a.cost.is_some());
        let cb: Vec<&Amount> = amounts.iter().filter(|a| a.lot.is_some()).collect();
        let transfer = cb
            .iter()
            .any(|a| self.has_counterpart(account, negative, &a.commodity, a.quantity))
            || (!priced
                && !w.feesplit
                && cb
                    .iter()
                    .any(|a| self.has_sum_counterpart(account, negative, &a.commodity)));
        let equity_transfer = !priced && self.equity_counterpart;
        if transfer || equity_transfer {
            return Some(if negative {
                LotRole::TransferFrom
            } else {
                LotRole::TransferTo
            });
        }
        if self
            .cfg
            .account_type(account)
            .is_some_and(super::config::AcctType::is_income_statement)
        {
            return None;
        }
        Some(if negative {
            LotRole::Dispose
        } else {
            LotRole::Acquire
        })
    }

    fn negative_lotful_role(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        if !self.lotful(amounts) || !amounts.iter().any(|a| a.quantity.mantissa < 0) {
            return None;
        }
        let account = w.account();
        let priced = amounts.iter().any(|a| a.cost.is_some());
        let negatives: Vec<&Amount> = amounts.iter().filter(|a| a.quantity.mantissa < 0).collect();
        let transfer = amounts
            .iter()
            .any(|a| self.has_counterpart(account, true, &a.commodity, a.quantity));
        let others = || {
            self.ps
                .iter()
                .filter(|q| !std::ptr::eq(*q, w) && !same_posting(q, w))
        };
        let other_asset_receives = others().any(|q| {
            q.account() != account
                && self.cfg.is_asset(q.account())
                && !self.opted_out(q)
                && self.lotful(q.amounts())
                && q.amounts().iter().any(|a| {
                    a.quantity.mantissa > 0 && negatives.iter().any(|n| n.commodity == a.commodity)
                })
        });
        let fee_counterpart = others().any(|q| {
            !self.cfg.is_asset(q.account())
                && q.amounts().iter().any(|a| {
                    a.quantity.mantissa > 0
                        && negatives
                            .iter()
                            .any(|n| n.commodity == a.commodity && abs(n.quantity) == a.quantity)
                })
        });
        if transfer || (other_asset_receives && !fee_counterpart && !priced) {
            return Some(LotRole::TransferFrom);
        }
        (priced || fee_counterpart || !other_asset_receives).then_some(LotRole::Dispose)
    }

    fn lotful_transfer_to(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        if !self.lotful(amounts)
            || amounts.iter().any(|a| a.quantity.mantissa < 0)
            || amounts.iter().any(|a| a.cost.is_some())
        {
            return None;
        }
        self.transfer_from_matches(w).then_some(LotRole::TransferTo)
    }

    fn bare_transfer_to(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        if amounts.iter().any(|a| a.quantity.mantissa < 0)
            || amounts.iter().any(|a| a.cost.is_some())
        {
            return None;
        }
        self.transfer_from_matches(w).then_some(LotRole::TransferTo)
    }

    fn transfer_from_matches(&self, w: &Work) -> bool {
        let account = w.account();
        w.amounts()
            .iter()
            .any(|a| self.has_transfer_from_counterpart(account, &a.commodity, a.quantity))
            || w.amounts()
                .iter()
                .any(|a| self.has_transfer_from_commodity(account, &a.commodity))
    }

    fn positive_lotful_role(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        if !self.lotful(amounts) || !amounts.iter().any(|a| a.quantity.mantissa > 0) {
            return None;
        }
        let priced = amounts.iter().any(|a| a.cost.is_some());
        let account = w.account();
        let transfer_from = amounts
            .iter()
            .any(|a| self.has_transfer_from_counterpart(account, &a.commodity, a.quantity));
        (priced || self.other_commodity_posting(w) || transfer_from).then_some(LotRole::Acquire)
    }

    fn short(&self, w: &Work) -> Option<LotRole> {
        let amounts = w.amounts();
        let has_cb = w.has_cost_basis();
        let priced = amounts.iter().any(|a| a.cost.is_some());
        let inflow = amounts.iter().any(|a| Direction::Short.is_inflow(a));
        if !(has_cb || self.lotful(amounts)) {
            return None;
        }
        if !priced && self.equity_counterpart {
            return Some(if inflow {
                LotRole::TransferTo
            } else {
                LotRole::TransferFrom
            });
        }
        if inflow {
            return (has_cb || priced || self.other_commodity_posting(w))
                .then_some(LotRole::Acquire);
        }
        Some(LotRole::Dispose)
    }

    fn other_commodity_posting(&self, w: &Work) -> bool {
        let commodities: BTreeSet<&Commodity> = w.amounts().iter().map(|a| &a.commodity).collect();
        self.ps
            .iter()
            .filter(|q| !same_posting(q, w) && q.has_amount())
            .any(|q| {
                q.amounts()
                    .iter()
                    .any(|a| !commodities.contains(&a.commodity))
            })
    }
}

/// hledger compares postings by value (`q /= p`): the same posting, or an
/// identical one.
fn same_posting(a: &Work, b: &Work) -> bool {
    a.posting == b.posting
}
