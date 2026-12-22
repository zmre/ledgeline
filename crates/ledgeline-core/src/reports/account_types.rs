//! Declared/inferred account types: the one rule for what type an account is.
//! The SPA reads its answers off `/api/journal` (`account_class.rs`) rather
//! than re-deriving them.
//!
//! **The account rule** ([`resolve_account_type`]): an account's type is its
//! own declared `type:`, else the nearest declared ancestor's, else the one its
//! name implies, else none. It classifies every posting: statements, filters'
//! `type:` terms, `=` rules, `assert`, the native hledger commands and lot
//! tracking all read it (the commands and lots through
//! [`crate::lots::config`], which applies the same rule to hledger's finer
//! subtypes). With every account typed, it is hledger's answer too; hledger
//! alone also stops guessing a subtype that some account declares.
//!
//! **The group rule** ([`resolve_group_type`]) is for a name that stands for a
//! group of accounts rather than for an account postings are classified by: a
//! report row cut to a depth, a budget goal, a projection line or `=` rule on
//! a parent, a parent in an account tree. It is the account rule's answer
//! when there is one, else the one type all the group's declared subaccounts
//! agree on. It never classifies a posting.
//!
//! `Cash` is the subtype `hledger cashflow` selects on.

use super::accounts::ascii_or_lowercased;
use crate::decimal::{Dec, DecError};
use crate::lots::config::AcctType;
use crate::model::{AccountDeclaration, Journal};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;

/// A resolved account type. `Cash`, `Conversion` and `Gain` are the subtypes
/// hledger tracks beyond the five roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountType {
    /// `A`
    Asset,
    /// `L`
    Liability,
    /// `E`
    Equity,
    /// `R`
    Revenue,
    /// `X`
    Expense,
    /// `C` — a subtype of Asset; what `hledger cashflow` selects on.
    Cash,
    /// `V` — a subtype of Equity (hledger `type:V` accounts also match
    /// `type:E`, and `bse` files them inside the Equity section).
    Conversion,
    /// `G` — a subtype of Revenue (hledger `type:G` accounts also match
    /// `type:R`).
    Gain,
}

impl AccountType {
    /// The wire spelling (`"asset"`, `"cash"`, …) — the SPA's `AccountType`
    /// union, word for word.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Liability => "liability",
            Self::Equity => "equity",
            Self::Revenue => "revenue",
            Self::Expense => "expense",
            Self::Cash => "cash",
            Self::Conversion => "conversion",
            Self::Gain => "gain",
        }
    }
}

/// Fold two types into the one that describes both, or `None` when they
/// genuinely disagree. Subtypes collapse into their parent type, mirroring
/// [`is_account_type`]'s hierarchy (`Cash`→`Asset`, `Gain`→`Revenue`,
/// `Conversion`→`Equity`).
fn unify(a: AccountType, b: AccountType) -> Option<AccountType> {
    use AccountType::{Asset, Cash, Conversion, Equity, Gain, Revenue};
    match (a, b) {
        _ if a == b => Some(a),
        (Cash, Asset) | (Asset, Cash) => Some(Asset),
        (Gain, Revenue) | (Revenue, Gain) => Some(Revenue),
        (Conversion, Equity) | (Equity, Conversion) => Some(Equity),
        _ => None,
    }
}

/// `ty` with its subtype folded into the root type it belongs to: `Cash` →
/// `Asset`, `Gain` → `Revenue`, `Conversion` → `Equity`; the five roots are
/// themselves. Two types with the same root never contradict each other.
#[must_use]
pub(crate) fn root_type(ty: AccountType) -> AccountType {
    match ty {
        AccountType::Cash => AccountType::Asset,
        AccountType::Gain => AccountType::Revenue,
        AccountType::Conversion => AccountType::Equity,
        root => root,
    }
}

/// One account's declared type as read from `account` directives (`None` when
/// no `type:` tag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDecl {
    /// Full account name.
    pub name: String,
    /// Declared type, or `None`.
    pub account_type: Option<AccountType>,
}

/// The `account` directive tag naming an account's TYPE — hledger's own, and
/// the only one of the five closed-vocabulary tags this codebase did not invent.
pub const ACCOUNT_TYPE_TAG: &str = "type";

/// The cash-like segments hledger's Cash-account heuristic looks for below an
/// asset root: `cash|bank|che(ck|que?)(ing)?|savings?|current`, each a whole
/// segment (verified with hledger 2.0's `accounts --types`).
const CASH_SEGMENTS: [&str; 11] = [
    "cash",
    "bank",
    "check",
    "checking",
    "chequ",
    "chequing",
    "cheque",
    "chequeing",
    "saving",
    "savings",
    "current",
];

/// hledger's Cash-account name heuristic, equivalent to the TS regex
/// `^assets?(:.+)?:(cash|bank|che(ck|que?)(ing)?|savings?|current)(:|$)`:
/// an `asset`/`assets`-rooted account with a cash-like segment anywhere below
/// the root.
///
/// Splitting and then comparing case-insensitively, rather than lowercasing the
/// whole name first, is what removes the per-call `String` (PERF-5e). It is the
/// same classification: nothing lowercases to or from `:`, so the segmentation
/// cannot move — see [`ascii_or_lowercased`] for the non-ASCII half.
pub(crate) fn matches_cash_name(account: &str) -> bool {
    let lowered = ascii_or_lowercased(account);
    let mut segments = lowered.split(':');
    let asset_rooted = segments.next().is_some_and(|root| {
        ["asset", "assets"]
            .iter()
            .any(|r| root.eq_ignore_ascii_case(r))
    });
    asset_rooted
        && segments.any(|segment| {
            CASH_SEGMENTS
                .iter()
                .any(|cash| segment.eq_ignore_ascii_case(cash))
        })
}

/// Parse a `type:` tag value, case-insensitively; `None` when unrecognized.
///
/// Accepts everything hledger 1.52 does — the single letters `A L E R X C V G`
/// and the singular words `Asset Liability Equity Revenue Expense Cash
/// Conversion` — plus a deliberate superset, because hledger's response to an
/// unrecognized code is a hard parse ERROR while ours is a silent `None`:
///
/// ```text
/// $ hledger -f j.journal bal            # account cogs:infra ; type: expenses
/// hledger: Error: j.journal:1:1: invalid account type code expenses, should be
///   one of A, L, E, R, X, C, V, G, Asset, Liability, ..., Gain
/// ```
///
/// A silent `None` falls back to name inference, so `type: expenses` on a
/// `cogs:` account used to declare NOTHING and vanish from the income statement
/// — the "reports read zero" symptom with a fresh cause (RPT-1). Until the
/// parser can reject the directive outright we accept the plurals (and
/// `income`, which hledger also rejects) rather than silently misfile them:
/// every journal hledger ACCEPTS is classified identically, and the ones it
/// rejects get the obviously-intended meaning instead of disappearing.
///
/// Note `Gains` is accepted by hledger 1.52 but the singular `Gain` is not,
/// despite its own error message listing `Gain`. We take both.
#[must_use]
pub fn parse_account_type_tag(value: &str) -> Option<AccountType> {
    parse_type_code(value).map(fold_subtype)
}

/// Every accepted `type:` spelling and what it means, lowercased, with
/// hledger 2's every subtype. The one vocabulary: [`parse_account_type_tag`]
/// and lot tracking's [`AcctType::parse`] both read it, so no spelling can
/// type an account in one place and not the other.
///
/// A TABLE rather than a `match`, so the vocabulary can be **enumerated** — see
/// [`accepted_type_tags`]. `fixtures/account-types/classification-cases.json`
/// names every spelling, which turns example-pinning into exhaustive pinning:
/// the browser carried a second copy of this list once, and the two drifted.
const TYPE_TAGS: &[(&str, AcctType)] = &[
    // Single letters — exactly hledger's set.
    ("a", AcctType::Asset),
    ("l", AcctType::Liability),
    ("e", AcctType::Equity),
    ("r", AcctType::Revenue),
    ("x", AcctType::Expense),
    ("c", AcctType::Cash),
    ("v", AcctType::Conversion),
    ("g", AcctType::Gain),
    ("m", AcctType::Imbalance),
    ("u", AcctType::UnrealisedGain),
    // Words. The singulars and hledger 2's other spellings are hledger's; the
    // plurals and `income` are ours (hledger errors on them) — see
    // [`parse_account_type_tag`].
    ("asset", AcctType::Asset),
    ("assets", AcctType::Asset),
    ("liability", AcctType::Liability),
    ("liabilities", AcctType::Liability),
    ("equity", AcctType::Equity),
    ("equities", AcctType::Equity),
    ("revenue", AcctType::Revenue),
    ("revenues", AcctType::Revenue),
    ("income", AcctType::Revenue),
    ("incomes", AcctType::Revenue),
    ("expense", AcctType::Expense),
    ("expenses", AcctType::Expense),
    ("cash", AcctType::Cash),
    ("conversion", AcctType::Conversion),
    ("conversions", AcctType::Conversion),
    ("gain", AcctType::Gain),
    ("gains", AcctType::Gain),
    ("imbalance", AcctType::Imbalance),
    ("unrealisedgain", AcctType::UnrealisedGain),
    ("unrealised", AcctType::UnrealisedGain),
    ("unrealised-gain", AcctType::UnrealisedGain),
    ("unrealised-gains", AcctType::UnrealisedGain),
    ("unrealizedgain", AcctType::UnrealisedGain),
    ("unrealized", AcctType::UnrealisedGain),
    ("unrealized-gain", AcctType::UnrealisedGain),
    ("unrealized-gains", AcctType::UnrealisedGain),
];

/// The spellings [`parse_account_type_tag`] accepts, lowercased.
pub fn accepted_type_tags() -> impl Iterator<Item = &'static str> {
    TYPE_TAGS.iter().map(|(word, _)| *word)
}

/// A `type:` value as one of hledger 2's types, subtypes kept; `None` when
/// unrecognized. Case-insensitive, surrounding space ignored.
pub(crate) fn parse_type_code(value: &str) -> Option<AcctType> {
    let key = value.trim().to_lowercase();
    TYPE_TAGS
        .iter()
        .find(|(word, _)| *word == key)
        .map(|(_, ty)| *ty)
}

/// hledger 2's type as an [`AccountType`]: its unrealised-gain and imbalance
/// equity subtypes fold into [`AccountType::Equity`], which reports nothing
/// apart from them yet. Give them their own variants if the UI ever does.
pub(crate) fn fold_subtype(ty: AcctType) -> AccountType {
    match ty {
        AcctType::Asset => AccountType::Asset,
        AcctType::Cash => AccountType::Cash,
        AcctType::Liability => AccountType::Liability,
        AcctType::Equity | AcctType::UnrealisedGain | AcctType::Imbalance => AccountType::Equity,
        AcctType::Conversion => AccountType::Conversion,
        AcctType::Revenue => AccountType::Revenue,
        AcctType::Gain => AccountType::Gain,
        AcctType::Expense => AccountType::Expense,
    }
}

/// hledger's name-based type inference — the fallback when nothing in the
/// ancestry is declared. `None` when no convention matches.
///
/// hledger 2.0's name inference (as `hledger accounts --types` shows it),
/// subtypes included: a whole-segment
/// root ([`categorize`](super::accounts::categorize)), then Cash below an asset root ([`matches_cash_name`]),
/// Conversion (`equity:trading`, `equity:conversion`, …) and Gain
/// (`income:capital gains`, `revenues:losses`, …) by their second segment. The
/// lots engine reads the same answer ([`crate::lots::config::infer_type`]),
/// with its subtypes folded ([`fold_subtype`]).
#[must_use]
pub fn infer_account_type(account: &str) -> Option<AccountType> {
    crate::lots::config::infer_type(account).map(fold_subtype)
}

/// The account rule over any table of declared types: `account`'s own
/// declared type, else its nearest declared ancestor's, else `infer(account)`.
/// [`resolve_account_type`] and lot tracking's
/// [`Config::account_type`](crate::lots::config::Config::account_type) are
/// this, at their two granularities.
pub(crate) fn account_rule<T>(
    account: &str,
    declared: impl Fn(&str) -> Option<T>,
    infer: impl FnOnce(&str) -> Option<T>,
) -> Option<T> {
    crate::lots::config::self_and_ancestors(account)
        .find_map(declared)
        .or_else(|| infer(account))
}

/// Declared (non-`None`) types keyed by account name.
#[must_use]
pub fn declared_types(decls: &[AccountDecl]) -> BTreeMap<String, AccountType> {
    decls
        .iter()
        .filter_map(|decl| decl.account_type.map(|ty| (decl.name.clone(), ty)))
        .collect()
}

/// The account rule: `account`'s own declared type, else its nearest declared
/// ancestor's, else the one its name implies ([`infer_account_type`]), else
/// `None`. What every posting is classified by; see the module docs.
///
/// A type is inherited from parents, never borrowed from subaccounts: a child
/// added or renamed under an untyped parent must not change the parent's type,
/// and with it every posting to the parent and to its other untyped children.
/// A name that stands for a group of accounts reads [`resolve_group_type`].
#[must_use]
pub fn resolve_account_type(
    account: &str,
    declared: &BTreeMap<String, AccountType>,
) -> Option<AccountType> {
    account_rule(
        account,
        |name| declared.get(name).copied(),
        infer_account_type,
    )
}

/// The group rule: the type of the accounts `name` stands for, as a group. The
/// account rule's answer ([`resolve_account_type`]) when there is one, else the
/// one type ALL of `name`'s declared subaccounts agree on (up to the subtype
/// hierarchy, see [`unify`]), else `None`.
///
/// For a name that stands for a group: a report row cut to a depth (cutting
/// `activo:banco` to depth 1 yields `activo`, which is declared nowhere and
/// means nothing to the English name heuristic), a budget goal, projection
/// line or `=` rule on a parent, a parent in an account tree. Never for a
/// posting.
///
/// The subaccounts must all agree. A genuinely mixed group has no single
/// type, so it gets `None` and is in no section; its typed accounts still
/// are, and section totals are summed from those. Merely renaming a child
/// can't reclassify the group, as taking the lexically first one would.
#[must_use]
pub fn resolve_group_type(
    name: &str,
    declared: &BTreeMap<String, AccountType>,
) -> Option<AccountType> {
    resolve_account_type(name, declared).or_else(|| agreed_subaccount_type(name, declared))
}

/// The one type all of `name`'s declared subaccounts agree on, if any.
fn agreed_subaccount_type(
    name: &str,
    declared: &BTreeMap<String, AccountType>,
) -> Option<AccountType> {
    declared_descendant_types(name, declared)
        .try_fold(None::<AccountType>, |acc, ty| match acc {
            None => Some(Some(ty)),
            Some(seen) => unify(seen, ty).map(Some),
        })
        .flatten()
}

/// How a list or tree of accounts types `name`: by the account rule when
/// `name` has postings of its own, since they are classified by it, and
/// otherwise, as a name that only stands for its subaccounts, by the group
/// rule. So an account tree agrees with the statements about every posting
/// and still types a parent row that nothing posts to.
#[must_use]
pub fn listed_account_type(
    name: &str,
    has_postings: bool,
    declared: &BTreeMap<String, AccountType>,
) -> Option<AccountType> {
    if has_postings {
        resolve_account_type(name, declared)
    } else {
        resolve_group_type(name, declared)
    }
}

/// Accounts with postings to them that the account rule leaves untyped while
/// the group rule types them (from their declared subaccounts), with that
/// type. Reports leave these postings out; each wants a `type:` of its own.
pub(crate) fn untyped_parents_with_postings<'a>(
    posted: impl IntoIterator<Item = &'a str>,
    declared: &BTreeMap<String, AccountType>,
) -> BTreeMap<&'a str, AccountType> {
    if declared.is_empty() {
        return BTreeMap::new();
    }
    posted
        .into_iter()
        .filter(|name| resolve_account_type(name, declared).is_none())
        .filter_map(|name| agreed_subaccount_type(name, declared).map(|ty| (name, ty)))
        .collect()
}

/// The types DECLARED on `account`'s strict descendants, in name order.
///
/// Declared descendants are contiguous in the `BTreeMap` under `account:`.
/// Seeking past `account` itself and taking while the name is still prefixed by
/// it spans that block; the `:` test then rejects the siblings that merely share
/// the same opening letters (`activos:banco` for `activo`) and would otherwise
/// sort in among them. Same set, same order, without the `format!("{account}:")`
/// key this used to allocate on every untyped account (PERF-5e).
pub(crate) fn declared_descendant_types<'a>(
    account: &'a str,
    declared: &'a BTreeMap<String, AccountType>,
) -> impl Iterator<Item = AccountType> + 'a {
    declared
        .range::<str, _>((Bound::Excluded(account), Bound::Unbounded))
        .take_while(move |(declared_name, _)| declared_name.starts_with(account))
        .filter(move |(declared_name, _)| {
            declared_name.as_bytes().get(account.len()) == Some(&b':')
        })
        .map(|(_, ty)| *ty)
}

/// True when `account`'s effective type belongs to `category`.
///
/// Use this rather than [`crate::reports::accounts::categorize`] for any report
/// that groups accounts: names are a fallback, not the source of truth, so a
/// chart of accounts that books costs under `cogs:` — or in a language other
/// than English — still lands in the right section.
///
/// `Cash` counts as an `Asset`, which is what it is: hledger treats it as an
/// Asset subtype that `cashflow` selects on, and a balance sheet that dropped
/// every declared `type: C` account would be missing most of its assets.
/// `Gain` counts as a `Revenue` for the same reason (verified: a `type:G`
/// account is matched by hledger's `type:R` query). `Conversion` counts as an
/// `Equity` likewise (verified: hledger 1.52's `type:E` query matches a
/// declared `type: V` account, and `bse` prints `equity:conversion` inside the
/// Equity section) — a balance sheet that dropped it would leak the whole
/// multi-commodity conversion residue into its `A − L − E` check line.
#[must_use]
pub fn is_account_type(
    account: &str,
    declared: &BTreeMap<String, AccountType>,
    category: AccountType,
) -> bool {
    is_category(resolve_account_type(account, declared), category)
}

/// [`is_account_type`] by the group rule ([`resolve_group_type`]), for a name
/// that stands for a group of accounts.
#[must_use]
pub fn is_group_type(
    name: &str,
    declared: &BTreeMap<String, AccountType>,
    category: AccountType,
) -> bool {
    is_category(resolve_group_type(name, declared), category)
}

/// Whether amounts on `account` are ENTERED as magnitudes but WRITTEN negated —
/// i.e. whether it is revenue (a declared `type: G` gain included).
///
/// hledger writes income negative while everybody says "I earn twelve
/// hundred". Revenue is the only inversion: an expense, an asset and a
/// liability all read naturally with hledger's own sign. Decided by the
/// account's resolved TYPE, never its name; the budget editor and the
/// projections table both sign through here, so a goal and a scenario line on
/// one account cannot disagree about which way up it is. A goal or a line
/// may sit on a parent and stand for the accounts beneath it, so this reads
/// the group rule ([`resolve_group_type`]).
#[must_use]
pub fn entered_negated(account: &str, declared: &BTreeMap<String, AccountType>) -> bool {
    is_group_type(account, declared, AccountType::Revenue)
}

/// A user-entered amount → the signed quantity the journal carries: its
/// magnitude, negated for a revenue account ([`entered_negated`]).
///
/// The sign the caller sent is discarded — an entry is a magnitude — so a
/// client never has to know the rule to send a correct number.
///
/// # Errors
/// [`DecError::Overflow`] only for a mantissa of `i128::MIN`.
pub fn signed_entry(
    account: &str,
    entry: Dec,
    declared: &BTreeMap<String, AccountType>,
) -> Result<Dec, DecError> {
    let magnitude = entry.abs()?;
    if entered_negated(account, declared) {
        magnitude.neg()
    } else {
        Ok(magnitude)
    }
}

/// Whether an already-resolved type is a member of `category`, subtypes
/// included. Shared by [`is_account_type`] and [`AccountTypes::is_type`] so the
/// two cannot drift.
pub(crate) fn is_category(resolved: Option<AccountType>, category: AccountType) -> bool {
    match resolved {
        Some(AccountType::Cash) => matches!(category, AccountType::Asset | AccountType::Cash),
        Some(AccountType::Gain) => matches!(category, AccountType::Revenue | AccountType::Gain),
        Some(AccountType::Conversion) => {
            matches!(category, AccountType::Equity | AccountType::Conversion)
        }
        Some(found) => found == category,
        None => false,
    }
}

/// [`resolve_account_type`] memoized over one immutable set of declarations.
///
/// Resolution is pure but not free: it probes a `BTreeMap` once per ancestor
/// and, when nothing in the ancestry is declared, infers from the name.
/// Reports call it once per POSTING — 840k times
/// at 200k transactions in `detect_subscriptions` alone — over only a couple of
/// hundred DISTINCT account names, so every answer after the first is a repeat
/// (PERF-5e).
///
/// Purity is intact: the cache observes nothing but its own declarations and the
/// names it is asked about, so for a given `declared` this is the same total
/// function as the free [`resolve_account_type`], only cheaper. No clock, no
/// I/O.
///
/// The memo is interior-mutable so this stays a `&self` API, shareable by
/// reference exactly where [`declared_types`]' map is passed today. That makes
/// it `Send` but NOT `Sync` — the right trade for a cache built per report. A
/// cache shared across threads (an HTTP snapshot serving concurrent requests)
/// wants the eager form instead: resolve every account name in the journal once
/// at build time into a plain immutable map.
#[derive(Debug, Clone)]
pub struct AccountTypes {
    declared: BTreeMap<String, AccountType>,
    memo: RefCell<HashMap<String, Option<AccountType>>>,
}

impl AccountTypes {
    /// Memoize over the types declared by `decls`.
    #[must_use]
    pub fn new(decls: &[AccountDecl]) -> Self {
        Self::from_declared(declared_types(decls))
    }

    /// Memoize over an already-built [`declared_types`] map.
    #[must_use]
    pub fn from_declared(declared: BTreeMap<String, AccountType>) -> Self {
        Self {
            declared,
            memo: RefCell::new(HashMap::new()),
        }
    }

    /// The declarations this was built from, for callers that still need to hand
    /// the raw map to a free function.
    #[must_use]
    pub fn declared(&self) -> &BTreeMap<String, AccountType> {
        &self.declared
    }

    /// [`resolve_account_type`], answered from the memo after the first ask.
    pub fn resolve(&self, account: &str) -> Option<AccountType> {
        if let Some(hit) = self.memo.borrow().get(account) {
            return *hit;
        }
        let resolved = resolve_account_type(account, &self.declared);
        self.memo.borrow_mut().insert(account.to_string(), resolved);
        resolved
    }

    /// [`is_account_type`], answered from the memo.
    pub fn is_type(&self, account: &str, category: AccountType) -> bool {
        is_category(self.resolve(account), category)
    }

    /// [`resolve_group_type`]: the memoized account rule, else the type the
    /// declared subaccounts agree on.
    pub fn resolve_group(&self, name: &str) -> Option<AccountType> {
        self.resolve(name)
            .or_else(|| agreed_subaccount_type(name, &self.declared))
    }

    /// [`is_group_type`], the account rule's half answered from the memo.
    pub fn is_group_type(&self, name: &str, category: AccountType) -> bool {
        is_category(self.resolve_group(name), category)
    }

    /// [`listed_account_type`], the account rule's half answered from the
    /// memo.
    pub fn resolve_listed(&self, name: &str, has_postings: bool) -> Option<AccountType> {
        if has_postings {
            self.resolve(name)
        } else {
            self.resolve_group(name)
        }
    }

    /// True when `account`'s effective type belongs on the balance sheet: an
    /// asset (cash included), a liability, or equity (conversion included).
    pub fn is_balance_sheet(&self, account: &str) -> bool {
        [
            AccountType::Asset,
            AccountType::Liability,
            AccountType::Equity,
        ]
        .into_iter()
        .any(|category| self.is_type(account, category))
    }

    /// True when `account`'s effective type is Cash — the [`cash_predicate`]
    /// test, answered from the memo.
    pub fn is_cash(&self, account: &str) -> bool {
        self.resolve(account) == Some(AccountType::Cash)
    }
}

/// Cash predicate for the cash-flow report: an account's effective type is Cash.
/// With NO declared types this reduces to the pure name heuristic.
///
/// Backed by [`AccountTypes`], so the repeated asks a bucketed cash-flow report
/// makes about the same handful of accounts cost one hash lookup each.
pub fn cash_predicate(decls: &[AccountDecl]) -> impl Fn(&str) -> bool {
    let types = AccountTypes::new(decls);
    move |account: &str| types.is_cash(account)
}

/// Read the declared `type:` per account from a parsed journal's `account`
/// directives — the engine's equivalent of `normalizeAccounts` over `/accounts`.
/// (Only explicitly-declared accounts carry a non-`None` type, which is all
/// [`cash_predicate`] consults.)
#[must_use]
pub fn account_decls(journal: &Journal) -> Vec<AccountDecl> {
    account_decls_from(&journal.accounts)
}

/// [`account_decls`] over a bare slice, for callers holding the declarations
/// without the whole [`Journal`] (the holdings engine).
#[must_use]
pub fn account_decls_from(accounts: &[AccountDeclaration]) -> Vec<AccountDecl> {
    accounts
        .iter()
        .map(|decl| {
            let account_type = decl
                .tags
                .iter()
                .find(|(key, _)| key == ACCOUNT_TYPE_TAG)
                .and_then(|(_, value)| parse_account_type_tag(value));
            AccountDecl {
                name: decl.name.0.clone(),
                account_type,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_type_tags() {
        assert_eq!(parse_account_type_tag("C"), Some(AccountType::Cash));
        assert_eq!(parse_account_type_tag("a"), Some(AccountType::Asset));
        assert_eq!(parse_account_type_tag("Cash"), Some(AccountType::Cash));
        assert_eq!(parse_account_type_tag("income"), Some(AccountType::Revenue));
        assert_eq!(parse_account_type_tag("  L "), Some(AccountType::Liability));
        assert_eq!(parse_account_type_tag("Z"), None);
        assert_eq!(parse_account_type_tag("nonsense"), None);
    }

    /// Every single letter and singular word hledger 1.52 accepts, verified
    /// against the CLI. hledger REJECTS the word `Gain` (its own error message
    /// notwithstanding) but accepts the letter `G`.
    #[test]
    fn parses_every_hledger_type_code() {
        for (tag, want) in [
            ("A", AccountType::Asset),
            ("L", AccountType::Liability),
            ("E", AccountType::Equity),
            ("R", AccountType::Revenue),
            ("X", AccountType::Expense),
            ("C", AccountType::Cash),
            ("V", AccountType::Conversion),
            ("G", AccountType::Gain),
            ("Asset", AccountType::Asset),
            ("Liability", AccountType::Liability),
            ("Equity", AccountType::Equity),
            ("Revenue", AccountType::Revenue),
            ("Expense", AccountType::Expense),
            ("Cash", AccountType::Cash),
            ("Conversion", AccountType::Conversion),
            ("Gains", AccountType::Gain),
        ] {
            assert_eq!(parse_account_type_tag(tag), Some(want), "tag {tag}");
            assert_eq!(
                parse_account_type_tag(&tag.to_lowercase()),
                Some(want),
                "tag {tag} lowercased"
            );
        }
    }

    /// The plurals hledger errors on. Ours must not silently return `None` —
    /// that is the "declares nothing, falls back to name inference, vanishes
    /// from the report" bug (RPT-1).
    #[test]
    fn parses_plurals_hledger_rejects_rather_than_silently_dropping_them() {
        for (tag, want) in [
            ("expenses", AccountType::Expense),
            ("assets", AccountType::Asset),
            ("liabilities", AccountType::Liability),
            ("equities", AccountType::Equity),
            ("revenues", AccountType::Revenue),
            ("incomes", AccountType::Revenue),
            ("conversions", AccountType::Conversion),
        ] {
            assert_eq!(parse_account_type_tag(tag), Some(want), "tag {tag}");
        }
        // Still nothing for genuinely unrecognized values.
        for tag in ["", "  ", "Ass", "Exp", "Cashs", "Z", "nonsense"] {
            assert_eq!(parse_account_type_tag(tag), None, "tag {tag:?}");
        }
    }

    /// A `type: X` account under a root the English heuristic cannot classify
    /// used to declare nothing when spelled `expenses`, and so vanished.
    #[test]
    fn plural_expense_tag_classifies_a_cogs_account() {
        let decls = vec![AccountDecl {
            name: "cogs:infra".into(),
            account_type: parse_account_type_tag("expenses"),
        }];
        let declared = declared_types(&decls);
        assert!(is_account_type(
            "cogs:infra",
            &declared,
            AccountType::Expense
        ));
    }

    #[test]
    fn gain_is_a_revenue_subtype() {
        let decls = vec![AccountDecl {
            name: "biz:fx".into(),
            account_type: Some(AccountType::Gain),
        }];
        let declared = declared_types(&decls);
        assert!(is_account_type("biz:fx", &declared, AccountType::Revenue));
        assert!(is_account_type("biz:fx", &declared, AccountType::Gain));
        assert!(!is_account_type("biz:fx", &declared, AccountType::Expense));
    }

    /// hledger defines `type: V` as a SUBTYPE of equity — its `type:E` query
    /// matches a declared `type: V` account, and `bse` files it under Equity.
    /// A `Conversion` that matched no balance-sheet section leaked its whole
    /// residue into the `A − L − E` check line. The name is deliberately one the
    /// English heuristic cannot classify, so the declared type does all the work.
    #[test]
    fn conversion_is_an_equity_subtype() {
        let decls = vec![AccountDecl {
            name: "trading:usd-eur".into(),
            account_type: Some(AccountType::Conversion),
        }];
        let declared = declared_types(&decls);
        assert!(is_account_type(
            "trading:usd-eur",
            &declared,
            AccountType::Equity
        ));
        assert!(is_account_type(
            "trading:usd-eur",
            &declared,
            AccountType::Conversion
        ));
        // The subtype folds UP only: an `Equity` account is not a `Conversion`,
        // exactly as an `Asset` is not a `Cash`.
        assert!(!is_account_type(
            "trading:usd-eur",
            &declared,
            AccountType::Asset
        ));
        let equity = declared_types(&[AccountDecl {
            name: "patrimonio:inicio".into(),
            account_type: Some(AccountType::Equity),
        }]);
        assert!(!is_account_type(
            "patrimonio:inicio",
            &equity,
            AccountType::Conversion
        ));
    }

    #[test]
    fn group_type_requires_declared_subaccounts_to_agree() {
        let mixed = declared_types(&[
            AccountDecl {
                name: "Personal:Card".into(),
                account_type: Some(AccountType::Liability),
            },
            AccountDecl {
                name: "Personal:Checking".into(),
                account_type: Some(AccountType::Cash),
            },
        ]);
        // Lexically first is `Personal:Card` (Liability). A mixed subtree has no
        // single type, so the parent is a member of NO section.
        assert_eq!(resolve_group_type("Personal", &mixed), None);

        // Renaming a child must not reclassify the parent.
        let renamed = declared_types(&[
            AccountDecl {
                name: "Personal:Aard".into(),
                account_type: Some(AccountType::Cash),
            },
            AccountDecl {
                name: "Personal:Zard".into(),
                account_type: Some(AccountType::Liability),
            },
        ]);
        assert_eq!(resolve_group_type("Personal", &renamed), None);
    }

    #[test]
    fn group_type_unifies_subtypes_and_agreeing_types() {
        // All Cash → Cash.
        let all_cash = declared_types(&[
            AccountDecl {
                name: "cuenta:uno".into(),
                account_type: Some(AccountType::Cash),
            },
            AccountDecl {
                name: "cuenta:dos".into(),
                account_type: Some(AccountType::Cash),
            },
        ]);
        assert_eq!(
            resolve_group_type("cuenta", &all_cash),
            Some(AccountType::Cash)
        );
        // An account is never typed by its subaccounts.
        assert_eq!(resolve_account_type("cuenta", &all_cash), None);

        // Cash is an Asset subtype, so a Cash+Asset subtree is an Asset subtree.
        let cash_and_asset = declared_types(&[
            AccountDecl {
                name: "activo:banco".into(),
                account_type: Some(AccountType::Asset),
            },
            AccountDecl {
                name: "activo:efectivo".into(),
                account_type: Some(AccountType::Cash),
            },
        ]);
        assert_eq!(
            resolve_group_type("activo", &cash_and_asset),
            Some(AccountType::Asset)
        );

        // Conversion is an Equity subtype, so a Conversion+Equity subtree is an
        // Equity subtree — the mixed declared equity of a journal that books
        // both `type: E` capital and a `type: V` conversion account.
        let conversion_and_equity = declared_types(&[
            AccountDecl {
                name: "patrimonio:cambio".into(),
                account_type: Some(AccountType::Conversion),
            },
            AccountDecl {
                name: "patrimonio:inicio".into(),
                account_type: Some(AccountType::Equity),
            },
        ]);
        assert_eq!(
            resolve_group_type("patrimonio", &conversion_and_equity),
            Some(AccountType::Equity)
        );

        // Only DESCENDANTS count — a sibling prefix must not leak in.
        let sibling = declared_types(&[AccountDecl {
            name: "activos:banco".into(),
            account_type: Some(AccountType::Asset),
        }]);
        assert_eq!(resolve_group_type("activo", &sibling), None);
    }

    /// The group rule runs after the whole account rule: a conventional root
    /// keeps its name's meaning rather than taking a declared child's.
    #[test]
    fn group_type_starts_from_the_account_rule() {
        let declared = declared_types(&[AccountDecl {
            name: "assets:bank:checking".into(),
            account_type: Some(AccountType::Cash),
        }]);
        assert_eq!(
            resolve_group_type("assets", &declared),
            Some(AccountType::Asset)
        );
        assert_eq!(
            resolve_group_type("assets:bank:checking", &declared),
            Some(AccountType::Cash)
        );
    }

    /// A list types a name with postings by the account rule and one without
    /// by the group rule.
    #[test]
    fn listed_type_follows_the_postings() {
        let declared = declared_types(&[AccountDecl {
            name: "ingresos:consultoria".into(),
            account_type: Some(AccountType::Revenue),
        }]);
        assert_eq!(
            listed_account_type("ingresos", false, &declared),
            Some(AccountType::Revenue)
        );
        assert_eq!(listed_account_type("ingresos", true, &declared), None);
        let types = AccountTypes::from_declared(declared.clone());
        assert_eq!(
            types.resolve_listed("ingresos", false),
            Some(AccountType::Revenue)
        );
        assert_eq!(types.resolve_listed("ingresos", true), None);
    }

    #[test]
    fn untyped_parents_with_postings_are_those_the_two_rules_split() {
        let declared = declared_types(&[
            AccountDecl {
                name: "ingresos:consultoria".into(),
                account_type: Some(AccountType::Revenue),
            },
            AccountDecl {
                name: "mixto:a".into(),
                account_type: Some(AccountType::Revenue),
            },
            AccountDecl {
                name: "mixto:b".into(),
                account_type: Some(AccountType::Expense),
            },
        ]);
        let found = untyped_parents_with_postings(
            [
                "ingresos",
                "ingresos:consultoria",
                "mixto",
                "expenses",
                "otros",
            ],
            &declared,
        );
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            [("ingresos", AccountType::Revenue)]
        );
        assert!(untyped_parents_with_postings(["ingresos"], &BTreeMap::new()).is_empty());
    }

    #[test]
    fn resolves_declared_then_ancestor_then_name() {
        let decls = vec![
            AccountDecl {
                name: "assets".into(),
                account_type: Some(AccountType::Asset),
            },
            AccountDecl {
                name: "assets:bank:checking".into(),
                account_type: Some(AccountType::Cash),
            },
        ];
        let declared = declared_types(&decls);
        // Own declaration wins even though the name says "bank" (Cash-ish).
        assert_eq!(
            resolve_account_type("assets:bank:checking", &declared),
            Some(AccountType::Cash)
        );
        // Nearest declared ancestor: assets ; type: A overrides the bank name.
        assert_eq!(
            resolve_account_type("assets:bankofamerica", &declared),
            Some(AccountType::Asset)
        );
        // No declaration in ancestry → name inference.
        assert_eq!(
            resolve_account_type("expenses:food", &BTreeMap::new()),
            Some(AccountType::Expense)
        );
    }

    #[test]
    fn cash_name_heuristic_matches_hledger() {
        assert!(matches_cash_name("assets:bank:checking"));
        assert!(matches_cash_name("assets:bank:wise:eur"));
        assert!(matches_cash_name("assets:broker:taxable:cash"));
        assert!(matches_cash_name("asset:savings"));
        assert!(matches_cash_name("ASSETS:BANK"));
        assert!(!matches_cash_name("assets:broker:taxable:aapl"));
        assert!(!matches_cash_name("assets"));
        assert!(!matches_cash_name("expenses:bank"));
        assert!(!matches_cash_name("liabilities:cc:visa"));
    }

    #[test]
    fn cash_predicate_falls_back_to_names_without_declarations() {
        let pred = cash_predicate(&[]);
        assert!(pred("assets:bank:checking"));
        assert!(!pred("assets:broker:taxable:aapl"));
        // Memoized: the second ask must give the same answer as the first.
        assert!(pred("assets:bank:checking"));
        assert!(!pred("assets:broker:taxable:aapl"));
    }

    /// The Cash heuristic compares segments case-insensitively instead of
    /// lowercasing the whole name, so the non-ASCII path has to keep doing the
    /// real Unicode lowering: U+212A KELVIN SIGN folds to a plain `k`, which
    /// `eq_ignore_ascii_case` alone would never see.
    #[test]
    fn cash_name_heuristic_keeps_unicode_lowering() {
        assert!(matches_cash_name("assets:BAN\u{212A}"));
        assert!(matches_cash_name("assets:BAN\u{212A}:checking"));
        assert!(!matches_cash_name("assets:BAN\u{212A}X"));
        assert!(!matches_cash_name("expenses:BAN\u{212A}"));
    }

    /// Every name in a chart that exercises the account rule's three steps —
    /// own declaration, declared ancestor, name inference — and the group
    /// rule's declared subaccounts, plus the misses in between.
    fn resolution_probe_chart() -> (BTreeMap<String, AccountType>, Vec<&'static str>) {
        let declared = declared_types(&[
            AccountDecl {
                name: "assets".into(),
                account_type: Some(AccountType::Asset),
            },
            AccountDecl {
                name: "assets:bank:checking".into(),
                account_type: Some(AccountType::Cash),
            },
            AccountDecl {
                name: "cuenta:uno".into(),
                account_type: Some(AccountType::Cash),
            },
            AccountDecl {
                name: "cuenta:dos".into(),
                account_type: Some(AccountType::Cash),
            },
            // Sorts between `cuenta` and `cuenta:` — the sibling the `:` test
            // has to reject.
            AccountDecl {
                name: "cuenta-vieja".into(),
                account_type: Some(AccountType::Liability),
            },
            AccountDecl {
                name: "mixto:a".into(),
                account_type: Some(AccountType::Liability),
            },
            AccountDecl {
                name: "mixto:b".into(),
                account_type: Some(AccountType::Expense),
            },
        ]);
        let names = vec![
            "assets",
            "assets:bank",
            "assets:bank:checking",
            "assets:bank:checkingx",
            "cuenta",
            "cuenta:uno",
            "cuenta-vieja",
            "cuentax",
            "mixto",
            "mixto:a",
            "expenses:food",
            "liabilities:cc:visa",
            "misc",
            "",
        ];
        (declared, names)
    }

    /// The group rule's scan seeks past `name` itself rather than building a
    /// `name:` key, so a sibling sorting between the two must not be mistaken
    /// for a subaccount — nor cut the scan short before the real ones.
    #[test]
    fn group_type_skips_siblings_that_sort_between_parent_and_children() {
        let (declared, _) = resolution_probe_chart();
        // `cuenta-vieja` (Liability) sorts before `cuenta:dos`; only the two
        // `cuenta:` children count, and they agree on Cash.
        assert_eq!(
            resolve_group_type("cuenta", &declared),
            Some(AccountType::Cash)
        );
        // `cuentax` has no subaccounts at all despite sharing a prefix.
        assert_eq!(resolve_group_type("cuentax", &declared), None);
        // Disagreeing subaccounts still collapse to `None`.
        assert_eq!(resolve_group_type("mixto", &declared), None);
    }

    /// Every reader of an account's type agrees about every posting: the
    /// reports' resolver, lot tracking's and the native commands'
    /// (`Config::account_type`), and a `type:` query term, which journal
    /// filters, `=` rules and `assert` directives read.
    #[test]
    fn every_reader_agrees_on_each_posting_s_account_type() {
        use crate::lots::config::Config;
        use crate::query::Query;
        let journals = [
            // A declared subtype; hledger alone stops guessing it elsewhere.
            "account assets:checking  ; type: C\n\n\
             2026-01-01 x\n    assets:checking  $100\n    assets:savings  $200\n    \
             equity:opening\n",
            // ...and with the base type declared above it.
            "account assets  ; type: A\naccount assets:checking  ; type: C\n\n\
             2026-01-01 x\n    assets:checking  $100\n    assets:savings  $200\n    \
             equity:opening\n",
            // An untyped parent with typed subaccounts, posted to directly.
            "account ingresos:consultoria  ; type: R\naccount activo  ; type: A\n\n\
             2026-01-01 x\n    activo:banco  $500\n    ingresos  $-300\n    \
             ingresos:consultoria  $-200\n",
            // Conversion declared on one account, and another named like one.
            "account fx  ; type: V\n\n\
             2026-01-01 x\n    fx:eur  1 EUR\n    equity:conversion:usd  -1 EUR\n",
            // Spellings: a plural, an hledger 2 subtype word, an unreadable one.
            "account cogs  ; type: expenses\naccount equity:unreal  ; type: unrealized-gains\n\
             account income:x  ; type: nonsense\n\n\
             2026-01-01 x\n    cogs:a  1 X\n    equity:unreal:b  1 X\n    income:x:c  -2 X\n",
        ];
        let terms = [
            ("a", AccountType::Asset),
            ("c", AccountType::Cash),
            ("l", AccountType::Liability),
            ("e", AccountType::Equity),
            ("v", AccountType::Conversion),
            ("r", AccountType::Revenue),
            ("g", AccountType::Gain),
            ("x", AccountType::Expense),
        ];
        for text in journals {
            let journal = crate::parse_journal(text, "t.journal").expect("parses");
            let declared = declared_types(&account_decls(&journal));
            let config = Config::new(&journal);
            let tags = crate::wire::account_tag_map(&journal.accounts);
            for txn in &journal.transactions {
                for posting in &txn.postings {
                    let name = posting.account.0.as_str();
                    let reports = resolve_account_type(name, &declared);
                    assert_eq!(
                        config.account_type(name).map(fold_subtype),
                        reports,
                        "lots and reports on {name} in\n{text}"
                    );
                    let inherited = |posting: &crate::model::Posting| {
                        crate::wire::inherited_account_tags(&posting.account, &tags)
                    };
                    for (code, category) in terms {
                        assert_eq!(
                            Query::parse(&format!("type:{code}")).matches(txn, posting, &inherited),
                            is_category(reports, category),
                            "type:{code} on {name} in\n{text}"
                        );
                    }
                }
            }
        }
    }

    /// The memo must be indistinguishable from the free function, on every
    /// resolution path and on repeat asks.
    #[test]
    fn account_types_memo_agrees_with_the_free_function() {
        let (declared, names) = resolution_probe_chart();
        let types = AccountTypes::from_declared(declared.clone());
        for pass in 0..2 {
            for name in &names {
                assert_eq!(
                    types.resolve(name),
                    resolve_account_type(name, &declared),
                    "pass {pass}, account {name:?}"
                );
                assert_eq!(
                    types.resolve_group(name),
                    resolve_group_type(name, &declared),
                    "pass {pass}, group {name:?}"
                );
                for category in [
                    AccountType::Asset,
                    AccountType::Liability,
                    AccountType::Equity,
                    AccountType::Revenue,
                    AccountType::Expense,
                    AccountType::Cash,
                    AccountType::Conversion,
                    AccountType::Gain,
                ] {
                    assert_eq!(
                        types.is_type(name, category),
                        is_account_type(name, &declared, category),
                        "pass {pass}, account {name:?}, category {category:?}"
                    );
                    assert_eq!(
                        types.is_group_type(name, category),
                        is_group_type(name, &declared, category),
                        "pass {pass}, group {name:?}, category {category:?}"
                    );
                }
                assert_eq!(
                    types.is_cash(name),
                    resolve_account_type(name, &declared) == Some(AccountType::Cash),
                    "pass {pass}, is_cash {name:?}"
                );
            }
        }
        assert_eq!(types.declared(), &declared);
    }
}
