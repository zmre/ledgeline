//! Resolving QuickBooks account names against a journal's own plain aliases,
//! and choosing a transaction description, for the QuickBooks Journal write
//! pipeline.
//!
//! # The narrow alias exception
//!
//! `docs/development/imports-internals.md` states, deliberately: "Ledgeline reads aliases; it does
//! not apply them" — because reproducing hledger's regex alias dialect would be
//! a near-miss silent-wrong-answer generator. That policy is about *regex*
//! aliases. A **plain** (non-regex) alias applied to an **exact QuickBooks
//! account string** needs no regex engine at all: it's string equality, plus
//! hledger's own plain-alias rule that a plain alias also matches a prefix
//! ending at `:` ([`crate::hledger_conf::conf_argument`]'s module docs:
//! "verified: it rewrites `a` and `a:sub` and leaves `abc` alone"). This is the
//! one place in the codebase Ledgeline computes an aliased name itself rather
//! than forwarding to hledger.
//!
//! The prefix rule cascades on purpose: an alias on `1520 Computer & Office
//! Equipment` also rewrites `1520 Computer & Office Equipment:1521 Computer &
//! Equipment - Accum Depr`, preserving the `:1521 …` suffix on the new name.
//! Confirmed with the user, and it is the same behaviour real hledger gives the
//! same alias against the same account names — `docs/development/imports-internals.md`'s "Column
//! interpolation composes with it" paragraph already relies on exactly this for
//! every other import. Ten of the real export's eighteen accounts carry a
//! colon, so this is the common case, not an edge case.
//!
//! A `/regex/` alias is never eligible: the account it might have matched is
//! simply reported unmapped (see [`unmapped_accounts`]), never guessed at.
//!
//! # Which aliases count
//!
//! [`plain_aliases`] starts from [`Journal::aliases_in_force`], so an alias an
//! `end aliases` line has closed is excluded exactly as it is from the aliases
//! the CSV import path forwards ([`crate::aliases::forward`]) — the user wrote
//! down where that mapping stops, and this is the same "in force" a new mapping
//! would need to be. Matched in file order, first match wins, exactly how
//! hledger composes several `--alias` options.

use crate::decimal::Dec;
use crate::journal_text;
use crate::model::{AliasDirective, Journal};
use crate::qb_journal::{
    CheckReason, ImportSource, QbJournal, QbTransaction, SourceAccount, SourceAccountKind,
    SourceRole,
};
use crate::reimport::IdIndex;
use crate::reports::account_types::{AccountType, AccountTypes};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The plain (non-regex), in-force aliases of `journal` — the set
/// [`resolve_account`] and [`unmapped_accounts`] are matched against.
#[must_use]
pub fn plain_aliases(journal: &Journal) -> Vec<&AliasDirective> {
    journal
        .aliases_in_force()
        .filter(|alias| !alias.regex)
        .collect()
}

/// Resolve one QuickBooks account name against `aliases`.
///
/// `None` when nothing matches — never a guess and never a default account.
/// Otherwise the hledger account name: `alias.replacement` on an exact match,
/// or `{replacement}:{rest}` when `account` is `{alias.pattern}:{rest}` for
/// some non-empty `rest` (the `:`-bounded prefix rule; see the module docs for
/// why it cascades on purpose). `rest` is the source's own text, so the name
/// goes through [`journal_text::account_name`].
///
/// A name no alias can be written for is matched under its [`mapping_name`]
/// too, which is what the user was asked to map.
#[must_use]
pub fn resolve_account(account: &str, aliases: &[&AliasDirective]) -> Option<String> {
    nearest_alias(account, aliases).map(|(_, account)| account)
}

/// [`resolve_account`], with how many `:`-separated parts of `account` the
/// alias names.
pub(crate) fn nearest_alias(account: &str, aliases: &[&AliasDirective]) -> Option<(usize, String)> {
    resolve_written(account, aliases).or_else(|| match mapping_name(account) {
        Cow::Borrowed(_) => None,
        Cow::Owned(name) => resolve_written(&name, aliases),
    })
}

/// The name an alias for the source account `raw` is written with: `raw`
/// itself, unless it holds something the alias editor won't write (`;`, `#`,
/// `=`, a leading `/`, a line break), which is replaced. So `Tax; state` is
/// mapped as `Tax, state`.
pub(crate) fn mapping_name(raw: &str) -> Cow<'_, str> {
    let unwritable = |c: char| matches!(c, ';' | '#' | '=') || c.is_ascii_control();
    if !raw.contains(unwritable) && !raw.starts_with('/') && raw.trim() == raw {
        return Cow::Borrowed(raw);
    }
    let name = raw
        .replace(|c: char| c.is_ascii_control(), " ")
        .replace(';', ",")
        .replace('#', "No.")
        .replace('=', "-");
    Cow::Owned(name.trim().trim_start_matches('/').trim_start().to_string())
}

fn resolve_written(account: &str, aliases: &[&AliasDirective]) -> Option<(usize, String)> {
    let (alias, name) = aliases.iter().find_map(|alias| {
        if account == alias.pattern {
            return Some((alias, alias.replacement.clone()));
        }
        account
            .strip_prefix(alias.pattern.as_str())
            .and_then(|rest| rest.strip_prefix(':'))
            .map(|rest| journal_text::account_name(&format!("{}:{rest}", alias.replacement)))
            .map(|name| (alias, name))
    })?;
    Some((alias.pattern.split(':').count(), name))
}

/// Every distinct QuickBooks account across `transactions` that `resolve` has no
/// account for, in first-seen order, each under the name to map it by
/// ([`mapping_name`]).
///
/// This is what blocks the write ("any unmapped account
/// blocks the write and must be reported to the caller by name") — the list is
/// meant to be shown to a person and asked for aliases, never defaulted.
#[must_use]
pub fn unmapped_accounts(
    resolve: impl Fn(&str) -> Option<String>,
    transactions: &[QbTransaction],
) -> Vec<String> {
    let mut unmapped: Vec<String> = Vec::new();
    for transaction in transactions {
        for posting in &transaction.postings {
            if resolve(&posting.account).is_some() {
                continue;
            }
            let name = mapping_name(&posting.account);
            if !unmapped.iter().any(|seen| *seen == name) {
                unmapped.push(name.into_owned());
            }
        }
    }
    unmapped
}

/// The source name for an entry with no category.
pub const UNCATEGORIZED: &str = "Uncategorized";

/// What a category's source name ends with when an account is spelled the
/// same: `Car (category)`.
pub(crate) const CATEGORY_SUFFIX: &str = " (category)";

/// Is this category's source name one an app writes for "none"? `(null)` is
/// what a Mac program prints for a value that isn't there.
#[must_use]
pub fn is_no_category(name: &str) -> bool {
    let name = name.strip_suffix(CATEGORY_SUFFIX).unwrap_or(name).trim();
    matches!(name, "" | "?" | UNCATEGORIZED) || name.eq_ignore_ascii_case("(null)")
}

/// Does a category's name read like a transfer or a correction? Never a reason
/// to call it one: only to ask.
#[must_use]
pub fn name_suggests_other(name: &str) -> bool {
    let name = name.to_lowercase();
    ["transfer", "xfer", "adjust", "correction"]
        .iter()
        .any(|word| name.contains(word))
}

/// How many entries a category needs before the sign of its total says
/// anything.
const ENOUGH_ENTRIES: usize = 3;

/// Say what every source account `parsed` hasn't classified yet is: nothing,
/// for the names of [`is_no_category`], or else a category whose kind is the
/// net direction of its postings: money in overall (a credit balance) reads
/// as income, money out as expense.
///
/// For a category of a single-entry or QIF export this is the only signal
/// there is. It is a *suggestion* input, never a classification anything is
/// written by: the user sees and can change every suggested account before an
/// alias is saved. When entries go both ways, or there are few of them, the
/// kind carries a [`CheckReason`].
pub fn classify_remaining_by_sign(parsed: &mut QbJournal) {
    #[derive(Default)]
    struct Tally {
        net: Option<Dec>,
        credits: usize,
        debits: usize,
    }
    let mut tallies: BTreeMap<&str, Tally> = BTreeMap::new();
    for posting in parsed.transactions.iter().flat_map(|txn| &txn.postings) {
        if parsed.sources.contains_key(&posting.account) {
            continue;
        }
        let tally = tallies.entry(&posting.account).or_default();
        // An overflow leaves the running total where it was; the suggestion
        // is advisory and the write path refuses overflow on its own.
        let net = tally.net.unwrap_or_else(Dec::zero);
        tally.net = Some(net.add(posting.amount).unwrap_or(net));
        tally.credits += usize::from(posting.amount < Dec::zero());
        tally.debits += usize::from(posting.amount > Dec::zero());
    }
    let sources: Vec<(String, SourceAccount)> = tallies
        .into_iter()
        .map(|(account, tally)| {
            let (kind, check) = if is_no_category(account) {
                (SourceAccountKind::NoCategory, Some(CheckReason::NoCategory))
            } else {
                let kind = if tally.net.is_some_and(|net| net < Dec::zero()) {
                    SourceAccountKind::Income
                } else {
                    SourceAccountKind::Expense
                };
                let check = if name_suggests_other(account) {
                    Some(CheckReason::NameSuggestsOther)
                } else if tally.credits > 0 && tally.debits > 0 {
                    Some(CheckReason::MixedSigns)
                } else {
                    (tally.credits + tally.debits < ENOUGH_ENTRIES)
                        .then_some(CheckReason::FewEntries)
                };
                (kind, check)
            };
            let source = SourceAccount::new(SourceRole::Category, kind, check);
            (account.to_string(), source)
        })
        .collect();
    parsed.sources.extend(sources);
}

/// `parsed` with each entry the journal already holds under the names it was
/// imported with.
///
/// A name can be told apart from another in one version that an earlier one
/// took for the same ([`QbJournal::earlier_names`]). The user has answered for
/// the name they were asked about, and importing the file again must not ask
/// about, or move, what that answer already covers. So an entry whose id
/// `index` knows, and which posts to the earlier name's account and not to the
/// new one's, keeps the earlier name.
///
/// A name that was misread ([`crate::qb_journal::QbPosting::misread_as`]) was only ever this one
/// account's, so the answer for it also answers for new entries, until the right name
/// has one of its own.
#[must_use]
pub fn under_earlier_names<'a>(
    parsed: &'a QbJournal,
    resolve: impl Fn(&str) -> Option<String>,
    index: &IdIndex<'_>,
) -> Cow<'a, QbJournal> {
    let mut renamed = Cow::Borrowed(parsed);
    for (at, txn) in parsed.transactions.iter().enumerate() {
        for (leg, posting) in txn.postings.iter().enumerate() {
            let named = parsed.earlier_names.get(&posting.account);
            let Some(earlier) = posting.misread_as.as_ref().or(named) else {
                continue;
            };
            let Some(kept) = resolve(earlier) else {
                continue;
            };
            let now = resolve(&posting.account);
            let held = |account: &str| {
                index
                    .get(&txn.id)
                    .is_some_and(|(txn, _)| txn.postings.iter().any(|p| p.account.0 == account))
            };
            if (posting.misread_as.is_some() && now.is_none())
                || (held(&kept) && !now.as_deref().is_some_and(held))
            {
                renamed.to_mut().transactions[at].postings[leg]
                    .account
                    .clone_from(earlier);
            }
        }
    }
    renamed
}

/// `parsed`, with the ids that an earlier version gave its entries where `index` has them
/// under those, when it has any.
///
/// An id says what an entry moves. A record whose minus that version dropped moves the
/// other way now, so it has another id, and would be added beside the old entry. All that
/// were alike then have theirs, or two of them could have one. None of them does when each
/// old entry is one that a record without a minus still has by that id: another with a
/// minus is its reversal, which isn't there yet. An old entry can have been brought up to
/// date since, and then it is the one with a minus.
#[must_use]
pub fn under_earlier_ids(parsed: &QbJournal, index: &IdIndex<'_>) -> Option<QbJournal> {
    let moves: HashMap<&str, Dec> = parsed
        .transactions
        .iter()
        .filter_map(|txn| Some((txn.id.as_str(), txn.postings.first()?.amount)))
        .collect();
    let earlier: HashMap<&str, &str> = parsed
        .earlier_ids
        .iter()
        .filter_map(|alike| earlier_of(alike, &moves, index))
        .flatten()
        .collect();
    if earlier.is_empty() {
        return None;
    }
    let was = |id: &mut String| {
        if let Some(then) = earlier.get(id.as_str()) {
            *id = (*then).to_string();
        }
    };
    let mut parsed = parsed.clone();
    parsed
        .transactions
        .iter_mut()
        .for_each(|txn| was(&mut txn.id));
    parsed
        .places
        .iter_mut()
        .for_each(|place| was(&mut place.id));
    let origins = std::mem::take(&mut parsed.registers.origins).into_iter();
    parsed.registers.origins = origins
        .map(|(mut id, origin)| {
            was(&mut id);
            (id, origin)
        })
        .collect();
    Some(parsed)
}

/// The id now and the earlier one of each of `alike`, when `index` has them under the
/// earlier ones. `moves` is what each record moves in the account it was read from.
fn earlier_of<'a>(
    alike: &'a [(String, String)],
    moves: &HashMap<&str, Dec>,
    index: &IdIndex<'_>,
) -> Option<Vec<(&'a str, &'a str)>> {
    let now: Vec<&str> = alike.iter().map(|(now, _)| now.as_str()).collect();
    let then: Vec<&str> = alike.iter().map(|(_, then)| then.as_str()).collect();
    let (ids_now, ids_then): (HashSet<&str>, HashSet<&str>) = (
        now.iter().copied().collect(),
        then.iter().copied().collect(),
    );
    let is_there = |id: &str| index.get(id).is_some();
    // The earlier version gave no record such an id.
    let has_minus = |id: &str| !ids_then.contains(id);
    if now.iter().any(|id| has_minus(id) && is_there(id)) {
        return None;
    }
    let with_minus = now.iter().find(|id| has_minus(id));
    let with_minus = with_minus.and_then(|id| moves.get(id));
    // An imported entry starts with the account it was read from.
    let is_updated = |id: &str| {
        let first = index.get(id).and_then(|(held, _)| held.postings.first());
        let amount = first.and_then(|line| line.amounts.first());
        amount.is_some_and(|amount| with_minus == Some(&amount.quantity))
    };
    if then.iter().any(|id| is_updated(id)) {
        let (mut now, mut then) = (now, then);
        now.sort_by_key(|id| !has_minus(id));
        then.sort_by_key(|id| (!is_updated(id), is_there(id)));
        return Some(now.into_iter().zip(then).collect());
    }
    let is_old = then.iter().any(|id| !ids_now.contains(id) && is_there(id));
    is_old.then(|| now.into_iter().zip(then).collect())
}

/// A suggested journal account for each of `unmapped` (source account names
/// with no alias yet), for the mapping step to pre-fill (the account
/// tree is derived from the export, then reviewed by the user).
///
/// In order of preference:
///
/// 1. The one existing account in `existing` whose last segment matches the
///    source name's last segment, ignoring case: `Groceries` → an existing
///    `expenses:food:groceries`. Two or more candidates suggest none of them. A
///    category is never suggested as an account that holds money, nor an account
///    as a category: `types` says which is which.
/// 2. GnuCash and hledger CSV names are already full hierarchical account
///    names, so they are suggested as they are.
/// 3. A new name under hledger's standard roots from the account's kind
///    ([`QbJournal::sources`]): `assets:bank:Checking`,
///    `liabilities:credit cards:Visa`, `expenses:Food:Groceries`. hledger and
///    Ledgeline infer those roots' types, so a new ledger needs no
///    declarations for them to land in the right reports.
///
/// What a source has no account for (an opening balance, a correction, no
/// category) goes by the usual name for it, whatever the source calls it.
///
/// A name with no kind and no match gets no suggestion.
#[must_use]
pub fn suggest_accounts(
    parsed: &QbJournal,
    unmapped: &[String],
    existing: &[String],
    types: &AccountTypes,
) -> BTreeMap<String, String> {
    let suggester = AccountSuggester::new(parsed.source, existing, types);
    let sources: BTreeMap<Cow<'_, str>, &SourceAccount> = parsed
        .sources
        .iter()
        .map(|(raw, source)| (mapping_name(raw), source))
        .collect();
    unmapped
        .iter()
        .filter_map(|source| {
            let kind = sources.get(source.as_str()).map(|source| source.kind);
            Some((source.clone(), suggester.suggest(source, kind)?))
        })
        .collect()
}

/// Suggests journal accounts for the names of one kind of export, as
/// [`suggest_accounts`] describes.
pub struct AccountSuggester<'a> {
    source: ImportSource,
    /// The journal's accounts by their last part, in lower case.
    by_leaf: BTreeMap<String, BTreeSet<String>>,
    types: &'a AccountTypes,
}

impl<'a> AccountSuggester<'a> {
    /// For an export of `source`, into a journal with the accounts `existing`, which
    /// are of `types`.
    #[must_use]
    pub fn new(source: ImportSource, existing: &[String], types: &'a AccountTypes) -> Self {
        let mut by_leaf: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for account in existing {
            by_leaf
                .entry(leaf(account).to_lowercase())
                .or_default()
                .insert(account.clone());
        }
        Self {
            source,
            by_leaf,
            types,
        }
    }

    /// The account for the source's `name`, which is a `kind`.
    #[must_use]
    pub fn suggest(&self, name: &str, kind: Option<SourceAccountKind>) -> Option<String> {
        let display = name.strip_suffix(CATEGORY_SUFFIX).unwrap_or(name);
        let usual = kind.and_then(usual_account);
        let alike = self
            .by_leaf
            .get(&leaf(usual.unwrap_or(display)).to_lowercase());
        let mut alike = alike
            .into_iter()
            .flatten()
            .filter(|account| self.can_be(account, kind));
        let existing_match = match (alike.next(), alike.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        };
        let suggestion = existing_match.or_else(|| match (self.source, usual) {
            (ImportSource::GnuCash | ImportSource::HledgerCsv, _) => Some(display.to_string()),
            (_, Some(usual)) => Some(usual.to_string()),
            (_, None) => kind.map(|kind| under_root(kind, display)),
        })?;
        let suggestion = journal_text::account_name(&suggestion);
        (!suggestion.is_empty()).then_some(suggestion)
    }

    /// Whether a `kind` can be `account`. A category with the name of a bank account
    /// would put what was spent in that.
    fn can_be(&self, account: &str, kind: Option<SourceAccountKind>) -> bool {
        use SourceAccountKind as Kind;
        match kind {
            Some(Kind::Income | Kind::Expense | Kind::NoCategory) => {
                !self.types.is_balance_sheet(account)
            }
            Some(
                Kind::Bank
                | Kind::Cash
                | Kind::CreditCard
                | Kind::OtherAsset
                | Kind::Tracked
                | Kind::OtherLiability
                | Kind::Investment,
            ) => {
                !self.types.is_type(account, AccountType::Revenue)
                    && !self.types.is_type(account, AccountType::Expense)
            }
            Some(Kind::Transfers | Kind::Equity | Kind::OpeningBalance | Kind::Adjustment)
            | None => true,
        }
    }
}

/// The journal account for a kind that has one usual name.
fn usual_account(kind: SourceAccountKind) -> Option<&'static str> {
    match kind {
        SourceAccountKind::OpeningBalance => Some("equity:opening balances"),
        SourceAccountKind::Adjustment => Some("equity:balance adjustments"),
        SourceAccountKind::NoCategory => Some("expenses:Uncategorized"),
        _ => None,
    }
}

/// The last `:`-separated segment of an account name.
fn leaf(account: &str) -> &str {
    account.rsplit(':').next().unwrap_or(account).trim()
}

/// `name` under the standard root for `kind`, without doubling a root the
/// source name already starts with (`Equity:Opening Balances` →
/// `equity:Opening Balances`).
fn under_root(kind: SourceAccountKind, name: &str) -> String {
    let (root, branch) = match kind {
        SourceAccountKind::Bank => ("assets", Some("bank")),
        SourceAccountKind::Cash => ("assets", Some("cash")),
        SourceAccountKind::CreditCard => ("liabilities", Some("credit cards")),
        SourceAccountKind::OtherAsset | SourceAccountKind::Tracked => ("assets", None),
        SourceAccountKind::OtherLiability => ("liabilities", None),
        SourceAccountKind::Investment => ("assets", Some("investments")),
        SourceAccountKind::Income => ("income", None),
        SourceAccountKind::Expense | SourceAccountKind::NoCategory => ("expenses", None),
        SourceAccountKind::Transfers => ("equity", Some("transfers")),
        SourceAccountKind::Equity
        | SourceAccountKind::OpeningBalance
        | SourceAccountKind::Adjustment => ("equity", None),
    };
    let name = match name.split_once(':') {
        Some((first, rest)) if first.trim().eq_ignore_ascii_case(root) => rest,
        _ => name,
    };
    match branch {
        Some(branch) => format!("{root}:{branch}:{name}"),
        None => format!("{root}:{name}"),
    }
}

/// hledger's description for one QuickBooks transaction.
///
/// `name` (the payee) when the report carried a non-empty one — that is the
/// column QuickBooks itself calls the payee, and every generated-report row
/// repeats it, so it is preferred outright. Otherwise `transaction_type` is
/// used, widened with the first posting's memo when there is one: the report
/// only ever uses one of six transaction types (`Deposit`, `Expense`, `Journal
/// Entry`, `Transfer`, `Bill`, `Credit Card Expense`), so on its own it would
/// give every un-payee'd transaction of a kind the identical description — a
/// real ten-line manual Journal Entry has no `Name` at all and would otherwise
/// read as bare "Journal Entry" no matter which of the file's several journal
/// entries it was.
///
/// Made safe to write by [`journal_text::description`].
#[must_use]
pub fn description_for(transaction: &QbTransaction) -> String {
    let raw = if let Some(name) = transaction.name.as_deref().filter(|name| !name.is_empty()) {
        name.to_string()
    } else {
        let memo = transaction
            .postings
            .first()
            .and_then(|posting| posting.memo.as_deref())
            .filter(|memo| !memo.is_empty());
        // A QIF bank record has no transaction type: its memo alone, then.
        match (memo, transaction.transaction_type.is_empty()) {
            (Some(memo), true) => memo.to_string(),
            (Some(memo), false) => format!("{}: {memo}", transaction.transaction_type),
            (None, _) => transaction.transaction_type.clone(),
        }
    };
    journal_text::description(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;
    use crate::qb_journal::QbPosting;

    fn journal(text: &str) -> Journal {
        parse_journal(text, "t.journal").expect("the fixture parses")
    }

    fn posting(account: &str) -> QbPosting {
        QbPosting::new(account, Dec::zero())
    }

    fn transaction(id: &str, postings: Vec<QbPosting>) -> QbTransaction {
        QbTransaction {
            id: id.to_string(),
            date: "2026-01-17".to_string(),
            transaction_type: "Journal Entry".to_string(),
            num: None,
            name: None,
            postings,
            status: crate::qb_journal::ImportStatus::Unmarked,
        }
    }

    #[test]
    fn an_exact_match_resolves() {
        let journal = journal("alias 1520 Computer & Office Equipment = assets:office\n");
        let aliases = plain_aliases(&journal);
        assert_eq!(
            resolve_account("1520 Computer & Office Equipment", &aliases).as_deref(),
            Some("assets:office")
        );
    }

    #[test]
    fn a_colon_bounded_prefix_cascades_and_preserves_the_suffix() {
        let journal = journal("alias 1520 Computer & Office Equipment = assets:office\n");
        let aliases = plain_aliases(&journal);
        assert_eq!(
            resolve_account(
                "1520 Computer & Office Equipment:1521 Computer & Equipment - Accum Depr",
                &aliases
            )
            .as_deref(),
            Some("assets:office:1521 Computer & Equipment - Accum Depr")
        );
    }

    #[test]
    fn a_prefix_not_bounded_by_a_colon_does_not_match() {
        // hledger's own rule: `a` rewrites `a` and `a:sub`, and leaves `abc` alone.
        let journal = journal("alias 1520 = assets:office\n");
        let aliases = plain_aliases(&journal);
        assert_eq!(
            resolve_account("1520 Computer & Office Equipment", &aliases),
            None
        );
    }

    #[test]
    fn a_regex_alias_is_never_eligible() {
        let journal = journal("alias /^1520.*/ = assets:office\n");
        let aliases = plain_aliases(&journal);
        assert!(aliases.is_empty(), "the regex alias must be filtered out");
        assert_eq!(
            resolve_account("1520 Computer & Office Equipment", &aliases),
            None
        );
    }

    #[test]
    fn an_alias_closed_by_end_aliases_is_excluded() {
        let journal = journal(
            "alias 1520 Computer & Office Equipment = assets:office\nend aliases\n2026-01-01 x\n    a  1\n    b  -1\n",
        );
        let aliases = plain_aliases(&journal);
        assert!(aliases.is_empty(), "the ended alias must not be in force");
        assert_eq!(
            resolve_account("1520 Computer & Office Equipment", &aliases),
            None
        );
    }

    #[test]
    fn the_first_matching_alias_in_file_order_wins() {
        let journal = journal(
            "alias 1520 Computer & Office Equipment = assets:first\n\
             alias 1520 Computer & Office Equipment = assets:second\n",
        );
        let aliases = plain_aliases(&journal);
        assert_eq!(
            resolve_account("1520 Computer & Office Equipment", &aliases).as_deref(),
            Some("assets:first")
        );
    }

    #[test]
    fn unmapped_accounts_are_reported_once_each_in_first_seen_order() {
        let journal = journal("alias Checking = assets:checking\n");
        let aliases = plain_aliases(&journal);
        let transactions = vec![
            transaction("1", vec![posting("Checking"), posting("Supplies")]),
            transaction("2", vec![posting("Supplies"), posting("Postage")]),
        ];
        assert_eq!(
            unmapped_accounts(|name| resolve_account(name, &aliases), &transactions),
            vec!["Supplies".to_string(), "Postage".to_string()]
        );
    }

    #[test]
    fn a_name_no_alias_can_hold_is_mapped_by_one_it_can() {
        let transactions = vec![transaction(
            "1",
            vec![
                posting("Tax; state"),
                posting("Loan #2:Interest"),
                posting("/Misc"),
            ],
        )];
        assert_eq!(
            unmapped_accounts(|_| None, &transactions),
            ["Tax, state", "Loan No.2:Interest", "Misc"]
        );
        let journal = journal(
            "alias Tax, state = expenses:tax\nalias Loan No.2 = liabilities:loan\nalias Misc = expenses:misc\n",
        );
        let aliases = plain_aliases(&journal);
        assert_eq!(
            unmapped_accounts(|name| resolve_account(name, &aliases), &transactions),
            [""; 0]
        );
        assert_eq!(
            resolve_account("Loan #2:Interest", &aliases).as_deref(),
            Some("liabilities:loan:Interest")
        );
    }

    #[test]
    fn mapping_every_account_leaves_nothing_unmapped() {
        let journal =
            journal("alias Checking = assets:checking\nalias Supplies = expenses:supplies\n");
        let aliases = plain_aliases(&journal);
        let transactions = vec![transaction(
            "1",
            vec![posting("Checking"), posting("Supplies")],
        )];
        assert_eq!(
            unmapped_accounts(|name| resolve_account(name, &aliases), &transactions),
            Vec::<String>::new()
        );
    }

    #[test]
    fn description_prefers_the_payee_name() {
        let mut txn = transaction("1", vec![posting("Checking")]);
        txn.name = Some("Ridgeline Partners, LP".to_string());
        assert_eq!(description_for(&txn), "Ridgeline Partners, LP");
    }

    #[test]
    fn description_falls_back_to_type_and_first_memo_when_there_is_no_name() {
        let mut txn = transaction("1", vec![posting("Checking")]);
        txn.postings[0].memo = Some("Opening Balance Entry".to_string());
        assert_eq!(
            description_for(&txn),
            "Journal Entry: Opening Balance Entry"
        );
    }

    #[test]
    fn description_falls_back_to_bare_type_with_no_name_and_no_memo() {
        let txn = transaction("1", vec![posting("Checking")]);
        assert_eq!(description_for(&txn), "Journal Entry");
    }

    #[test]
    fn description_with_no_type_is_the_bare_memo() {
        let mut txn = transaction("1", vec![posting("Checking")]);
        txn.transaction_type = String::new();
        txn.postings[0].memo = Some("ATM withdrawal".to_string());
        assert_eq!(description_for(&txn), "ATM withdrawal");
        txn.postings[0].memo = None;
        assert_eq!(description_for(&txn), "");
    }

    #[test]
    fn an_empty_name_is_treated_as_absent() {
        let mut txn = transaction("1", vec![posting("Checking")]);
        txn.name = Some(String::new());
        txn.postings[0].memo = Some("Opening Balance Entry".to_string());
        assert_eq!(
            description_for(&txn),
            "Journal Entry: Opening Balance Entry"
        );
    }

    #[test]
    fn a_semicolon_in_the_payee_name_does_not_reach_the_description_verbatim() {
        // The exact failure mode reported against a real export: a payee
        // name with a semicolon reached the journal-writing round-trip guard
        // as an unnamed EditError::RoundTripMismatch.
        let mut txn = transaction("1", vec![posting("Checking")]);
        txn.name = Some("Smith; Jones LLP".to_string());
        assert_eq!(description_for(&txn), "Smith, Jones LLP");
    }
}
