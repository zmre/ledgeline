//! What a journal declares about lots: which commodities are lotful, which
//! accounts opt out, the reduction method in force, the account types lot
//! tracking reads, and where inferred gains go. Ported from hledger 2.0's
//! `Hledger.Data.Journal` and `Hledger.Data.AccountName`. Account types are
//! the account rule every reader shares ([`crate::reports::account_types`]),
//! at hledger 2's granularity: the unrealised-gain and imbalance equity
//! subtypes kept apart.

use crate::model::{
    AccountDeclaration, Amount, AmountStyle, Commodity, Journal, Posting, PostingType, Transaction,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// hledger's default account for inferred gain postings.
pub const DEFAULT_GAIN_ACCOUNT: &str = "revenues:gain";

/// An account type, with every subtype hledger 2 distinguishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum AcctType {
    Asset,
    Cash,
    Liability,
    Equity,
    Conversion,
    UnrealisedGain,
    Imbalance,
    Revenue,
    Gain,
    Expense,
}

impl AcctType {
    pub(crate) fn is_asset(self) -> bool {
        matches!(self, Self::Asset | Self::Cash)
    }

    pub(crate) fn is_liability(self) -> bool {
        self == Self::Liability
    }

    pub(crate) fn is_equity(self) -> bool {
        matches!(
            self,
            Self::Equity | Self::Conversion | Self::UnrealisedGain | Self::Imbalance
        )
    }

    /// Revenue (Gain included) or Expense.
    pub(crate) fn is_income_statement(self) -> bool {
        matches!(self, Self::Revenue | Self::Gain | Self::Expense)
    }

    /// The type's one-letter code, as hledger shows it (`A`, `C`, `L`, `E`,
    /// `V`, `U`, `M`, `R`, `G`, `X`).
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Asset => "A",
            Self::Cash => "C",
            Self::Liability => "L",
            Self::Equity => "E",
            Self::Conversion => "V",
            Self::UnrealisedGain => "U",
            Self::Imbalance => "M",
            Self::Revenue => "R",
            Self::Gain => "G",
            Self::Expense => "X",
        }
    }

    /// A `type:` value, by the one vocabulary every reader shares
    /// ([`crate::reports::account_types::parse_account_type_tag`]'s): hledger
    /// 2's spellings plus the plurals Ledgeline accepts.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        crate::reports::account_types::parse_type_code(value)
    }
}

/// Which way an account holds lots (hledger's `LotDirection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Direction {
    /// Asset accounts: a positive posting opens a lot.
    Long,
    /// Liability accounts, holding short positions: a negative posting opens
    /// a lot.
    Short,
}

impl Direction {
    /// The sign of a lot-opening quantity.
    pub(crate) fn sign(self) -> i128 {
        match self {
            Self::Long => 1,
            Self::Short => -1,
        }
    }

    /// Does `amount` open or receive a lot here?
    pub(crate) fn is_inflow(self, amount: &Amount) -> bool {
        amount.quantity.mantissa.signum() * self.sign() > 0
    }

    /// Does `amount` close or send a lot here?
    pub(crate) fn is_outflow(self, amount: &Amount) -> bool {
        amount.quantity.mantissa.signum() * self.sign() < 0
    }
}

/// A reduction (booking) method: the order lots are taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Fifo,
    Lifo,
    Hifo,
    Average,
    Specid,
    FifoAll,
    LifoAll,
    HifoAll,
    AverageAll,
}

impl Method {
    /// hledger's `parseReductionMethod`.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_uppercase().as_str() {
            "FIFO" => Self::Fifo,
            "LIFO" => Self::Lifo,
            "HIFO" => Self::Hifo,
            "AVERAGE" => Self::Average,
            "SPECID" => Self::Specid,
            "FIFOALL" => Self::FifoAll,
            "LIFOALL" => Self::LifoAll,
            "HIFOALL" => Self::HifoAll,
            "AVERAGEALL" => Self::AverageAll,
            _ => return None,
        })
    }

    /// The method's name as hledger shows it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Fifo => "FIFO",
            Self::Lifo => "LIFO",
            Self::Hifo => "HIFO",
            Self::Average => "AVERAGE",
            Self::Specid => "SPECID",
            Self::FifoAll => "FIFOALL",
            Self::LifoAll => "LIFOALL",
            Self::HifoAll => "HIFOALL",
            Self::AverageAll => "AVERAGEALL",
        }
    }

    pub(crate) fn is_average(self) -> bool {
        matches!(self, Self::Average | Self::AverageAll)
    }

    pub(crate) fn is_global(self) -> bool {
        matches!(
            self,
            Self::FifoAll | Self::LifoAll | Self::HifoAll | Self::AverageAll
        )
    }

    /// A `*ALL` method's per-account ordering.
    pub(crate) fn base(self) -> Self {
        match self {
            Self::FifoAll => Self::Fifo,
            Self::LifoAll => Self::Lifo,
            Self::HifoAll => Self::Hifo,
            Self::AverageAll => Self::Average,
            other => other,
        }
    }
}

/// Every account's type, by the account rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedTypes {
    /// Each declared account's own `type:`.
    declared: HashMap<String, AcctType>,
    /// Every account name the journal knows with a type (see
    /// [`account_types`]).
    names: BTreeMap<String, AcctType>,
}

impl NamedTypes {
    /// The types of the accounts `accounts` declares and `txns` post to.
    pub(crate) fn of(accounts: &[AccountDeclaration], txns: &[Transaction]) -> Self {
        let declared = declared_types(accounts);
        let names = account_types(&declared, accounts, txns);
        Self { declared, names }
    }

    /// The account's type by the account rule, hledger's subtypes kept:
    /// declared, else the nearest declared ancestor's, else inferred from the
    /// name ([`crate::reports::account_types::account_rule`]).
    pub(crate) fn account_type(&self, account: &str) -> Option<AcctType> {
        self.names.get(account).copied().or_else(|| {
            crate::reports::account_types::account_rule(
                account,
                |name| self.declared.get(name).copied(),
                infer_type,
            )
        })
    }

    /// The types one of several `-f` files finds for the accounts it declares
    /// or uses, to [`Self::join`] to the others'. A file that declares some
    /// account's type doesn't find that type in other accounts' names
    /// (hledger's `accountNameInferTypeExcept`), so it leaves theirs to the
    /// others.
    pub(crate) fn of_one_file(accounts: &[AccountDeclaration], txns: &[Transaction]) -> Self {
        let Self {
            declared,
            mut names,
        } = Self::of(accounts, txns);
        let taken: HashSet<AcctType> = declared.values().copied().collect();
        names.retain(|name, _| {
            self_and_ancestors(name).any(|name| {
                declared.contains_key(name)
                    || infer_type(name).is_some_and(|ty| !taken.contains(&ty))
            })
        });
        Self { declared, names }
    }

    /// These types with a later file's over them, as hledger joins `-f`
    /// files (`journalConcat`'s `jaccounttypes`): the last file to find a
    /// type for an account decides, even where an earlier one declares
    /// another. Checked on hledger 2.0.99, 2026-12-27.
    pub(crate) fn join(&mut self, later: Self) {
        self.declared
            .retain(|name, _| !later.names.contains_key(name));
        self.declared.extend(later.declared);
        self.names.extend(later.names);
    }
}

/// Everything lot tracking reads off a journal's declarations.
pub(crate) struct Config {
    /// Commodities declared with a `lots:` tag, and the tag's value.
    commodity_lots: HashMap<Commodity, String>,
    /// Declared account name → its first `lots:` tag value.
    account_lots: HashMap<String, String>,
    types: NamedTypes,
    /// Inferred gain postings go here.
    pub(crate) gain_account: String,
    /// The canonical display style of each commodity (hledger's
    /// `journalCommodityStyles`): declared, else inferred from the amounts.
    pub(crate) styles: BTreeMap<Commodity, AmountStyle>,
}

impl Config {
    pub(crate) fn new(journal: &Journal) -> Self {
        Self {
            styles: canonical_styles(journal),
            ..Self::from_parts(
                &journal.transactions,
                &journal.accounts,
                &journal.commodity_tags,
            )
        }
    }

    /// [`Self::new`] from the parts of a journal a report holds, without the
    /// commodity styles (left empty: only lot tracking's own amounts read
    /// them). Enough to resolve a lot's method, pool and direction, which is
    /// all [`super::holdings::held_lots_with`] asks.
    pub(crate) fn from_parts(
        txns: &[Transaction],
        accounts: &[AccountDeclaration],
        commodity_tags: &[(Commodity, Vec<(String, String)>)],
    ) -> Self {
        let commodity_lots = commodity_tags
            .iter()
            .filter_map(|(commodity, tags)| {
                tags.iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("lots"))
                    .map(|(_, value)| (commodity.clone(), value.clone()))
            })
            .collect();
        let mut account_lots = HashMap::new();
        for decl in accounts {
            if let Some((_, value)) = decl
                .tags
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("lots"))
            {
                account_lots
                    .entry(decl.name.0.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        let types = NamedTypes::of(accounts, txns);
        let gain_account = gain_account(accounts, &types.names);
        Self {
            commodity_lots,
            account_lots,
            types,
            gain_account,
            styles: BTreeMap::new(),
        }
    }

    /// Is the commodity declared lotful?
    pub(crate) fn is_lotful(&self, commodity: &Commodity) -> bool {
        self.commodity_lots.contains_key(commodity)
    }

    /// Has any commodity a `lots:` tag?
    pub(crate) fn any_lotful(&self) -> bool {
        !self.commodity_lots.is_empty()
    }

    /// The account's type ([`NamedTypes::account_type`]).
    pub(crate) fn account_type(&self, account: &str) -> Option<AcctType> {
        self.types.account_type(account)
    }

    /// The account's lot direction, if it holds lots.
    pub(crate) fn direction(&self, account: &str) -> Option<Direction> {
        let ty = self.account_type(account)?;
        if ty.is_asset() {
            Some(Direction::Long)
        } else if ty.is_liability() {
            Some(Direction::Short)
        } else {
            None
        }
    }

    /// [`Self::direction`], with any other account counted as Long.
    pub(crate) fn direction_or_long(&self, account: &str) -> Direction {
        self.direction(account).unwrap_or(Direction::Long)
    }

    pub(crate) fn is_asset(&self, account: &str) -> bool {
        self.account_type(account).is_some_and(AcctType::is_asset)
    }

    /// Is this a conversion account (hledger's `journalConversionAccounts`:
    /// an account whose type is `V`, declared, inherited or inferred)?
    pub(crate) fn is_conversion(&self, account: &str) -> bool {
        self.account_type(account) == Some(AcctType::Conversion)
    }

    pub(crate) fn is_equity(&self, account: &str) -> bool {
        self.account_type(account).is_some_and(AcctType::is_equity)
    }

    /// Does the account (or its nearest ancestor with a `lots:` tag) opt out
    /// with `lots: NONE`?
    pub(crate) fn uses_no_lots(&self, account: &str) -> bool {
        self_and_ancestors(account)
            .find_map(|name| self.account_lots.get(name))
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("NONE"))
    }

    /// The method in force for `commodity` in `account`, and where it came
    /// from (hledger's `resolveReductionMethodForAccount`).
    pub(crate) fn method(&self, account: &str, commodity: &Commodity) -> (Method, String) {
        if let Some(method) = self_and_ancestors(account)
            .find_map(|name| self.account_lots.get(name))
            .and_then(|value| Method::parse(value))
        {
            return (method, format!("from account tag on {account}"));
        }
        match self
            .commodity_lots
            .get(commodity)
            .and_then(|value| Method::parse(value))
        {
            Some(method) => (method, format!("from commodity tag on {}", commodity.0)),
            None => (Method::Fifo, "default".to_string()),
        }
    }

    /// The commodity `lots:` tag values and account `lots:` tag values that
    /// hledger 2 refuses, as messages (`journalCheckLotsTagValues`).
    pub(crate) fn tag_value_problems(&self, journal: &Journal) -> Vec<(TagSite, String)> {
        const METHODS: &str =
            "FIFO, LIFO, HIFO, AVERAGE, SPECID, FIFOALL, LIFOALL, HIFOALL, AVERAGEALL";
        let mut problems = Vec::new();
        for (commodity, tags) in &journal.commodity_tags {
            for (name, value) in tags {
                if !name.eq_ignore_ascii_case("lots") || value.trim().is_empty() {
                    continue;
                }
                if value.trim().eq_ignore_ascii_case("NONE") {
                    problems.push((
                        TagSite::Commodity(commodity.clone()),
                        "lots: NONE is not supported on commodity declarations.\nTo disable lot \
                         tracking of this commodity in particular accounts,\nadd a lots: NONE tag \
                         to those accounts' declarations instead;\nto disable it everywhere, \
                         remove the commodity's lots: tag."
                            .to_string(),
                    ));
                } else if Method::parse(value).is_none() {
                    problems.push((
                        TagSite::Commodity(commodity.clone()),
                        format!(
                            "unrecognised lots: tag value {value:?}.\nUse {METHODS}, or nothing \
                             (meaning FIFO)"
                        ),
                    ));
                }
            }
        }
        for (index, decl) in journal.accounts.iter().enumerate() {
            for (name, value) in &decl.tags {
                if !name.eq_ignore_ascii_case("lots") {
                    continue;
                }
                if value.trim().is_empty() {
                    problems.push((
                        TagSite::Account(index),
                        format!(
                            "An account lots: tag sets the disposal order for lot-tracked \
                             commodities there,\nso it needs a value, one of {METHODS};\nor NONE, \
                             to disable lot tracking in this account.\n(A commodity lots: tag \
                             enables lot tracking, and can also set the disposal order.)"
                        ),
                    ));
                } else if !value.trim().eq_ignore_ascii_case("NONE")
                    && Method::parse(value).is_none()
                {
                    problems.push((
                        TagSite::Account(index),
                        format!(
                            "unrecognised lots: tag value {value:?}.\nUse {METHODS}, or nothing \
                             (meaning FIFO)"
                        ),
                    ));
                }
            }
        }
        problems
    }

    /// Is this a lot-tracked posting for the coherence check: a cost basis, or
    /// a lotful commodity in an account that has not opted out?
    pub(crate) fn tracks(&self, posting: &Posting, amount: &Amount) -> bool {
        posting.ptype == PostingType::Regular
            && (amount.lot.is_some()
                || (self.is_lotful(&amount.commodity) && !self.uses_no_lots(&posting.account.0)))
    }

    /// The canonical style of `commodity`, if known.
    pub(crate) fn style(&self, commodity: &Commodity) -> Option<&AmountStyle> {
        self.styles.get(commodity)
    }
}

/// Is `tags` carrying a `lots:` tag (any case, as [`Config`] reads it)?
fn has_lots_tag(tags: &[(String, String)]) -> bool {
    tags.iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("lots"))
}

/// Does the journal use lots at all (hledger's `journalHasLotFeatures`): a
/// `lots:` tag on a commodity or account declaration, or a lot annotation on
/// any posting? Reads only those, so a caller can skip building a [`Config`]
/// (account types, commodity styles) for the common journal without lots.
pub(crate) fn has_lot_features(journal: &Journal) -> bool {
    journal
        .commodity_tags
        .iter()
        .any(|(_, tags)| has_lots_tag(tags))
        || journal.accounts.iter().any(|decl| has_lots_tag(&decl.tags))
        || journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .chain(
                journal
                    .periodic_transactions
                    .iter()
                    .flat_map(|rule| &rule.postings),
            )
            .any(|posting| posting.amounts.iter().any(|amount| amount.lot.is_some()))
}

/// Could some entry hold equity conversion postings: two adjacent postings,
/// beside at least one other, to accounts named as conversion accounts
/// (`equity:conversion`, `equity:trade`, …) or under one declared `type: V`?
/// A cheap superset of what [`Config::is_conversion`] decides, so a journal
/// with none skips building a [`Config`].
pub(crate) fn may_have_conversion_postings(journal: &Journal) -> bool {
    conversion_postings_possible(&journal.accounts, &journal.transactions)
}

/// [`may_have_conversion_postings`] over `txns`, with `accounts`' declared
/// types.
pub(crate) fn conversion_postings_possible(
    accounts: &[AccountDeclaration],
    txns: &[Transaction],
) -> bool {
    let declared: Vec<&str> = accounts
        .iter()
        .filter(|decl| {
            decl.tags.iter().any(|(name, value)| {
                name == "type" && AcctType::parse(value) == Some(AcctType::Conversion)
            })
        })
        .map(|decl| decl.name.0.as_str())
        .collect();
    let conversion = |account: &str| {
        let named = account.split(':').nth(1).is_some_and(|second| {
            ["conversion", "trade", "trades", "trading"]
                .iter()
                .any(|word| second.eq_ignore_ascii_case(word))
        }) && infer_type(account) == Some(AcctType::Conversion);
        named || self_and_ancestors(account).any(|name| declared.contains(&name))
    };
    txns.iter().any(|txn| {
        txn.postings.len() >= 3
            && txn
                .postings
                .windows(2)
                .any(|pair| conversion(&pair[0].account.0) && conversion(&pair[1].account.0))
    })
}

/// hledger's commodity styles (`journalCommodityStyles`): a declared style,
/// else the first written amount's style with the most places any written
/// amount uses (an inferred amount does not count), `P` directive amounts
/// first, as hledger reads them (`journalStyleInfluencingAmounts`), else
/// likewise from the costs, for a commodity only costs mention. Checked on
/// hledger 2.0.99, 2026-12-21: `P … ACME $75.000` names a lot bought
/// `@ $60` `{2026-01-02, $60.000}`; without the `P`, `$60.00` from the
/// costs.
pub(crate) fn canonical_styles(journal: &Journal) -> BTreeMap<Commodity, AmountStyle> {
    let mut styles: BTreeMap<Commodity, AmountStyle> =
        journal.commodity_styles.iter().cloned().collect();
    let declared: BTreeSet<Commodity> = styles.keys().cloned().collect();
    let written = || {
        journal
            .transactions
            .iter()
            .flat_map(|txn| &txn.postings)
            .filter(|posting| !posting.elided && posting.generated.is_none())
    };
    let add = |styles: &mut BTreeMap<Commodity, AmountStyle>,
               commodity: &Commodity,
               written: &AmountStyle| {
        if declared.contains(commodity) {
            return;
        }
        styles
            .entry(commodity.clone())
            .and_modify(|style| style.precision = style.precision.max(written.precision))
            .or_insert_with(|| written.clone());
    };
    for (commodity, style) in journal.prices.target_styles() {
        add(&mut styles, commodity, style);
    }
    for amount in written().flat_map(|posting| &posting.amounts) {
        add(&mut styles, &amount.commodity, &amount.style);
    }
    let have: BTreeSet<Commodity> = styles.keys().cloned().collect();
    for cost in written()
        .flat_map(|posting| &posting.amounts)
        .filter_map(|amount| amount.cost.as_deref())
        .filter(|cost| !have.contains(&cost.amount.commodity))
    {
        add(&mut styles, &cost.amount.commodity, &cost.amount.style);
    }
    styles
}

/// Where a `lots:` tag was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TagSite {
    Commodity(Commodity),
    /// The index of the declaration in [`Journal::accounts`].
    Account(usize),
}

/// `name`, then each ancestor, most specific first.
pub(crate) fn self_and_ancestors(name: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(name);
    std::iter::from_fn(move || {
        let current = next?;
        next = current.rfind(':').map(|cut| &current[..cut]);
        Some(current)
    })
}

/// hledger's `accountNameInferType`: an English top-level name
/// ([`categorize`], the one root matcher), refined by the subtype regexes.
/// The reports' own inference reads this too
/// ([`infer_account_type`](crate::reports::account_types::infer_account_type)),
/// so the two can never disagree about a name.
pub(crate) fn infer_type(account: &str) -> Option<AcctType> {
    use crate::reports::accounts::{RootCategory, categorize};
    let lower = account.to_lowercase();
    let second = lower.split(':').nth(1);
    match categorize(account) {
        RootCategory::Asset => {
            if crate::reports::account_types::matches_cash_name(account) {
                Some(AcctType::Cash)
            } else {
                Some(AcctType::Asset)
            }
        }
        RootCategory::Liability => Some(AcctType::Liability),
        RootCategory::Equity => Some(match second {
            Some("trade" | "trades" | "trading" | "conversion") => AcctType::Conversion,
            Some(part) if is_unrealised(part) => AcctType::UnrealisedGain,
            Some("imbalance" | "imbalances") => AcctType::Imbalance,
            _ => AcctType::Equity,
        }),
        RootCategory::Revenue => Some(match second {
            Some(part) if is_gain(part) => AcctType::Gain,
            _ => AcctType::Revenue,
        }),
        RootCategory::Expense => Some(AcctType::Expense),
        RootCategory::Other => None,
    }
}

/// `unreali[sz]ed([- ](capital[- ])?gains?)?`, a whole account part.
fn is_unrealised(part: &str) -> bool {
    let Some(rest) = part
        .strip_prefix("unrealised")
        .or_else(|| part.strip_prefix("unrealized"))
    else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix(['-', ' ']) else {
        return false;
    };
    let rest = rest
        .strip_prefix("capital")
        .and_then(|after| after.strip_prefix(['-', ' ']))
        .unwrap_or(rest);
    matches!(rest, "gain" | "gains")
}

/// `(capital[- ]?)?(gains?|loss(es)?)`, a whole account part.
fn is_gain(part: &str) -> bool {
    let rest = match part.strip_prefix("capital") {
        Some(after) => after.strip_prefix(['-', ' ']).unwrap_or(after),
        None => part,
    };
    matches!(rest, "gain" | "gains" | "loss" | "losses")
}

/// Each declared account's own `type:` (the first `type:` tag of its
/// directive; a repeated directive's, last).
fn declared_types(accounts: &[AccountDeclaration]) -> HashMap<String, AcctType> {
    accounts
        .iter()
        .filter_map(|decl| {
            decl.tags
                .iter()
                .find(|(name, _)| name == "type")
                .and_then(|(_, value)| AcctType::parse(value))
                .map(|ty| (decl.name.0.clone(), ty))
        })
        .collect()
}

/// Every account name in the journal (and each ancestor) with its type by the
/// account rule: declared, else the nearest declared ancestor's, else inferred
/// from the name. Names with no type are left out.
///
/// hledger's `journalAccountTypes` differs in one case: it also skips an
/// inferred type that some account declares (`accountNameInferTypeExcept`),
/// so with only `assets:checking  ; type: C` declared it reads
/// `assets:savings` as a plain Asset rather than Cash by its name. Ledgeline
/// keeps the name's answer; declaring `assets  ; type: A` (or the account's
/// own type) makes the two agree.
fn account_types(
    declared: &HashMap<String, AcctType>,
    accounts: &[AccountDeclaration],
    txns: &[Transaction],
) -> BTreeMap<String, AcctType> {
    // Distinct accounts first (as `wire::journal_to_accountnames` does): a
    // journal posts to a few hundred names across hundreds of thousands of
    // postings, so expanding each posting's ancestors repeats the same work.
    let used: HashSet<&str> = accounts
        .iter()
        .map(|decl| decl.name.0.as_str())
        .chain(
            txns.iter()
                .flat_map(|txn| &txn.postings)
                .map(|posting| posting.account.0.as_str()),
        )
        .collect();
    let names: BTreeSet<&str> = used.into_iter().flat_map(self_and_ancestors).collect();
    names
        .into_iter()
        .filter_map(|name| {
            crate::reports::account_types::account_rule(
                name,
                |name| declared.get(name).copied(),
                infer_type,
            )
            .map(|ty| (name.to_string(), ty))
        })
        .collect()
}

/// hledger's `journalBaseGainAccount`: the first account declared `type: G`,
/// else the alphabetically first account of Gain type, else `revenues:gain`.
fn gain_account(accounts: &[AccountDeclaration], types: &BTreeMap<String, AcctType>) -> String {
    accounts
        .iter()
        .find(|decl| {
            decl.tags
                .iter()
                .find(|(name, _)| name == "type")
                .and_then(|(_, value)| AcctType::parse(value))
                == Some(AcctType::Gain)
        })
        .map(|decl| decl.name.0.clone())
        .or_else(|| {
            types
                .iter()
                .find(|(_, ty)| **ty == AcctType::Gain)
                .map(|(name, _)| name.clone())
        })
        .unwrap_or_else(|| DEFAULT_GAIN_ACCOUNT.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_hledger_types_from_names() {
        assert_eq!(infer_type("assets:bank:checking"), Some(AcctType::Cash));
        assert_eq!(infer_type("Assets:Broker"), Some(AcctType::Asset));
        assert_eq!(infer_type("revenues:gain"), Some(AcctType::Gain));
        assert_eq!(infer_type("income:capital-gains"), Some(AcctType::Gain));
        assert_eq!(infer_type("income:capital gains:x"), Some(AcctType::Gain));
        assert_eq!(infer_type("revenue:salary"), Some(AcctType::Revenue));
        assert_eq!(
            infer_type("equity:unrealized capital gains"),
            Some(AcctType::UnrealisedGain)
        );
        assert_eq!(infer_type("equity:conversion"), Some(AcctType::Conversion));
        assert_eq!(infer_type("liabilities:broker"), Some(AcctType::Liability));
        assert_eq!(infer_type("stuff"), None);
        // Whole root segments only, and `debts` is a liability (hledger 2.0's
        // `accounts --types` on each name).
        assert_eq!(infer_type("debts:card"), Some(AcctType::Liability));
        assert_eq!(infer_type("incometax:federal"), None);
        assert_eq!(infer_type("assets:check"), Some(AcctType::Cash));
        assert_eq!(infer_type("assets:cheque"), Some(AcctType::Cash));
        assert_eq!(infer_type("assets:cashbox"), Some(AcctType::Asset));
        assert_eq!(infer_type("equity:trades"), Some(AcctType::Conversion));
    }

    #[test]
    fn parses_methods_case_insensitively() {
        assert_eq!(Method::parse(" hifoall "), Some(Method::HifoAll));
        assert_eq!(Method::parse("NONE"), None);
        assert_eq!(Method::parse("SPECIFIC"), None);
    }

    /// Every posted account and each ancestor gets a type once, however many
    /// postings repeat it: declared, inherited from a declared parent, or
    /// inferred from its name, a declared kind included.
    #[test]
    fn account_types_cover_each_distinct_account_and_its_ancestors() {
        let journal = crate::parse_journal(
            "account broker  ; type: A\n\
             account assets:checking  ; type: C\n\
             \n\
             2026-01-01 a\n    broker:aapl  1 X\n    assets:bank:checking  -1 X\n\
             \n\
             2026-01-02 b\n    broker:aapl  1 X\n    expenses:food:out  1 X\n    revenues:gain  -2 X\n\
             \n\
             2026-01-03 c\n    assets:savings  1 X\n    assets:checking  -1 X\n",
            "t.journal",
        )
        .expect("parses");
        let types = account_types(
            &declared_types(&journal.accounts),
            &journal.accounts,
            &journal.transactions,
        );
        let got: Vec<(&str, AcctType)> = types.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        assert_eq!(
            got,
            [
                // hledger has no type for `assets` (Asset is declared) and
                // reads `assets:savings` as Asset (Cash is declared).
                ("assets", AcctType::Asset),
                ("assets:bank", AcctType::Cash),
                ("assets:bank:checking", AcctType::Cash),
                ("assets:checking", AcctType::Cash),
                ("assets:savings", AcctType::Cash),
                ("broker", AcctType::Asset),
                ("broker:aapl", AcctType::Asset),
                ("expenses", AcctType::Expense),
                ("expenses:food", AcctType::Expense),
                ("expenses:food:out", AcctType::Expense),
                ("revenues", AcctType::Revenue),
                ("revenues:gain", AcctType::Gain),
            ]
        );
    }
}
