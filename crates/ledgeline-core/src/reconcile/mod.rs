//! Reconciled periods, as the journal records them.
//!
//! A person reconciles an account against a statement: these postings are on
//! it, those are not, and the bank's figure is this. The journal keeps that in
//! plain hledger, so the books still say it without Ledgeline:
//!
//! ```journal
//! 2026-01-08 * Groceries
//!     expenses:food              $40.00
//!     assets:bank:checking      $-40.00  ; outstanding:2026-01-12
//!
//! 2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:800.00
//!     assets:bank:checking        $0.00 = $760.00
//! ```
//!
//! The second entry is a **checkpoint** ([`Checkpoint`]). It asserts what the
//! books hold at the end of the statement's day and carries the statement's own
//! figure in a tag. Only the postings the two differ by are tagged. Everything
//! else dated by then is on the statement.
//!
//! [`checkpoint`] reads and builds these; [`flags`] works out what to write for
//! the reconciled marks another app exported, and [`keep`] keeps the periods
//! closed before an import right; [`periods`] tells whether each
//! still matches its statement, and [`entries`] which entries that settles.
//! [`overview`](mod@overview) lists the accounts there are
//! to reconcile. [`session`] is one statement to tick entries against, [`finish`](mod@finish) closes it and takes it back, and [`absorb`]
//! changes a closed period without making it false. [`explain`](mod@explain)
//! says what a difference could be, [`adjust`](mod@adjust) writes it off, and
//! [`draft`] keeps the ticks of one that isn't finished.
//!
//! The tags are named here and nowhere else.

pub mod absorb;
pub mod adjust;
pub mod checkpoint;
pub mod draft;
pub mod entries;
pub mod explain;
pub mod finish;
pub mod flags;
pub mod keep;
pub mod overview;
pub mod periods;
pub mod session;
pub mod words;

pub use absorb::{
    Affected, Restated, Touched, affected, affected_by_import, into_reconciled, set_aside, settle,
    settle_added,
};
pub use adjust::{Adjust, adjust, usual_account};
pub use checkpoint::{Checkpoint, CheckpointSpec, Checkpoints, checkpoint_entry};
pub use draft::{Draft, Drafts, Tick};
pub use entries::Reconciled;
pub use explain::{Explained, Fix, Idea, explain};
pub use finish::{Books, Finish, Finished, finish, open, remove};
pub use flags::{
    AccountFlags, Checks, Corrected, Effect, FlagPlan, FlaggedEntry, HeldLines, LineTag,
    NoCheckpoint, Place, plan_flags, plan_flags_with, set_tag,
};
pub use keep::KeepError;

pub use overview::{AccountKind, Newest, Standing, overview};
pub use session::{Ask, Group, Locked, Previous, ReconcileError, Row, Session};

/// On a posting: the date of the statement it is on. On a checkpoint: the date
/// of the statement it closes.
pub const RECONCILED: &str = "reconciled";

/// On a posting: it was not on the statement of this date, though it is dated
/// by then.
pub const OUTSTANDING: &str = "outstanding";

/// On a checkpoint: the balance the statement shows, as a plain number. A tag's
/// value ends at a comma, so it has no symbol and no digit groups.
pub const STATEMENT: &str = "statement";

/// On a checkpoint: only postings tagged [`RECONCILED`] are on its statement.
/// Written by an import when most of an account's lines were never reconciled.
pub const ONLY_TAGGED: &str = "only-tagged";

/// On a checkpoint: an import wrote it, and worked out its figures from the
/// entries there were. Without it the figures are a person's, and stay.
pub const FROM_IMPORT: &str = "from-import";

/// On a checkpoint: hledger's own convention for an entry that is there for its
/// balance assertion.
pub const ASSERT: &str = "assert";

/// Every tag here is written by Ledgeline to say what is on a statement, and is
/// not one a person tags entries with.
pub const TAGS: [&str; 6] = [
    RECONCILED,
    OUTSTANDING,
    STATEMENT,
    ONLY_TAGGED,
    FROM_IMPORT,
    ASSERT,
];

/// A checkpoint's description.
pub const DESCRIPTION: &str = "Statement balance";
