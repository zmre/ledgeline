//! hledger's query language, as an `= QUERY` auto-posting rule reads it: does
//! this query match this POSTING (of this transaction)?
//!
//! # What hledger 1.52 does, and therefore what this does
//!
//! Each fact below was checked by driving `hledger print --auto` over a
//! scratch journal, one query at a time:
//!
//! - A bare word is `acct:` — a **case-insensitive, infix** regular
//!   expression on the account name. `Food` matches `expenses:food` and
//!   `(budget:food)`; `^exp.*d$` matches `expenses:food`.
//! - `desc:`, `payee:` (the description before `|`), `note:` (after it, or the
//!   whole description), `code:` — the same kind of match on the transaction.
//! - `tag:NAME[=VALUE]` — both halves infix regexes, over the posting's own
//!   tags, its transaction's, and any the caller passes as inherited (account
//!   and commodity tags). Hidden tags count: `tag:_generated-transaction` is
//!   how a rule limits itself to forecast transactions.
//! - `amt:N`, `amt:<N`, `amt:<=N`, `amt:>N`, `amt:>=N` — a signed comparison
//!   when `N` is written with a sign (or is zero), otherwise a comparison of
//!   MAGNITUDES. A posting holding more than one commodity matches when any
//!   one of its amounts does (not "always", as hledger's manual says); an
//!   amountless posting compares as zero.
//! - `amt:>$50`, `amt:<200 EUR`, `amt:-$10`, `amt:>="A B" 7` — the same, over
//!   only the amounts in that commodity (case-sensitive); an amountless
//!   posting has none, so never matches. Reports then show only that
//!   commodity's amounts, as for `cur:` ([`Query::admits_commodity`]); a
//!   negated one narrows nothing. Checked with hledger 2.0.99 `reg`/`bal`.
//! - `cur:` — a regex that must match the WHOLE commodity symbol.
//! - `status:` / `status:!` / `status:*`, `depth:N`, `date:PERIOD`.
//! - `date2:PERIOD` — the secondary date (the posting's, else the
//!   transaction's), falling back to the primary date where there is none.
//! - `type:CODES` — one or more of hledger's account type letters
//!   `ALERXCVGUM`, case-insensitive (`type:RX`, `type:ALE`, `type:C`). An
//!   account's type is the `type:` tag declared on it or its nearest
//!   ancestor (passed in the inherited tags), else the one its name implies.
//!   `A`, `E` and `R` also match their subtypes: `C` (cash) under `A`, `V`
//!   (conversion), `U` (unrealised gain) and `M` (imbalance) under `E`, `G`
//!   (gain) under `R`. Checked with hledger 2.0.99 `bal type:…`.
//! - `real:` and `real:1` select real postings; any other value (`real:0`,
//!   but also `real:yes`, `real:true`) selects virtual ones.
//! - `not:` negates any term.
//! - Several terms: the positive `desc:` terms are ORed, the positive account
//!   terms are ORed, the positive `status:` terms are ORed, and those groups
//!   and every other term (each `not:` included) are ANDed.
//!
//! # What is refused, and how
//!
//! `expr:`/`any:`/`all:` boolean queries, `change:`/`balance:`/`find:`,
//! hledger's `inacct:`/`inacctonly:` register options,
//! relative dates (they need a "today") and a regex the `regex` crate cannot
//! compile are not guessed at. The query
//! is [`Query::unsupported`] and says why; a rule holding one is kept, shown
//! and never fires — the same "still parsed, still carried, locked" contract
//! period expressions have. A query this module misread would
//! silently move money, which is worse than a rule that visibly does nothing.

use crate::decimal::Dec;
use crate::lots::config::AcctType;
use crate::model::{Journal, Posting, PostingType, Status, Transaction};
use regex::{Regex, RegexBuilder};
use std::cmp::Ordering;

/// The largest compiled program one query term may build. A query is typed
/// into a journal file; a pattern that wants more than this is not one.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// A parsed hledger query.
///
/// Equality is equality of the text it was parsed from: two queries written
/// the same way ARE the same query, and a compiled regex has no equality of
/// its own.
#[derive(Debug, Clone)]
pub struct Query {
    raw: String,
    compiled: Result<Compiled, String>,
}

impl PartialEq for Query {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for Query {}

#[derive(Debug, Clone)]
struct Compiled {
    /// Positive `desc:` terms, ORed.
    descriptions: Vec<Regex>,
    /// Positive account terms (bare words and `acct:`), ORed.
    accounts: Vec<Regex>,
    /// Positive `status:` terms, ORed.
    statuses: Vec<Status>,
    /// Every other term, each negated or not, ANDed.
    others: Vec<(bool, Term)>,
}

#[derive(Debug, Clone)]
enum Term {
    Acct(Regex),
    Desc(Regex),
    Payee(Regex),
    Note(Regex),
    Code(Regex),
    Tag(Regex, Option<Regex>),
    Amt(AmountTest),
    Cur(Regex),
    Status(Status),
    Real(bool),
    Depth(usize),
    Date(Option<String>, Option<String>),
    Date2(Option<String>, Option<String>),
    Type(TypeMask),
}

/// An `amt:` comparison.
#[derive(Debug, Clone)]
struct AmountTest {
    /// The orderings of `quantity.cmp(n)` that pass (`<=` is two).
    accept: (Ordering, Option<Ordering>),
    /// Signed, or by magnitude.
    signed: bool,
    n: Dec,
    /// Only amounts in this commodity are compared (`amt:>$50`).
    commodity: Option<String>,
}

impl AmountTest {
    fn accepts(&self, quantity: Dec) -> bool {
        let compared = if self.signed {
            Ok(quantity)
        } else {
            quantity.abs()
        };
        compared.is_ok_and(|q| {
            let ordering = q.cmp(&self.n);
            ordering == self.accept.0 || Some(ordering) == self.accept.1
        })
    }
}

/// A set of hledger account type letters, as `type:` reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TypeMask(u16);

impl TypeMask {
    const LETTERS: &'static str = "alerxcvgum";

    fn parse(value: &str) -> Option<Self> {
        if value.is_empty() {
            return None;
        }
        value.chars().try_fold(Self(0), |mask, c| {
            let at = Self::LETTERS.find(c.to_ascii_lowercase())?;
            Some(Self(mask.0 | 1 << at))
        })
    }

    fn has(self, letter: char) -> bool {
        Self::LETTERS
            .find(letter)
            .is_some_and(|at| self.0 & (1 << at) != 0)
    }

    /// Whether an account of type `ty` matches, subtypes folded into their
    /// parents.
    fn admits(self, ty: AcctType) -> bool {
        match ty {
            AcctType::Asset => self.has('a'),
            AcctType::Cash => self.has('a') || self.has('c'),
            AcctType::Liability => self.has('l'),
            AcctType::Equity => self.has('e'),
            AcctType::Conversion => self.has('e') || self.has('v'),
            AcctType::UnrealisedGain => self.has('e') || self.has('u'),
            AcctType::Imbalance => self.has('e') || self.has('m'),
            AcctType::Revenue => self.has('r'),
            AcctType::Gain => self.has('r') || self.has('g'),
            AcctType::Expense => self.has('x'),
        }
    }
}

impl Query {
    /// Parse `raw`. Infallible: a query this module cannot read is
    /// [`unsupported`](Self::unsupported), with the reason.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let raw = raw.trim().to_string();
        let compiled = tokens(&raw).and_then(|tokens| compile(&tokens));
        Self { raw, compiled }
    }

    /// A query from terms already split, as a command line's arguments are:
    /// each term is one word however many spaces it holds, and quotes in it
    /// are literal. Infallible, as [`Query::parse`].
    #[must_use]
    pub fn from_terms<S: AsRef<str>>(terms: &[S]) -> Self {
        let terms: Vec<String> = terms.iter().map(|t| t.as_ref().to_string()).collect();
        let raw = terms
            .iter()
            .map(|t| {
                if t.is_empty() || t.contains(char::is_whitespace) {
                    format!("'{t}'")
                } else {
                    t.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let compiled = compile(&terms);
        Self { raw, compiled }
    }

    /// The query as written.
    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// Why this query cannot be evaluated, or `None` when it can.
    #[must_use]
    pub fn unsupported(&self) -> Option<&str> {
        self.compiled.as_ref().err().map(String::as_str)
    }

    /// Whether `commodity` passes this query's `cur:` terms (each ANDed,
    /// `not:cur:` negated) and its `amt:` terms that name a commodity
    /// (`amt:>$50` admits only `$`; negated, it narrows nothing), ignoring
    /// every other term. A query with neither, or one that can't be
    /// evaluated, passes everything: it is for reports that filter amounts by
    /// commodity after they are computed, as hledger shows only the matching
    /// commodity's amounts for both.
    #[must_use]
    pub fn admits_commodity(&self, commodity: &str) -> bool {
        let Ok(compiled) = &self.compiled else {
            return true;
        };
        compiled.others.iter().all(|(negated, term)| match term {
            Term::Cur(pattern) => pattern.is_match(commodity) != *negated,
            Term::Amt(AmountTest {
                commodity: Some(symbol),
                ..
            }) => *negated || symbol == commodity,
            _ => true,
        })
    }

    /// Whether every term of this query is a `cur:` term (or it is empty).
    #[must_use]
    pub fn only_commodities(&self) -> bool {
        self.compiled.as_ref().is_ok_and(|c| {
            c.descriptions.is_empty()
                && c.accounts.is_empty()
                && c.statuses.is_empty()
                && c.others
                    .iter()
                    .all(|(_, term)| matches!(term, Term::Cur(_)))
        })
    }

    /// Every posting written in `journal`'s files that this query matches,
    /// with its transaction, in file order. A `tag:` term also sees the tags
    /// each posting inherits from its account's declaration and its
    /// ancestors' (as [`crate::auto::apply_journal`] matches them). Postings
    /// an auto rule generated are left out, as `hledger` without `--auto`
    /// leaves them out.
    #[must_use]
    pub fn matching_postings<'j>(
        &self,
        journal: &'j Journal,
    ) -> Vec<(&'j Transaction, &'j Posting)> {
        let account_tags = crate::wire::account_tag_map(&journal.accounts);
        journal
            .transactions
            .iter()
            .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
            .filter(|(txn, posting)| {
                posting.generated.is_none()
                    && self.matches(
                        txn,
                        posting,
                        &crate::wire::inherited_account_tags(&posting.account, &account_tags),
                    )
            })
            .collect()
    }

    /// Whether this query matches `posting` of `txn`. `inherited` is the tags
    /// the posting inherits beyond its own and its transaction's (its
    /// account's and commodity's); a `type:` term finds the account's
    /// declared type there, so leaving them out reads every account's type
    /// from its name alone. An unsupported query matches nothing.
    #[must_use]
    pub fn matches(
        &self,
        txn: &Transaction,
        posting: &Posting,
        inherited: &[(String, String)],
    ) -> bool {
        self.matches_as(txn, posting, inherited, &[&posting.account.0], &|name| {
            account_type(name, inherited)
        })
    }

    /// [`Self::matches`] for a posting that goes by several account names,
    /// with each account's type from `type_of`: account terms (bare words,
    /// `acct:`) and `type:` terms match when any of `accounts` does. Every
    /// other term reads `posting` and `inherited` as `matches` does. This is
    /// how hledger 2.0.99 matches a posting under `--pivot` (its pivoted
    /// name, or its own account), checked 2026-12-19.
    #[must_use]
    pub(crate) fn matches_as(
        &self,
        txn: &Transaction,
        posting: &Posting,
        inherited: &[(String, String)],
        accounts: &[&str],
        type_of: &dyn Fn(&str) -> Option<AcctType>,
    ) -> bool {
        let Ok(compiled) = &self.compiled else {
            return false;
        };
        let any = |patterns: &[Regex], text: &str| {
            patterns.is_empty() || patterns.iter().any(|p| p.is_match(text))
        };
        any(&compiled.descriptions, &txn.description)
            && (compiled.accounts.is_empty()
                || accounts
                    .iter()
                    .any(|name| compiled.accounts.iter().any(|p| p.is_match(name))))
            && (compiled.statuses.is_empty()
                || compiled.statuses.contains(&effective_status(txn, posting)))
            && compiled.others.iter().all(|(negated, term)| {
                term_matches(term, txn, posting, inherited, accounts, type_of) != *negated
            })
    }

    /// Whether the query's positive `status:` and `real:` terms keep
    /// `posting` of `txn`, every other term (negated ones included) set
    /// aside: how hledger's `aregister` narrows the account's postings
    /// before picking the transactions that have one. An unsupported query
    /// keeps nothing.
    #[must_use]
    pub(crate) fn status_and_real_keep(&self, txn: &Transaction, posting: &Posting) -> bool {
        let Ok(compiled) = &self.compiled else {
            return false;
        };
        (compiled.statuses.is_empty()
            || compiled.statuses.contains(&effective_status(txn, posting)))
            && compiled.others.iter().all(|(negated, term)| match term {
                Term::Real(real) if !negated => (posting.ptype == PostingType::Regular) == *real,
                _ => true,
            })
    }

    /// Whether `amount` is one a report keeps of a matched posting
    /// (hledger's `filterJournalAmounts`): it passes every positive `cur:`
    /// and `amt:` term. Negated ones keep everything here (they only
    /// select postings), as does every other term. Checked on hledger
    /// 2.0.99 `bal`, 2026-12-19: `cur:EUR` shows only the EUR part of a
    /// posting holding EUR and $, `not:cur:EUR` leaves that posting out.
    #[must_use]
    pub fn keeps_amount(&self, amount: &crate::model::Amount) -> bool {
        let Ok(compiled) = &self.compiled else {
            return true;
        };
        compiled.others.iter().all(|(negated, term)| match term {
            _ if *negated => true,
            Term::Cur(pattern) => pattern.is_match(&amount.commodity.0),
            Term::Amt(test) => {
                test.commodity
                    .as_ref()
                    .is_none_or(|symbol| *symbol == amount.commodity.0)
                    && test.accepts(amount.quantity)
            }
            _ => true,
        })
    }

    /// Whether [`Self::keeps_amount`] can leave any amount out: the query
    /// has a positive `cur:` or `amt:` term. hledger then also drops a
    /// posting left with no amounts (an amountless one included).
    #[must_use]
    pub fn filters_amounts(&self) -> bool {
        self.compiled.as_ref().is_ok_and(|compiled| {
            compiled
                .others
                .iter()
                .any(|(negated, term)| !negated && matches!(term, Term::Cur(_) | Term::Amt(_)))
        })
    }

    /// The terms of this query that select `balance --budget`'s goal
    /// postings (hledger's `budgetGoalQuery`): account, `type:`, `cur:`,
    /// `depth:`, `date:` and `date2:` terms, negated or not. The others
    /// (`desc:`, `payee:`, `note:`, `code:`, `tag:`, `status:`, `real:`,
    /// `amt:`) describe actual transactions, which goal transactions are not.
    /// Checked on hledger 2.0.99, 2026-12-20. Its text is this query's.
    #[must_use]
    pub(crate) fn goal_terms(&self) -> Self {
        let compiled = self.compiled.clone().map(|compiled| Compiled {
            descriptions: Vec::new(),
            accounts: compiled.accounts,
            statuses: Vec::new(),
            others: compiled
                .others
                .into_iter()
                .filter(|(_, term)| {
                    matches!(
                        term,
                        Term::Acct(_)
                            | Term::Type(_)
                            | Term::Cur(_)
                            | Term::Depth(_)
                            | Term::Date(..)
                            | Term::Date2(..)
                    )
                })
                .collect(),
        });
        Self {
            raw: self.raw.clone(),
            compiled,
        }
    }

    /// Whether the account `name` (whose declaration and ancestors' carry
    /// `tags`, most specific first; whose type is `ty`) passes this query's
    /// account, `type:` and `tag:` terms, negated ones included; every other
    /// term is ignored. hledger's `--declared` lists the declared accounts
    /// this accepts (`matchesAccountExtra`). An unsupported query matches
    /// nothing.
    #[must_use]
    pub(crate) fn matches_account(
        &self,
        name: &str,
        tags: &[(String, String)],
        ty: Option<AcctType>,
    ) -> bool {
        let Ok(compiled) = &self.compiled else {
            return false;
        };
        (compiled.accounts.is_empty() || compiled.accounts.iter().any(|p| p.is_match(name)))
            && compiled.others.iter().all(|(negated, term)| {
                let matched = match term {
                    Term::Acct(pattern) => pattern.is_match(name),
                    Term::Type(mask) => ty.is_some_and(|ty| mask.admits(ty)),
                    Term::Tag(tag_name, value) => tags.iter().any(|(tag, tag_value)| {
                        tag_name.is_match(tag)
                            && value.as_ref().is_none_or(|v| v.is_match(tag_value))
                    }),
                    _ => return true,
                };
                matched != *negated
            })
    }
}

impl Query {
    /// Whether this query matches `txn` as a whole, as hledger's `print`
    /// selects transactions. Verified on hledger 2.0.99, 2026-12-19:
    ///
    /// - Account, `amt:`, `cur:` and `type:` terms match when ANY posting
    ///   does, so `not:assets` keeps only transactions with no posting in
    ///   `assets` (not the other postings of the rest).
    /// - `tag:` sees the transaction's tags and every posting's (with the
    ///   tags each inherits, from `inherited`).
    /// - `status:` (and `-C`/`-P`/`-U`) is the transaction's own mark;
    ///   postings' marks don't count.
    /// - `real:` (and `-R`) asks whether the transaction has a real posting:
    ///   `real:0` keeps only all-virtual transactions.
    /// - `date:` and `date2:` are the transaction's dates (not a posting's
    ///   `date:` tag); `depth:` matches everything.
    /// - `type:` reads each account's type from `type_of`.
    ///
    /// An unsupported query matches nothing.
    #[must_use]
    pub(crate) fn matches_transaction(
        &self,
        txn: &Transaction,
        inherited: &dyn Fn(&Posting) -> Vec<(String, String)>,
        type_of: &dyn Fn(&str) -> Option<AcctType>,
    ) -> bool {
        let Ok(compiled) = &self.compiled else {
            return false;
        };
        let any_posting = |test: &dyn Fn(&Posting) -> bool| txn.postings.iter().any(test);
        (compiled.descriptions.is_empty()
            || compiled
                .descriptions
                .iter()
                .any(|p| p.is_match(&txn.description)))
            && (compiled.accounts.is_empty()
                || any_posting(&|posting| {
                    compiled
                        .accounts
                        .iter()
                        .any(|p| p.is_match(&posting.account.0))
                }))
            && (compiled.statuses.is_empty() || compiled.statuses.contains(&txn.status))
            && compiled.others.iter().all(|(negated, term)| {
                let matched = match term {
                    Term::Desc(pattern) => pattern.is_match(&txn.description),
                    Term::Payee(pattern) => pattern.is_match(payee(&txn.description)),
                    Term::Note(pattern) => pattern.is_match(note(&txn.description)),
                    Term::Code(pattern) => pattern.is_match(&txn.code),
                    Term::Status(status) => txn.status == *status,
                    Term::Real(real) => {
                        any_posting(&|posting| posting.ptype == PostingType::Regular) == *real
                    }
                    Term::Depth(_) => true,
                    Term::Date(start, end) => {
                        in_bounds(&txn.date, start.as_deref(), end.as_deref())
                    }
                    Term::Date2(start, end) => in_bounds(
                        txn.date2.as_deref().unwrap_or(&txn.date),
                        start.as_deref(),
                        end.as_deref(),
                    ),
                    Term::Tag(name, value) => {
                        let hit = |(tag, tag_value): &(String, String)| {
                            name.is_match(tag)
                                && value.as_ref().is_none_or(|v| v.is_match(tag_value))
                        };
                        txn.tags.iter().any(hit)
                            || any_posting(&|posting| {
                                posting.tags.iter().any(hit) || inherited(posting).iter().any(hit)
                            })
                    }
                    Term::Acct(_) | Term::Amt(_) | Term::Cur(_) | Term::Type(_) => {
                        any_posting(&|posting| {
                            let tags = inherited(posting);
                            term_matches(term, txn, posting, &tags, &[&posting.account.0], type_of)
                        })
                    }
                };
                matched != *negated
            })
    }
}

impl Query {
    /// Whether `amount` passes this query's `cur:` and `amt:` terms (each
    /// ANDed, `not:` negated; every other term is ignored): which of a
    /// matched posting's amounts an auto posting's `*N` multiplies. An
    /// `amt:` term naming a commodity admits only that commodity's amounts.
    /// An unsupported query admits nothing.
    #[must_use]
    pub fn matches_amount(&self, amount: &crate::model::Amount) -> bool {
        let Ok(compiled) = &self.compiled else {
            return false;
        };
        compiled.others.iter().all(|(negated, term)| match term {
            Term::Cur(pattern) => pattern.is_match(&amount.commodity.0) != *negated,
            Term::Amt(test) => {
                let admitted = test
                    .commodity
                    .as_ref()
                    .is_none_or(|symbol| *symbol == amount.commodity.0)
                    && test.accepts(amount.quantity);
                admitted != *negated
            }
            _ => true,
        })
    }
}

/// A posting's status, or its transaction's when it has none of its own.
fn effective_status(txn: &Transaction, posting: &Posting) -> Status {
    if posting.status == Status::Unmarked {
        txn.status
    } else {
        posting.status
    }
}

/// Whether `term` matches `posting` of `txn`; account and `type:` terms try
/// each of `accounts` (see [`Query::matches_as`]).
fn term_matches(
    term: &Term,
    txn: &Transaction,
    posting: &Posting,
    inherited: &[(String, String)],
    accounts: &[&str],
    type_of: &dyn Fn(&str) -> Option<AcctType>,
) -> bool {
    match term {
        Term::Acct(pattern) => accounts.iter().any(|name| pattern.is_match(name)),
        Term::Desc(pattern) => pattern.is_match(&txn.description),
        Term::Payee(pattern) => pattern.is_match(payee(&txn.description)),
        Term::Note(pattern) => pattern.is_match(note(&txn.description)),
        Term::Code(pattern) => pattern.is_match(&txn.code),
        Term::Tag(name, value) => {
            posting
                .tags
                .iter()
                .chain(&txn.tags)
                .chain(inherited)
                .any(|(tag, tag_value)| {
                    name.is_match(tag) && value.as_ref().is_none_or(|v| v.is_match(tag_value))
                })
        }
        Term::Amt(test) => amount_matches(posting, test),
        Term::Cur(pattern) => posting
            .amounts
            .iter()
            .any(|amount| pattern.is_match(&amount.commodity.0)),
        Term::Status(status) => effective_status(txn, posting) == *status,
        Term::Real(real) => (posting.ptype == PostingType::Regular) == *real,
        Term::Depth(depth) => posting.account.0.split(':').count() <= *depth,
        Term::Date(start, end) => {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            in_bounds(date, start.as_deref(), end.as_deref())
        }
        Term::Date2(start, end) => {
            let date = posting
                .date2
                .as_deref()
                .or(txn.date2.as_deref())
                .or(posting.date.as_deref())
                .unwrap_or(&txn.date);
            in_bounds(date, start.as_deref(), end.as_deref())
        }
        Term::Type(mask) => accounts
            .iter()
            .any(|name| type_of(name).is_some_and(|ty| mask.admits(ty))),
    }
}

fn in_bounds(date: &str, start: Option<&str>, end: Option<&str>) -> bool {
    start.is_none_or(|s| date >= s) && end.is_none_or(|e| date < e)
}

/// An account's type as [`Query::matches`] reads it: the account rule
/// ([`crate::reports::account_types::resolve_account_type`]) over the tags it
/// inherits, which hold its own declaration's tags first and then its
/// ancestors', nearest first. So the first readable `type:` among them is the
/// nearest declared one, and with none the name decides.
fn account_type(account: &str, inherited: &[(String, String)]) -> Option<AcctType> {
    inherited
        .iter()
        .filter(|(name, _)| name == "type")
        .find_map(|(_, value)| AcctType::parse(value))
        .or_else(|| crate::lots::config::infer_type(account))
}

/// `amt:` — each of the posting's amounts compared against `n`, signed or by
/// magnitude; the term matches when ANY of them is accepted. An amountless
/// posting compares as zero. (hledger's manual says a multi-commodity
/// posting always matches; hledger 1.52 does this instead.) With a
/// commodity, only that commodity's amounts are compared, and an amountless
/// posting has none.
fn amount_matches(posting: &Posting, test: &AmountTest) -> bool {
    let amountless = (posting.amounts.is_empty() && test.commodity.is_none()).then(Dec::zero);
    let mut quantities = posting
        .amounts
        .iter()
        .filter(|amount| {
            test.commodity
                .as_ref()
                .is_none_or(|symbol| *symbol == amount.commodity.0)
        })
        .map(|amount| amount.quantity)
        .chain(amountless);
    quantities.any(|quantity| test.accepts(quantity))
}

/// The description before `|`, trimmed; the whole description when there is
/// no `|`.
fn payee(description: &str) -> &str {
    description
        .split_once('|')
        .map_or(description, |(payee, _)| payee.trim())
}

/// The description after `|`, trimmed; the whole description when there is
/// no `|`.
fn note(description: &str) -> &str {
    description
        .split_once('|')
        .map_or(description, |(_, note)| note.trim())
}

fn compile(tokens: &[String]) -> Result<Compiled, String> {
    let mut compiled = Compiled {
        descriptions: Vec::new(),
        accounts: Vec::new(),
        statuses: Vec::new(),
        others: Vec::new(),
    };
    for (at, token) in tokens.iter().enumerate() {
        let (negated, term) = term(token).map_err(|why| with_quote_hint(why, &tokens[at..]))?;
        match (negated, term) {
            (false, Term::Desc(pattern)) => compiled.descriptions.push(pattern),
            (false, Term::Acct(pattern)) => compiled.accounts.push(pattern),
            (false, Term::Status(status)) => compiled.statuses.push(status),
            other => compiled.others.push(other),
        }
    }
    Ok(compiled)
}

/// Split a query into terms on whitespace, honouring single and double
/// quotes anywhere in a term (`'desc:team lunch'`, `desc:"team lunch"`). The
/// quotes themselves are dropped.
pub(crate) fn tokens(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => {
                current.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("a quote in the query is never closed".to_string());
    }
    if started {
        out.push(current);
    }
    Ok(out)
}

/// How many following terms [`with_quote_hint`] tries joining back on.
const QUOTE_HINT_REACH: usize = 16;

/// `why`, plus the quoted spelling of the term when `failed[0]` only failed
/// because whitespace split it: `acct:^(1200 Accounts Receivable|4000 Sales)`
/// reads as four terms, the first an unclosed group, exactly as in hledger
/// (which refuses the whole file over it). Joining `failed[0]` back to the
/// shortest run of following terms that reads gives the pattern meant.
fn with_quote_hint(why: String, failed: &[String]) -> String {
    let joined = (2..=failed.len().min(QUOTE_HINT_REACH))
        .map(|count| failed[..count].join(" "))
        .find(|joined| term(joined).is_ok());
    match joined {
        Some(joined) => format!(
            "{why} (a pattern with spaces in it needs quotes: `{}`)",
            quoted(&joined)
        ),
        None => why,
    }
}

/// `term` as written in a query, its value quoted: `acct:"a b"`,
/// `not:desc:"a b"`, or the whole term for a bare account pattern.
fn quoted(term: &str) -> String {
    let quote = if term.contains('"') { '\'' } else { '"' };
    let mut rest = term;
    let mut nots = String::new();
    while let Some(after) = rest.strip_prefix("not:") {
        nots.push_str("not:");
        rest = after;
    }
    match rest.split_once(':') {
        Some((prefix, value))
            if ["acct", "desc", "payee", "note", "code", "cur", "tag"].contains(&prefix) =>
        {
            format!("{nots}{prefix}:{quote}{value}{quote}")
        }
        _ => format!("{nots}{quote}{rest}{quote}"),
    }
}

/// One term, with its `not:` prefixes resolved.
fn term(token: &str) -> Result<(bool, Term), String> {
    let mut negated = false;
    let mut rest = token;
    while let Some(after) = rest.strip_prefix("not:") {
        negated = !negated;
        rest = after;
    }
    if rest.starts_with("::") {
        // hledger 2's short form of `find:`, not an account name.
        return Err("`::` (find:) queries are not supported yet".to_string());
    }
    let (prefix, value) = rest.split_once(':').unwrap_or(("", rest));
    let term = match prefix {
        "acct" => Term::Acct(pattern(value)?),
        "desc" => Term::Desc(pattern(value)?),
        "payee" => Term::Payee(pattern(value)?),
        "note" => Term::Note(pattern(value)?),
        "code" => Term::Code(pattern(value)?),
        "cur" => Term::Cur(pattern(&format!("^(?:{value})$"))?),
        "tag" => match value.split_once('=') {
            Some((name, tag_value)) => Term::Tag(pattern(name)?, Some(pattern(tag_value)?)),
            None => Term::Tag(pattern(value)?, None),
        },
        "amt" => amount_term(value)?,
        "status" => Term::Status(match value {
            "" => Status::Unmarked,
            "!" => Status::Pending,
            "*" => Status::Cleared,
            other => return Err(format!("`status:{other}` is not a status hledger knows")),
        }),
        // hledger's parseBool: only `1` or nothing is true; `yes`, `true`
        // and every other spelling mean virtual.
        "real" => Term::Real(matches!(value, "" | "1")),
        "depth" => Term::Depth(
            value
                .parse()
                .map_err(|_| format!("`depth:{value}` is not a depth this engine reads"))?,
        ),
        "date" => {
            let (start, end) = crate::parse::date_query_bounds(value)
                .ok_or_else(|| format!("`date:{value}` is not a period this engine reads"))?;
            Term::Date(start, end)
        }
        "date2" => {
            let (start, end) = crate::parse::date_query_bounds(value)
                .ok_or_else(|| format!("`date2:{value}` is not a period this engine reads"))?;
            Term::Date2(start, end)
        }
        "type" => Term::Type(TypeMask::parse(value).ok_or_else(|| {
            format!("`type:{value}` is not a set of account type letters (ALERXCVGUM)")
        })?),
        "expr" | "any" | "all" | "change" | "balance" | "find" => {
            return Err(format!("`{prefix}:` queries are not supported yet"));
        }
        // hledger reads these as options for its web and terminal UIs'
        // account register, not as filters: they match everything, and
        // negated, nothing. Not an account name either.
        "inacct" | "inacctonly" => {
            return Err(format!("`{prefix}:` is not supported yet"));
        }
        // Not a query prefix: an account name with colons in it, which is the
        // common case (`expenses:people-costs`).
        _ => Term::Acct(pattern(rest)?),
    };
    Ok((negated, term))
}

/// `amt:` — `[<|<=|>|>=|=]AMOUNT`, signed when the number is written with a
/// sign or is zero. AMOUNT is a number with an optional commodity symbol
/// before or after it, spaced or not, the sign on either side of a leading
/// symbol (`$50`, `-$50`, `$-50`, `50 EUR`, `EUR-4`, `"A B" 7`). The number
/// has a `.` decimal mark and no digit groups, as hledger requires.
fn amount_term(value: &str) -> Result<Term, String> {
    let (operator, amount) = ["<=", ">=", "<", ">", "="]
        .iter()
        .find_map(|op| value.strip_prefix(op).map(|rest| (*op, rest)))
        .unwrap_or(("=", value));
    let unreadable = || format!("`amt:{value}` is not an amount this engine reads");
    let (number, commodity) = split_amount(amount.trim()).ok_or_else(unreadable)?;
    let n = Dec::parse(&number, '.').map_err(|_| unreadable())?;
    let signed = number.starts_with(['+', '-']) || n == Dec::new(0, 0);
    let accept = match operator {
        "<" => (Ordering::Less, None),
        ">" => (Ordering::Greater, None),
        "<=" => (Ordering::Less, Some(Ordering::Equal)),
        ">=" => (Ordering::Greater, Some(Ordering::Equal)),
        _ => (Ordering::Equal, None),
    };
    Ok(Term::Amt(AmountTest {
        accept,
        signed,
        n,
        commodity,
    }))
}

/// Split an `amt:` amount into its signed number and its commodity symbol,
/// or `None` when it isn't one number with at most one symbol and one sign.
fn split_amount(text: &str) -> Option<(String, Option<String>)> {
    fn sign(text: &str) -> (Option<char>, &str) {
        match text.chars().next() {
            Some(c @ ('+' | '-')) => (Some(c), text[1..].trim_start()),
            _ => (None, text),
        }
    }
    fn symbol(text: &str) -> Option<(String, &str)> {
        if let Some(quoted) = text.strip_prefix('"') {
            let (inside, rest) = quoted.split_once('"')?;
            return (!inside.is_empty()).then(|| (inside.to_string(), rest.trim_start()));
        }
        let end = text
            .find(|c: char| {
                c.is_ascii_digit() || c.is_whitespace() || "-+.,;@*\"{}=()[]<>".contains(c)
            })
            .unwrap_or(text.len());
        (end > 0).then(|| (text[..end].to_string(), text[end..].trim_start()))
    }
    let (sign_before, rest) = sign(text);
    let (prefix, rest) = match symbol(rest) {
        Some((symbol, rest)) => (Some(symbol), rest),
        None => (None, rest),
    };
    let (sign_after, rest) = sign(rest);
    let sign = match (sign_before, sign_after) {
        (Some(_), Some(_)) => return None,
        (a, b) => a.or(b),
    };
    let digits = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    if digits == 0 {
        return None;
    }
    let (number, rest) = (&rest[..digits], rest[digits..].trim_start());
    let suffix = match (rest.is_empty(), &prefix) {
        (true, _) => None,
        (false, Some(_)) => return None,
        (false, None) => {
            let (symbol, rest) = symbol(rest)?;
            if !rest.is_empty() {
                return None;
            }
            Some(symbol)
        }
    };
    let number = sign.map_or_else(|| number.to_string(), |s| format!("{s}{number}"));
    Some((number, prefix.or(suffix)))
}

/// A case-insensitive infix regex, as every hledger query pattern is.
fn pattern(text: &str) -> Result<Regex, String> {
    RegexBuilder::new(text)
        .case_insensitive(true)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|_| format!("`{text}` is not a regular expression this engine reads"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_journal;

    #[test]
    fn commodity_filter_reads_only_cur_terms() {
        let dollars = Query::parse(r"cur:\$");
        assert!(dollars.only_commodities());
        assert!(dollars.admits_commodity("$"));
        assert!(!dollars.admits_commodity("EUR"));
        let not_eur = Query::parse("not:cur:EUR");
        assert!(not_eur.admits_commodity("$"));
        assert!(!not_eur.admits_commodity("EUR"));
        let mixed = Query::parse("expenses cur:EUR");
        assert!(!mixed.only_commodities());
        assert!(Query::parse("").admits_commodity("anything"));
        assert!(Query::parse("").only_commodities());
    }

    /// The two transactions every case below runs against, as the hledger
    /// check that established each expectation used them.
    const JOURNAL: &str = "\
2026-01-01 * (42) acme | team lunch  ; trip: paris
    expenses:food   $60
    assets:checking

2026-01-02 dinner
    expenses:rent   $40  ; trip: rome
    expenses:food   10 EUR
    (budget:food)   $-5
    assets:checking   $-40
    assets:checking   -10 EUR
";

    /// `date account` for every posting `query` matches, in journal order.
    fn matched(query: &str) -> Vec<String> {
        matched_in(JOURNAL, query)
    }

    /// [`matched`], over `text` instead of [`JOURNAL`].
    fn matched_in(text: &str, query: &str) -> Vec<String> {
        let journal = parse_journal(text, "q.journal").expect("parses");
        let query = Query::parse(query);
        assert_eq!(query.unsupported(), None, "{query:?}");
        journal
            .transactions
            .iter()
            .flat_map(|txn| {
                let query = &query;
                txn.postings
                    .iter()
                    .filter(move |posting| query.matches(txn, posting, &[]))
                    .map(move |posting| format!("{} {}", &txn.date[8..], posting.account.0))
            })
            .collect()
    }

    #[test]
    fn matching_postings_sees_account_tags_and_skips_generated_ones() {
        let journal = parse_journal(
            "account expenses:food  ; taxable:yes\n\
             = expenses:food\n    (budget:food)  *1\n\n\
             2026-01-02 lunch\n    expenses:food:lunch  $10\n    assets:cash\n\n\
             2026-01-03 fuel\n    expenses:car  $40\n    assets:cash\n",
            "q.journal",
        )
        .expect("parses");
        let applied = crate::auto::apply_journal(&journal);
        let accounts = |query: &str| -> Vec<String> {
            Query::parse(query)
                .matching_postings(&applied)
                .into_iter()
                .map(|(txn, posting)| format!("{} {}", &txn.date[8..], posting.account.0))
                .collect()
        };
        assert_eq!(accounts("tag:taxable"), ["02 expenses:food:lunch"]);
        assert_eq!(accounts("budget"), Vec::<String>::new());
        assert_eq!(accounts("cash"), ["02 assets:cash", "03 assets:cash"]);
    }

    /// Every expectation is `hledger print --auto`'s, one query at a time
    /// (2026-10-28).
    #[test]
    fn each_query_matches_the_postings_hledger_matches() {
        let cases: &[(&str, &[&str])] = &[
            (
                "expenses not:rent",
                &["01 expenses:food", "02 expenses:food"],
            ),
            (
                "acct:food acct:rent",
                &[
                    "01 expenses:food",
                    "02 expenses:rent",
                    "02 expenses:food",
                    "02 budget:food",
                ],
            ),
            ("desc:lunch acct:food", &["01 expenses:food"]),
            (
                "Food",
                &["01 expenses:food", "02 expenses:food", "02 budget:food"],
            ),
            ("^exp.*d$", &["01 expenses:food", "02 expenses:food"]),
            ("amt:>50", &["01 expenses:food", "01 assets:checking"]),
            ("amt:50", &[]),
            ("amt:<-39", &["01 assets:checking", "02 assets:checking"]),
            ("amt:<=-40", &["01 assets:checking", "02 assets:checking"]),
            (
                r"cur:\$",
                &[
                    "01 expenses:food",
                    "01 assets:checking",
                    "02 expenses:rent",
                    "02 budget:food",
                    "02 assets:checking",
                ],
            ),
            ("cur:EU", &[]),
            (
                "tag:trip",
                &["01 expenses:food", "01 assets:checking", "02 expenses:rent"],
            ),
            ("tag:trip=par", &["01 expenses:food", "01 assets:checking"]),
            ("not:tag:trip expenses", &["02 expenses:food"]),
            ("payee:acme", &["01 expenses:food", "01 assets:checking"]),
            ("note:lunch", &["01 expenses:food", "01 assets:checking"]),
            ("real:0", &["02 budget:food"]),
            (
                "real:",
                &[
                    "01 expenses:food",
                    "01 assets:checking",
                    "02 expenses:rent",
                    "02 expenses:food",
                    "02 assets:checking",
                    "02 assets:checking",
                ],
            ),
            ("not:real:1", &["02 budget:food"]),
            ("status:*", &["01 expenses:food", "01 assets:checking"]),
            ("code:42", &["01 expenses:food", "01 assets:checking"]),
            (
                "'desc:team lunch'",
                &["01 expenses:food", "01 assets:checking"],
            ),
            (
                "\"desc:team lunch\"",
                &["01 expenses:food", "01 assets:checking"],
            ),
            (
                "not:acct:assets not:acct:budget",
                &["01 expenses:food", "02 expenses:rent", "02 expenses:food"],
            ),
            ("not:desc:dinner expenses", &["01 expenses:food"]),
            ("acct:food not:food", &[]),
            (
                "date:2026-01-02",
                &[
                    "02 expenses:rent",
                    "02 expenses:food",
                    "02 budget:food",
                    "02 assets:checking",
                    "02 assets:checking",
                ],
            ),
        ];
        for (query, want) in cases {
            assert_eq!(matched(query), *want, "`{query}`");
        }
    }

    /// `real:` reads its value as hledger's parseBool does: only `1` or
    /// nothing is true, so `real:yes` selects VIRTUAL postings (hledger 1.52
    /// `print --auto`, each spelling and its `not:` form, 2026-10-28).
    #[test]
    fn real_yes_and_other_spellings_select_virtual_postings_as_hledger_does() {
        let real = matched("real:1");
        let virtual_only: &[&str] = &["02 budget:food"];
        assert_eq!(matched("real:"), real);
        for value in [
            "0", "yes", "true", "y", "Y", "True", "no", "false", "01", "t", "2",
        ] {
            assert_eq!(
                matched(&format!("real:{value}")),
                virtual_only,
                "`real:{value}`"
            );
            assert_eq!(
                matched(&format!("not:real:{value}")),
                real,
                "`not:real:{value}`"
            );
        }
    }

    /// A leg whose amount is inferred in two commodities (`$-10, -5 EUR`) and
    /// a lone amountless leg: the cases [`JOURNAL`] has none of.
    const MULTI_COMMODITY_JOURNAL: &str = "\
2026-01-01 multi
    expenses:a   $10
    expenses:b   5 EUR
    assets:checking

2026-01-02 empty
    (virtual:x)
";

    /// `amt:` on a multi-commodity leg matches when SOME commodity's amount
    /// does, and an amountless leg compares as zero; it does not "always
    /// match" as hledger's manual says. Every expectation is `hledger print
    /// --auto`'s over [`MULTI_COMMODITY_JOURNAL`] (hledger 1.52, 2026-10-28).
    #[test]
    fn amt_on_a_multi_commodity_or_amountless_leg_matches_as_hledger_does() {
        let cases: &[(&str, &[&str])] = &[
            ("amt:>60", &[]),
            ("amt:<-20", &[]),
            (
                "amt:>-3",
                &["01 expenses:a", "01 expenses:b", "02 virtual:x"],
            ),
            ("amt:7", &[]),
            (
                "not:amt:>60",
                &[
                    "01 expenses:a",
                    "01 expenses:b",
                    "01 assets:checking",
                    "02 virtual:x",
                ],
            ),
            ("amt:0", &["02 virtual:x"]),
            ("amt:<1", &["02 virtual:x"]),
            ("amt:<=0", &["01 assets:checking", "02 virtual:x"]),
            ("amt:10", &["01 expenses:a", "01 assets:checking"]),
            ("amt:5", &["01 expenses:b", "01 assets:checking"]),
            ("amt:-5", &["01 assets:checking"]),
            ("amt:<-6", &["01 assets:checking"]),
            (
                "not:amt:<-6",
                &["01 expenses:a", "01 expenses:b", "02 virtual:x"],
            ),
        ];
        for (query, want) in cases {
            assert_eq!(
                matched_in(MULTI_COMMODITY_JOURNAL, query),
                *want,
                "`{query}`"
            );
        }
    }

    const COMMODITY_JOURNAL: &str = "\
2026-01-01 multi
    expenses:a   $10
    expenses:b   5 EUR
    assets:checking

2026-01-02 empty
    (virtual:x)

2026-01-03 cost
    expenses:c   100 EUR @ $1.10
    assets:checking

2026-01-04 neg
    expenses:d   $-30
    assets:checking   $30

2026-01-05 spaced
    expenses:e   \"A B\" 7
    expenses:f   EUR 60
    assets:checking
";

    /// `amt:` with a commodity compares only that commodity's amounts, and an
    /// amountless leg has none. Every expectation is `hledger reg -E`'s over
    /// [`COMMODITY_JOURNAL`] (hledger 2.0.99, 2026-12-15).
    #[test]
    fn amt_with_a_commodity_compares_only_that_commoditys_amounts() {
        let dollars_over_5: &[&str] = &[
            "01 expenses:a",
            "01 assets:checking",
            "03 assets:checking",
            "04 expenses:d",
            "04 assets:checking",
        ];
        let eur_over_5: &[&str] = &["03 expenses:c", "05 expenses:f", "05 assets:checking"];
        let ten: &[&str] = &["01 expenses:a", "01 assets:checking"];
        let cases: &[(&str, &[&str])] = &[
            ("amt:>$5", dollars_over_5),
            ("'amt:> $5'", dollars_over_5),
            ("amt:>$5.5", dollars_over_5),
            ("'amt:>5 EUR'", eur_over_5),
            ("amt:>5EUR", eur_over_5),
            ("amt:>EUR5", eur_over_5),
            ("'amt:>EUR 5'", eur_over_5),
            ("'amt:>50 eur'", &[]),
            ("'amt:>5 USD'", &[]),
            ("amt:$10", ten),
            ("amt:=$10", ten),
            ("amt:<$20", ten),
            ("amt:$-10", &["01 assets:checking"]),
            ("amt:-$10", &["01 assets:checking"]),
            (
                "amt:>-$40",
                &[
                    "01 expenses:a",
                    "01 assets:checking",
                    "04 expenses:d",
                    "04 assets:checking",
                ],
            ),
            ("amt:<$-20", &["03 assets:checking", "04 expenses:d"]),
            ("amt:<-$20", &["03 assets:checking", "04 expenses:d"]),
            ("amt:>$+5", &["01 expenses:a", "04 assets:checking"]),
            ("amt:>+$5", &["01 expenses:a", "04 assets:checking"]),
            ("amt:>$100", &["03 assets:checking"]),
            ("'amt:\"A B\"7'", &["05 expenses:e", "05 assets:checking"]),
            (
                "'amt:>=\"A B\" 7'",
                &["05 expenses:e", "05 assets:checking"],
            ),
            ("amt:$0", &[]),
            ("amt:<$1", &[]),
            (
                "not:amt:>$5",
                &[
                    "01 expenses:b",
                    "02 virtual:x",
                    "03 expenses:c",
                    "05 expenses:e",
                    "05 expenses:f",
                    "05 assets:checking",
                ],
            ),
        ];
        for (query, want) in cases {
            assert_eq!(matched_in(COMMODITY_JOURNAL, query), *want, "`{query}`");
        }
        // hledger refuses these too.
        for query in [
            "amt:>$1,000",
            "amt:$",
            "amt:>4,5EUR",
            "amt:-$-5",
            "'amt:$5 EUR'",
        ] {
            assert!(Query::parse(query).unsupported().is_some(), "`{query}`");
        }
    }

    /// A report shows only the commodity a positive `amt:` names (`bal
    /// amt:<$5` shows `$-3`, not `$-3, -10 EUR`); two such terms naming
    /// different commodities show nothing; a negated one narrows nothing.
    #[test]
    fn amt_with_a_commodity_narrows_the_amounts_a_report_shows() {
        let dollars = Query::parse("amt:<$5");
        assert!(dollars.admits_commodity("$"));
        assert!(!dollars.admits_commodity("EUR"));
        assert!(!dollars.only_commodities());
        let both = Query::parse("amt:$3 'amt:>9 EUR'");
        assert!(!both.admits_commodity("$") && !both.admits_commodity("EUR"));
        let negated = Query::parse("not:amt:>$5");
        assert!(negated.admits_commodity("$") && negated.admits_commodity("EUR"));
        assert!(Query::parse("amt:>5").admits_commodity("EUR"));
    }

    /// The two forms this commit does not evaluate are refused by name rather
    /// than guessed at, and an unreadable regex is refused too. None of them
    /// ever matches.
    #[test]
    fn a_query_this_engine_cannot_evaluate_says_why_and_matches_nothing() {
        for query in [
            "expr:'food and not lunch'",
            "any:cash",
            "change:>100",
            "find:lunch",
            "::lunch",
            "inacct:assets",
            "inacctonly:assets",
            "type:Z",
            "date2:last month",
            "(unclosed",
            "'open quote",
        ] {
            let parsed = Query::parse(query);
            assert!(parsed.unsupported().is_some(), "`{query}` is refused");
            let journal = parse_journal(JOURNAL, "q.journal").expect("parses");
            let txn = &journal.transactions[0];
            assert!(!parsed.matches(txn, &txn.postings[0], &[]));
        }
    }

    /// `type:` reads the declared `type:` tag (the account's or its nearest
    /// ancestor's, as inherited tags carry it), else the name's type, with
    /// `A`, `E`, `R` taking their subtypes. Every expectation is `hledger bal
    /// -N type:…`'s over this journal (hledger 2.0.99, 2026-12-15).
    #[test]
    fn type_matches_declared_then_inferred_account_types_as_hledger_does() {
        let journal = parse_journal(
            "account money       ; type: C\n\
             account stuff:owed  ; type: L\n\
             2026-01-01 x\n\
             \x20   money:wallet       10 USD\n\
             \x20   asset:thing         1 USD\n\
             \x20   assets:thing        1 USD\n\
             \x20   revenue:x          -2 USD\n\
             \x20   income:y           -2 USD\n\
             \x20   stuff:owed:card    -3 USD\n\
             \x20   liability:z        -1 USD\n\
             \x20   expense:food        1 USD\n\
             \x20   equity:conversion  -1 USD\n\
             \x20   expenses:misc      -4 USD\n",
            "t.journal",
        )
        .expect("parses");
        let accounts = |query: &str| -> Vec<String> {
            let mut found: Vec<String> = Query::parse(query)
                .matching_postings(&journal)
                .into_iter()
                .map(|(_, posting)| posting.account.0.clone())
                .collect();
            found.sort();
            found
        };
        assert_eq!(
            accounts("type:A"),
            ["asset:thing", "assets:thing", "money:wallet"]
        );
        assert_eq!(accounts("type:C"), ["money:wallet"]);
        assert_eq!(accounts("type:L"), ["liability:z", "stuff:owed:card"]);
        assert_eq!(accounts("type:R"), ["income:y", "revenue:x"]);
        assert_eq!(accounts("type:X"), ["expense:food", "expenses:misc"]);
        assert_eq!(accounts("type:E"), ["equity:conversion"]);
        assert_eq!(
            accounts("type:rx"),
            ["expense:food", "expenses:misc", "income:y", "revenue:x"]
        );
        assert_eq!(accounts("not:type:ALERX"), Vec::<String>::new());
    }

    /// `date2:` matches the secondary date, else the primary one (`hledger
    /// reg date2:2026-02` lists both, hledger 2.0.99, 2026-12-15).
    #[test]
    fn date2_matches_secondary_dates_falling_back_to_primary() {
        let text = "2026-01-15=2026-02-03 lunch\n    expenses:food  20 USD\n    liabilities:card\n\n\
                    2026-02-01 salary\n    assets:bank  3000 USD\n    income:salary\n\n\
                    2026-02-20=2026-03-01 late\n    expenses:food  5 USD\n    liabilities:card\n";
        let q = Query::from_terms(&["date2:2026-02", "expenses"]);
        assert_eq!(q.unsupported(), None);
        let journal = parse_journal(text, "d.journal").expect("parses");
        let hits: Vec<&str> = q
            .matching_postings(&journal)
            .into_iter()
            .map(|(txn, _)| txn.description.as_str())
            .collect();
        assert_eq!(hits, ["lunch"]);
        assert_eq!(
            matched_in(text, "date2:2026-02"),
            [
                "15 expenses:food",
                "15 liabilities:card",
                "01 assets:bank",
                "01 income:salary"
            ]
        );
    }

    /// Terms already split keep their spaces and quotes as written.
    #[test]
    fn from_terms_takes_each_term_whole() {
        let q = Query::from_terms(&["desc:team lunch"]);
        assert_eq!(q.unsupported(), None);
        assert_eq!(q.raw(), "'desc:team lunch'");
        assert_eq!(Query::from_terms::<&str>(&[]).raw(), "");
    }

    /// A pattern split by its own spaces is refused as hledger refuses it,
    /// and the reason shows the quoted spelling that reads; the quoted
    /// spelling then matches. Numbered account names (QuickBooks charts)
    /// are ordinary names.
    #[test]
    fn a_pattern_split_by_spaces_suggests_quoting_it() {
        let journal = "2026-01-01 Stripe\n    1000 Checking   $100\n    4000 Sales\n";
        let split = Query::parse("acct:^(1200 Accounts Receivable|4000 Sales) amt:<0");
        assert_eq!(
            split.unsupported(),
            Some(
                "`^(1200` is not a regular expression this engine reads (a pattern with spaces \
                 in it needs quotes: `acct:\"^(1200 Accounts Receivable|4000 Sales)\"`)"
            )
        );
        assert_eq!(
            Query::parse("not:desc:(team lunch)").unsupported(),
            Some(
                "`(team` is not a regular expression this engine reads (a pattern with spaces \
                 in it needs quotes: `not:desc:\"(team lunch)\"`)"
            )
        );
        assert_eq!(
            Query::parse("(unclosed").unsupported(),
            Some("`(unclosed` is not a regular expression this engine reads")
        );
        assert_eq!(
            matched_in(
                journal,
                "acct:\"^(1200 Accounts Receivable|4000 Sales)\" amt:<0"
            ),
            ["01 4000 Sales"]
        );
        assert_eq!(
            matched_in(journal, "acct:^(1000|4000)"),
            ["01 1000 Checking", "01 4000 Sales"]
        );
    }

    /// The forecast-only idiom: hidden tags are tags.
    #[test]
    fn a_hidden_tag_matches_like_any_other() {
        let journal = parse_journal(
            "2027-01-01 forecast  ; _generated-transaction: ~ monthly\n    revenue:sales  $-100\n    assets:checking\n",
            "g.journal",
        )
        .expect("parses");
        let txn = &journal.transactions[0];
        let query = Query::parse("revenue:sales tag:_generated-transaction");
        assert!(query.matches(txn, &txn.postings[0], &[]));
        assert!(!query.matches(txn, &txn.postings[1], &[]));
    }

    /// A rule on a parent account fires for its CHILD accounts too: account
    /// queries are infix (2026-10-28, the user's payroll-tax rule on
    /// per-person wage accounts). Infix also reaches a sibling that merely
    /// starts with the same name, as in hledger; an anchored query keeps to
    /// the subtree.
    #[test]
    fn an_account_query_matches_the_account_and_its_children() {
        let journal = parse_journal(
            "2027-01-01 payroll\n\
             \x20   expenses:people-costs:wages-salaries:george   $6000\n\
             \x20   expenses:people-costs:wages-salaries:john     $5000\n\
             \x20   expenses:people-costs:wages-salaries          $1000\n\
             \x20   expenses:people-costs:wages-salaries2          $100\n\
             \x20   expenses:people-costs:payroll-tax              $10\n\
             \x20   assets:mercury:checking\n",
            "w.journal",
        )
        .expect("parses");
        let txn = &journal.transactions[0];
        let hits = |query: &str| -> Vec<&str> {
            let query = Query::parse(query);
            txn.postings
                .iter()
                .filter(|posting| query.matches(txn, posting, &[]))
                .map(|posting| posting.account.0.as_str())
                .collect()
        };
        assert_eq!(
            hits("expenses:people-costs:wages-salaries"),
            [
                "expenses:people-costs:wages-salaries:george",
                "expenses:people-costs:wages-salaries:john",
                "expenses:people-costs:wages-salaries",
                "expenses:people-costs:wages-salaries2",
            ]
        );
        assert_eq!(
            hits("^expenses:people-costs:wages-salaries(:|$)"),
            [
                "expenses:people-costs:wages-salaries:george",
                "expenses:people-costs:wages-salaries:john",
                "expenses:people-costs:wages-salaries",
            ]
        );
    }
}
