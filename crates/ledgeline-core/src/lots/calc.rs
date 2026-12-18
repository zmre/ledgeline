//! Lot calculation: hledger 2.0's `journalCalculateLots` and
//! `processTransaction` (`Hledger.Data.Lots`), ported function for function.
//! Transactions are walked in date order (same-date ones in parse order);
//! acquisitions create lots, disposals and transfers select them by the
//! reduction method in force, and every lot posting is split into one
//! fragment per lot it touches.

use super::config::{Config, Direction, Method};
use super::work::{
    Basis, LotError, Result, Work, WorkTxn, divide_amount, fail, mul, show_amount, unit_cost,
    with_quantity,
};
use crate::decimal::Dec;
use crate::model::{Amount, AmountStyle, Commodity, Cost, CostKind, LotRole};
use std::collections::{BTreeMap, BTreeSet};

/// A lot's identity: its date and label (hledger's `LotId`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LotId {
    pub(crate) date: String,
    pub(crate) label: Option<String>,
}

/// One account's holding of one lot.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    /// The quantity held, as an unsigned magnitude.
    pub(crate) quantity: Dec,
    /// The lot's full cost basis (date, label, per-unit cost).
    pub(crate) basis: Basis,
    /// The acquiring amount, for its commodity and style.
    pub(crate) template: Amount,
}

/// Lot id → account → holding. A lot with no accounts is a tombstone: fully
/// disposed, its label never reused.
pub(crate) type Lots = BTreeMap<LotId, BTreeMap<String, Held>>;

/// Every commodity's lots (hledger's `LotState`).
pub(crate) type State = BTreeMap<Commodity, Lots>;

/// A selected lot: its id, the holding as selected, the quantity consumed.
type Selected = (LotId, Held, Dec);

/// Shared inputs of one transaction's processing.
pub(crate) struct Ctx<'a> {
    pub(crate) cfg: &'a Config,
    pub(crate) needs_labels: &'a BTreeSet<(Commodity, String)>,
}

/// The (commodity, date) pairs with several unlabelled acquisitions, which
/// need generated labels.
pub(crate) fn dates_needing_labels(txns: &[WorkTxn]) -> BTreeSet<(Commodity, String)> {
    let mut counts: BTreeMap<(Commodity, String), usize> = BTreeMap::new();
    for t in txns {
        for w in t.postings.iter().filter(|w| w.is(LotRole::Acquire)) {
            for amount in w.amounts() {
                let lot = amount.lot.as_deref();
                if lot.and_then(|lot| lot.label.as_ref()).is_some() {
                    continue;
                }
                let date = lot
                    .and_then(|lot| lot.date.clone())
                    .unwrap_or_else(|| t.txn.date.clone());
                *counts.entry((amount.commodity.clone(), date)).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .filter(|(_, n)| *n > 1)
        .map(|(key, _)| key)
        .collect()
}

/// `validateUserLabels`: user labels must not make two acquisitions share a
/// lot id. Returns the offending transaction's position and message.
pub(crate) fn duplicate_user_label(txns: &[WorkTxn]) -> Option<(usize, String)> {
    let mut seen: BTreeMap<(Commodity, String, String), usize> = BTreeMap::new();
    let mut duplicates: BTreeMap<(Commodity, String, String), usize> = BTreeMap::new();
    for (at, t) in txns.iter().enumerate() {
        for w in t.postings.iter().filter(|w| w.is(LotRole::Acquire)) {
            for amount in w.amounts() {
                let Some(lot) = amount.lot.as_deref() else {
                    continue;
                };
                let Some(label) = lot.label.clone() else {
                    continue;
                };
                let date = lot.date.clone().unwrap_or_else(|| t.txn.date.clone());
                let key = (amount.commodity.clone(), date, label);
                if let std::collections::btree_map::Entry::Vacant(slot) = seen.entry(key.clone()) {
                    slot.insert(at);
                } else {
                    duplicates.entry(key).or_insert(at);
                }
            }
        }
    }
    duplicates
        .into_iter()
        .next()
        .map(|((commodity, date, label), at)| {
            (
                at,
                format!(
                    "lot id is not unique: commodity {}, date {date}, label \"{label}\"",
                    commodity.0
                ),
            )
        })
}

/// The cost restyled in the commodity's canonical style, its own precision
/// kept (hledger's `styleLotCbCost` with NoRounding).
fn styled(cfg: &Config, basis: &Basis) -> Basis {
    Basis {
        cost: basis.cost.as_ref().map(|cost| restyle(cfg, cost)),
        styled: true,
        ..basis.clone()
    }
}

/// `amount` in its commodity's canonical style, precision kept.
pub(crate) fn restyle(cfg: &Config, amount: &Amount) -> Amount {
    match cfg.style(&amount.commodity) {
        Some(style) => Amount {
            style: AmountStyle {
                precision: amount.style.precision,
                ..style.clone()
            },
            ..amount.clone()
        },
        None => amount.clone(),
    }
}

/// The cost widened to at least the commodity's canonical precision
/// (`widenLotCbCost`).
fn widened(cfg: &Config, basis: &Basis) -> Basis {
    Basis {
        cost: basis
            .cost
            .as_ref()
            .map(|cost| match cfg.style(&cost.commodity) {
                Some(style) => Amount {
                    style: AmountStyle {
                        precision: cost.style.precision.max(style.precision),
                        ..cost.style.clone()
                    },
                    ..cost.clone()
                },
                None => cost.clone(),
            }),
        ..basis.clone()
    }
}

/// A lot's subaccount part under `method`: costless under AVERAGE.
fn name_for(method: Method, basis: &Basis) -> String {
    if method.is_average() {
        Basis {
            cost: None,
            ..basis.clone()
        }
        .name()
    } else {
        basis.name()
    }
}

/// `mergeCostBasis`: fields both have must agree.
fn merge(a: &Basis, b: &Basis) -> std::result::Result<(), ()> {
    let agree = |x: &Option<String>, y: &Option<String>| match (x, y) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    };
    let costs = match (&a.cost, &b.cost) {
        (Some(x), Some(y)) => super::work::costs_match(x, y),
        _ => true,
    };
    if agree(&a.date, &b.date) && agree(&a.label, &b.label) && costs {
        Ok(())
    } else {
        Err(())
    }
}

/// `mergeCostBasisForMethod`: under AVERAGE the cost is not compared.
fn merge_for(method: Method, a: &Basis, b: &Basis) -> std::result::Result<(), ()> {
    if method.is_average() {
        merge(
            &Basis {
                cost: None,
                ..a.clone()
            },
            &Basis {
                cost: None,
                ..b.clone()
            },
        )
    } else {
        merge(a, b)
    }
}

/// The smallest `0001`-style label no same-date lot of the commodity uses.
fn generate_label(state: &State, commodity: &Commodity, date: &str) -> String {
    let used: BTreeSet<&str> = state
        .get(commodity)
        .into_iter()
        .flat_map(|lots| lots.keys())
        .filter(|id| id.date == date)
        .filter_map(|id| id.label.as_deref())
        .collect();
    (1..)
        .map(|n: u32| format!("{n:04}"))
        .find(|label| !used.contains(label.as_str()))
        .unwrap_or_default()
}

fn add_held(state: &mut State, commodity: &Commodity, id: LotId, account: &str, held: Held) {
    let lots = state.entry(commodity.clone()).or_default();
    let accounts = lots.entry(id).or_default();
    match accounts.get_mut(account) {
        Some(have) => {
            have.quantity = have.quantity.add(held.quantity).unwrap_or(have.quantity);
        }
        None => {
            accounts.insert(account.to_string(), held);
        }
    }
}

fn reduce(state: &mut State, account: &str, commodity: &Commodity, consumed: &[(LotId, Dec)]) {
    let Some(lots) = state.get_mut(commodity) else {
        return;
    };
    for (id, quantity) in consumed {
        if let Some(accounts) = lots.get_mut(id)
            && let Some(held) = accounts.get_mut(account)
        {
            if held.quantity <= *quantity {
                accounts.remove(account);
            } else {
                held.quantity = held.quantity.sub(*quantity).unwrap_or(held.quantity);
            }
        }
    }
}

/// One commodity's lots, restricted to accounts of one direction
/// (`lotStateForDirection`).
fn lots_for(cfg: &Config, state: &State, direction: Direction, commodity: &Commodity) -> Lots {
    state
        .get(commodity)
        .map(|lots| {
            lots.iter()
                .map(|(id, accounts)| {
                    (
                        id.clone(),
                        accounts
                            .iter()
                            .filter(|(account, _)| cfg.direction_or_long(account) == direction)
                            .map(|(account, held)| (account.clone(), held.clone()))
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Does the lot match the selector?
fn matches(selector: &Basis, held: &Held) -> bool {
    let lot = &held.basis;
    let cost = match (&selector.cost, &lot.cost) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(sel), Some(cost)) => super::work::costs_match(sel, cost),
    };
    let field = |sel: &Option<String>, have: &Option<String>| match sel {
        None => true,
        Some(value) => have.as_ref() == Some(value),
    };
    cost && field(&selector.date, &lot.date) && field(&selector.label, &lot.label)
}

fn per_unit(held: &Held) -> Dec {
    held.basis
        .cost
        .as_ref()
        .map_or(Dec::zero(), |cost| cost.quantity)
}

/// Lots in the method's order.
fn ordered(method: Method, lots: Vec<(LotId, Held)>) -> Vec<(LotId, Held)> {
    match method.base() {
        Method::Lifo => lots.into_iter().rev().collect(),
        Method::Hifo => {
            let mut lots = lots;
            lots.sort_by_key(|lot| std::cmp::Reverse(per_unit(&lot.1)));
            lots
        }
        _ => lots,
    }
}

/// Greedily take `need` from lots in order.
fn consume(need: Dec, lots: Vec<(LotId, Held)>) -> Vec<Selected> {
    let mut remaining = need;
    let mut out = Vec::new();
    for (id, held) in lots {
        if remaining.is_zero() {
            break;
        }
        if remaining >= held.quantity {
            remaining = remaining.sub(held.quantity).unwrap_or(remaining);
            let quantity = held.quantity;
            out.push((id, held, quantity));
        } else {
            out.push((id, held, remaining));
            break;
        }
    }
    out
}

/// Show a quantity as hledger's `show` of a Decimal does.
pub(crate) fn show_dec(q: Dec) -> String {
    let style = AmountStyle {
        side: crate::model::CommoditySide::Left,
        spaced: false,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: q.places,
    };
    super::work::show_quantity(q, &style)
}

fn lot_list(commodity: &Commodity, lots: &[(LotId, Dec, Basis)]) -> String {
    let mut out = String::new();
    for (_, quantity, basis) in lots.iter().take(10) {
        out.push_str(&format!("\n  {}  {}", basis.name(), show_dec(*quantity)));
    }
    match lots.len().saturating_sub(10) {
        0 => {}
        1 => out.push_str("\n  ...and 1 more lot"),
        n => out.push_str(&format!("\n  ...and {n} more lots")),
    }
    let total = lots
        .iter()
        .try_fold(Dec::zero(), |sum, (_, q, _)| sum.add(*q))
        .unwrap_or_else(|_| Dec::zero());
    out.push_str(&format!("\n  Total: {} {}", show_dec(total), commodity.0));
    out
}

fn other_account_lots(lots: &Lots, account: &str, commodity: &Commodity) -> String {
    let mut by_account: BTreeMap<&str, (Dec, usize)> = BTreeMap::new();
    for accounts in lots.values() {
        for (other, held) in accounts.iter().filter(|(other, _)| *other != account) {
            let entry = by_account.entry(other).or_insert((Dec::zero(), 0));
            entry.0 = entry.0.add(held.quantity).unwrap_or(entry.0);
            entry.1 += 1;
        }
    }
    if by_account.is_empty() {
        return String::new();
    }
    let mut out = format!("\nLots of {} in other accounts:", commodity.0);
    for (other, (quantity, count)) in &by_account {
        out.push_str(&format!(
            "\n  {other}: {} {} in {count} {}",
            show_dec(*quantity),
            commodity.0,
            if *count == 1 { "lot" } else { "lots" }
        ));
    }
    if by_account.len() >= 2 {
        let total = by_account
            .values()
            .try_fold(Dec::zero(), |sum, (q, _)| sum.add(*q))
            .unwrap_or_else(|_| Dec::zero());
        out.push_str(&format!("\n  Total: {} {}", show_dec(total), commodity.0));
    }
    out
}

/// The inputs of one lot selection.
struct Selection<'a> {
    method: Method,
    method_source: &'a str,
    operation: &'a str,
    date: &'a str,
    direction: Direction,
    account: &'a str,
    commodity: &'a Commodity,
    quantity: Dec,
    selector: &'a Basis,
}

/// `selectLots`.
fn select(lots: &Lots, s: &Selection<'_>) -> Result<Vec<Selected>> {
    let method_line = format!("\nUsing {} ({}).", s.method.name(), s.method_source);
    if s.method == Method::Specid && s.selector.is_wildcard() {
        return fail(format!(
            "SPECID requires an explicit lot selector{method_line}"
        ));
    }
    let flat: Vec<(LotId, Held)> = lots
        .iter()
        .filter_map(|(id, accounts)| {
            accounts
                .get(s.account)
                .map(|held| (id.clone(), held.clone()))
        })
        .collect();
    let matching: Vec<(LotId, Held)> = flat
        .iter()
        .filter(|(_, held)| matches(s.selector, held))
        .cloned()
        .collect();
    let listing = |list: &[(LotId, Held)]| {
        lot_list(
            s.commodity,
            &list
                .iter()
                .map(|(id, held)| (id.clone(), held.quantity, held.basis.clone()))
                .collect::<Vec<_>>(),
        )
    };
    if matching.is_empty() {
        return fail(if flat.is_empty() {
            let short_hint = if s.direction == Direction::Long && s.operation == "disposal" {
                "\n(To record a short position, use a liability account.)"
            } else {
                ""
            };
            format!(
                "no {} lots available for {} from account {} on {}{}{short_hint}",
                s.commodity.0,
                s.operation,
                s.account,
                s.date,
                other_account_lots(lots, s.account, s.commodity)
            )
        } else {
            format!(
                "no lots matching {} for commodity {} in account {} on {}\nAvailable lots in this \
                 account:{}",
                s.selector.name(),
                s.commodity.0,
                s.account,
                s.date,
                listing(&flat)
            )
        });
    }
    if s.method == Method::Specid && matching.len() > 1 {
        return fail(format!(
            "lot selector is ambiguous, matches {} lots in account {}:{}{method_line}",
            matching.len(),
            s.account,
            listing(&matching)
        ));
    }
    let available = matching
        .iter()
        .try_fold(Dec::zero(), |sum, (_, held)| sum.add(held.quantity))?;
    if available < s.quantity {
        let matched = if s.selector.is_wildcard() {
            String::new()
        } else {
            format!(
                "\nLots matching {}:{}",
                s.selector.name(),
                listing(&matching)
            )
        };
        return fail(format!(
            "Insufficient lots for commodity {} in account {}: need {} but only {} \
             available{matched}{}",
            s.commodity.0,
            s.account,
            show_dec(s.quantity),
            show_dec(available),
            other_account_lots(lots, s.account, s.commodity)
        ));
    }
    let selected = consume(s.quantity, ordered(s.method, matching));
    if s.method.is_global() {
        global_compliance(lots, s, &selected).map_err(|LotError(e)| LotError(e + &method_line))?;
    }
    Ok(selected)
}

/// `validateGlobalCompliance`: the lots selected must be those an all-account
/// selection would take first.
fn global_compliance(lots: &Lots, s: &Selection<'_>, selected: &[Selected]) -> Result<()> {
    let global: Vec<(LotId, Held)> = lots
        .iter()
        .filter_map(|(id, accounts)| {
            let mut held = accounts.values();
            let first = held.next()?.clone();
            let quantity = held
                .try_fold(first.quantity, |sum, h| sum.add(h.quantity))
                .ok()?;
            Some((id.clone(), Held { quantity, ..first }))
        })
        .filter(|(_, held)| matches(s.selector, held))
        .collect();
    let globally: BTreeSet<LotId> = consume(s.quantity, ordered(s.method, global))
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    let chosen: BTreeSet<LotId> = selected.iter().map(|(id, _, _)| id.clone()).collect();
    let elsewhere: Vec<&LotId> = globally.difference(&chosen).collect();
    if elsewhere.is_empty() {
        return Ok(());
    }
    let mut by_account: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for id in elsewhere {
        if let Some(accounts) = lots.get(id) {
            for (account, held) in accounts {
                by_account.entry(account).or_default().push(format!(
                    "{}  {}",
                    held.basis.name(),
                    show_dec(held.quantity)
                ));
            }
        }
    }
    let mut message = format!(
        "{}: lot(s) on other account(s) have higher priority than the lots in {}:",
        s.method.name(),
        s.account
    );
    for (account, entries) in by_account {
        message.push_str(&format!("\n  {account}: {}", entries.join(", ")));
    }
    message.push_str(&format!("\nSelected from {}:", s.account));
    for (_, held, quantity) in selected {
        message.push_str(&format!(
            "\n  {}  {}",
            held.basis.name(),
            show_dec(*quantity)
        ));
    }
    message.push_str(&format!(
        "\nConsider disposing from the account(s) listed above first, or use {} for per-account \
         scope.",
        s.method.base().name()
    ));
    fail(message)
}

/// `updatePoolOnAcquire`: fold an acquisition into an AVERAGE pool, giving
/// every pool lot the new average cost.
fn update_pool(
    state: &mut State,
    in_pool: &dyn Fn(&str) -> bool,
    commodity: &Commodity,
    quantity: Dec,
    cost: &Amount,
    styled: bool,
) -> Result<Amount> {
    let entries: Vec<(Dec, Amount)> = state
        .get(commodity)
        .into_iter()
        .flat_map(|lots| lots.values())
        .flat_map(|accounts| accounts.iter())
        .filter(|(account, _)| in_pool(account))
        .filter_map(|(_, held)| held.basis.cost.clone().map(|c| (held.quantity, c)))
        .collect();
    if let Some((_, first)) = entries.first()
        && first.commodity != cost.commodity
    {
        return fail("cannot average lots with different cost commodities");
    }
    let mut total_quantity = quantity;
    let mut total_cost = mul(quantity, cost.quantity)?;
    for (q, c) in &entries {
        total_quantity = total_quantity.add(*q)?;
        total_cost = total_cost.add(mul(*q, c.quantity)?)?;
    }
    if total_quantity.is_zero() {
        return fail("cannot average lots with zero total quantity");
    }
    let (average, _) = super::work::div(total_cost, total_quantity)?;
    let average = Amount {
        quantity: average,
        ..cost.clone()
    };
    if let Some(lots) = state.get_mut(commodity) {
        for accounts in lots.values_mut() {
            for (account, held) in accounts.iter_mut() {
                if in_pool(account) && held.basis.cost.is_some() {
                    held.basis.cost = Some(average.clone());
                    held.basis.styled = styled;
                }
            }
        }
    }
    Ok(average)
}

/// The postings a transaction's lot processing produced.
pub(crate) fn process(ctx: &Ctx<'_>, state: &mut State, t: &WorkTxn) -> Result<Vec<Work>> {
    let cfg = ctx.cfg;
    let froms = t
        .postings
        .iter()
        .filter(|w| w.is(LotRole::TransferFrom))
        .count();
    let tos = t
        .postings
        .iter()
        .filter(|w| w.is(LotRole::TransferTo))
        .count();
    let equity_other = t.postings.iter().any(|w| {
        !w.is(LotRole::TransferFrom) && !w.is(LotRole::TransferTo) && cfg.is_equity(w.account())
    });
    let mut st = state.clone();
    let mut out: Vec<Work> = Vec::new();
    if froms > 0 && tos == 0 && equity_other {
        for w in &t.postings {
            if w.is(LotRole::TransferFrom) {
                out.extend(to_equity(ctx, &mut st, t, w)?);
            } else {
                out.push(w.clone());
            }
        }
    } else if froms == 0 && tos > 0 && equity_other {
        for w in &t.postings {
            if w.is(LotRole::TransferTo) {
                out.push(acquire(ctx, &mut st, t, w)?);
            } else {
                out.push(w.clone());
            }
        }
    } else {
        let mut expanded: BTreeMap<usize, Vec<Work>> = BTreeMap::new();
        for (at, w) in t.postings.iter().enumerate() {
            if w.is(LotRole::Dispose) && w.feesplit {
                expanded.insert(at, dispose(ctx, &mut st, t, w)?);
            }
        }
        let groups = transfer_groups(t)?;
        let mut by_first: BTreeMap<usize, TransferGroup> = groups
            .into_iter()
            .map(|(commodity, from, to)| {
                let first = from.iter().chain(&to).min().copied().unwrap_or_default();
                (first, (commodity, from, to))
            })
            .collect();
        for (at, w) in t.postings.iter().enumerate() {
            if let Some(group) = by_first.remove(&at) {
                expanded.extend(transfer(ctx, &mut st, t, &group)?);
            }
            if let Some(parts) = expanded.remove(&at) {
                out.extend(parts);
            } else if w.is(LotRole::Acquire) {
                out.push(acquire(ctx, &mut st, t, w)?);
            } else if w.is(LotRole::Dispose) {
                out.extend(dispose(ctx, &mut st, t, w)?);
            } else if unclassified_lotful(cfg, w) {
                return fail(unclassified_message(cfg, w));
            } else {
                out.push(w.clone());
            }
        }
    }
    let out = price_in_kind(cfg, out)?;
    *state = st;
    Ok(out)
}

/// `inKindOutflow`: the postings' in-kind outflow of `commodity`, if any:
/// their priceless dispose postings of it, and their uncosted receipts of it
/// by non-lot accounts (not asset or liability, or opted out with
/// `lots: NONE`; equity conversion postings don't count, they stand for a
/// sale's cost), when the two quantities are equal. Each as its index.
fn in_kind_outflow(
    cfg: &Config,
    commodity: &Commodity,
    postings: &[Work],
) -> Result<Option<(Vec<usize>, Vec<usize>)>> {
    let amount_of = |w: &Work| match w.amounts() {
        [a] if w.is_real() && &a.commodity == commodity && a.cost.is_none() => Some(a.quantity),
        _ => None,
    };
    let holds_lots = |account: &str| cfg.direction(account).is_some() && !cfg.uses_no_lots(account);
    let mut disposals = Vec::new();
    let mut disposed = Dec::zero();
    let mut receipts = Vec::new();
    let mut received = Dec::zero();
    for (at, w) in postings.iter().enumerate() {
        let Some(quantity) = amount_of(w) else {
            continue;
        };
        if w.is(LotRole::Dispose) && quantity.mantissa < 0 {
            disposals.push(at);
            disposed = disposed.sub(quantity)?;
        } else if w.role.is_none()
            && !holds_lots(w.account())
            && !w.posting.lot_marks.conversion_posting
            && quantity.mantissa > 0
        {
            receipts.push(at);
            received = received.add(quantity)?;
        }
    }
    Ok((received.mantissa > 0 && received == disposed).then_some((disposals, receipts)))
}

/// `transactionPriceInKindDisposals`: record a processed entry's in-kind
/// outflows (units leaving without a price, received by non-lot accounts: a
/// fee paid in kind, a gift, inventory used) as disposals at cost basis.
/// Each dispose fragment gets its lot's unit basis as its `@`, so no gain;
/// each receiving posting gets the total basis of the units it received as
/// its `@@`, the fragments shared out over the receipts in posting order. So
/// the entry balances at cost. Both costs are inferred: the file, the editor
/// and the journal view keep the entry as written, as `hledger print` does.
/// A receipt of lots whose bases are in different commodities is an error.
fn price_in_kind(cfg: &Config, mut postings: Vec<Work>) -> Result<Vec<Work>> {
    let commodities: BTreeSet<Commodity> = postings
        .iter()
        .filter(|w| w.is(LotRole::Dispose))
        .flat_map(|w| w.amounts())
        .map(|a| a.commodity.clone())
        .collect();
    for commodity in commodities {
        let Some((disposals, receipts)) = in_kind_outflow(cfg, &commodity, &postings)? else {
            continue;
        };
        // After lot selection each fragment is one lot's, with its unit basis.
        let Some(fragments) = disposals
            .iter()
            .map(|&at| {
                let amount = postings[at].amounts().first()?.clone();
                let basis = Basis::of_amount(&amount)?.cost?;
                Some((at, amount, basis))
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let mut queue: std::collections::VecDeque<(Dec, &Amount)> = fragments
            .iter()
            .map(|(_, amount, basis)| Ok((amount.quantity.neg()?, basis)))
            .collect::<Result<_>>()?;
        let mut costs = Vec::new();
        for &at in &receipts {
            let mut need = postings[at].amounts()[0].quantity;
            let mut pieces: Vec<(Dec, &Amount)> = Vec::new();
            while need.mantissa > 0
                && let Some(front) = queue.front_mut()
            {
                if front.0 <= need {
                    need = need.sub(front.0)?;
                    pieces.extend(queue.pop_front());
                } else {
                    pieces.push((need, front.1));
                    front.0 = front.0.sub(need)?;
                    need = Dec::zero();
                }
            }
            let Some((_, first)) = pieces.first() else {
                continue;
            };
            if pieces.iter().any(|(_, b)| b.commodity != first.commodity) {
                let bases: BTreeSet<&str> =
                    pieces.iter().map(|(_, b)| b.commodity.0.as_str()).collect();
                return fail(format!(
                    "{} receives {} without a price,\nso it is recorded at the cost basis of the \
                     lots it receives;\nbut their bases are in different commodities ({}), and a \
                     posting can have only one cost.\nPlease write the price of this disposal \
                     (with @ or @@).",
                    postings[at].account(),
                    commodity.0,
                    bases.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            let mut total = Dec::zero();
            for (quantity, basis) in &pieces {
                total = total.add(mul(*quantity, basis.quantity)?)?;
            }
            // Exact, shown with all its digits (`amountSetFullPrecisionUpTo
            // Nothing`), but at eight places when a basis is an infinite
            // decimal (shown at fewer places than it holds).
            let infinite = pieces
                .iter()
                .any(|(_, b)| b.quantity.normalized().places > b.style.precision);
            let mut cost = plain_of(first);
            cost.quantity = total;
            cost.style.precision = if infinite {
                super::work::MAX_DISPLAY_PRECISION
            } else {
                first.style.precision.max(total.normalized().places)
            };
            costs.push((at, cost));
        }
        for (at, _, basis) in &fragments {
            let w = &mut postings[*at];
            w.posting.amounts[0].cost = Some(Box::new(Cost {
                kind: CostKind::Unit,
                amount: plain_of(basis),
                inferred: true,
            }));
            w.posting.lot_marks.atcost_disposal = true;
        }
        for (at, total) in costs {
            let w = &mut postings[at];
            w.posting.amounts[0].cost = Some(Box::new(Cost {
                kind: CostKind::Total,
                amount: total,
                inferred: true,
            }));
            w.posting.lot_marks.atcost_disposal = true;
        }
    }
    Ok(postings)
}

/// `amount` without a cost or lot.
fn plain_of(amount: &Amount) -> Amount {
    Amount {
        cost: None,
        lot: None,
        commodity_as_written: None,
        ..amount.clone()
    }
}

/// `isUnclassifiedLotfulPosting`.
pub(crate) fn unclassified_lotful(cfg: &Config, w: &Work) -> bool {
    w.is_real()
        && w.has_amount()
        && w.role.is_none()
        && cfg.direction(w.account()).is_some()
        && !cfg.uses_no_lots(w.account())
        && w.amounts()
            .iter()
            .any(|a| cfg.is_lotful(&a.commodity) && !a.quantity.is_zero())
        && !w.has_balancer_copied_basis()
}

/// `unclassifiedLotWarning`.
pub(crate) fn unclassified_message(cfg: &Config, w: &Work) -> String {
    let source = w
        .amounts()
        .iter()
        .find(|a| cfg.is_lotful(&a.commodity))
        .map_or_else(
            || "this posting involves a lotful commodity".to_string(),
            |a| format!("{} is declared lotful (commodity lots: tag)", a.commodity.0),
        );
    let inferred = if w.written_has_amount() {
        String::new()
    } else {
        format!(
            " (with inferred amount {})",
            w.amounts()
                .iter()
                .map(show_amount)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let short = if cfg.direction(w.account()) == Some(Direction::Short) {
        "\n(Liability accounts hold short positions, and transferring those between\naccounts is \
         not supported yet: cover the position in one account and\nopen it in the other, with \
         prices.)"
    } else {
        ""
    };
    format!(
        "{source} but this posting{inferred} was not classified as\nacquire, dispose, or \
         transfer. Lot state will not be updated.\nPossible fixes: add a cost basis ({{$X}}), a \
         price (@ $X),\nor check the account type declaration.{short}"
    )
}

/// A fragment of `w`: the same posting, now on a lot subaccount with one
/// amount.
fn fragment(w: &Work, lot_account: String, amount: Amount, styled: bool) -> Work {
    let mut part = w.clone();
    part.posting.amounts = vec![amount];
    part.lot_account = Some(lot_account);
    part.basis_styled = Some(styled);
    part
}

/// `preserveParentAssertion` and the lot-split tag: several fragments share
/// the original's identity; a balance assertion moves to a zero posting on
/// the parent, made inclusive.
fn finish_fragments(w: &Work, mut parts: Vec<Work>, keep_assertion: bool) -> Vec<Work> {
    if parts.len() > 1 {
        for part in &mut parts {
            part.split_of = Some(w.origin);
        }
    }
    if keep_assertion || w.explicit_lot_account {
        return parts;
    }
    let Some(assertion) = w.posting.balance_assertion.clone() else {
        return parts;
    };
    for part in &mut parts {
        part.posting.balance_assertion = None;
    }
    let mut carrier = w.clone();
    carrier.posting.amounts = vec![Amount {
        quantity: Dec::zero(),
        cost: None,
        lot: None,
        ..assertion.amount.clone()
    }];
    carrier.posting.balance_assertion = Some(crate::model::BalanceAssertion {
        inclusive: true,
        ..assertion
    });
    carrier.generated = true;
    carrier.parent_assertion = true;
    carrier.role = None;
    carrier.split_of = None;
    parts.push(carrier);
    parts
}

/// `processAcquirePosting`.
fn acquire(ctx: &Ctx<'_>, state: &mut State, t: &WorkTxn, w: &Work) -> Result<Work> {
    let cfg = ctx.cfg;
    let account = w.account();
    let direction = cfg.direction_or_long(account);
    let with_lot: Vec<&Amount> = w.amounts().iter().filter(|a| a.lot.is_some()).collect();
    let (lot_amount, written, bare) = match with_lot.as_slice() {
        [single] => (
            (*single).clone(),
            Basis::of_amount(single).unwrap_or_default(),
            false,
        ),
        _ => {
            let bare: Vec<&Amount> = w
                .amounts()
                .iter()
                .filter(|a| !direction.is_outflow(a))
                .collect();
            match bare.as_slice() {
                [single] => ((*single).clone(), Basis::default(), true),
                _ => return fail("acquire posting has no cost basis"),
            }
        }
    };
    let commodity = lot_amount.commodity.clone();
    let date = written.date.clone().unwrap_or_else(|| t.txn.date.clone());
    let original = w
        .written
        .iter()
        .find(|a| a.commodity == commodity)
        .cloned()
        .unwrap_or_else(|| lot_amount.clone());
    let lot_basis = match &written.cost {
        Some(cost) => Some(cost.clone()),
        None => match (original.cost.as_deref(), lot_amount.cost.as_deref()) {
            (Some(cost), _) if cost.kind == CostKind::Unit => Some(cost.amount.clone()),
            (_, Some(cost)) => Some(unit_cost(lot_amount.quantity, cost)?),
            _ => None,
        },
    };
    let Some(lot_basis) = lot_basis else {
        if bare {
            return fail(format!(
                "{} is lotful but this acquire posting has no cost basis or price.\nNo lot will be \
                 created.",
                commodity.0
            ));
        }
        let name = written.name();
        let example = if name == "{}" {
            "{$50}".to_string()
        } else {
            format!("{}, $50}}", &name[..name.len() - 1])
        };
        return fail(format!(
            "This posting creates a new {} lot, but its lot annotation {name} has no cost,\nand \
             there is no price (@ or @@) to infer one from.\nPlease add a per-unit cost to the \
             annotation, eg {example}.",
            commodity.0
        ));
    };
    let inferred = written.cost.is_none();
    let needs_label = ctx
        .needs_labels
        .contains(&(commodity.clone(), date.clone()));
    let mut label = written
        .label
        .clone()
        .or_else(|| needs_label.then(|| generate_label(state, &commodity, &date)));
    let id0 = LotId {
        date: date.clone(),
        label: label.clone(),
    };
    let exists = state
        .get(&commodity)
        .is_some_and(|lots| lots.contains_key(&id0));
    if written.label.is_none() && exists {
        label = Some(generate_label(state, &commodity, &date));
    }
    let id = LotId {
        date: date.clone(),
        label: label.clone(),
    };
    let (method, _) = cfg.method(account, &commodity);
    let stored = if method.is_average() {
        let in_pool = |other: &str| {
            if method.is_global() {
                cfg.direction_or_long(other) == direction
            } else {
                other == account
            }
        };
        update_pool(
            state,
            &in_pool,
            &commodity,
            lot_amount.quantity.abs()?,
            &lot_basis,
            false,
        )?
    } else {
        lot_basis.clone()
    };
    let widen = |basis: Basis| {
        if inferred {
            widened(cfg, &basis)
        } else {
            basis
        }
    };
    let full = widen(styled(
        cfg,
        &Basis {
            date: Some(date.clone()),
            label: label.clone(),
            cost: Some(stored),
            styled: true,
        },
    ));
    let lot_name = name_for(method, &full);
    let filled = widen(styled(
        cfg,
        &Basis {
            cost: Some(lot_basis),
            ..written.clone()
        },
    ));
    let expected = format!("{account}:{lot_name}");
    if w.explicit_lot_account && merge_for(method, &written, &full).is_err() {
        return fail(format!(
            "lot subaccount {account}:{} does not match the resolved lot {expected}",
            written.name()
        ));
    }
    if state
        .get(&commodity)
        .and_then(|lots| lots.get(&id))
        .is_some_and(|accounts| !accounts.is_empty())
    {
        return fail(format!(
            "duplicate lot id: {lot_name} for commodity {}",
            commodity.0
        ));
    }
    // The posting shows the written annotation (filled in when its cost was
    // inferred) plus the lot's label, generated or written, with the lot
    // date a label needs — so `print` defines the lot ids that later
    // disposals and transfers name (hledger since 2.0.99). A label-less lot's
    // implicit date stays implicit.
    let mut shown = if inferred { filled } else { written.clone() };
    if label.is_some() {
        shown.date = shown.date.or_else(|| Some(date.clone()));
        shown.label.clone_from(&label);
    }
    let posting_amount = if inferred || shown != written {
        Amount {
            lot: Some(Box::new(keep_notation(&lot_amount, &shown))),
            ..lot_amount.clone()
        }
    } else {
        lot_amount.clone()
    };
    add_held(
        state,
        &commodity,
        id,
        account,
        Held {
            quantity: lot_amount.quantity.abs()?,
            basis: full,
            template: lot_amount.clone(),
        },
    );
    Ok(fragment(w, expected, posting_amount, true))
}

/// `basis` as a model lot, in the written lot's notation when there is one.
fn keep_notation(amount: &Amount, basis: &Basis) -> crate::model::Lot {
    let mut lot = basis.to_lot();
    if let Some(written) = amount.lot.as_deref() {
        lot.notation = written.notation;
    }
    lot
}

/// The amount's lot annotation and lot, for a disposal or transfer source:
/// a written basis selects, else the wildcard.
fn selector(w: &Work, outflow: impl Fn(&Amount) -> bool) -> Result<(Amount, Basis, bool)> {
    let with_lot: Vec<&Amount> = w.amounts().iter().filter(|a| a.lot.is_some()).collect();
    if let [single] = with_lot.as_slice() {
        let basis = Basis::of_amount(single).unwrap_or_default();
        return Ok(((*single).clone(), basis, false));
    }
    let bare: Vec<&Amount> = w.amounts().iter().filter(|a| outflow(a)).collect();
    match bare.as_slice() {
        [single] => Ok(((*single).clone(), Basis::default(), true)),
        _ => Err(LotError(String::new())),
    }
}

/// `processDisposePosting`.
fn dispose(ctx: &Ctx<'_>, state: &mut State, t: &WorkTxn, w: &Work) -> Result<Vec<Work>> {
    let cfg = ctx.cfg;
    let account = w.account();
    let direction = cfg.direction_or_long(account);
    let close_sign = -direction.sign();
    let (lot_amount, written, bare) = selector(w, |a| direction.is_outflow(a))
        .map_err(|_| LotError("dispose posting has no cost basis".to_string()))?;
    let commodity = lot_amount.commodity.clone();
    // An unpriced disposal with a lot selector is an error, unless the
    // entry is an in-kind outflow: then it is recorded at cost basis, like a
    // bare one ([`price_in_kind`]).
    let in_kind = in_kind_outflow(cfg, &commodity, &t.postings)?.is_some();
    if lot_amount.cost.is_none() && !bare && !in_kind {
        return fail(format!(
            "dispose posting has no transacted price ({}) for {}",
            if direction == Direction::Short {
                "buying price, to cover the short"
            } else {
                "selling price"
            },
            commodity.0
        ));
    }
    if !direction.is_outflow(&lot_amount) {
        return fail(format!(
            "dispose posting has {} for {}",
            if direction == Direction::Short {
                "non-positive quantity (a short position is covered by a positive posting)"
            } else {
                "non-negative quantity"
            },
            commodity.0
        ));
    }
    let quantity = lot_amount.quantity.abs()?;
    let (method, source) = cfg.method(account, &commodity);
    if bare && method == Method::Specid {
        return fail(format!(
            "SPECID requires a lot selector on dispose postings\nUsing SPECID ({source})."
        ));
    }
    let lots = lots_for(cfg, state, direction, &commodity);
    let selected = select(
        &lots,
        &Selection {
            method,
            method_source: &source,
            operation: "disposal",
            date: &t.txn.date,
            direction,
            account,
            commodity: &commodity,
            quantity,
            selector: &written,
        },
    )?;
    let many = selected.len() > 1;
    let mut parts = Vec::new();
    for (id, held, consumed) in &selected {
        let Some(cost) = held.basis.cost.clone() else {
            return fail(format!(
                "lot {} for commodity {} has no cost basis (internal error)",
                held.basis.name(),
                commodity.0
            ));
        };
        let basis = Basis {
            date: Some(id.date.clone()),
            label: id.label.clone(),
            cost: Some(cost),
            styled: held.basis.styled,
        };
        let lot_name = name_for(method, &styled(cfg, &basis));
        let expected = format!("{account}:{lot_name}");
        if w.explicit_lot_account && merge_for(method, &written, &basis).is_err() {
            return fail(format!(
                "lot subaccount {account}:{} does not match the resolved lot {expected}",
                written.name()
            ));
        }
        // A Decimal product is normalised (`-1 * 40.00` is `-40`).
        let quantity = Dec::new(consumed.mantissa * close_sign, consumed.places).normalized();
        let mut amount = Amount {
            lot: Some(Box::new(keep_notation(&lot_amount, &basis))),
            ..with_quantity(&lot_amount, quantity)
        };
        amount.cost = match lot_amount.cost.as_deref() {
            None => None,
            Some(cost) if many => Some(Box::new(Cost {
                kind: CostKind::Unit,
                amount: unit_cost(lot_amount.quantity, cost)?,
                inferred: false,
            })),
            Some(cost) => Some(Box::new(cost.clone())),
        };
        parts.push(fragment(w, expected, amount, held.basis.styled));
    }
    let consumed: Vec<(LotId, Dec)> = selected
        .iter()
        .map(|(id, _, quantity)| (id.clone(), *quantity))
        .collect();
    reduce(state, account, &commodity, &consumed);
    let no_other_lots = state.get(&commodity).is_none_or(|lots| {
        lots.values()
            .all(|accounts| !accounts.contains_key(account))
    });
    let keep = parts.len() == 1 && no_other_lots;
    Ok(finish_fragments(w, parts, keep))
}

/// `reduceLotTransferToEquity`: lots sent to equity (a closing entry).
fn to_equity(ctx: &Ctx<'_>, state: &mut State, t: &WorkTxn, w: &Work) -> Result<Vec<Work>> {
    let cfg = ctx.cfg;
    let account = w.account();
    let direction = cfg.direction_or_long(account);
    let candidates: Vec<&Amount> = w
        .amounts()
        .iter()
        .filter(|a| a.lot.is_some() && direction.is_outflow(a))
        .collect();
    let [lot_amount] = candidates.as_slice() else {
        return Ok(vec![w.clone()]);
    };
    let commodity = lot_amount.commodity.clone();
    let quantity = lot_amount.quantity.abs()?;
    let written = Basis::of_amount(lot_amount).unwrap_or_default();
    let (method, source) = cfg.method(account, &commodity);
    let lots = lots_for(cfg, state, direction, &commodity);
    let selected = select(
        &lots,
        &Selection {
            method,
            method_source: &source,
            operation: "transfer",
            date: &t.txn.date,
            direction,
            account,
            commodity: &commodity,
            quantity,
            selector: &written,
        },
    )?;
    let mut parts = Vec::new();
    for (id, held, consumed) in &selected {
        let Some(cost) = held.basis.cost.clone() else {
            return fail(format!(
                "lot {} for commodity {} has no cost basis (internal error)",
                held.basis.name(),
                commodity.0
            ));
        };
        let basis = Basis {
            date: Some(id.date.clone()),
            label: id.label.clone(),
            cost: Some(cost),
            styled: held.basis.styled,
        };
        let lot_name = name_for(method, &styled(cfg, &basis));
        let quantity =
            Dec::new(-direction.sign() * consumed.mantissa, consumed.places).normalized();
        let amount = Amount {
            lot: Some(Box::new(keep_notation(lot_amount, &basis))),
            ..with_quantity(lot_amount, quantity)
        };
        parts.push(fragment(
            w,
            format!("{account}:{lot_name}"),
            amount,
            held.basis.styled,
        ));
    }
    let consumed: Vec<(LotId, Dec)> = selected
        .iter()
        .map(|(id, _, quantity)| (id.clone(), *quantity))
        .collect();
    reduce(state, account, &commodity, &consumed);
    Ok(finish_fragments(w, parts, false))
}

/// The commodity of a transfer posting.
fn transfer_commodity(w: &Work, label: &str) -> Result<Commodity> {
    let with_lot: Vec<&Commodity> = w
        .amounts()
        .iter()
        .filter(|a| a.lot.is_some())
        .map(|a| &a.commodity)
        .collect();
    if let [single] = with_lot.as_slice() {
        return Ok((*single).clone());
    }
    match w.amounts() {
        [single] => Ok(single.commodity.clone()),
        _ => fail(format!(
            "This {label} posting has amounts in several commodities ({}).\nIn a lot transfer, \
             each posting should have just one commodity;\nplease write these amounts on separate \
             postings.",
            w.amounts()
                .iter()
                .map(show_amount)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// One commodity's transfer: its from and to postings, by index.
type TransferGroup = (Commodity, Vec<usize>, Vec<usize>);

/// `groupIndexedTransferPostings`: per commodity, the from and to postings,
/// with equal totals.
fn transfer_groups(t: &WorkTxn) -> Result<Vec<TransferGroup>> {
    let mut from: BTreeMap<Commodity, Vec<usize>> = BTreeMap::new();
    let mut to: BTreeMap<Commodity, Vec<usize>> = BTreeMap::new();
    for (at, w) in t.postings.iter().enumerate() {
        if w.is(LotRole::TransferFrom) {
            from.entry(transfer_commodity(w, "transfer-from")?)
                .or_default()
                .push(at);
        } else if w.is(LotRole::TransferTo) {
            to.entry(transfer_commodity(w, "transfer-to")?)
                .or_default()
                .push(at);
        }
    }
    let commodities: BTreeSet<Commodity> = from.keys().chain(to.keys()).cloned().collect();
    let mut groups = Vec::new();
    for commodity in commodities {
        let fs = from.remove(&commodity).unwrap_or_default();
        let ts = to.remove(&commodity).unwrap_or_default();
        if fs.is_empty() {
            return fail(format!(
                "transfer-to posting for {} has no matching transfer-from posting",
                commodity.0
            ));
        }
        if ts.is_empty() {
            return fail(format!(
                "transfer-from posting for {} has no matching transfer-to posting",
                commodity.0
            ));
        }
        let total = |list: &[usize]| {
            list.iter()
                .flat_map(|&at| t.postings[at].amounts())
                .filter(|a| a.commodity == commodity)
                .try_fold(Dec::zero(), |sum, a| sum.add(a.quantity.abs()?))
        };
        let (from_total, to_total) = (total(&fs)?, total(&ts)?);
        if from_total != to_total {
            let advice = if to_total > from_total {
                "More was received than sent, which a fee can't explain;\ncheck the entry for sign \
                 errors or rounding adjustments."
            } else {
                "If the difference is a fee, you can either\n- record the fee expense in the \
                 lot-tracked commodity, with posting(s)\n  adding up to the missing quantity\n- or \
                 split the sending posting into a transfer part and fee part(s)\n  matching the fee \
                 expense(s)."
            };
            return fail(format!(
                "Mismatched transfer quantities for lot-tracked commodity {}: {} transferred out \
                 but {} received.\n{advice}",
                commodity.0,
                show_dec(from_total),
                show_dec(to_total)
            ));
        }
        let key = |at: &usize| -> (Option<String>, Option<String>, Option<(Commodity, Dec)>) {
            let lots: Vec<Basis> = t.postings[*at]
                .amounts()
                .iter()
                .filter_map(|a| a.lot.as_deref().map(Basis::of))
                .collect();
            match lots.as_slice() {
                [basis] => (
                    basis.date.clone(),
                    basis.label.clone(),
                    basis
                        .cost
                        .as_ref()
                        .map(|c| (c.commodity.clone(), c.quantity)),
                ),
                _ => (None, None, None),
            }
        };
        let (mut fs, mut ts) = (fs, ts);
        fs.sort_by_key(key);
        ts.sort_by_key(key);
        groups.push((commodity, fs, ts));
    }
    Ok(groups)
}

/// `processTransferGroup`: select each source's lots, then hand them out to
/// the destinations in order, splitting a lot at a boundary.
fn transfer(
    ctx: &Ctx<'_>,
    state: &mut State,
    t: &WorkTxn,
    (commodity, froms, tos): &TransferGroup,
) -> Result<BTreeMap<usize, Vec<Work>>> {
    let cfg = ctx.cfg;
    let mut out = BTreeMap::new();
    // (lot, holding, quantity, from amount)
    let mut queue: Vec<(LotId, Held, Dec, Amount)> = Vec::new();
    let mut from_done: Vec<(usize, Amount, Vec<Selected>)> = Vec::new();
    for &at in froms {
        let w = &t.postings[at];
        let (amount, written, _) = selector(w, |a| a.quantity.mantissa < 0)
            .map_err(|_| LotError("transfer-from posting has no cost basis".to_string()))?;
        no_written_price(w)?;
        if amount.quantity.mantissa >= 0 {
            return fail(format!(
                "transfer-from posting has non-negative quantity for {}",
                commodity.0
            ));
        }
        let quantity = amount.quantity.neg()?;
        let (method, source) = cfg.method(w.account(), commodity);
        let lots = lots_for(cfg, state, Direction::Long, commodity);
        let selected = select(
            &lots,
            &Selection {
                method,
                method_source: &source,
                operation: "transfer",
                date: &t.txn.date,
                direction: Direction::Long,
                account: w.account(),
                commodity,
                quantity,
                selector: &written,
            },
        )?;
        let consumed: Vec<(LotId, Dec)> =
            selected.iter().map(|(id, _, q)| (id.clone(), *q)).collect();
        reduce(state, w.account(), commodity, &consumed);
        queue.extend(
            selected
                .iter()
                .map(|(id, held, q)| (id.clone(), held.clone(), *q, amount.clone())),
        );
        from_done.push((at, amount, selected));
    }
    for &at in tos {
        let w = &t.postings[at];
        no_written_price(w)?;
        let quantities: Vec<Dec> = w
            .amounts()
            .iter()
            .filter(|a| &a.commodity == commodity && a.quantity.mantissa > 0)
            .map(|a| a.quantity)
            .collect();
        let [need] = quantities.as_slice() else {
            return fail(format!(
                "transfer-to posting has no single positive {} amount",
                commodity.0
            ));
        };
        let to_basis = match w
            .amounts()
            .iter()
            .filter_map(|a| a.lot.as_deref().map(Basis::of))
            .collect::<Vec<_>>()
            .as_slice()
        {
            [basis] => Some(basis.clone()),
            _ => None,
        };
        let (method, _) = cfg.method(w.account(), commodity);
        let mut portions = Vec::new();
        let mut need = *need;
        while !need.is_zero() && !queue.is_empty() {
            let (id, held, quantity, from_amount) = queue.remove(0);
            if need >= quantity {
                need = need.sub(quantity)?;
                portions.push((id, held, quantity, from_amount));
            } else {
                let rest = quantity.sub(need)?;
                portions.push((id.clone(), held.clone(), need, from_amount.clone()));
                queue.insert(0, (id, held, rest, from_amount));
                need = Dec::zero();
            }
        }
        if !need.is_zero() {
            return fail("could not distribute transferred lots exactly (internal error)");
        }
        let mut parts = Vec::new();
        for (id, held, quantity, from_amount) in &portions {
            let Some(cost) = held.basis.cost.clone() else {
                return fail(format!(
                    "lot {} for commodity {} has no cost basis (internal error)",
                    held.basis.name(),
                    commodity.0
                ));
            };
            let basis = Basis {
                date: Some(id.date.clone()),
                label: id.label.clone(),
                cost: Some(cost),
                styled: held.basis.styled,
            };
            if let Some(to_basis) = &to_basis {
                let date = to_basis
                    .date
                    .as_ref()
                    .is_some_and(|d| basis.date.as_ref() != Some(d));
                let label = to_basis
                    .label
                    .as_ref()
                    .is_some_and(|l| basis.label.as_ref() != Some(l));
                let cost = !method.is_average()
                    && match (&to_basis.cost, &basis.cost) {
                        (Some(c), Some(lc)) => !super::work::costs_match(c, lc),
                        _ => false,
                    };
                if date || label || cost {
                    return fail(format!(
                        "Destination lot info {} does not match the source lot {}.\nTransfers \
                         must preserve the source lot's identity.\nRemove the destination lot \
                         annotation, or make it match the source lot's info.",
                        to_basis.name(),
                        basis.name()
                    ));
                }
            }
            let lot_name = name_for(method, &styled(cfg, &basis));
            let amount = Amount {
                lot: Some(Box::new(keep_notation(from_amount, &basis))),
                ..with_quantity(from_amount, *quantity)
            };
            parts.push(fragment(
                w,
                format!("{}:{lot_name}", w.account()),
                amount,
                held.basis.styled,
            ));
            // Re-add the lot under the destination, re-averaging its pool.
            let held_basis = if method.is_average() {
                let in_pool = |other: &str| {
                    if method.is_global() {
                        cfg.direction_or_long(other) == Direction::Long
                    } else {
                        other == w.account()
                    }
                };
                let carried = basis.cost.clone().unwrap_or_else(|| from_amount.clone());
                let average = update_pool(
                    state,
                    &in_pool,
                    commodity,
                    *quantity,
                    &carried,
                    basis.styled,
                )?;
                Basis {
                    cost: Some(average),
                    ..basis.clone()
                }
            } else {
                held.basis.clone()
            };
            add_held(
                state,
                commodity,
                id.clone(),
                w.account(),
                Held {
                    quantity: *quantity,
                    basis: held_basis,
                    template: held.template.clone(),
                },
            );
        }
        out.insert(at, finish_fragments(w, parts, false));
    }
    if !queue.is_empty() {
        return fail("could not distribute transferred lots exactly (internal error)");
    }
    for (at, amount, selected) in from_done {
        let w = &t.postings[at];
        let (method, _) = cfg.method(w.account(), commodity);
        let mut parts = Vec::new();
        for (id, held, quantity) in &selected {
            let basis = Basis {
                date: Some(id.date.clone()),
                label: id.label.clone(),
                cost: held.basis.cost.clone(),
                styled: held.basis.styled,
            };
            let lot_name = name_for(method, &styled(cfg, &basis));
            let amount = Amount {
                lot: Some(Box::new(keep_notation(&amount, &basis))),
                ..with_quantity(&amount, quantity.neg()?)
            };
            parts.push(fragment(
                w,
                format!("{}:{lot_name}", w.account()),
                amount,
                held.basis.styled,
            ));
        }
        out.insert(at, finish_fragments(w, parts, false));
    }
    Ok(out)
}

/// A transfer posting must not carry a written `@`.
fn no_written_price(w: &Work) -> Result<()> {
    if w.written.iter().any(|a| a.cost.is_some()) {
        return fail("lot transfers should have no transacted price");
    }
    Ok(())
}

/// The unit cost of a dispose's transacted price, for display.
#[allow(dead_code)]
pub(crate) fn unit_price(amount: &Amount) -> Result<Option<Amount>> {
    amount
        .cost
        .as_deref()
        .map(|cost| match cost.kind {
            CostKind::Unit => Ok(cost.amount.clone()),
            CostKind::Total => divide_amount(&cost.amount, amount.quantity.abs()?),
        })
        .transpose()
}

/// A hint when a later same-date entry would have supplied the lots
/// (`laterSupplyHint`).
pub(crate) fn later_supply_hint(state: &State, t: &WorkTxn, later: &[&WorkTxn]) -> String {
    let unheld: Vec<(String, Commodity)> = t
        .postings
        .iter()
        .filter(|w| w.is(LotRole::TransferFrom) || w.is(LotRole::Dispose))
        .flat_map(|w| {
            w.amounts()
                .iter()
                .filter(|a| a.quantity.mantissa < 0)
                .map(move |a| (w.account().to_string(), a.commodity.clone()))
        })
        .filter(|(account, commodity)| {
            !state
                .get(commodity)
                .is_some_and(|lots| lots.values().any(|accounts| accounts.contains_key(account)))
        })
        .collect();
    for (account, commodity) in &unheld {
        for other in later.iter().take_while(|o| o.txn.date == t.txn.date) {
            let supplies = other.postings.iter().any(|q| {
                (q.is(LotRole::Acquire) || q.is(LotRole::TransferTo))
                    && q.account() == account
                    && q.amounts().iter().any(|a| &a.commodity == commodity)
            });
            if supplies {
                return format!(
                    "\n\nA later entry on the same date adds {} to {account}:\n  {} {}\nSame-date \
                     entries are processed in the order they are read; perhaps that entry should \
                     come first.",
                    commodity.0, other.txn.date, other.txn.description
                );
            }
        }
    }
    String::new()
}
