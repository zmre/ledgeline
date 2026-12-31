//! Which whole entries count as reconciled: the bank has seen them, so nobody
//! need be asked about them again.

use super::checkpoint::{Checkpoints, OwnTag, is_checkpoint};
use super::periods::{PeriodState, check_periods, status};
use crate::model::{Journal, Status, Transaction};

/// Tells whether an entry of one journal is reconciled.
#[derive(Debug, Clone, Default)]
pub struct Reconciled {
    checkpoints: Checkpoints,
    /// By place in [`Checkpoints::all`]: the period still says what its
    /// statement said, or only carries on what changed before it.
    trusted: Vec<bool>,
}

impl Reconciled {
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let checkpoints = Checkpoints::find(journal);
        let trusted = check_periods(journal, &checkpoints)
            .iter()
            .map(|period| period.state == PeriodState::Matches || !period.changed_here)
            .collect();
        Self {
            checkpoints,
            trusted,
        }
    }

    /// Whether `txn` is reconciled: one of its lines is tagged `reconciled:`
    /// with a date, or is on the newest statement of its account. A line that is
    /// there only because of its date doesn't count, unless it is marked `*`,
    /// when its own period no longer matches: it may be what changed.
    ///
    /// The entry that closes a period counts too. There is nothing in it to ask
    /// about.
    #[must_use]
    pub fn entry(&self, txn: &Transaction) -> bool {
        is_checkpoint(txn)
            || txn
                .postings
                .iter()
                .filter(|posting| posting.generated.is_none())
                .any(|posting| match OwnTag::of(posting) {
                    OwnTag::Reconciled(_) => true,
                    OwnTag::Outstanding => false,
                    OwnTag::None => {
                        !self.trusted.is_empty()
                            && posting.amounts.iter().any(|amount| {
                                self.checkpoints
                                    .covering_period(txn, posting, &amount.commodity)
                                    .is_some_and(|at| {
                                        self.trusted[at] || status(txn, posting) == Status::Cleared
                                    })
                            })
                    }
                })
    }
}
