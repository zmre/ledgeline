//! The names a whole-book import file uses, as a mapping screen lists them:
//! what each one is, how much it is used and what it is suggested to be, and a
//! few entries that show what it is for.

use crate::decimal::Dec;
use crate::model::Journal;
use crate::qb_import::{self, AccountSuggester};
use crate::qb_journal::{
    CheckReason, QbJournal, QbTransaction, SourceAccount, SourceAccountKind, SourceRole,
};
use crate::reports::account_types::{AccountTypes, account_decls};
use crate::source_names::{AnsweredBy, Choice, SourceNames};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// How many entries [`examples`] gives for one name.
pub const MAX_EXAMPLES: usize = 5;

/// Which part of the screen a name is listed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceGroup {
    /// An account the file holds.
    Accounts,
    /// Something to ask about.
    Check,
    /// Everything else.
    Sure,
}

/// Why a person should look at a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// What the file says about it doesn't settle it.
    File(CheckReason),
    /// These accounts all have an `original:` tag for it.
    Claimed(Vec<String>),
    /// Nothing suggests an account for it.
    NoAccount,
}

impl Check {
    /// The word a client switches on.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::File(CheckReason::NotInFile) => "not-in-file",
            Self::File(CheckReason::TypeUnknown) => "type-unknown",
            Self::File(CheckReason::NoCategory) => "no-category",
            Self::File(CheckReason::LooksLikeTransfers) => "looks-like-transfers",
            Self::File(CheckReason::NameSuggestsOther) => "name-suggests-other",
            Self::File(CheckReason::MixedSigns) => "mixed-signs",
            Self::File(CheckReason::FewEntries) => "few-entries",
            Self::Claimed(_) => "claimed-twice",
            Self::NoAccount => "no-account",
        }
    }

    /// The sentence to show.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::File(reason) => match reason {
                CheckReason::NotInFile => {
                    "Transfers name this account, but the file doesn't hold it. It may be closed, \
                     or left out of the export."
                }
                CheckReason::TypeUnknown => {
                    "The file doesn't say whether this is something you own or something you owe."
                }
                CheckReason::NoCategory => "These entries have no category in the file.",
                CheckReason::LooksLikeTransfers => {
                    "Most of its entries have an equal and opposite one in another account."
                }
                CheckReason::NameSuggestsOther => {
                    "Its name reads like a transfer or a correction, though its entries don't."
                }
                CheckReason::MixedSigns => {
                    "Money goes both ways, and the file doesn't say if it is spending or income."
                }
                CheckReason::FewEntries => "It has too few entries to judge by.",
            }
            .to_string(),
            Self::Claimed(accounts) => format!(
                "More than one of your accounts is marked as this name: {}.",
                accounts.join(", ")
            ),
            Self::NoAccount => "Nothing in the file says which account this is.".to_string(),
        }
    }
}

/// One name of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceUse<'a> {
    pub name: &'a str,
    /// `None` for a source that says nothing about its accounts.
    pub role: Option<SourceRole>,
    /// What the user said it is, else what the file says.
    pub kind: Option<SourceAccountKind>,
    pub group: SourceGroup,
    pub check: Option<Check>,
    /// The source's own description of it.
    pub description: Option<&'a str>,
    /// How many entries have a line for it.
    pub entries: usize,
    /// The first and last of their dates.
    pub first_date: &'a str,
    pub last_date: &'a str,
    /// What its lines add up to, in the money the file is in. `None` when that
    /// is too large to hold.
    pub total: Option<Dec>,
    /// The journal account it is, or is suggested to be.
    pub account: Option<String>,
    /// What says so; `None` for a suggestion.
    pub answered_by: Option<AnsweredBy>,
}

/// What `mapping` and the journal say about a file's names.
pub struct Known<'a> {
    pub names: &'a SourceNames<'a>,
    pub mapping: &'a BTreeMap<String, Choice>,
    /// Kinds the user chose without saying which account it is yet.
    pub kinds: &'a BTreeMap<String, SourceAccountKind>,
}

/// Every name an entry of `parsed` uses, a parent before what is under it and
/// otherwise by name.
#[must_use]
pub fn uses<'a>(parsed: &'a QbJournal, journal: &Journal, known: &Known<'_>) -> Vec<SourceUse<'a>> {
    let mut tallies: HashMap<&str, Tally<'a>> = HashMap::new();
    for txn in &parsed.transactions {
        for (at, posting) in txn.postings.iter().enumerate() {
            let tally = tallies
                .entry(posting.account.as_str())
                .or_insert_with(|| Tally::starting(&txn.date));
            tally.total = plus(tally.total, posting.amount);
            let again = txn.postings[..at]
                .iter()
                .any(|before| before.account == posting.account);
            if !again {
                tally.entries += 1;
                tally.first = tally.first.min(&txn.date);
                tally.last = tally.last.max(&txn.date);
            }
        }
    }
    let types = AccountTypes::new(&account_decls(journal));
    let suggester = AccountSuggester::new(parsed.source, &journal_accounts(journal), &types);
    let mut uses: Vec<SourceUse<'a>> = tallies
        .into_iter()
        .map(|(name, tally)| describe(name, tally, parsed.sources.get(name), known, &suggester))
        .collect();
    uses.sort_by_cached_key(|used| tree_key(used.name));
    uses
}

/// One name's lines so far.
struct Tally<'a> {
    entries: usize,
    first: &'a str,
    last: &'a str,
    total: Option<Dec>,
}

fn plus(total: Option<Dec>, amount: Dec) -> Option<Dec> {
    total?.add(amount).ok()
}

impl<'a> Tally<'a> {
    fn starting(date: &'a str) -> Self {
        Self {
            entries: 0,
            first: date,
            last: date,
            total: Some(Dec::zero()),
        }
    }
}

fn describe<'a>(
    name: &'a str,
    tally: Tally<'a>,
    source: Option<&'a SourceAccount>,
    known: &Known<'_>,
    suggester: &AccountSuggester<'_>,
) -> SourceUse<'a> {
    let chosen = known
        .mapping
        .get(name)
        .and_then(|choice| choice.kind)
        .or_else(|| known.kinds.get(name).copied());
    let kind = chosen.or_else(|| source.map(|source| source.kind));
    let answer = known.names.answer(name);
    let contested = known.names.contested(name);
    let account = answer
        .as_ref()
        .map(|answer| answer.account.clone())
        .or_else(|| suggester.suggest(&qb_import::mapping_name(name), kind));
    let check = if account.is_none() {
        Some(Check::NoAccount)
    } else if answer.is_some() || chosen.is_some() {
        None
    } else if contested.is_empty() {
        source.and_then(|source| source.check).map(Check::File)
    } else {
        Some(Check::Claimed(contested))
    };
    let group = match (&check, source.map(|source| source.role)) {
        (Some(_), _) => SourceGroup::Check,
        (None, Some(SourceRole::Account)) => SourceGroup::Accounts,
        (None, _) => SourceGroup::Sure,
    };
    let answered_by = answer.as_ref().map(|answer| answer.by);
    SourceUse {
        name,
        role: source.map(|source| source.role),
        kind,
        group,
        check,
        description: source.and_then(|source| source.description.as_deref()),
        entries: tally.entries,
        first_date: tally.first,
        last_date: tally.last,
        total: tally.total,
        account,
        answered_by,
    }
}

/// Every account the journal declares or posts to, sorted and distinct: what a
/// source account's suggestion may match by name.
#[must_use]
pub fn journal_accounts(journal: &Journal) -> Vec<String> {
    let declared = journal.accounts.iter().map(|decl| decl.name.0.as_str());
    let posted = journal
        .transactions
        .iter()
        .flat_map(|txn| &txn.postings)
        .map(|posting| posting.account.0.as_str());
    let distinct: HashSet<&str> = declared.chain(posted).collect();
    let mut accounts: Vec<String> = distinct.into_iter().map(str::to_string).collect();
    accounts.sort_unstable();
    accounts
}

/// Sorts names as a tree: by each part in turn, whatever the case.
fn tree_key(name: &str) -> (Vec<String>, String) {
    let parts = name.split(':').map(|part| part.trim().to_lowercase());
    (parts.collect(), name.to_string())
}

/// One entry that shows what a name is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example<'a> {
    pub entry: &'a QbTransaction,
    /// What the entry's lines for the name add up to, as [`SourceUse::total`].
    pub amount: Option<Dec>,
    /// The other names in it, in order.
    pub others: Vec<&'a str>,
}

/// Up to [`MAX_EXAMPLES`] entries that use `name`, newest first: the two
/// newest, the oldest and the two largest, or the next newest where those are
/// the same.
#[must_use]
pub fn examples<'a>(parsed: &'a QbJournal, name: &str) -> Vec<Example<'a>> {
    let mut found: Vec<Example<'a>> = parsed
        .transactions
        .iter()
        .filter_map(|entry| example(entry, name))
        .collect();
    // The file's own order settles a tie, later first.
    found.reverse();
    found.sort_by(|a, b| b.entry.date.cmp(&a.entry.date));
    let mut by_size: Vec<usize> = (0..found.len()).collect();
    by_size.sort_by_key(|&at| std::cmp::Reverse(size(&found[at])));
    let mut wanted: Vec<usize> = Vec::with_capacity(MAX_EXAMPLES);
    let newest = 0..found.len().min(2);
    let oldest = found.len().checked_sub(1);
    let picks = newest.chain(oldest).chain(by_size).take(5);
    for at in picks.chain(0..found.len()) {
        if wanted.len() == MAX_EXAMPLES {
            break;
        }
        if !wanted.contains(&at) {
            wanted.push(at);
        }
    }
    wanted.sort_unstable();
    wanted.into_iter().map(|at| found[at].clone()).collect()
}

/// How large an example's amount is, whichever way it goes.
fn size(example: &Example<'_>) -> Option<Dec> {
    example.amount?.abs().ok()
}

/// `entry` as an example of `name`, when it has a line for it.
fn example<'a>(entry: &'a QbTransaction, name: &str) -> Option<Example<'a>> {
    let mut amount = Some(Dec::zero());
    let mut others: Vec<&str> = Vec::new();
    let mut has_it = false;
    for posting in &entry.postings {
        if posting.account == name {
            has_it = true;
            amount = plus(amount, posting.amount);
        } else if !others.contains(&posting.account.as_str()) {
            others.push(&posting.account);
        }
    }
    has_it.then_some(Example {
        entry,
        amount,
        others,
    })
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
