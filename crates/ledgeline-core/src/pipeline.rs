//! The journal as hledger reads it, built from the journal as the files write
//! it: the passes hledger runs on every read, in its order.
//!
//! 1. Lot tracking ([`crate::lots`]): hledger 2 classifies lot postings,
//!    infers their costs and bases and adds gain postings (with
//!    `--infer-costs`, giving postings the costs their equity conversion
//!    postings record first).
//! 2. Costs inferred from amounts ([`crate::implied_costs`]): an entry
//!    balanced by two commodities gets the conversion cost that balances it.
//! 3. With `--auto` in force, the `=` rules ([`crate::auto`]), whose `*N`
//!    amounts copy the matched posting's cost, inferred or not; then step 2
//!    again, for a balanced-virtual pair a rule generated on its own.
//!
//! The parser's journal stays exactly as the files write it: the editor
//! writes from it. Every report, view and check reads the processed one.

use crate::model::{Journal, Transaction};
use std::borrow::Cow;
use std::sync::Arc;

/// `raw` processed as hledger reads it (see the module docs), with `--auto`
/// when `auto` is set. A journal no pass changes is shared as it is.
#[must_use]
pub fn processed(raw: &Arc<Journal>, auto: bool) -> Arc<Journal> {
    let lotted = crate::lots::apply_shared(raw);
    let costed = crate::implied_costs::apply_shared(&lotted);
    if auto && !raw.auto_rules.is_empty() {
        let applied = Arc::new(crate::auto::apply_journal(&costed));
        crate::implied_costs::apply_shared(&applied)
    } else {
        costed
    }
}

/// [`processed`] for a journal held by value.
#[must_use]
pub fn processed_journal(raw: &Journal, auto: bool) -> Journal {
    processed_cow(Cow::Borrowed(raw), auto, false).into_owned()
}

/// [`processed_journal`] over a borrowed or owned journal, which no pass that
/// changes nothing copies: most books come back as they were given. With
/// `infer_costs`, as hledger reads with `--infer-costs`: lot tracking gives a
/// posting its equity conversion postings stand for the cost they record
/// ([`crate::lots::apply_cow`]).
#[must_use]
pub fn processed_cow(raw: Cow<'_, Journal>, auto: bool, infer_costs: bool) -> Cow<'_, Journal> {
    let auto = auto && !raw.auto_rules.is_empty();
    let costed = crate::implied_costs::apply_cow(crate::lots::apply_cow(raw, infer_costs));
    if auto {
        crate::implied_costs::apply_cow(Cow::Owned(crate::auto::apply_journal(&costed)))
    } else {
        costed
    }
}

/// `raw` with its timedot and timeclock entries among its transactions, in
/// the order hledger read them (see [`Journal::time_transactions`]), as
/// hledger's commands read them: its reports and its checks. Ledgeline's own
/// views never count hours as money, so only those read this. Borrowed when
/// it has none.
#[must_use]
pub fn with_time_entries(raw: &Journal) -> Cow<'_, Journal> {
    if raw.time_transactions.is_empty() {
        return Cow::Borrowed(raw);
    }
    let mut file = raw.clone();
    let regular = std::mem::take(&mut file.transactions);
    let mut time = std::mem::take(&mut file.time_transactions)
        .into_iter()
        .peekable();
    let mut read_order: Vec<Transaction> = Vec::with_capacity(regular.len() + time.len());
    for (read_before, txn) in regular.into_iter().enumerate() {
        let read_before = u32::try_from(read_before).unwrap_or(u32::MAX);
        read_order.extend(std::iter::from_fn(|| {
            time.next_if(|entry| entry.index.0 <= read_before)
        }));
        read_order.push(txn);
    }
    read_order.extend(time);
    file.transactions = read_order;
    Cow::Owned(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CostKind;
    use crate::parse::parse_journal;

    #[test]
    fn an_auto_posting_copies_the_inferred_cost() {
        let raw = parse_journal(
            "= assets:eur\n    assets:x  *1\n    assets:y  *-1\n\n2026-03-01\n    assets:eur  -90 \
             EUR\n    assets:usd  $100\n",
            "auto.journal",
        )
        .expect("parses");
        let served = processed_journal(&raw, true);
        let postings = &served.transactions[0].postings;
        let accounts: Vec<&str> = postings.iter().map(|p| p.account.0.as_str()).collect();
        assert_eq!(
            accounts,
            ["assets:eur", "assets:x", "assets:y", "assets:usd"]
        );
        for (at, posting) in postings.iter().enumerate().take(3) {
            let cost = posting.amounts[0].cost.as_deref().expect("a cost");
            assert_eq!(cost.kind, CostKind::Total, "posting {at}");
            assert!(cost.inferred, "posting {at}");
        }
        assert!(postings[3].amounts[0].cost.is_none());
    }

    #[test]
    fn a_generated_balanced_virtual_pair_gets_its_own_cost() {
        let raw = parse_journal(
            "= assets:usd\n    [x]  *1\n    [y]  -90 EUR\n\n2026-03-01\n    assets:eur  -90 EUR\n    \
             assets:usd  $100\n",
            "auto.journal",
        )
        .expect("parses");
        let served = processed_journal(&raw, true);
        let postings = &served.transactions[0].postings;
        let x = postings.iter().find(|p| p.account.0 == "x").expect("x");
        let cost = x.amounts[0].cost.as_deref().expect("a cost on [x]");
        assert_eq!(cost.amount.commodity.0, "EUR");
        assert_eq!(cost.kind, CostKind::Total);
        let shared = Arc::new(raw);
        assert_eq!(*processed(&shared, true), served);
    }

    #[test]
    fn a_journal_no_pass_changes_is_shared() {
        let raw = Arc::new(
            parse_journal("2026-01-01\n    a  $1\n    b\n", "plain.journal").expect("parses"),
        );
        assert!(Arc::ptr_eq(&processed(&raw, true), &raw));
    }
}
