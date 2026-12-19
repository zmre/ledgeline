//! The oracle: compare an engine's answer with hledger's, by value.
//!
//! hledger is the reference for every command a native engine reimplements.
//! Its answers are captured once, as committed `-O json` goldens under
//! `fixtures/oracle/`, and any engine's answer is compared against them under
//! one equivalence rule. The comparison is on parsed values, never on text:
//! whitespace, alignment, digit grouping and the number of displayed decimals
//! do not matter. See `docs/development/oracle.md`.
//!
//! Behind the `oracle` feature (off by default); test suites turn it on from
//! their dev-dependencies.
//!
//! # The equivalence rule
//!
//! - **Exact:** dates (and secondary dates), status marks, codes,
//!   descriptions, comments (line-trimmed), accounts, posting kinds
//!   (real/virtual), commodities, cost kinds, balance assertion flags, own
//!   tags, the number of transactions and of postings in each, and the
//!   **sign** of every amount.
//! - **Quantities** are equal at full precision, or differ by at most half a
//!   unit of the commodity's display precision as hledger reported it (its
//!   `asprecision`): `10.555` against `10.56` passes at precision 2,
//!   `10.555` against `10.561` does not. [`Tolerance::Exact`] drops the half
//!   unit, for checking hledger against its own committed answers.
//! - Opposite non-zero signs always fail, whatever their size
//!   ([`Field::Sign`]). So does zero against non-zero, even within half a
//!   unit ([`Field::ZeroVsNonZero`]): each one is worth a look. So does a
//!   posting on a different account.
//! - Postings are an ordered list. When the only difference is their order
//!   (or the order of the transactions), the comparator says so with one
//!   order-only difference ([`Field::is_order_only`]) rather than a list of
//!   field mismatches, so it is easy to triage. The suites fail on it.
//!
//! # Tags
//!
//! hledger's JSON gives a posting's tags with inherited ones mixed in
//! (`ptags` holds the posting's own, then its account's, then its
//! commodities'), plus hidden `_`-prefixed tags it adds itself
//! (`_generated-posting`, `_modified-transaction`, `_ptype`). Core's model
//! keeps own tags, plus the generated-posting pair on an auto posting. Both
//! sides are normalised the same way by [`own_tags`]: a tag counts when its
//! name is not hidden and the item's own comment declares it.

mod canon;
mod compare;
#[cfg(test)]
mod tests;

pub use canon::{
    CanonAmount, CanonAssertion, CanonCost, CanonPosting, CanonTransaction, from_hledger_print,
    from_journal, normalize_comment, own_tags,
};
pub use compare::{
    Difference, Field, PostingRef, QuantityVerdict, Tolerance, TxnRef, check_quantity, compare,
    compare_with, half_unit, plain, verdict_note,
};
