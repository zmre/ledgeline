//! hledger 2's lot tracking: classification, lot selection by
//! reduction method, transfers, AVERAGE pools, short positions, inferred gain
//! postings and the lot checks, ported from hledger 2.0's
//! `Hledger.Data.Lots` and the lot rules of its balancer. hledger's
//! `doc/SPEC-lots.md` describes the algorithm; each stage here names the
//! hledger function it follows.
//!
//! # Where it runs
//!
//! [`apply_journal`] is a pass over a parsed journal, like
//! [`crate::auto::apply_journal`]: the parser's journal stays exactly as the
//! files write it (the editor writes from it), and the journal Ledgeline
//! serves and reports from is the processed one. hledger 2 tracks lots on
//! every read, so the server applies it always (before `--auto`).
//! The same pass balances an entry with no lots whose equity conversion
//! postings stand for a posting's cost, which hledger 2 also does on every
//! read ([`balance::prebalance_conversions`]).
//!
//! The processed journal is hledger's view without `--lots`, as `hledger
//! print -O json` shows it:
//!
//! - an acquisition carries its cost basis (`{$50}` inferred from `@ $50`
//!   under a `lots:` tag) and a basis carries its `@`;
//! - a disposal carries the selected lot's basis (`{2026-01-15, $50}`), or the
//!   fields its lots agree on, and its transacted price;
//! - a priced disposal with no gain posting gets one, to the first `type: G`
//!   account or `revenues:gain`, marked [`Generated::Lots`]; a written gain
//!   is checked and made exact;
//! - a lot transfer's fee, recorded in the commodity, is split off as a
//!   generated disposal.
//!
//! Every lot posting records its role and the lots it touched (one fragment
//! per lot, with its `--lots` subaccount) in [`Posting::lot`], which the
//! holdings report and the wire read.
//!
//! # Errors
//!
//! hledger 2 refuses a journal with a lot error. Ledgeline reads it: the
//! failing entry is served as written, without lot processing, and a
//! [`FindingKind::Lots`] finding carries hledger's message. Later entries
//! carry on with the lots as they stood.

mod balance;
mod calc;
mod classify;
pub(crate) mod config;
mod conversion;
mod gain;
pub mod holdings;
pub mod track;
mod work;

use crate::model::{
    AccountName, Amount, FindingKind, Generated, Journal, LotFragment, LotRole, ParseFinding,
    PostingLot, Transaction,
};
use config::{Config, Method, TagSite};
use std::collections::BTreeMap;
use std::sync::Arc;
use work::{LotError, WorkTxn};

/// The display precision hledger gives a non-terminating quotient.
pub(crate) use work::MAX_DISPLAY_PRECISION;

/// `numerator / denominator` as lot tracking divides (exact when it
/// terminates within twenty places, else rounded there), and whether it was
/// exact; `None` on overflow.
pub(crate) fn divide(
    numerator: crate::decimal::Dec,
    denominator: crate::decimal::Dec,
) -> Option<(crate::decimal::Dec, bool)> {
    work::div(numerator, denominator).ok()
}

/// An amount as hledger shows it in a lot name or message (`$50`).
#[must_use]
pub fn show_amount(amount: &Amount) -> String {
    work::show_amount(amount)
}

/// Is `account` named like a gain account (`revenues:gain`,
/// `income:capital-gains`, hledger's Gain-type name inference)?
#[must_use]
pub fn is_gain_account_name(account: &str) -> bool {
    config::infer_type(account) == Some(config::AcctType::Gain)
}

/// Does `journal` use lots at all (a `lots:` tag, or a lot annotation)? When
/// it does not, [`apply_journal`] only balances the entries whose equity
/// conversion postings stand for a cost, as every hledger 2 read does.
#[must_use]
pub fn uses_lots(journal: &Journal) -> bool {
    config::has_lot_features(journal)
}

/// How each commodity's lots are tracked in a journal, for a writer that is
/// about to add lot syntax to it ([`crate::lot_writer::LotTracking`]).
pub struct Tracking {
    cfg: Config,
    annotated: std::collections::BTreeSet<crate::model::Commodity>,
}

impl Tracking {
    /// Read `journal`'s `lots:` tags and lot annotations.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let annotated = journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .flat_map(|posting| &posting.amounts)
            .filter(|amount| amount.lot.is_some())
            .map(|amount| amount.commodity.clone())
            .collect();
        Self {
            cfg: Config::new(journal),
            annotated,
        }
    }

    /// How `commodity` is tracked in `account`: a `lots:` tag on the
    /// commodity covers it (unless the account opts out with `lots: NONE`),
    /// else lot annotations elsewhere in the journal, else nothing.
    #[must_use]
    pub fn get(
        &self,
        account: &str,
        commodity: &crate::model::Commodity,
    ) -> crate::lot_writer::LotTracking {
        use crate::lot_writer::LotTracking;
        if self.cfg.is_lotful(commodity) && !self.cfg.uses_no_lots(account) {
            LotTracking::Tagged
        } else if self.annotated.contains(commodity) {
            LotTracking::Annotated
        } else {
            LotTracking::Off
        }
    }
}

/// The reduction methods a `lots:` tag may name, as hledger spells them.
pub const METHODS: [&str; 9] = [
    "FIFO",
    "LIFO",
    "HIFO",
    "AVERAGE",
    "SPECID",
    "FIFOALL",
    "LIFOALL",
    "HIFOALL",
    "AVERAGEALL",
];

/// Each commodity a `lots:` tag tracks, with the method the tag names
/// (`FIFO` for an empty or unreadable value, as hledger defaults), in
/// declaration order.
#[must_use]
pub fn tracked_commodities(journal: &Journal) -> Vec<(crate::model::Commodity, &'static str)> {
    journal
        .commodity_tags
        .iter()
        .filter_map(|(commodity, tags)| {
            let (_, value) = tags
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("lots"))?;
            let method = Method::parse(value).map_or("FIFO", Method::name);
            Some((commodity.clone(), method))
        })
        .collect()
}

/// The journal with hledger 2's lot tracking applied (see the module docs).
#[must_use]
pub fn apply_journal(journal: &Journal) -> Journal {
    apply_cow(std::borrow::Cow::Borrowed(journal), false).into_owned()
}

/// [`apply_journal`] over a borrowed or owned journal, which is given back as
/// it is when lot tracking changes nothing. With `infer_costs`, as hledger 2
/// reads with `--infer-costs`: once an entry is balanced (and its lot
/// postings classified), a posting its equity conversion postings stand for
/// that has no cost gets the one they record
/// ([`conversion::infer_costs_from_equity`]), before lot calculation, so an
/// acquisition written that way gets its basis.
#[must_use]
pub fn apply_cow(
    journal: std::borrow::Cow<'_, Journal>,
    infer_costs: bool,
) -> std::borrow::Cow<'_, Journal> {
    // The cheap checks first: most journals use no lots, and a `Config`
    // (account types, commodity styles) costs a pass over every posting.
    let lots = config::has_lot_features(&journal);
    if already_applied(&journal) || !(lots || config::may_have_conversion_postings(&journal)) {
        return journal;
    }
    if lots {
        return std::borrow::Cow::Owned(tracked(&journal, infer_costs));
    }
    let entries = conversion_entries(&Config::new(&journal), &journal.transactions, infer_costs);
    match converted_journal(&journal, entries) {
        Some(converted) => std::borrow::Cow::Owned(converted),
        None => journal,
    }
}

/// [`apply_cow`] of a journal that uses lots.
fn tracked(journal: &Journal, infer_costs: bool) -> Journal {
    let cfg = Config::new(journal);
    let converted = conversion_entries(&cfg, &journal.transactions, infer_costs);
    let mut out = journal.clone();
    for (index, postings) in converted {
        out.transactions[index].postings = postings;
    }
    let mut findings: Vec<ParseFinding> = Vec::new();
    let fail = |findings: &mut Vec<ParseFinding>, index: usize, message: String| {
        let txn = &journal.transactions[index];
        findings.push(ParseFinding {
            kind: FindingKind::Lots,
            source_file: txn.source_file.clone(),
            line: txn.source_span.0.line,
            transaction: Some(index),
            account: None,
            message,
        });
    };

    // The entries lot tracking looks at, prepared and classified.
    let mut work: BTreeMap<usize, WorkTxn> = BTreeMap::new();
    for (index, txn) in journal.transactions.iter().enumerate() {
        if !has_lotful_amounts(&cfg, txn) {
            continue;
        }
        let mut t = WorkTxn::new(txn);
        let read = balance::prebalance(&cfg, &mut t).and_then(|()| {
            classify::classify(&cfg, &mut t);
            if infer_costs {
                conversion::infer_costs_from_equity(&cfg, &mut t)?;
            }
            Ok(())
        });
        match read {
            Ok(()) => {
                work.insert(index, t);
            }
            Err(LotError(message)) => fail(&mut findings, index, message),
        }
    }

    for (site, message) in cfg.tag_value_problems(journal) {
        findings.push(declaration_finding(journal, &site, message));
    }
    findings.extend(method_coherence(&cfg, journal));

    // Lot calculation, in date order (same-date entries in file order).
    let txns: Vec<&WorkTxn> = work.values().collect();
    let owned: Vec<WorkTxn> = txns.iter().map(|t| (*t).clone()).collect();
    if let Some((at, message)) = calc::duplicate_user_label(&owned) {
        let index = *work.keys().nth(at).unwrap_or(&0);
        fail(&mut findings, index, message);
        work.remove(&index);
    }
    let needs_labels = calc::dates_needing_labels(&owned);
    let ctx = calc::Ctx {
        cfg: &cfg,
        needs_labels: &needs_labels,
    };
    let mut order: Vec<usize> = work.keys().copied().collect();
    order.sort_by(|a, b| {
        journal.transactions[*a]
            .date
            .cmp(&journal.transactions[*b].date)
    });
    let mut state = calc::State::new();
    let mut processed: BTreeMap<usize, WorkTxn> = BTreeMap::new();
    for (step, index) in order.iter().enumerate() {
        let Some(t) = work.get(index) else { continue };
        match calc::process(&ctx, &mut state, t) {
            Ok(postings) => {
                let mut done = WorkTxn {
                    txn: t.txn.clone(),
                    postings,
                };
                match gain::add_or_check(&cfg, &mut done) {
                    Ok(()) => {
                        processed.insert(*index, done);
                    }
                    Err(LotError(message)) => {
                        fail(&mut findings, *index, with_read_as(&done, message));
                    }
                }
            }
            Err(LotError(message)) => {
                let later: Vec<&WorkTxn> = order[step + 1..]
                    .iter()
                    .filter_map(|other| work.get(other))
                    .collect();
                let hint = calc::later_supply_hint(&state, t, &later);
                fail(&mut findings, *index, with_read_as(t, message + &hint));
            }
        }
    }

    for (index, t) in processed {
        out.transactions[index].postings = collapse(t);
    }
    findings.extend(lot_subaccount_assertions(journal, &mut out));
    crate::parse::settle_after_lots(&mut out);
    out.findings.extend(findings);
    out
}

/// The journal as hledger 2 reads it with `--ignore-lots`: what an import
/// shows, the entries as the rules wrote them. hledger still reads every lot
/// and balances lot entries its lot-aware way, and does no more:
///
/// - A lot subaccount stays in the account name, spelled as hledger writes a
///   lot name (`assets:b:{2026-01-15, 1500 EUR}` for `{2026-01-15, 1.500
///   EUR}` under `decimal-mark ,`), and its lot is on the amount too, as
///   `print` then shows it (`2 AAA {2026-01-15, 1500 EUR}`).
/// - An amountless leg is inferred as lot tracking infers it: in units
///   opposite an equity posting (`-2 AAA`), else at the basis, which becomes
///   the lot posting's `@` (inferred: `print` leaves it out).
/// - No lot is selected or collapsed and no gain posting is added. An entry
///   whose lot stages fail is kept as read, as hledger skips the error.
///
/// Verified with hledger 2.0.99 `--ignore-lots print -O json` and `import
/// --dry-run`, 2026-12-19.
#[must_use]
pub fn ignoring_lots(journal: &Journal) -> Journal {
    if !(config::has_lot_features(journal) || config::may_have_conversion_postings(journal)) {
        return journal.clone();
    }
    let cfg = Config::new(journal);
    let mut out = journal.clone();
    for (index, postings) in conversion_entries(&cfg, &journal.transactions, false) {
        out.transactions[index].postings = postings;
    }
    for (index, txn) in journal.transactions.iter().enumerate() {
        if !has_lotful_amounts(&cfg, txn) {
            continue;
        }
        let mut t = WorkTxn::new(txn);
        let mut postings = match balance::prebalance_ignoring_lots(&cfg, &mut t) {
            Ok(()) => as_balanced(t),
            Err(LotError(_)) => txn.postings.clone(),
        };
        for posting in &mut postings {
            keep_lot_subaccount(posting);
        }
        out.transactions[index].postings = postings;
    }
    crate::parse::settle_after_lots(&mut out);
    out
}

/// The postings of an entry lot-aware balancing has been through, without
/// lot tracking's roles: a cost it inferred is marked inferred (the file
/// writes none), and a basis it copied onto an amountless leg is dropped.
fn as_balanced(t: WorkTxn) -> Vec<crate::model::Posting> {
    t.postings
        .into_iter()
        .map(|work| {
            let mut posting = work.posting;
            if work.generated {
                posting.generated = Some(Arc::new(Generated::Lots));
                posting.elided = false;
            }
            if work.written.len() == posting.amounts.len() {
                for (amount, written) in posting.amounts.iter_mut().zip(&work.written) {
                    if written.cost.is_none()
                        && let Some(cost) = amount.cost.as_deref_mut()
                    {
                        cost.inferred = true;
                    }
                }
            }
            strip_copied_basis(&work.written, work.role, &mut posting.amounts);
            posting.lot = None;
            posting
        })
        .collect()
}

/// A posting that wrote its lot as a subaccount keeps it in its account name
/// (see [`ignoring_lots`]); the lot stays on the amount, in hledger's
/// notation.
fn keep_lot_subaccount(posting: &mut crate::model::Posting) {
    let [amount] = posting.amounts.as_mut_slice() else {
        return;
    };
    let Some(lot) = amount
        .lot
        .as_deref_mut()
        .filter(|lot| lot.notation == crate::model::LotNotation::Subaccount)
    else {
        return;
    };
    posting.account.0 = format!("{}:{}", posting.account.0, work::Basis::of(lot).name());
    lot.notation = crate::model::LotNotation::Hledger;
}

/// A balance assertion on a posting that writes its lot subaccount
/// (`assets:stocks:{2026-01-15, $50}  -10 AAPL = 0 AAPL`) asserts that lot's
/// balance: hledger 2 checks it, before lot processing, against the postings
/// that write the same lot subaccount, and its collapsed view no longer
/// shows it (the parent's balance would differ). The check is made here, in
/// date order, and the assertion leaves the served posting.
fn lot_subaccount_assertions(raw: &Journal, served: &mut Journal) -> Vec<ParseFinding> {
    let lot_account = |posting: &crate::model::Posting, amount: &Amount| -> Option<String> {
        let lot = amount.lot.as_deref()?;
        (lot.notation == crate::model::LotNotation::Subaccount)
            .then(|| format!("{}:{}", posting.account.0, work::Basis::of(lot).name()))
    };
    let mut order: Vec<usize> = (0..raw.transactions.len()).collect();
    order.sort_by(|a, b| raw.transactions[*a].date.cmp(&raw.transactions[*b].date));
    let mut balances: BTreeMap<(String, crate::model::Commodity), crate::decimal::Dec> =
        BTreeMap::new();
    let mut findings = Vec::new();
    for index in order {
        let txn = &raw.transactions[index];
        for (at, posting) in txn.postings.iter().enumerate() {
            let Some((name, amount)) = posting
                .amounts
                .iter()
                .find_map(|amount| lot_account(posting, amount).map(|name| (name, amount)))
            else {
                continue;
            };
            let key = (name.clone(), amount.commodity.clone());
            let balance = balances
                .entry(key)
                .or_insert_with(crate::decimal::Dec::zero);
            *balance = balance.add(amount.quantity).unwrap_or(*balance);
            let Some(assertion) = &posting.balance_assertion else {
                continue;
            };
            let have = balances
                .get(&(name.clone(), assertion.amount.commodity.clone()))
                .copied()
                .unwrap_or_else(crate::decimal::Dec::zero);
            if have != assertion.amount.quantity {
                let shown = |quantity| {
                    work::show_amount(&Amount {
                        quantity,
                        ..assertion.amount.clone()
                    })
                };
                findings.push(ParseFinding {
                    kind: FindingKind::Lots,
                    source_file: txn.source_file.clone(),
                    line: assertion.position.line,
                    transaction: Some(index),
                    account: Some(name.clone()),
                    message: format!(
                        "balance assertion failed in {name}\nthe asserted balance is:       \
                         {}\nbut the calculated balance is: {}\n\nNote '{name}' is a lot \
                         subaccount.\nBalance assertions on lot subaccounts work only if all \
                         postings to this lot mention the lot subaccount name explicitly.",
                        shown(assertion.amount.quantity),
                        shown(have)
                    ),
                });
            }
            // The served entry may hold generated postings the file does not.
            if let Some(served_posting) = served.transactions[index]
                .postings
                .iter_mut()
                .filter(|p| p.generated.is_none())
                .nth(at)
            {
                served_posting.balance_assertion = None;
            }
        }
    }
    findings
}

/// Has lot tracking already run over `journal` (a posting carries its
/// result)? [`apply_journal`] is then the identity, so a caller handed the
/// served journal can apply it again safely.
fn already_applied(journal: &Journal) -> bool {
    journal.transactions.iter().any(|txn| {
        txn.postings.iter().any(|posting| {
            posting.lot.is_some() || matches!(posting.generated.as_deref(), Some(Generated::Lots))
        })
    })
}

/// [`apply_journal`], sharing the journal when it changes nothing: it uses
/// no lots and no entry's equity conversion postings stand for a cost.
#[must_use]
pub fn apply_shared(journal: &Arc<Journal>) -> Arc<Journal> {
    if uses_lots(journal) {
        return if already_applied(journal) {
            Arc::clone(journal)
        } else {
            Arc::new(apply_journal(journal))
        };
    }
    if !config::may_have_conversion_postings(journal) {
        return Arc::clone(journal);
    }
    converted_journal(
        journal,
        conversion_entries(&Config::new(journal), &journal.transactions, false),
    )
    .map_or_else(|| Arc::clone(journal), Arc::new)
}

/// A journal with no lots, with its [`conversion_entries`] in place; `None`
/// when there are none, so the caller can keep the journal it has.
fn converted_journal(
    journal: &Journal,
    converted: Vec<(usize, Vec<crate::model::Posting>)>,
) -> Option<Journal> {
    if converted.is_empty() {
        return None;
    }
    let mut out = journal.clone();
    for (index, postings) in converted {
        out.transactions[index].postings = postings;
    }
    crate::parse::settle_after_lots(&mut out);
    Some(out)
}

/// `journal` with each of its [`conversion_entries`] balanced in place, as
/// every read balances them, and nothing else of lot tracking done: what a
/// check of its entries' balance reads. Borrowed when no entry changes.
pub(crate) fn conversions_balanced(journal: &Journal) -> std::borrow::Cow<'_, Journal> {
    if !config::may_have_conversion_postings(journal) {
        return std::borrow::Cow::Borrowed(journal);
    }
    let converted = conversion_entries(&Config::new(journal), &journal.transactions, false);
    if converted.is_empty() {
        return std::borrow::Cow::Borrowed(journal);
    }
    let mut out = journal.clone();
    for (index, postings) in converted {
        out.transactions[index].postings = postings;
    }
    std::borrow::Cow::Owned(out)
}

/// `txn`'s postings balanced as [`conversion_entries`] balances an entry of
/// `journal` (with its declared account types and lot commodities), when
/// its equity conversion postings stand for a posting's cost; `None` when
/// they don't. For an entry the editor is about to write, which no read has
/// balanced yet.
pub(crate) fn conversion_balanced_postings(
    journal: &Journal,
    txn: &Transaction,
) -> Option<Vec<crate::model::Posting>> {
    let txns = std::slice::from_ref(txn);
    if !config::conversion_postings_possible(&journal.accounts, txns) {
        return None;
    }
    let cfg = Config::from_parts(txns, &journal.accounts, &journal.commodity_tags);
    conversion_entries(&cfg, txns, false)
        .into_iter()
        .next()
        .map(|(_, postings)| postings)
}

/// The entries with no lots whose equity conversion postings stand for a
/// posting's cost, by index, with their postings balanced as hledger 2
/// balances them ([`balance::prebalance_conversions`]). An entry the stage
/// refuses keeps the parser's balancing, and its balance check reports it.
/// With `infer_costs`, also those where `--infer-costs` adds a cost to the
/// balanced entry ([`conversion::infer_costs_from_equity`]).
fn conversion_entries(
    cfg: &Config,
    txns: &[Transaction],
    infer_costs: bool,
) -> Vec<(usize, Vec<crate::model::Posting>)> {
    txns.iter()
        .enumerate()
        .filter(|(_, txn)| {
            !has_lotful_amounts(cfg, txn)
                && txn
                    .postings
                    .iter()
                    .any(|posting| cfg.is_conversion(&posting.account.0))
        })
        .filter_map(|(index, txn)| {
            let mut t = WorkTxn::new(txn);
            let balanced = balance::prebalance_conversions(cfg, &mut t).ok()?;
            let costed = infer_costs && conversion::infer_costs_from_equity(cfg, &mut t).ok()?;
            (balanced || costed).then(|| (index, as_balanced(t)))
        })
        .collect()
}

/// Could this entry involve lots (`transactionHasLotfulAmounts`)?
fn has_lotful_amounts(cfg: &Config, txn: &Transaction) -> bool {
    txn.postings
        .iter()
        .flat_map(|p| &p.amounts)
        .any(|a| a.lot.is_some() || cfg.is_lotful(&a.commodity))
}

/// `postingsReadAs`, appended to a lot error.
fn with_read_as(t: &WorkTxn, message: String) -> String {
    if !t.postings.iter().any(|w| w.role.is_some()) {
        return message;
    }
    let read = |w: &work::Work| match w.role {
        Some(role) => role.code().to_string(),
        None if w.parent_assertion => "balance-assertion".to_string(),
        None => "unclassified".to_string(),
    };
    // A posting split across lots is listed once, as written (hledger's
    // `writtenPostings`): its later fragments follow the first.
    let later_fragment = |at: usize| {
        at > 0
            && t.postings[at].split_of.is_some()
            && t.postings[at].split_of == t.postings[at - 1].split_of
    };
    let written: Vec<String> = t
        .postings
        .iter()
        .enumerate()
        .filter(|&(at, w)| !w.generated && !later_fragment(at))
        .map(|(_, w)| read(w))
        .collect();
    let generated: Vec<String> = t
        .postings
        .iter()
        .filter(|w| w.generated)
        .map(read)
        .collect();
    let mut line = format!("Postings were read as: {}", written.join(", "));
    if !generated.is_empty() {
        line.push_str(&format!("; and generated: {}", generated.join(", ")));
    }
    format!("{}\n\n{line}.", message.trim_end_matches('\n'))
}

/// A finding at a `lots:` tag's declaration.
fn declaration_finding(journal: &Journal, site: &TagSite, message: String) -> ParseFinding {
    match site {
        TagSite::Account(index) => {
            let decl = &journal.accounts[*index];
            ParseFinding {
                kind: FindingKind::Lots,
                source_file: decl.source_file.clone(),
                line: decl.position.line,
                transaction: None,
                account: Some(decl.name.0.clone()),
                message,
            }
        }
        TagSite::Commodity(commodity) => ParseFinding {
            kind: FindingKind::Lots,
            source_file: journal.source_files.first().cloned().unwrap_or_default(),
            line: 0,
            transaction: None,
            account: None,
            message: format!("{message}\n(commodity {})", commodity.0),
        },
    }
}

/// `journalCheckLotsMethodCoherence`: a global (`*ALL`) method must be every
/// holding account's method for that commodity and direction.
fn method_coherence(cfg: &Config, journal: &Journal) -> Vec<ParseFinding> {
    let mut holdings: BTreeMap<(crate::model::Commodity, config::Direction), Vec<String>> =
        BTreeMap::new();
    for posting in journal.transactions.iter().flat_map(|t| &t.postings) {
        for amount in &posting.amounts {
            if cfg.tracks(posting, amount) {
                let account = posting.account.0.clone();
                let entry = holdings
                    .entry((amount.commodity.clone(), cfg.direction_or_long(&account)))
                    .or_default();
                if !entry.contains(&account) {
                    entry.push(account);
                }
            }
        }
    }
    let mut findings = Vec::new();
    for ((commodity, _), mut accounts) in holdings {
        accounts.sort();
        let resolved: Vec<(String, Method, String)> = accounts
            .into_iter()
            .map(|account| {
                let (method, source) = cfg.method(&account, &commodity);
                (account, method, source)
            })
            .collect();
        let Some((global_account, global, global_source)) =
            resolved.iter().find(|(_, m, _)| m.is_global())
        else {
            continue;
        };
        let conflicts: Vec<String> = resolved
            .iter()
            .filter(|(_, m, _)| m != global)
            .map(|(account, method, source)| {
                format!("  {account} uses {} ({source})", method.name())
            })
            .collect();
        if conflicts.is_empty() {
            continue;
        }
        findings.push(ParseFinding {
            kind: FindingKind::Lots,
            source_file: journal.source_files.first().cloned().unwrap_or_default(),
            line: 0,
            transaction: None,
            account: Some(global_account.clone()),
            message: format!(
                "{} uses the global method {} ({global_source}) in {global_account},\nbut a \
                 different method elsewhere:\n{}\nA global (*ALL) method must be used by every \
                 account holding the commodity.\nDeclare it once on the commodity declaration, and \
                 remove conflicting account lots: tags.",
                commodity.0,
                global.name(),
                conflicts.join("\n")
            ),
        });
    }
    findings
}

/// hledger's view without `--lots` (`journalCollapseLotDetail`): lot
/// subaccounts stripped, a posting's per-lot fragments merged back into one,
/// synthetic assertion carriers dropped; each lot posting keeps its role and
/// fragments in [`crate::model::Posting::lot`].
fn collapse(t: WorkTxn) -> Vec<crate::model::Posting> {
    let mut out = Vec::new();
    let (carriers, postings): (Vec<work::Work>, Vec<work::Work>) =
        t.postings.into_iter().partition(|w| w.parent_assertion);
    let mut parts = postings.into_iter().peekable();
    while let Some(first) = parts.next() {
        let mut run = vec![first];
        if let Some(origin) = run[0].split_of {
            while parts.peek().is_some_and(|w| w.split_of == Some(origin)) {
                run.extend(parts.next());
            }
        }
        let fragments: Vec<LotFragment> = run
            .iter()
            .filter_map(|w| {
                let account = w.lot_account.clone()?;
                let [amount] = w.amounts() else { return None };
                Some(LotFragment {
                    account,
                    amount: amount.clone(),
                })
            })
            .collect();
        let mut merged = run[0].clone();
        if run.len() > 1 {
            merged.posting.amounts = merge_amounts(&run);
            merged.posting.balance_assertion = run
                .iter()
                .find_map(|w| w.posting.balance_assertion.clone())
                .or_else(|| merged.posting.balance_assertion.clone());
        }
        let mut posting = merged.posting;
        if merged.generated {
            posting.generated = Some(Arc::new(Generated::Lots));
            posting.elided = false;
        }
        if let Some(role) = merged.role {
            posting.lot = Some(Arc::new(PostingLot {
                role,
                fragments,
                written: if merged.generated {
                    Vec::new()
                } else {
                    merged.written.clone()
                },
            }));
        }
        strip_copied_basis(&merged.written, merged.role, &mut posting.amounts);
        out.push(posting);
    }
    // A balance assertion lot tracking moved off a split posting rides on a
    // zero generated posting to the parent, last in the entry, where the
    // assertion check still sees it. hledger's collapsed view drops it (it
    // checked the assertion before lot processing); so do the wire and the
    // rows ([`is_assertion_carrier`]).
    for carrier in carriers {
        let mut posting = carrier.posting;
        posting.generated = Some(Arc::new(Generated::Lots));
        posting.elided = false;
        posting.lot = None;
        posting
            .tags
            .push((PARENT_ASSERTION_TAG.to_string(), String::new()));
        out.push(posting);
    }
    out
}

/// The lot detail hledger shows with `--lots`, the journal before
/// `journalCollapseLotDetail`: each lot posting back in its lot subaccount
/// (`assets:broker:{2026-01-15, $50}`), one posting per lot it moved
/// (marked [`LotMarks::lot_split`](crate::model::LotMarks) when several),
/// and the carrier of a balance assertion moved off it shown right after
/// them (after any conversion postings `--infer-equity` added there, as
/// hledger adds those before collapsing). For a report's journal; nothing
/// re-reads it.
pub(crate) fn expand_lot_detail(journal: &mut Journal) {
    for txn in &mut journal.transactions {
        if !txn.postings.iter().any(|posting| posting.lot.is_some()) {
            continue;
        }
        let (mut carriers, postings): (Vec<crate::model::Posting>, Vec<crate::model::Posting>) =
            std::mem::take(&mut txn.postings)
                .into_iter()
                .partition(is_assertion_carrier);
        for carrier in &mut carriers {
            carrier
                .tags
                .retain(|(name, _)| name != PARENT_ASSERTION_TAG);
            carrier.lot_marks.parent_assertion = true;
        }
        let mut out = Vec::with_capacity(postings.len() + carriers.len());
        // A carrier follows its posting's lots and any conversion postings
        // `--infer-equity` added after them.
        let mut pending: Option<crate::model::Posting> = None;
        for posting in postings {
            if !matches!(posting.generated.as_deref(), Some(Generated::Conversion)) {
                out.extend(pending.take());
            }
            let Some(lot) = posting.lot.clone().filter(|lot| !lot.fragments.is_empty()) else {
                out.push(posting);
                continue;
            };
            let split = lot.fragments.len() > 1;
            let moved = lot
                .fragments
                .iter()
                .any(|fragment| fragment.account != posting.account.0);
            for fragment in &lot.fragments {
                let mut part = posting.clone();
                part.account = AccountName(fragment.account.clone());
                part.amounts = vec![fragment.amount.clone()];
                part.lot = Some(Arc::new(PostingLot {
                    role: lot.role,
                    fragments: vec![fragment.clone()],
                    written: lot.written.clone(),
                }));
                part.lot_marks.lot_split = split;
                if split {
                    part.balance_assertion = None;
                }
                out.push(part);
            }
            if moved
                && let Some(at) = carriers
                    .iter()
                    .position(|carrier| carrier.account == posting.account)
            {
                pending = Some(carriers.remove(at));
            }
        }
        out.extend(pending);
        out.extend(carriers);
        txn.postings = out;
    }
}

/// hledger's hidden tag on a balance assertion's carrier posting.
const PARENT_ASSERTION_TAG: &str = "_lot-parent-assertion";

/// Is this the zero posting that carries a balance assertion lot tracking
/// moved off a split posting? Hidden on the wire, as in hledger's JSON.
#[must_use]
pub fn is_assertion_carrier(posting: &crate::model::Posting) -> bool {
    matches!(posting.generated.as_deref(), Some(Generated::Lots))
        && posting
            .tags
            .iter()
            .any(|(name, _)| name == PARENT_ASSERTION_TAG)
}

/// `journalStripBalancerCopiedBases`: an unclassified posting whose amount
/// the balancer inferred keeps no lot it copied.
fn strip_copied_basis(written: &[Amount], role: Option<LotRole>, amounts: &mut [Amount]) {
    if written.is_empty() && role.is_none() {
        for amount in amounts {
            amount.lot = None;
        }
    }
}

/// Several fragments summed back into one amount, with the basis fields all
/// their lots agree on (`mergeLotSplits`).
fn merge_amounts(run: &[work::Work]) -> Vec<Amount> {
    // Fragments with different costs (an in-kind disposal priced at each
    // lot's basis) are summed at their exact total costs, into one amount.
    let cost_key = |amount: &Amount| {
        amount.cost.as_deref().map(|cost| {
            (
                cost.kind,
                cost.amount.commodity.clone(),
                cost.amount.quantity.normalized(),
            )
        })
    };
    let keys: Vec<_> = run.iter().flat_map(|w| w.amounts()).map(cost_key).collect();
    let mixed_costs = keys
        .first()
        .is_some_and(|first| keys.iter().any(|key| key != first));
    let mut sum = work::Sum::default();
    for w in run {
        for amount in w.amounts() {
            if mixed_costs {
                let _ = sum.add(&unit_cost_to_total(amount));
            } else {
                let _ = sum.add(amount);
            }
        }
    }
    let bases: Vec<work::Basis> = run
        .iter()
        .flat_map(|w| w.amounts())
        .filter_map(|a| a.lot.as_deref().map(work::Basis::of))
        .collect();
    // hledger compares the lots' costs with their styles: an AVERAGE pool's
    // rewritten cost and a newly styled one never agree, equal or not.
    let lineages: std::collections::BTreeSet<Option<bool>> =
        run.iter().map(|w| w.basis_styled).collect();
    let agreed = |f: &dyn Fn(&work::Basis) -> Option<String>| {
        let first = bases.first().and_then(f);
        bases
            .iter()
            .all(|b| f(b) == first)
            .then_some(first)
            .flatten()
    };
    let common = work::Basis {
        date: agreed(&|b| b.date.clone()),
        label: agreed(&|b| b.label.clone()),
        cost: {
            let first = bases.first().and_then(|b| b.cost.clone());
            (lineages.len() <= 1
                && bases.iter().all(|b| match (&b.cost, &first) {
                    (Some(x), Some(y)) => x.commodity == y.commodity && x.quantity == y.quantity,
                    (None, None) => true,
                    _ => false,
                }))
            .then_some(first)
            .flatten()
        },
        styled: false,
    };
    sum.all()
        .into_iter()
        .map(|amount| {
            let mut amount = work::with_quantity(amount, amount.quantity);
            if !bases.is_empty() {
                let mut lot = common.to_lot();
                if let Some(written) = amount.lot.as_deref() {
                    lot.notation = written.notation;
                }
                amount.lot = Some(Box::new(lot));
            }
            amount
        })
        .collect()
}

/// An amount's unit cost as the equivalent total cost (exact, every digit
/// shown, or eight places for an infinite decimal), as hledger's
/// `journalCollapseLotDetail` sums fragments of different costs.
fn unit_cost_to_total(amount: &Amount) -> Amount {
    let Some(cost) = amount
        .cost
        .as_deref()
        .filter(|cost| cost.kind == crate::model::CostKind::Unit)
    else {
        return amount.clone();
    };
    let Ok(total) = amount
        .quantity
        .mul(cost.amount.quantity)
        .and_then(|total| total.abs())
    else {
        return amount.clone();
    };
    let mut total_cost = cost.clone();
    total_cost.kind = crate::model::CostKind::Total;
    total_cost.amount.quantity = total;
    total_cost.amount.style.precision = cost.amount.product_precision(total);
    Amount {
        cost: Some(Box::new(total_cost)),
        ..amount.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decimal::Dec;
    use crate::model::{LotNotation, Posting};
    use crate::parse::parse_journal;

    fn read(text: &str) -> Journal {
        parse_journal(text, "t.journal").expect("parses")
    }

    fn accounts(txn: &Transaction) -> Vec<&str> {
        txn.postings
            .iter()
            .map(|posting| posting.account.0.as_str())
            .collect()
    }

    fn only(posting: &Posting) -> &Amount {
        match posting.amounts.as_slice() {
            [amount] => amount,
            other => panic!("one amount, got {other:?}"),
        }
    }

    /// hledger 2.0.99 `--ignore-lots print -O json`: the name stays, in
    /// hledger's spelling, and the equity leg takes the units.
    #[test]
    fn ignoring_lots_keeps_a_lot_subaccount_and_balances_in_units() {
        let raw = read(concat!(
            "decimal-mark ,\n\n2026-01-15\n",
            "    assets:b:{2026-01-15, 1.500 EUR}    2 AAA\n",
            "    equity:x\n",
        ));
        let view = ignoring_lots(&raw);
        let txn = &view.transactions[0];
        assert_eq!(
            accounts(txn),
            ["assets:b:{2026-01-15, 1500 EUR}", "equity:x"]
        );
        let lotted = only(&txn.postings[0]);
        let lot = lotted.lot.as_deref().expect("the lot stays on the amount");
        assert_eq!(lot.notation, LotNotation::Hledger);
        assert_eq!(lot.date.as_deref(), Some("2026-01-15"));
        assert!(lotted.cost.is_none(), "opposite equity, no `@` is inferred");
        let units = only(&txn.postings[1]);
        assert_eq!(
            (units.commodity.0.as_str(), units.quantity),
            ("AAA", Dec::new(-2, 0))
        );
        assert!(units.lot.is_none() && units.cost.is_none());
        // Journal reading is unchanged: lot tracking collapses the name.
        assert_eq!(
            accounts(&apply_journal(&raw).transactions[0]),
            ["assets:b", "equity:x"]
        );
    }

    /// Opposite any other account the basis becomes the `@`, inferred, and
    /// the leg is balanced at it.
    #[test]
    fn ignoring_lots_infers_the_cost_opposite_cash() {
        let raw = read(concat!(
            "2026-01-15\n",
            "    assets:b:{2026-01-15, EUR 1,500.00}    2 AAA\n",
            "    assets:cash\n",
        ));
        let view = ignoring_lots(&raw);
        let txn = &view.transactions[0];
        assert_eq!(
            accounts(txn),
            ["assets:b:{2026-01-15, EUR 1500.00}", "assets:cash"]
        );
        let cost = only(&txn.postings[0]).cost.as_deref().expect("a cost");
        assert!(cost.inferred, "the file writes no `@`");
        assert_eq!(cost.amount.quantity, Dec::new(150_000, 2));
        let cash = only(&txn.postings[1]);
        assert_eq!(cash.quantity, Dec::new(-300_000, 2));
        // Written as `hledger import` writes it, without the `@`.
        let text = crate::import::engine::print_text(&view);
        assert!(
            text.contains("{2026-01-15, EUR 1500.00}") && !text.contains('@'),
            "{text}"
        );
    }

    /// A lot annotation balances the same way, and keeps its account.
    #[test]
    fn ignoring_lots_balances_an_annotated_lot_in_units_too() {
        let raw = read(concat!(
            "2026-01-15\n",
            "    assets:b    2 AAA {2026-01-15, 1500 EUR}\n",
            "    equity:x\n",
        ));
        // The parser alone balances at the basis.
        assert_eq!(
            only(&raw.transactions[0].postings[1]).quantity,
            Dec::new(-3000, 0)
        );
        let view = ignoring_lots(&raw);
        let txn = &view.transactions[0];
        assert_eq!(accounts(txn), ["assets:b", "equity:x"]);
        assert_eq!(only(&txn.postings[1]).quantity, Dec::new(-2, 0));
    }

    #[test]
    fn ignoring_lots_leaves_a_journal_without_lots_alone() {
        let raw = read("2026-01-15\n    assets:b:{x}    $5\n    assets:cash\n");
        let view = ignoring_lots(&raw);
        assert_eq!(view.transactions, raw.transactions);
    }

    /// An exchange recorded with equity conversion postings beside its cost,
    /// the amountless leg last.
    const CONVERTED: &str = concat!(
        "2026-01-01\n",
        "    assets:euros    €100 @ $1.35\n",
        "    equity:conversion:$-€:€    €-100\n",
        "    equity:conversion:$-€:$    $135\n",
        "    assets:dollars\n",
    );

    /// Each posting's amounts as `quantity commodity`, and whether it is
    /// marked as a cost or a conversion posting.
    fn shown(txn: &Transaction) -> Vec<(String, bool, bool)> {
        txn.postings
            .iter()
            .map(|posting| {
                let amounts: Vec<String> = posting
                    .amounts
                    .iter()
                    .map(|amount| {
                        let q = amount.quantity.normalized();
                        match q.places {
                            0 => format!("{} {}", q.mantissa, amount.commodity.0),
                            places => format!("{}e-{places} {}", q.mantissa, amount.commodity.0),
                        }
                    })
                    .collect();
                (
                    amounts.join(", "),
                    posting.lot_marks.cost_posting,
                    posting.lot_marks.conversion_posting,
                )
            })
            .collect()
    }

    fn row(amounts: &str, cost: bool, conversion: bool) -> (String, bool, bool) {
        (amounts.to_string(), cost, conversion)
    }

    /// hledger 2.0.99 `print -x` infers `$-135`: the conversion postings
    /// stand for the euros' cost, so it is left out of balancing. The parser
    /// alone balances at cost, as hledger 1.52 does.
    #[test]
    fn conversion_postings_stand_for_a_cost_outside_lots() {
        let raw = read(CONVERTED);
        assert_eq!(
            shown(&raw.transactions[0])[3],
            row("-270 $, 100 €", false, false)
        );
        let expected = [
            row("100 €", true, false),
            row("-100 €", false, true),
            row("135 $", false, true),
            row("-135 $", false, false),
        ];
        assert_eq!(shown(&apply_journal(&raw).transactions[0]), expected);
        let shared = apply_shared(&Arc::new(raw.clone()));
        assert_eq!(shown(&shared.transactions[0]), expected);
        assert_eq!(shown(&ignoring_lots(&raw).transactions[0]), expected);
    }

    /// Written out, the same entry balances: hledger 2.0.99 and 1.52 accept it.
    #[test]
    fn a_written_out_conversion_balances() {
        let raw = read(&CONVERTED.replace("assets:dollars\n", "assets:dollars    $-135\n"));
        assert!(
            !crate::parse::check_transaction_balances(&raw)
                .expect("checks")
                .is_empty(),
            "the parser alone balances at cost"
        );
        let served = apply_journal(&raw);
        assert!(
            crate::parse::check_transaction_balances(&served)
                .expect("checks")
                .is_empty()
        );
    }

    /// hledger 2.0.99: a cost the conversion postings do not match is
    /// balanced at cost (`$-275, €100`), and the journal is shared as it is.
    #[test]
    fn an_unmatched_cost_is_balanced_at_cost() {
        let raw = Arc::new(read(&CONVERTED.replace("@ $1.35", "@ $1.40")));
        let served = apply_shared(&raw);
        assert!(Arc::ptr_eq(&served, &raw));
        assert_eq!(
            shown(&served.transactions[0])[3],
            row("-275 $, 100 €", false, false)
        );
    }

    /// hledger 2.0.99 `print -O json`: a costless posting a conversion amount
    /// matches is marked too, and nothing else changes.
    #[test]
    fn a_costless_match_is_only_marked() {
        let raw = read(
            &CONVERTED
                .replace(" @ $1.35", "")
                .replace("assets:dollars\n", "assets:dollars    $-135\n"),
        );
        let served = apply_journal(&raw);
        assert_eq!(
            shown(&served.transactions[0]),
            [
                row("100 €", true, false),
                row("-100 €", false, true),
                row("135 $", false, true),
                row("-135 $", false, false),
            ]
        );
    }

    /// An account declared `type: V` is a conversion account whatever its
    /// name, and `equity:conversion` still is by its name (hledger stops that
    /// guess once some account declares `V`).
    #[test]
    fn declared_conversion_accounts() {
        let raw = read(concat!(
            "account fx  ; type: V\n\n",
            "2026-01-01\n",
            "    assets:euros    €100 @@ $135\n",
            "    fx:eur    €-100\n",
            "    fx:usd    $135\n",
            "    assets:dollars\n\n",
            "2026-01-02\n",
            "    assets:euros    €50 @ $1.30\n",
            "    equity:conversion:a    €-50\n",
            "    equity:conversion:b    $65\n",
            "    assets:dollars\n",
        ));
        let served = apply_journal(&raw);
        assert_eq!(
            shown(&served.transactions[0])[3],
            row("-135 $", false, false)
        );
        assert_eq!(
            shown(&served.transactions[1])[3],
            row("-65 $", false, false)
        );
    }

    #[test]
    fn conversion_candidates_need_a_pair_beside_another_posting() {
        let candidate = |text: &str| config::may_have_conversion_postings(&read(text));
        assert!(candidate(CONVERTED));
        assert!(!candidate(
            "2026-01-01\n    equity:trade:a    €1\n    equity:trade:b    €-1\n"
        ));
        assert!(!candidate(
            "2026-01-01\n    assets:a    €1\n    equity:opening    €-1\n    equity:x    €0\n"
        ));
        assert!(candidate(concat!(
            "account fx  ; type: Conversion\n\n2026-01-01\n",
            "    assets:a    €1\n    fx:a    €-1\n    fx:b:c    $1\n    assets:b\n",
        )));
    }

    /// hledger 2.0.99: without `--infer-costs` the buy is refused ("AAPL is
    /// lotful but this acquire posting has no cost basis or price"); with
    /// it, `print` shows `10 AAPL {$100} @@ $1000`.
    #[test]
    fn infer_costs_gives_an_acquisition_written_with_conversion_postings_its_basis() {
        let raw = read(concat!(
            "commodity AAPL  ; lots:\n\n2026-01-02 buy\n",
            "    assets:cash          $-1000\n",
            "    equity:conversion     $1000\n",
            "    equity:conversion  -10 AAPL\n",
            "    assets:stock        10 AAPL\n",
        ));
        let refused = apply_journal(&raw);
        assert!(
            refused
                .findings
                .iter()
                .any(|finding| finding.kind == FindingKind::Lots)
        );
        let read = apply_cow(std::borrow::Cow::Borrowed(&raw), true);
        assert!(
            read.findings
                .iter()
                .all(|finding| finding.kind != FindingKind::Lots)
        );
        let bought = only(&read.transactions[0].postings[3]);
        let cost = bought.cost.as_deref().expect("the inferred cost");
        assert_eq!(
            (cost.kind, cost.amount.quantity, cost.inferred),
            (crate::model::CostKind::Total, Dec::new(1000, 0), false)
        );
        let basis = bought.lot_cost().expect("a basis");
        assert_eq!(basis.basis.quantity, Dec::new(100, 0));
    }
}
