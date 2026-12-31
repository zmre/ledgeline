//! Help with writing a filter: what the books hold that the typed text could
//! mean, as hledger query text ready to put in the field.
//!
//! [`Vocabulary::of`] reads the accounts, payees and tags of a journal once.
//! [`Vocabulary::suggest`] completes the word being typed,
//! [`Vocabulary::instead`] offers a way out of a filter that finds nothing or
//! can't be read, and [`Vocabulary::examples`] fills the syntax help with the
//! books' own names.
//!
//! Choosing a suggestion writes the query, so the text is the lesson: it is the
//! shortest that picks exactly what the suggestion names ([`term`] says how it
//! is spelled). Where there is none, the count beside it is of what the text
//! really picks.
//!
//! Pages read a bare word differently ([`Place`]). On a report it is part of an
//! account's name, as in hledger; in the journal's own search it is text. On
//! Holdings it is part of an account's name or of a stock's symbol or name
//! ([`Vocabulary::holdings_filter`]), and someone typing there most likely
//! means a stock, so those are named first.

mod term;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use regex::Regex;

use crate::commands::load::account_types;
use crate::holdings::held_securities;
use crate::lots::config::AcctType;
use crate::model::Journal;
use crate::query::{pattern, words};
use crate::reconcile::{self, checkpoint::is_checkpoint};
use crate::reports::RootCategory;
use crate::reports::insights::payee_key;
use crate::review::similarity_key;
use crate::scope::{Filter, FilterError};
use crate::view::filter::is_query;
use crate::wire::{inherited_tag_maps, inherited_tags, posting_tags};
use term::{Term, any_of, escaped, loose, split_tag, strict};

/// The most accounts, the most payees, and the most holdings, suggested at once.
const NAMES: usize = 4;
/// The most tags suggested at once.
const TAGS: usize = 4;
/// Spellings of a payee listed one by one in a pattern; past this, what they
/// have in common stands for them.
const LISTED_SPELLINGS: usize = 30;
/// The fewest letters worth matching a payee by.
const SHORTEST: usize = 3;
/// The most values of a tag a page is told of.
const TAG_VALUES: usize = 200;

/// What an import tags an entry with to keep the category it had.
const ORIGINAL: &str = "original";

/// More tags the app and hledger keep their own notes in. Filtering by one answers
/// no question about money. `tax` and `tax-line` are a person's.
const BOOKKEEPING_TAGS: &[&str] = &[
    "reviewed",
    "problems",
    "match",
    "nomatch",
    "kpi",
    "holdings",
    "yahoo",
    "lots",
    "type",
    "date",
    "date2",
    "id",
    "name",
    "payee-key",
    "qif",
    "bsgroup",
    "bsterm",
    "isgroup",
    "issection",
    "cfgroup",
    "cfsection",
    "generated-transaction",
    "generated-posting",
    "modified-transaction",
    "modified",
    // `tag:payee=X` is hledger's `payee:X`, and `tag:note=X` its `note:X`.
    "payee",
    "note",
];

/// Whether `name` is one of the tags the app writes for itself, about imports
/// and statements: a person's in no books, whatever they keep in them.
#[must_use]
pub fn is_app_tag(name: &str) -> bool {
    let name = name.to_lowercase();
    name == ORIGINAL || reconcile::TAGS.contains(&name.as_str())
}

/// Whether `name` is a tag the app or hledger keeps notes in, not a person's.
pub(crate) fn is_bookkeeping(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('_')
        || is_app_tag(name)
        || BOOKKEEPING_TAGS.contains(&name.to_lowercase().as_str())
}

/// The tags a person could group `journal`'s postings to the accounts `counts`
/// picks by, each with how many of those postings have it, the most first.
///
/// A posting has its own tags, its transaction's, and its account's and
/// commodities'. A tag needs a value on one of them at least, and is never one
/// the app or hledger keeps notes in.
#[must_use]
pub fn tags_to_group_by(journal: &Journal, counts: impl Fn(&str) -> bool) -> Vec<(String, usize)> {
    let (account_tags, commodity_tags) = inherited_tag_maps(journal);
    let mut found: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
    for txn in &journal.transactions {
        for posting in txn.postings.iter().filter(|p| counts(&p.account.0)) {
            let mut seen: BTreeSet<&str> = BTreeSet::new();
            for (name, value) in posting.tags.iter().chain(&txn.tags).chain(inherited_tags(
                posting,
                &account_tags,
                &commodity_tags,
            )) {
                if is_bookkeeping(name) {
                    continue;
                }
                let tag = found.entry(name).or_default();
                tag.0 += usize::from(seen.insert(name));
                tag.1 |= !value.trim().is_empty();
            }
        }
    }
    let mut tags: Vec<(String, usize)> = found
        .into_iter()
        .filter(|(_, (_, valued))| *valued)
        .map(|(name, (uses, _))| (name.to_string(), uses))
        .collect();
    by_use(&mut tags, |(name, uses)| (*uses, name));
    tags
}

/// The account types, by the letter `type:` takes.
const TYPES: [(char, &str, AcctType); 7] = [
    ('A', "Assets", AcctType::Asset),
    ('C', "Cash", AcctType::Cash),
    ('L', "Liabilities", AcctType::Liability),
    ('E', "Equity", AcctType::Equity),
    ('R', "Income", AcctType::Revenue),
    ('X', "Expenses", AcctType::Expense),
    ('G', "Gains", AcctType::Gain),
];

/// Which field a query is being written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The filter the reports share, always an hledger query.
    Reports,
    /// The same filter on Holdings, where a bare word also names stocks.
    Holdings,
    /// The journal's search: text, unless it has a query's prefix.
    Journal,
}

/// What a suggestion picks by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Every account with the typed text in its name.
    Accounts,
    /// One account, and those under it.
    Account,
    /// A payee, however it was spelled.
    Payee,
    /// A tag, or one value of it.
    Tag,
    /// A type of account.
    Type,
    /// A commodity that is money.
    Commodity,
    /// A commodity that is held: a stock, by its name and its symbol.
    Holding,
    /// Whether an entry is cleared, pending or neither.
    Status,
    /// The text anywhere in an entry.
    Text,
}

/// A whole new text for the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// The text up to where the cursor goes.
    pub before: String,
    /// The text after it.
    pub after: String,
}

/// One thing the typed text could mean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What it picks by.
    pub kind: Kind,
    /// Its name.
    pub label: String,
    /// How many transactions it picks, or for [`Kind::Accounts`] how many
    /// accounts. `None` where counting them would mean reading every entry.
    pub count: Option<usize>,
    /// The field once it is chosen.
    pub text: Rewrite,
    /// The spellings of a payee entered in more ways than one, each to choose
    /// on its own.
    pub spellings: Vec<Suggestion>,
}

/// A filter to use instead of one that finds nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// What is wrong with the other, where there is something to say.
    pub reason: Option<String>,
    /// What choosing it does.
    pub label: String,
    /// The filter.
    pub text: String,
    /// How many transactions it picks.
    pub transactions: usize,
}

/// A filter that works on these books, for the syntax help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example {
    /// The filter.
    pub text: String,
    /// What it picks.
    pub means: String,
}

struct Account {
    name: String,
    /// Money is earned or spent there, rather than kept.
    flow: bool,
    transactions: usize,
    /// Something is posted to it, not only to accounts under it.
    posted: bool,
}

struct Payee {
    /// As most often spelled.
    label: String,
    key: Option<String>,
    /// Each spelling, letter case aside, and its transactions; most used first.
    spellings: Vec<(String, usize)>,
    transactions: usize,
}

struct Tag {
    name: String,
    transactions: usize,
    values: Vec<(String, usize)>,
}

struct Commodity {
    symbol: String,
    /// Shares or a thing of value, rather than money.
    held: bool,
    /// What the Holdings page calls it, when it has a name.
    name: Option<String>,
    transactions: usize,
}

impl Commodity {
    fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} · {}", self.symbol),
            None => self.symbol.clone(),
        }
    }

    /// Whether `word` is in its symbol or its name.
    fn is_named(&self, word: &Regex) -> bool {
        word.is_match(&self.symbol) || self.name.as_ref().is_some_and(|name| word.is_match(name))
    }

    /// How well it answers `text`, by its symbol or its name: its symbol, to
    /// the letter, before all else.
    fn rank(&self, text: &str) -> Option<u8> {
        let symbol = self.symbol.to_lowercase();
        if symbol == text {
            return Some(0);
        }
        let name = self.name.as_ref().map(|name| name.to_lowercase());
        let named = name.and_then(|name| rank(&name, text));
        rank(&symbol, text)
            .into_iter()
            .chain(named)
            .min()
            .map(|rank| rank + 1)
    }
}

/// The names in a set of books that a filter can pick by.
pub struct Vocabulary {
    accounts: Vec<Account>,
    payees: Vec<Payee>,
    /// What the entries that close a statement are called, never suggested:
    /// they are no one's, and move no money.
    statements: Vec<(String, usize)>,
    tags: Vec<Tag>,
    /// Every tag's name, the ones never suggested included.
    tag_names: BTreeSet<String>,
    commodities: Vec<Commodity>,
    types: Vec<(char, &'static str)>,
}

/// Most used first, then by name.
fn by_use<T>(items: &mut [T], of: impl Fn(&T) -> (usize, &str)) {
    items.sort_by(|a, b| {
        let ((a_uses, a_name), (b_uses, b_name)) = (of(a), of(b));
        b_uses.cmp(&a_uses).then_with(|| a_name.cmp(b_name))
    });
}

/// The payee as `payee:` reads it.
fn payee_of(description: &str) -> &str {
    description
        .split_once('|')
        .map_or(description, |(payee, _)| payee.trim())
}

impl Vocabulary {
    /// The vocabulary of `journal`: a pass over every posting.
    #[must_use]
    pub fn of(journal: &Journal) -> Self {
        let (account_tags, commodity_tags) = inherited_tag_maps(journal);
        let mut accounts: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
        let mut commodities: HashMap<&str, usize> = HashMap::new();
        let mut spellings: HashMap<&str, usize> = HashMap::new();
        let mut statements: BTreeMap<&str, usize> = BTreeMap::new();
        let mut tags: HashMap<String, (usize, HashMap<String, usize>)> = HashMap::new();
        for txn in &journal.transactions {
            let payee = payee_of(&txn.description);
            if is_checkpoint(txn) {
                *statements.entry(payee).or_default() += 1;
            } else if !payee.is_empty() {
                *spellings.entry(payee).or_default() += 1;
            }
            // Each counts once in a transaction, however many postings have it.
            let mut touched: BTreeSet<&str> = BTreeSet::new();
            let mut held: BTreeSet<&str> = BTreeSet::new();
            let mut tagged: BTreeSet<(String, String)> = txn.tags.iter().cloned().collect();
            for posting in &txn.postings {
                let name = posting.account.0.as_str();
                accounts.entry(name).or_default().1 = true;
                touched.extend(crate::lots::config::self_and_ancestors(name));
                held.extend(
                    posting
                        .amounts
                        .iter()
                        .map(|amount| amount.commodity.0.as_str()),
                );
                tagged.extend(posting_tags(posting, &account_tags, &commodity_tags));
            }
            for name in touched {
                accounts.entry(name).or_default().0 += 1;
            }
            for commodity in held.into_iter().filter(|name| !name.is_empty()) {
                *commodities.entry(commodity).or_default() += 1;
            }
            let mut names: BTreeSet<&str> = BTreeSet::new();
            for (name, value) in &tagged {
                let used = match tags.get_mut(name) {
                    Some(used) => used,
                    None => tags.entry(name.clone()).or_default(),
                };
                used.0 += usize::from(names.insert(name));
                let value = value.trim();
                if !value.is_empty() {
                    match used.1.get_mut(value) {
                        Some(uses) => *uses += 1,
                        None => {
                            used.1.insert(value.to_string(), 1);
                        }
                    }
                }
            }
        }
        let named = account_types(journal);
        let used: Vec<AcctType> = accounts
            .iter()
            .filter(|(_, (_, posted))| *posted)
            .filter_map(|(name, _)| named.account_type(name))
            .collect();
        let mut held = held_securities(journal);
        let mut commodities: Vec<Commodity> = commodities
            .into_iter()
            .map(|(symbol, transactions)| {
                let held = held.remove(symbol);
                Commodity {
                    symbol: symbol.to_string(),
                    held: held.is_some(),
                    name: held.flatten().filter(|name| name != symbol),
                    transactions,
                }
            })
            .collect();
        by_use(&mut commodities, |commodity| {
            (commodity.transactions, &commodity.symbol)
        });
        Self {
            accounts: accounts
                .into_iter()
                .map(|(name, (transactions, posted))| Account {
                    name: name.to_string(),
                    flow: named.account_type(name).is_some_and(|ty| {
                        matches!(ty, AcctType::Revenue | AcctType::Gain | AcctType::Expense)
                    }),
                    transactions,
                    posted,
                })
                .collect(),
            payees: payees(spellings),
            statements: statements
                .into_iter()
                .map(|(name, uses)| (name.to_string(), uses))
                .collect(),
            tag_names: tags.keys().cloned().collect(),
            tags: suggestable(tags),
            commodities,
            types: TYPES
                .into_iter()
                .filter(|(_, _, ty)| {
                    used.iter().any(|used| match ty {
                        AcctType::Asset => used.is_asset(),
                        AcctType::Revenue => matches!(used, AcctType::Revenue | AcctType::Gain),
                        ty => used == ty,
                    })
                })
                .map(|(letter, name, _)| (letter, name))
                .collect(),
        }
    }
}

/// The payees, each with the ways it is spelled: alike once numbers,
/// punctuation and letter case are set aside ([`similarity_key`]).
fn payees(spellings: HashMap<&str, usize>) -> Vec<Payee> {
    // A pattern can't tell letter case apart, so neither can a spelling.
    let mut folded: HashMap<String, (&str, usize, usize)> = HashMap::new();
    for (payee, uses) in spellings {
        let held = folded
            .entry(payee.to_lowercase())
            .or_insert((payee, uses, 0));
        held.2 += uses;
        if (uses, held.0) > (held.1, payee) {
            (held.0, held.1) = (payee, uses);
        }
    }
    let mut groups: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    for (lower, (payee, _, uses)) in folded {
        groups
            .entry(similarity_key(payee).unwrap_or(lower))
            .or_default()
            .push((payee.to_string(), uses));
    }
    let mut payees: Vec<Payee> = groups
        .into_values()
        .filter_map(|mut spellings| {
            // Of two used as much, the one a person would write.
            spellings.sort_by_key(|(name, uses)| {
                (
                    std::cmp::Reverse(*uses),
                    name.chars().any(char::is_numeric),
                    !name.chars().any(char::is_lowercase),
                    name.clone(),
                )
            });
            let label = spellings.first()?.0.clone();
            Some(Payee {
                key: similarity_key(&label),
                label,
                transactions: spellings.iter().map(|(_, uses)| uses).sum(),
                spellings,
            })
        })
        .collect();
    by_use(&mut payees, |payee| (payee.transactions, &payee.label));
    payees
}

fn suggestable(tags: HashMap<String, (usize, HashMap<String, usize>)>) -> Vec<Tag> {
    let mut tags: Vec<Tag> = tags
        .into_iter()
        .filter(|(name, _)| !is_bookkeeping(name))
        .map(|(name, (transactions, values))| {
            let mut values: Vec<(String, usize)> = values.into_iter().collect();
            by_use(&mut values, |(value, uses)| (*uses, value));
            Tag {
                name,
                transactions,
                values,
            }
        })
        .collect();
    by_use(&mut tags, |tag| (tag.transactions, &tag.name));
    tags
}

// ---------------------------------------------------------------------------
// The shortest text for a name
// ---------------------------------------------------------------------------

/// The first of `candidates` that `exact` accepts.
fn shortest(
    candidates: impl IntoIterator<Item = String>,
    exact: impl Fn(&Regex) -> bool,
) -> Option<String> {
    candidates
        .into_iter()
        .find(|text| !text.is_empty() && pattern(text).is_ok_and(|pattern| exact(&pattern)))
}

/// Whether `pattern` matches `wanted` and nothing else in `all`.
fn picks_only<'a>(pattern: &Regex, wanted: &str, all: impl IntoIterator<Item = &'a str>) -> bool {
    all.into_iter()
        .all(|name| (name == wanted) == pattern.is_match(name))
}

/// The longest text all of `texts` have in common, near enough: what the first
/// shares with each of the others in turn.
fn in_common<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut texts = texts.into_iter();
    let mut common: Vec<char> = texts
        .next()
        .map(|text| text.chars().collect())
        .unwrap_or_default();
    for text in texts {
        let text: Vec<char> = text.chars().collect();
        let mut best = 0..0;
        let mut ends = vec![0_usize; text.len() + 1];
        for (at, c) in common.iter().enumerate() {
            let mut diagonal = 0;
            for (end, other) in text.iter().enumerate() {
                let run = if c == other { diagonal + 1 } else { 0 };
                diagonal = std::mem::replace(&mut ends[end + 1], run);
                if run > best.len() {
                    best = at + 1 - run..at + 1;
                }
            }
        }
        common = common[best].to_vec();
        if common.is_empty() {
            break;
        }
    }
    common.into_iter().collect::<String>().trim().to_string()
}

impl Vocabulary {
    /// The accounts `term`'s value picks, of those posted to.
    fn accounts_in(&self, value: &str) -> Vec<&str> {
        pattern(value).map_or_else(
            |_| Vec::new(),
            |pattern| {
                self.accounts
                    .iter()
                    .filter(|account| account.posted && pattern.is_match(&account.name))
                    .map(|account| account.name.as_str())
                    .collect()
            },
        )
    }

    /// The pattern of `root` and the accounts under it.
    fn account_pattern(&self, root: &str) -> String {
        let exact = |pattern: &Regex| {
            self.accounts
                .iter()
                .filter(|account| account.posted)
                .all(|account| {
                    crate::reports::account_matches(root, &account.name)
                        == pattern.is_match(&account.name)
                })
        };
        let starts: Vec<usize> = root.match_indices(':').map(|(at, _)| at + 1).collect();
        let endings = starts
            .into_iter()
            .rev()
            .chain([0])
            .map(|start| loose(&root[start..]));
        let whole = strict(root);
        let certain = format!("^{whole}(:|$)");
        shortest(endings.chain([format!("^{whole}")]), exact).unwrap_or(certain)
    }

    /// The pattern of `spellings` (one payee's), and the transactions it picks:
    /// theirs, or where no text is theirs alone, more.
    fn payee_pattern(&self, key: Option<&str>, spellings: &[&str]) -> (String, usize) {
        let named: BTreeSet<&str> = spellings.iter().copied().collect();
        let everyone = || {
            let payees = self.payees.iter().flat_map(|payee| &payee.spellings);
            payees.chain(&self.statements)
        };
        let exact = |pattern: &Regex| {
            everyone().all(|(payee, _)| named.contains(payee.as_str()) == pattern.is_match(payee))
        };
        let lower: Vec<String> = spellings.iter().map(|text| text.to_lowercase()).collect();
        let common = in_common(lower.iter().map(String::as_str));
        let common = Some(common).filter(|text| text.chars().count() >= SHORTEST);
        let listed = |write: fn(&str) -> String| match spellings {
            [only] => format!("^{}$", write(only)),
            _ => {
                let all: Vec<String> = spellings.iter().map(|text| write(text)).collect();
                format!("^({})$", all.join("|"))
            }
        };
        let few = spellings.len() <= LISTED_SPELLINGS;
        let candidates = key
            .map(loose)
            .into_iter()
            .chain(common.as_deref().map(loose))
            .chain(few.then(|| listed(loose)))
            .chain(few.then(|| listed(strict)));
        let text = shortest(candidates, exact).unwrap_or_else(|| {
            common
                .filter(|_| !few)
                .map_or_else(|| listed(strict), |common| strict(&common))
        });
        let picked = pattern(&text).map_or(0, |pattern| {
            everyone()
                .filter(|(payee, _)| pattern.is_match(payee))
                .map(|(_, uses)| uses)
                .sum()
        });
        (text, picked)
    }

    /// The `cur:` value for `symbol` and no other in the books, but for one
    /// that differs only in letter case: no pattern tells those apart.
    fn symbol_pattern(&self, symbol: &str) -> String {
        let readable = strict(symbol);
        let alone = pattern(&format!("^{readable}$")).is_ok_and(|pattern| {
            self.commodities.iter().all(|other| {
                other.symbol.eq_ignore_ascii_case(symbol) || !pattern.is_match(&other.symbol)
            })
        });
        if alone {
            readable
        } else {
            escaped(symbol).unwrap_or(readable)
        }
    }

    /// The `tag:` value for a tag, or for one value of it.
    fn tag_pattern(&self, tag: &Tag, value: Option<&str>) -> String {
        let spelled = |text: &str| [loose(text), format!("^{}$", loose(text))];
        let certain = |text: &str| format!("^{}$", strict(text));
        let name = shortest(spelled(&tag.name), |pattern| {
            picks_only(
                pattern,
                &tag.name,
                self.tag_names.iter().map(String::as_str),
            )
        })
        .unwrap_or_else(|| certain(&tag.name));
        let Some(value) = value else {
            return name;
        };
        let value = shortest(spelled(value), |pattern| {
            // No pattern tells it from one that differs only in letter case.
            let others = tag
                .values
                .iter()
                .map(|(held, _)| held.as_str())
                .filter(|held| *held == value || held.to_lowercase() != value.to_lowercase());
            picks_only(pattern, value, others)
        })
        .unwrap_or_else(|| certain(value));
        format!("{name}={value}")
    }
}

// ---------------------------------------------------------------------------
// The filter on Holdings
// ---------------------------------------------------------------------------

/// What the bare words of a filter found on Holdings, where they found stocks
/// ([`Vocabulary::found_on_holdings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The stocks, as suggestions name them; most used first.
    pub stocks: Vec<String>,
    /// The same words are in an account's name too.
    pub accounts: bool,
    /// The same filter with nothing left to how a page reads a bare word, for
    /// a page that reads it otherwise. `None` where it can't be written.
    pub spelled_out: Option<String>,
}

impl Vocabulary {
    /// `text` as Holdings reads it: as [`Filter::parse`] does, but that a bare
    /// word also picks the stocks with it in their symbol or their name. It
    /// finds them as it finds accounts (a pattern, in any letter case), so what
    /// it picks is what `acct:` and `cur:` pick between them.
    ///
    /// # Errors
    /// As [`Filter::parse`].
    pub fn holdings_filter(&self, text: &str, today: &str) -> Result<Option<Filter>, FilterError> {
        Filter::parse_naming(text, today, &|word| {
            self.commodities
                .iter()
                .filter(|commodity| commodity.held && commodity.is_named(word))
                .map(|commodity| commodity.symbol.clone())
                .collect()
        })
    }

    /// What the bare words of `filter`, one of [`Self::holdings_filter`]'s,
    /// found by stock; `None` when that is nothing.
    #[must_use]
    pub fn found_on_holdings(&self, filter: &Filter) -> Option<Found> {
        let named = filter.query().named();
        if named.is_empty() {
            return None;
        }
        Some(Found {
            stocks: self
                .commodities
                .iter()
                .filter(|commodity| {
                    named
                        .iter()
                        .any(|(_, symbols)| symbols.contains(&commodity.symbol))
                })
                .map(Commodity::label)
                .collect(),
            accounts: named.iter().any(|(word, _)| self.names_an_account(word)),
            spelled_out: self.spelled_out(filter.text()),
        })
    }

    fn names_an_account(&self, word: &Regex) -> bool {
        self.accounts
            .iter()
            .any(|account| account.posted && word.is_match(&account.name))
    }

    /// `text`, a filter on Holdings, with its bare words as the `acct:` and
    /// `cur:` terms they are read as there. Several accounts side by side are
    /// any of them, and so is a stock among them, which takes an `expr:`.
    fn spelled_out(&self, text: &str) -> Option<String> {
        let mut any: Vec<Term> = Vec::new();
        let mut rest: Vec<Term> = Vec::new();
        for word in words(text).0 {
            let term = Term::read(&word.read);
            let is_account = matches!(term.prefix.as_str(), "" | "acct");
            let expression = matches!(term.prefix.as_str(), "expr" | "any" | "all");
            // Bare words in there are read as these are, and `not:not:` isn't
            // one word more.
            if (expression && self.expression_names_stocks(&term.value))
                || term.value.starts_with("not:")
            {
                return None;
            }
            let terms = if term.prefix.is_empty() {
                self.accounts_and_stocks(&term.value)?
            } else {
                vec![term.clone()]
            };
            if is_account && !term.negated {
                any.extend(terms);
            } else {
                rest.extend(terms.into_iter().map(|found| Term {
                    negated: term.negated,
                    ..found
                }));
            }
        }
        let mut out: Vec<String> = Vec::new();
        match any.as_slice() {
            [] => {}
            [only] => out.push(only.write()?),
            several => {
                let written: Option<Vec<String>> = several.iter().map(Term::write).collect();
                out.push(any_of(&written?)?);
            }
        }
        for term in &rest {
            out.push(term.write()?);
        }
        Some(out.join(" "))
    }

    /// Whether a bare word inside `expression` names a stock.
    fn expression_names_stocks(&self, expression: &str) -> bool {
        any_of(&[expression.to_string()])
            .and_then(|text| self.holdings_filter(&text, "2000-01-01").ok().flatten())
            .is_none_or(|filter| !filter.query().named().is_empty())
    }

    /// The bare word `word` as terms with a prefix: its account term, but where
    /// only stocks have that name, and one for the stocks it names.
    fn accounts_and_stocks(&self, word: &str) -> Option<Vec<Term>> {
        let named = pattern(word).ok()?;
        let stocks = self
            .commodities
            .iter()
            .filter(|commodity| commodity.held && commodity.is_named(&named))
            .map(|commodity| Term::new("cur", self.symbol_pattern(&commodity.symbol)))
            .reduce(|held, next| held.either(&next).unwrap_or(held));
        let account =
            (stocks.is_none() || self.names_an_account(&named)).then(|| Term::new("acct", word));
        Some(account.into_iter().chain(stocks).collect())
    }
}

// ---------------------------------------------------------------------------
// The word being typed
// ---------------------------------------------------------------------------

/// A name for the typed text, not yet written into the field.
struct Named {
    kind: Kind,
    label: String,
    count: Option<usize>,
    term: Term,
    spellings: Vec<Named>,
}

/// How well `name` answers `typed` (both lowercase): it starts with it, a word
/// in it does, or it holds it anywhere. Smaller is better.
fn rank(name: &str, typed: &str) -> Option<u8> {
    let at = name.find(typed)?;
    if at == 0 {
        return Some(0);
    }
    let starts_a_word = name.match_indices(typed).any(|(at, _)| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric())
    });
    Some(if starts_a_word { 1 } else { 2 })
}

/// The best `most` of `ranked`, each kind of match in the order it came.
fn best<T>(mut ranked: Vec<(u8, T)>, most: usize) -> Vec<T> {
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked
        .into_iter()
        .take(most)
        .map(|(_, item)| item)
        .collect()
}

/// A word of the field, by where it stands in it.
struct Typed {
    start: usize,
    end: usize,
    /// Its quotes dropped.
    read: String,
    /// Written in quotes, or with a prefix: more than a word of text.
    marked: bool,
}

/// The field's words. A quote not closed yet runs to the end: it is still
/// being typed.
fn typed_words(text: &str) -> Vec<Typed> {
    let mut out = Vec::new();
    let mut from = 0;
    for word in words(text).0 {
        let Some(at) = text[from..].find(word.written) else {
            break;
        };
        let start = from + at;
        if word.unclosed {
            let written = text[start..].trim_end();
            out.push(Typed {
                start,
                end: start + written.len(),
                read: written.replacen(['\'', '"'], "", 1),
                marked: true,
            });
            break;
        }
        from = start + word.written.len();
        out.push(Typed {
            start,
            end: from,
            marked: word.read != word.written || {
                let term = Term::read(&word.read);
                term.negated || !term.prefix.is_empty()
            },
            read: word.read,
        });
    }
    out
}

fn is_or(word: &str) -> bool {
    ["or", "|", "||"].contains(&word.to_lowercase().as_str())
}

impl Vocabulary {
    /// What the word at the cursor could be, the likeliest of each kind first.
    /// `before` and `after` are the field's text on either side of it.
    #[must_use]
    pub fn suggest(&self, before: &str, after: &str, place: Place) -> Vec<Suggestion> {
        let whole = format!("{before}{after}");
        let words = typed_words(&whole);
        let Some(at) = words.iter().rposition(|word| word.start < before.len()) else {
            return Vec::new();
        };
        let word = &words[at];
        let reached = &whole[word.start..word.end.min(before.len())];
        if word.marked {
            // Past its end it is finished, and there is nothing to add to it.
            if before.len() > word.end {
                return Vec::new();
            }
            let typed = Term::read(&reached.replacen(['\'', '"'], "", 1));
            let found = self.find(&typed, place);
            return self.written(found, &whole, &words, at, at, place);
        }
        // The longest run of plain words that is a name of something.
        let run = words[..=at]
            .iter()
            .rev()
            .take_while(|word| !word.marked && !is_or(&word.read))
            .count();
        (at + 1 - run..=at)
            .find_map(|start| {
                let typed = words[start..at]
                    .iter()
                    .map(|word| word.read.as_str())
                    .chain([reached])
                    .collect::<Vec<_>>()
                    .join(" ");
                let found = self.find(&Term::new("", typed), place);
                let named = found.iter().any(|found| found.kind != Kind::Text);
                (named || start == at)
                    .then(|| self.written(found, &whole, &words, start, at, place))
            })
            .unwrap_or_default()
    }

    /// The names that hold what `typed` says, of the kind its prefix asks for.
    fn find(&self, typed: &Term, place: Place) -> Vec<Named> {
        let text = typed.value.trim().to_lowercase();
        let mut found = Vec::new();
        match typed.prefix.as_str() {
            "" if text.is_empty() => {}
            "" => {
                if place == Place::Holdings {
                    found.extend(self.find_holdings(&text));
                }
                found.extend(self.find_accounts(&text));
                found.extend(self.find_payees(&text));
                found.extend(self.find_tags(&text));
                if place != Place::Holdings {
                    found.extend(self.find_holdings(&text));
                }
                if place != Place::Journal && text.chars().count() > 1 {
                    found.push(Named {
                        kind: Kind::Text,
                        label: typed.value.trim().to_string(),
                        count: None,
                        term: Term::new("find", loose(typed.value.trim())),
                        spellings: Vec::new(),
                    });
                }
            }
            "acct" => found.extend(self.find_accounts(&text)),
            "payee" | "desc" => found.extend(self.find_payees(&text)),
            "tag" => found.extend(self.find_tags(&text)),
            "type" => found.extend(
                self.types
                    .iter()
                    .filter(|(letter, name)| {
                        text.eq_ignore_ascii_case(&letter.to_string())
                            || name.to_lowercase().starts_with(&text)
                    })
                    .map(|(letter, name)| Named {
                        kind: Kind::Type,
                        label: (*name).to_string(),
                        count: None,
                        term: Term::new("type", letter.to_string()),
                        spellings: Vec::new(),
                    }),
            ),
            "cur" => found.extend(
                self.commodities
                    .iter()
                    .filter(|commodity| commodity.rank(&text).is_some())
                    .take(NAMES + TAGS)
                    .map(|commodity| self.commodity(commodity)),
            ),
            "status" => found.extend(
                [("Cleared", "*"), ("Pending", "!"), ("Not marked", "")].map(|(name, mark)| {
                    Named {
                        kind: Kind::Status,
                        label: name.to_string(),
                        count: None,
                        term: Term::new("status", mark),
                        spellings: Vec::new(),
                    }
                }),
            ),
            _ => {}
        }
        for found in &mut found {
            found.term.negated = typed.negated;
            for spelling in &mut found.spellings {
                spelling.term.negated = typed.negated;
            }
        }
        found
    }

    /// The holdings whose symbol or name holds `text`: what the Holdings page's
    /// own list of them finds.
    fn find_holdings(&self, text: &str) -> Vec<Named> {
        let ranked = self
            .commodities
            .iter()
            .filter(|commodity| commodity.held)
            .filter_map(|commodity| Some((commodity.rank(text)?, commodity)))
            .collect();
        best(ranked, NAMES)
            .into_iter()
            .map(|commodity| self.commodity(commodity))
            .collect()
    }

    fn commodity(&self, commodity: &Commodity) -> Named {
        Named {
            kind: if commodity.held {
                Kind::Holding
            } else {
                Kind::Commodity
            },
            label: commodity.label(),
            count: Some(commodity.transactions),
            term: Term::new("cur", self.symbol_pattern(&commodity.symbol)),
            spellings: Vec::new(),
        }
    }

    fn find_accounts(&self, text: &str) -> Vec<Named> {
        // The account the text names, not each one under it.
        let mut roots: Vec<(u8, &Account)> = self
            .accounts
            .iter()
            .filter_map(|account| {
                let name = account.name.to_lowercase();
                let own = name.rfind(':').map_or(0, |at| at + 1);
                let last = name.rfind(text)?;
                (last + text.len() > own)
                    .then(|| Some((rank(&name[own..], text).or(rank(&name, text))?, account)))
                    .flatten()
            })
            .collect();
        roots.sort_by(|(_, a), (_, b)| {
            b.transactions
                .cmp(&a.transactions)
                .then_with(|| a.name.cmp(&b.name))
        });
        let named = self.accounts_in(&loose(text)).len();
        let all = (roots.len() > 1 && named > 1).then(|| Named {
            kind: Kind::Accounts,
            label: text.to_string(),
            count: Some(named),
            term: Term::new("acct", loose(text)),
            spellings: Vec::new(),
        });
        all.into_iter()
            .chain(best(roots, NAMES).into_iter().map(|account| Named {
                kind: Kind::Account,
                label: account.name.clone(),
                count: Some(account.transactions),
                term: Term::new("acct", self.account_pattern(&account.name)),
                spellings: Vec::new(),
            }))
            .collect()
    }

    fn find_payees(&self, text: &str) -> Vec<Named> {
        let ranked = self
            .payees
            .iter()
            .filter_map(|payee| {
                let best = payee
                    .spellings
                    .iter()
                    .filter_map(|(name, _)| rank(&name.to_lowercase(), text))
                    .min()?;
                Some((best, payee))
            })
            .collect();
        best(ranked, NAMES)
            .into_iter()
            .map(|payee| self.payee(payee))
            .collect()
    }

    fn payee(&self, payee: &Payee) -> Named {
        let names: Vec<&str> = payee
            .spellings
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let named = |label: &str, key: Option<&str>, names: &[&str]| {
            let (text, count) = self.payee_pattern(key, names);
            Named {
                kind: Kind::Payee,
                label: label.to_string(),
                count: Some(count),
                term: Term::new("payee", text),
                spellings: Vec::new(),
            }
        };
        let spellings = if names.len() > 1 {
            names
                .iter()
                .take(LISTED_SPELLINGS)
                .map(|name| named(name, None, &[*name]))
                .collect()
        } else {
            Vec::new()
        };
        Named {
            spellings,
            ..named(&payee.label, payee.key.as_deref(), &names)
        }
    }

    fn find_tags(&self, text: &str) -> Vec<Named> {
        let (name_text, value_text) = split_tag(text);
        let found = |tag: &Tag, value: Option<&(String, usize)>| Named {
            kind: Kind::Tag,
            label: value.map_or_else(
                || tag.name.clone(),
                |(value, _)| format!("{}: {value}", tag.name),
            ),
            count: Some(value.map_or(tag.transactions, |(_, uses)| *uses)),
            term: Term::new(
                "tag",
                self.tag_pattern(tag, value.map(|(value, _)| value.as_str())),
            ),
            spellings: Vec::new(),
        };
        let mut ranked = Vec::new();
        for tag in &self.tags {
            let name = tag.name.to_lowercase();
            let values = tag.values.iter().take(TAG_VALUES);
            if let Some(value_text) = value_text {
                if name.contains(name_text) {
                    let values = values.filter_map(|value| {
                        Some((
                            rank(&value.0.to_lowercase(), value_text)?,
                            (tag, Some(value)),
                        ))
                    });
                    ranked.extend(values);
                }
            } else if let Some(rank) = rank(&name, text) {
                ranked.push((rank, (tag, None)));
                // A tag with a value of its own on every entry names nothing.
                if tag.values.len() * 2 <= tag.transactions {
                    ranked.extend(
                        values
                            .take(TAGS - 1)
                            .map(|value| (rank, (tag, Some(value)))),
                    );
                }
            } else {
                let values = values.filter_map(|value| {
                    Some((rank(&value.0.to_lowercase(), text)? + 1, (tag, Some(value))))
                });
                ranked.extend(values.take(TAGS));
            }
        }
        best(ranked, TAGS)
            .into_iter()
            .map(|(tag, value)| found(tag, value))
            .collect()
    }

    /// `found` as suggestions: the field with the words `from..=to` replaced.
    /// One that would leave the field as it is says nothing.
    fn written(
        &self,
        found: Vec<Named>,
        whole: &str,
        words: &[Typed],
        from: usize,
        to: usize,
        place: Place,
    ) -> Vec<Suggestion> {
        found
            .into_iter()
            .filter_map(|found| {
                let text = self.rewrite(&found.term, whole, words, from, to, place)?;
                let unchanged = format!("{}{}", text.before.trim_end(), text.after);
                if unchanged.trim() == whole.trim() {
                    return None;
                }
                Some(Suggestion {
                    kind: found.kind,
                    label: found.label,
                    count: found.count,
                    text,
                    spellings: self.written(found.spellings, whole, words, from, to, place),
                })
            })
            .collect()
    }

    /// The field with `term` in place of the words `from..=to`: joined to a
    /// term it could only contradict, and with the words around it still
    /// meaning what they did.
    fn rewrite(
        &self,
        term: &Term,
        whole: &str,
        words: &[Typed],
        from: usize,
        to: usize,
        place: Place,
    ) -> Option<Rewrite> {
        let written = |words: &[Typed]| -> Vec<String> {
            words
                .iter()
                .map(|word| whole[word.start..word.end].to_string())
                .collect()
        };
        let (mut before, mut after) = (written(&words[..from]), written(&words[to + 1..]));
        if place == Place::Journal && !is_query(whole) {
            before = as_text(&before)?;
            after = as_text(&after)?;
        }
        if before.last().is_some_and(|word| is_or(word)) && before.len() > 1 {
            before.pop();
            let either = self.either(&[before.join(" "), term.write()?], place)?;
            return Some(Rewrite {
                before: format!("{either} "),
                after: after.join(" "),
            });
        }
        let mut others = [before.as_slice(), after.as_slice()].concat();
        let joined = others.iter().enumerate().find_map(|(at, word)| {
            let held = Term::read(&crate::query::tokens(word).pop()?);
            Some((at, held.either(term)?))
        });
        if let Some((at, joined)) = joined {
            others[at] = joined.write()?;
            let (before, after) = others.split_at(at + 1);
            return Some(Rewrite {
                before: format!("{} ", before.join(" ")),
                after: after.join(" "),
            });
        }
        before.push(term.write()?);
        Some(Rewrite {
            before: format!("{} ", before.join(" ")),
            after: after.join(" "),
        })
    }
}

/// One bar of a chart of money by payee, or by a tag's values
/// ([`crate::view::series::Bars`]).
#[derive(Debug, Clone, Copy)]
pub struct Bar<'a> {
    /// The tag; `None` for payees.
    pub tag: Option<&'a str>,
    /// Its name; `None` for the money with no payee, or without the tag.
    pub name: Option<&'a str>,
    /// Payees alike but for numbers and punctuation are one bar.
    pub similar: bool,
    /// The kind of account the chart is of; `None` for every kind.
    pub category: Option<RootCategory>,
}

impl Vocabulary {
    /// The journal's search `text`, narrowed to what `bar` is of: it finds
    /// every transaction the bar counts, so the bar is the same after it.
    #[must_use]
    pub fn narrowed(&self, text: &str, bar: Bar<'_>) -> String {
        let text = text.trim();
        let term = self.bar_term(bar);
        if typed_words(text)
            .iter()
            .any(|word| Term::read(&word.read) == term)
        {
            return text.to_string();
        }
        let held = if text.is_empty() || is_query(text) {
            Some(text.to_string())
        } else {
            as_text(&[text.to_string()]).map(|words| words.concat())
        };
        held.zip(term.write()).map_or_else(
            || text.to_string(),
            |(held, term)| format!("{held} {term}").trim_start().to_string(),
        )
    }

    /// The term that finds the entries of `bar`, whose name stands for every
    /// way it is spelled.
    fn bar_term(&self, bar: Bar<'_>) -> Term {
        let Some(tag) = bar.tag else {
            let Some(payee) = bar.name else {
                return Term::new("payee", "^$");
            };
            let key = |name: &str| {
                bar.similar
                    .then(|| similarity_key(name))
                    .flatten()
                    .unwrap_or_else(|| payee_key(name))
            };
            let wanted = key(payee);
            let mut spellings: Vec<&str> = self
                .payees
                .iter()
                .flat_map(|payee| &payee.spellings)
                .map(|(name, _)| name.as_str())
                .filter(|name| key(name) == wanted)
                .collect();
            if spellings.is_empty() {
                spellings.push(payee);
            }
            return Term::new("payee", self.payee_pattern(Some(&wanted), &spellings).0);
        };
        let unused = Tag {
            name: tag.to_string(),
            transactions: 0,
            values: Vec::new(),
        };
        let tag = self
            .tags
            .iter()
            .find(|held| held.name == tag)
            .unwrap_or(&unused);
        let Some(value) = bar.name else {
            // `not:tag:` alone finds no transaction that has the tag anywhere,
            // on another posting even, and this money is of single postings.
            // It goes inside another query's quotes, so it can have none.
            let named = self.tag_pattern(tag, None).replace('\'', ".");
            let without = Term::new("tag", named).write();
            let kind = bar.category.and_then(type_letter);
            let kind = kind.map_or(String::new(), |letter| format!("type:{letter} and "));
            return Term::new("any", format!("{kind}not {}", without.unwrap_or_default()));
        };
        let wanted = payee_key(value);
        let spellings: BTreeSet<String> = tag
            .values
            .iter()
            .filter(|(held, _)| payee_key(held) == wanted)
            .map(|(held, _)| held.to_lowercase())
            .collect();
        if spellings.len() < 2 {
            return Term::new("tag", self.tag_pattern(tag, Some(value)));
        }
        let listed: Vec<String> = spellings.iter().map(|value| strict(value)).collect();
        Term::new(
            "tag",
            format!("{}=^({})$", self.tag_pattern(tag, None), listed.join("|")),
        )
    }
}

/// The letter `type:` takes for a kind of account, its subtypes included.
fn type_letter(category: RootCategory) -> Option<char> {
    match category {
        RootCategory::Asset => Some('A'),
        RootCategory::Liability => Some('L'),
        RootCategory::Equity => Some('E'),
        RootCategory::Revenue => Some('R'),
        RootCategory::Expense => Some('X'),
        RootCategory::Other => None,
    }
}

/// `words`, the journal's plain search, as a query's words: one term that finds
/// them as they stand.
fn as_text(words: &[String]) -> Option<Vec<String>> {
    if words.is_empty() {
        return Some(Vec::new());
    }
    let term = Term::new("find", loose(&words.join(" "))).write()?;
    Some(vec![term])
}

// ---------------------------------------------------------------------------
// When nothing matches
// ---------------------------------------------------------------------------

impl Vocabulary {
    /// Filters that find something where `text` finds nothing or can't be read,
    /// the likeliest first. Every one is tried on `journal`, whose vocabulary
    /// this is.
    #[must_use]
    pub fn instead(&self, text: &str, place: Place, journal: &Journal, today: &str) -> Vec<Offer> {
        let mut offers: Vec<Offer> = Vec::new();
        let mut offer = |reason: Option<String>, label: String, new: Option<String>| {
            let Some(new) = new.filter(|new| new != text.trim()) else {
                return;
            };
            if offers.iter().any(|offer| offer.text == new) {
                return;
            }
            let read = match place {
                Place::Holdings => self.holdings_filter(&new, today),
                Place::Reports | Place::Journal => Filter::parse(&new, today),
            };
            let transactions = read
                .ok()
                .flatten()
                .map_or(0, |filter| filter.apply(journal).transactions());
            if transactions > 0 {
                offers.push(Offer {
                    reason,
                    label,
                    text: new,
                    transactions,
                });
            }
        };
        offer(
            None,
            "Match either".to_string(),
            self.match_either(text, place),
        );
        offer(None, "Close the quote".to_string(), close_quote(text));
        if place != Place::Journal {
            for (reason, label, new) in self.other_names(text, place) {
                offer(reason, label, Some(new));
            }
        }
        offers
    }

    /// An attempt at "or", written so that it means it.
    fn match_either(&self, text: &str, place: Place) -> Option<String> {
        let words: Vec<String> = crate::query::tokens(text);
        if let Some(rest) = text.trim().strip_prefix("expr:") {
            // Without quotes the expression ends at the first space.
            return (words.len() > 1 && !rest.starts_with(['\'', '"']))
                .then(|| any_of(&[rest.to_string()]))
                .flatten();
        }
        let marked = place != Place::Journal || is_query(text);
        let bare = words.iter().all(|word| {
            let term = Term::read(word);
            !term.negated && term.prefix.is_empty()
        });
        let mut parts: Vec<Vec<String>> = vec![Vec::new()];
        for word in &words {
            if is_or(word) {
                parts.push(Vec::new());
                continue;
            }
            let pieces: Vec<&str> = if bare {
                word.split('|').collect()
            } else {
                vec![word]
            };
            for (at, piece) in pieces.into_iter().enumerate() {
                if at > 0 {
                    parts.push(Vec::new());
                }
                if let Some(part) = parts.last_mut().filter(|_| !piece.is_empty()) {
                    part.push(if bare {
                        piece.to_string()
                    } else {
                        Term::read(piece).write()?
                    });
                }
            }
        }
        parts.retain(|part| !part.is_empty());
        if parts.len() > 1 {
            let parts: Vec<String> = parts.iter().map(|part| part.join(" ")).collect();
            return self.either(&parts, place);
        }
        if !marked {
            return None;
        }
        // Two payees at once: no transaction has both.
        let mut kept: Vec<Term> = Vec::new();
        for word in &words {
            let term = Term::read(word);
            match kept.iter_mut().find_map(|held| {
                let joined = held.either(&term)?;
                Some((held, joined))
            }) {
                Some((held, joined)) => *held = joined,
                None => kept.push(term),
            }
        }
        if kept.len() == words.len() {
            return None;
        }
        let written: Option<Vec<String>> = kept.iter().map(Term::write).collect();
        written.map(|words| words.join(" "))
    }

    /// A query that matches any of `parts`.
    fn either(&self, parts: &[String], place: Place) -> Option<String> {
        let read: Vec<Vec<Term>> = parts
            .iter()
            .map(|part| {
                let words = crate::query::tokens(part);
                let bare = words
                    .iter()
                    .map(|word| Term::read(word))
                    .all(|term| !term.negated && term.prefix.is_empty());
                if bare {
                    vec![self.meant(&words.join(" "), place)]
                } else {
                    words.iter().map(|word| Term::read(word)).collect()
                }
            })
            .collect();
        let single: Option<Vec<&Term>> = read
            .iter()
            .map(|terms| match terms.as_slice() {
                [only] => Some(only),
                _ => None,
            })
            .collect();
        if let Some(terms) = single
            && let Some((first, rest)) = terms.split_first()
        {
            // Accounts can also stand side by side, but one term reads better.
            let joined = rest.iter().try_fold((*first).clone(), |held, term| {
                held.either(term).or_else(|| {
                    (held.prefix == "acct"
                        && term.prefix == "acct"
                        && !held.negated
                        && !term.negated)
                        .then(|| Term::new("acct", term::alternatives(&held.value, &term.value)))
                })
            });
            if let Some(joined) = joined {
                return joined.write();
            }
        }
        let written: Option<Vec<String>> = read
            .iter()
            .map(|terms| {
                let words: Option<Vec<String>> = terms.iter().map(Term::write).collect();
                words.map(|words| match words.len() {
                    1 => words.concat(),
                    _ => format!("({})", words.join(" ")),
                })
            })
            .collect();
        any_of(&written?)
    }

    /// The term `phrase`, typed without a prefix, was most likely meant as.
    fn meant(&self, phrase: &str, place: Place) -> Term {
        let text = loose(phrase);
        if place == Place::Journal {
            return Term::new("find", text);
        }
        let lower = phrase.to_lowercase();
        if !self.accounts_in(&text).is_empty() {
            return Term::new("acct", text);
        }
        let is_a_payee = self
            .payees
            .iter()
            .flat_map(|payee| &payee.spellings)
            .any(|(name, _)| name.to_lowercase().contains(&lower));
        let holding = self.find_holdings(&lower).into_iter().next();
        if let Some(holding) = holding.filter(|_| place == Place::Holdings || !is_a_payee) {
            return holding.term;
        }
        if is_a_payee {
            return Term::new("payee", text);
        }
        self.find_tags(&lower)
            .into_iter()
            .next()
            .map_or_else(|| Term::new("find", text), |found| found.term)
    }

    /// For plain words that name no account, what else they are: why another is
    /// needed, what to offer, and the whole filter with it in their place. On
    /// Holdings, where they name stocks too, those are what they already are.
    fn other_names(&self, text: &str, place: Place) -> Vec<(Option<String>, String, String)> {
        let words = typed_words(text);
        let Some(from) = words.iter().position(|word| !word.marked) else {
            return Vec::new();
        };
        let run: Vec<&str> = words[from..]
            .iter()
            .take_while(|word| !word.marked)
            .map(|word| word.read.as_str())
            .collect();
        let to = from + run.len() - 1;
        let no_account = run.iter().all(|word| self.accounts_in(word).is_empty());
        let phrase = run.join(" ");
        let lower = phrase.to_lowercase();
        let holdings = self.find_holdings(&lower);
        if !no_account || (place == Place::Holdings && !holdings.is_empty()) {
            return Vec::new();
        }
        let mut found = self.find_payees(&lower);
        found.truncate(2);
        found.extend(self.find_tags(&lower).into_iter().take(1));
        found.extend(holdings.into_iter().take(1));
        found.extend(
            self.find(&Term::new("", phrase.clone()), place)
                .into_iter()
                .filter(|found| found.kind == Kind::Text),
        );
        let reason = match place {
            Place::Holdings => format!("No account or stock is named “{phrase}”."),
            _ => format!("No account is named “{phrase}”."),
        };
        found
            .into_iter()
            .filter_map(|found| {
                let new = self.rewrite(&found.term, text, &words, from, to, place)?;
                let label = match found.kind {
                    Kind::Payee => format!("Show the payee {} instead", found.label),
                    Kind::Tag => format!("Show the tag {} instead", found.label),
                    Kind::Holding => format!("Show {} instead", found.label),
                    _ => format!("Look for “{}” anywhere", found.label),
                };
                let whole = format!("{}{}", new.before, new.after);
                Some((Some(reason.clone()), label, whole.trim().to_string()))
            })
            .collect()
    }
}

/// `text` with the quote it leaves open closed.
fn close_quote(text: &str) -> Option<String> {
    let text = text.trim();
    let open = words(text).0.into_iter().find(|word| word.unclosed)?;
    let quote = open.written.chars().find(|c| matches!(c, '\'' | '"'))?;
    Some(format!("{text}{quote}"))
}

// ---------------------------------------------------------------------------
// Syntax help
// ---------------------------------------------------------------------------

impl Vocabulary {
    /// One filter of each kind worth knowing, over names these books have.
    #[must_use]
    pub fn examples(&self) -> Vec<Example> {
        let example = |term: Term, means: String| {
            Some(Example {
                text: term.write()?,
                means,
            })
        };
        // An account most entries touch, such as a bank's, tells little.
        let account = self
            .accounts
            .iter()
            .filter(|account| account.flow && account.name.contains(':'))
            .max_by_key(|account| account.transactions)
            .or_else(|| {
                self.accounts
                    .iter()
                    .max_by_key(|account| account.transactions)
            });
        let account_term =
            account.map(|account| Term::new("acct", self.account_pattern(&account.name)));
        let payee = |at: usize| self.payees.get(at).map(|payee| (self.payee(payee), payee));
        let tag = self
            .tags
            .iter()
            .find_map(|tag| Some((tag, tag.values.first()?)));
        let mut out = Vec::new();
        if let (Some(term), Some(account)) = (&account_term, account) {
            out.extend(example(
                term.clone(),
                format!("The account {}", account.name),
            ));
        }
        if let Some((found, payee)) = payee(0) {
            out.extend(example(found.term, format!("One payee: {}", payee.label)));
        }
        if let (Some((first, one)), Some((second, two))) = (payee(0), payee(1)) {
            out.extend(
                first.term.either(&second.term).and_then(|term| {
                    example(term, format!("Either {} or {}", one.label, two.label))
                }),
            );
        }
        if let Some((tag, (value, _))) = tag {
            out.extend(example(
                Term::new("tag", self.tag_pattern(tag, Some(value))),
                format!("Everything tagged {}: {value}", tag.name),
            ));
        }
        if let (Some(term), Some(account)) = (account_term, account) {
            out.extend(example(
                Term {
                    negated: true,
                    ..term
                },
                format!("Everything but {}", account.name),
            ));
        }
        if let Some(word) = self
            .payees
            .first()
            .and_then(|payee| similarity_key(&payee.label))
            .and_then(|key| {
                key.split(' ')
                    .max_by_key(|word| word.len())
                    .map(str::to_string)
            })
        {
            out.extend(example(
                Term::new("find", loose(&word)),
                format!("“{word}” anywhere in an entry"),
            ));
        }
        out.extend(example(
            Term::new("amt", ">100"),
            "Amounts over 100, in or out".to_string(),
        ));
        out
    }
}
