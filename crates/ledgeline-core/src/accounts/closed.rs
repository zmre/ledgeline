//! The `closed:` account tag: `account assets:bank:old  ; closed: 2026-06-30`.
//!
//! hledger ignores it. Ledgeline reads it two ways: an account closed before
//! today is left out of the account pickers and autocomplete, and a posting
//! dated after the account closed is a Problems finding
//! (`posted-after-closed`, [`crate::view::checks`]).
//!
//! Like every account tag it is inherited: closing `assets:bank:old` closes
//! the accounts below it. The nearest declaration wins, so a subaccount can
//! carry its own, later date. A value that is not a real `YYYY-MM-DD` date is
//! no closing at all (and keeps the tag as written).

use crate::accrual::is_iso_date;
use crate::model::{AccountDeclaration, Journal};
use std::collections::BTreeMap;

/// The tag's name.
pub const CLOSED_TAG: &str = "closed";

/// The `closed:` date each account declares for itself, when it is a real
/// date. A later declaration of the same account wins, as hledger merges
/// repeated declarations.
#[must_use]
pub fn declared_closed(accounts: &[AccountDeclaration]) -> BTreeMap<String, String> {
    accounts
        .iter()
        .filter_map(|decl| {
            decl.tags
                .iter()
                .rev()
                .find(|(name, _)| name == CLOSED_TAG)
                .map(|(_, value)| value.trim())
                .filter(|value| is_iso_date(value))
                .map(|value| (decl.name.to_string(), value.to_string()))
        })
        .collect()
}

/// `account`'s effective closing date: its own, else its nearest declared
/// ancestor's.
#[must_use]
pub fn effective_closed<'a>(
    declared: &'a BTreeMap<String, String>,
    account: &str,
) -> Option<&'a str> {
    let mut name = account;
    loop {
        if let Some(date) = declared.get(name) {
            return Some(date);
        }
        name = &name[..name.rfind(':')?];
    }
}

/// Every account the journal knows (`/accountnames`) that is closed, with its
/// effective date.
#[must_use]
pub fn closed_accounts(journal: &Journal) -> BTreeMap<String, String> {
    let declared = declared_closed(&journal.accounts);
    if declared.is_empty() {
        return BTreeMap::new();
    }
    closed_among(&declared, &crate::wire::journal_to_accountnames(journal))
}

/// [`closed_accounts`] over `names`, the journal's `/accountnames` already in
/// hand, given its [`declared_closed`] dates.
pub(crate) fn closed_among(
    declared: &BTreeMap<String, String>,
    names: &[String],
) -> BTreeMap<String, String> {
    names
        .iter()
        .filter_map(|name| {
            effective_closed(declared, name).map(|date| (name.clone(), date.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    #[test]
    fn the_nearest_valid_declaration_wins() {
        let journal = parse_journal(
            "account assets:old  ; closed: 2026-06-30\n\
             account assets:old:kept  ; closed: 2026-09-01\n\
             account assets:typo  ; closed: soon\n\
             account assets:bad  ; closed: 2026-02-30\n\
             2026-01-01 x\n    assets:old:sub  $1\n    assets:typo  $-1\n",
            "t",
        )
        .expect("parses");
        let closed = closed_accounts(&journal);
        assert_eq!(
            closed.get("assets:old").map(String::as_str),
            Some("2026-06-30")
        );
        assert_eq!(
            closed.get("assets:old:sub").map(String::as_str),
            Some("2026-06-30")
        );
        assert_eq!(
            closed.get("assets:old:kept").map(String::as_str),
            Some("2026-09-01")
        );
        assert!(!closed.contains_key("assets:typo"));
        assert!(!closed.contains_key("assets:bad"));
        assert!(!closed.contains_key("assets"));
    }
}
