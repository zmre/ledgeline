//! A filter over the books: the postings an hledger query picks out, for
//! reports to count, and what is left over where it splits an entry in two.
//!
//! [`Filter::parse`] reads the text, [`Filter::apply`] runs it over a journal
//! once, and the [`Scope`] that gives can then be read by any number of
//! reports: [`Scope::entries`] hands each one the transactions with a matching
//! posting, and in each the postings to count, beside the WHOLE transaction.
//!
//! # What a filtered report counts
//!
//! What hledger's `bs`, `is`, `cf` and `bal` count for the same query: every
//! posting that matches it, on its own. A sale booked to `assets:biz:checking`
//! and `income:biz:sales` is counted whole under `:biz`; of an owner's draw
//! from `assets:biz:checking` to `assets:bank:checking` only the business side
//! is. Positive `cur:` and `amt:` terms also narrow a posting that holds
//! several amounts to the ones they match, as hledger does.
//!
//! Everything that judges rather than counts reads the whole books: account
//! types and tags, prices, and what kind of entry a transaction is. So an
//! [`Entry`] carries its whole transaction, and [`Entries::books`] every one.
//!
//! # What is left over
//!
//! An entry whose postings all match sums to zero, as it does without a
//! filter. One the filter splits does not: the business side of that draw is
//! `$-450` with nothing against it. That is its [leftover](Entry::leftover),
//! at cost and per commodity: money that moved between what is shown and the
//! rest of the books, positive when it came in. hledger prints no such figure,
//! and a balance sheet of matching postings alone doesn't tie without it, so
//! the statements add it as a line of their own.
//!
//! Two kinds of entry are told apart from that, by their shape and never by an
//! account's name:
//!
//! - A year-end closing entry ([`Crossing::Closing`]) moves a year's profit
//!   into equity, and a filter often matches its income side only. Its
//!   leftover is profit already earned, not money from elsewhere, so it
//!   belongs to retained earnings.
//! - An entry that opens accounts ([`Crossing::Opening`]) gives them what they
//!   already held when the books began. That came from no other account, so it
//!   has a line of its own too.
//!
//! # What it doesn't hold
//!
//! A [`Scope`] is positions into the journal it was made from, plus a copy of
//! the few postings `cur:` or `amt:` cut down. It borrows nothing, so it can be
//! kept beside the journal and used until the journal changes.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use thiserror::Error;

use crate::commands::load::LazyTypes;
use crate::decimal::DecError;
use crate::holdings::AccountCommodities;
use crate::lots::config::canonical_styles;
use crate::model::{AccountName, Journal, Posting, PostingType, Transaction};
use crate::query::{Names, Query, ReportTerm, Sight};
use crate::reports::aggregate::effective_date;
use crate::reports::cash_flow_statement::is_closing_entry;
use crate::reports::mixed_amount::MixedAmount;
use crate::reports::{AccountType, AccountTypes, account_decls};

/// Why the text of a filter can't be used, in words for the person typing it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FilterError {
    /// `date:` or `date2:`.
    #[error(
        "`{term}` can't be used in this filter. Take it out, and choose the dates with the \
         page's own date controls."
    )]
    Dates {
        /// The term's prefix.
        term: &'static str,
    },
    /// `depth:`.
    #[error(
        "`{term}` can't be used in this filter. A filter picks what is counted, not how much \
         detail is shown. Take it out, and use the page's own controls to show more or less."
    )]
    Detail {
        /// The term's prefix.
        term: &'static str,
    },
    /// `change:` or `balance:`.
    #[error(
        "`{term}` can't be used in this filter. It picks lines by their total, and a filter \
         picks what goes into the totals. To pick single amounts, use `amt:`, such as `amt:>100`."
    )]
    Totals {
        /// The term's prefix.
        term: &'static str,
    },
    /// `inacct:` or `inacctonly:`.
    #[error(
        "`{term}` can't be used in this filter. To pick an account, type part of its name, such \
         as `checking`."
    )]
    OpenAccount {
        /// The term's prefix.
        term: &'static str,
    },
    /// Text right after a closing quote, which hledger drops along with
    /// everything after it.
    #[error("There is something right after a closing quote: `{rest}`. Put a space before it.")]
    AfterQuote {
        /// The text that would be ignored.
        rest: String,
    },
    /// The query engine can't read it.
    #[error("This filter can't be read: {reason}")]
    Unreadable {
        /// The query engine's reason.
        reason: String,
    },
}

/// The text of a filter, read and found usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    text: String,
    query: Query,
    /// The day a `find:` was read against. Two queries are equal when their
    /// text is, and `find:lastmonth` is another filter next month.
    day: Option<String>,
    /// Its bare words also name stocks ([`Self::parse_naming`]), so it is
    /// another filter than the same text read as an hledger query.
    names_stocks: bool,
}

impl std::hash::Hash for Filter {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        self.day.hash(state);
        self.names_stocks.hash(state);
    }
}

impl Filter {
    /// `text` as an hledger query, so a bare word is part of an account's
    /// name. `None` when there is nothing in it: the whole books. `today`
    /// (`YYYY-MM-DD`) places a `find:` that names a period relative to it.
    ///
    /// # Errors
    /// [`FilterError`] when `text` can't be read, or has a term that would
    /// fight a report's own controls.
    pub fn parse(text: &str, today: &str) -> Result<Option<Self>, FilterError> {
        Self::read(text, today, None)
    }

    /// [`Self::parse`] where a bare word also picks the commodities `names`
    /// says it is the name of, as Holdings reads one
    /// ([`Vocabulary::holdings_filter`](crate::suggest::Vocabulary::holdings_filter)).
    pub(crate) fn parse_naming(
        text: &str,
        today: &str,
        names: Names<'_>,
    ) -> Result<Option<Self>, FilterError> {
        Self::read(text, today, Some(names))
    }

    fn read(
        text: &str,
        today: &str,
        names: Option<Names<'_>>,
    ) -> Result<Option<Self>, FilterError> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        if let Some(term) = crate::query::report_term(text) {
            return Err(refused(term));
        }
        let (_, rest) = crate::query::words(text);
        if !rest.is_empty() {
            return Err(FilterError::AfterQuote {
                rest: rest.to_string(),
            });
        }
        let terms = crate::query::tokens(text);
        let query = match names {
            None => Query::from_terms_on(&terms, today),
            Some(names) => Query::from_terms_naming(&terms, today, names),
        };
        if let Some(reason) = query.unsupported() {
            return Err(FilterError::Unreadable {
                reason: reason.to_string(),
            });
        }
        Ok(Some(Self {
            text: text.to_string(),
            day: query.finds().then(|| today.to_string()),
            names_stocks: !query.named().is_empty(),
            query,
        }))
    }

    /// The query it reads as.
    pub(crate) fn query(&self) -> &Query {
        &self.query
    }

    /// The filter as typed, without the spaces around it.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether this picks whole accounts: it has only account, `type:` and
    /// `tag:` terms. A `tag:` also matches entries that carry it themselves.
    #[must_use]
    pub fn accounts_only(&self) -> bool {
        self.query.only_accounts()
    }

    /// Whether the account names this accepts, by its account, `type:` and
    /// `tag:` terms: which of `journal`'s declared accounts, or its goals',
    /// belong in a report of what it picks.
    pub fn accounts<'a>(&'a self, journal: &'a Journal) -> impl Fn(&str) -> bool + 'a {
        let types = LazyTypes::of(journal);
        let tags = crate::wire::account_tag_map(&journal.accounts);
        move |account| {
            self.query.matches_account(
                account,
                &crate::wire::inherited_account_tags(&AccountName(account.to_string()), &tags),
                types.account_type(account),
            )
        }
    }

    /// The accounts of `journal` this picks whole, for a report of things that
    /// one posting is no part of: a goal is for everything an account spends.
    /// ([`Self::whole_holdings`] is the same for holdings.) `scope` is what this
    /// picks of `journal`.
    /// `None` when it doesn't pick accounts: it has a term of another kind, or a
    /// `tag:` that only single entries carry.
    #[must_use]
    pub fn whole_accounts(&self, journal: &Journal, scope: &Scope) -> Option<WholeAccounts> {
        if !self.accounts_only() {
            return None;
        }
        let accepts = self.accounts(journal);
        let mut posted: HashMap<&str, (bool, usize)> = HashMap::new();
        for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
            let account = posting.account.0.as_str();
            posted
                .entry(account)
                .or_insert_with(|| (accepts(account), 0))
                .1 += 1;
        }
        let names: BTreeSet<String> = posted
            .iter()
            .filter(|(_, (accepted, _))| *accepted)
            .map(|(account, _)| (*account).to_string())
            .collect();
        if names.is_empty() && scope.postings() > 0 {
            return None;
        }
        let in_accounts: usize = posted
            .values()
            .filter(|(accepted, _)| *accepted)
            .map(|(_, postings)| postings)
            .sum();
        let picked_there = scope
            .entries(journal)
            .into_iter()
            .flat_map(|entry| entry.postings())
            .filter(|posting| names.contains(&posting.account.0))
            .count();
        Some(WholeAccounts {
            differs: picked_there != in_accounts || picked_there != scope.postings(),
            names,
        })
    }

    /// The holdings of `journal` this picks whole. A holding is a commodity in
    /// an account, and is all its buys and sells, so it can be picked by what
    /// it is, the account, its type, the commodity and the tags either is
    /// declared with, and by nothing about one entry. `scope` is what this
    /// picks of `journal`. `None` when it doesn't pick holdings: it has a term
    /// of another kind, or a `tag:` that only single entries carry.
    ///
    /// These are the postings hledger picks for the same query, but for a
    /// `tag:` that single entries carry too ([`WholeHoldings::differs`]).
    #[must_use]
    pub fn whole_holdings(&self, journal: &Journal, scope: &Scope) -> Option<WholeHoldings> {
        if !self.query.only_accounts_and_commodities() {
            return None;
        }
        let types = LazyTypes::of(journal);
        let account_tags = crate::wire::account_tag_map(&journal.accounts);
        let commodity_tags = crate::wire::commodity_tag_map(&journal.commodity_tags);
        let accepts = |account: &str, commodity: &str| {
            let mut tags = crate::wire::inherited_account_tags(
                &AccountName(account.to_string()),
                &account_tags,
            );
            tags.extend(
                commodity_tags
                    .get(commodity)
                    .into_iter()
                    .copied()
                    .flatten()
                    .cloned(),
            );
            self.query
                .matches_commodity_of(account, commodity, &tags, types.account_type(account))
        };
        let reads_tags = self.query.reads_tags();
        let reads_commodities = self.query.reads_commodities();
        let mut asked: HashMap<&str, HashMap<&str, bool>> = HashMap::new();
        let mut differs = false;
        for (at, txn) in journal.transactions.iter().enumerate() {
            let counted = scope.at(journal, position(at));
            for (k, posting) in txn.postings.iter().enumerate() {
                let account = posting.account.0.as_str();
                let mut whole = false;
                for amount in &posting.amounts {
                    let commodity = amount.commodity.0.as_str();
                    whole |= *asked
                        .entry(account)
                        .or_default()
                        .entry(commodity)
                        .or_insert_with(|| accepts(account, commodity));
                }
                // One that lot tracking adds inherits no tags, and a posting of
                // several commodities is one answer to a `cur:`, not several.
                let comparable = posting.generated.is_none()
                    && (posting.amounts.len() == 1
                        || !(posting.amounts.is_empty() || reads_commodities));
                differs |= reads_tags && comparable && counted.posting(k).is_some() != whole;
            }
        }
        let holdings: AccountCommodities = asked
            .into_iter()
            .filter_map(|(account, commodities)| {
                let kept: BTreeSet<String> = commodities
                    .into_iter()
                    .filter(|(_, accepted)| *accepted)
                    .map(|(commodity, _)| commodity.to_string())
                    .collect();
                (!kept.is_empty()).then(|| (account.to_string(), kept))
            })
            .collect();
        if holdings.is_empty() && scope.postings() > 0 {
            return None;
        }
        Some(WholeHoldings { holdings, differs })
    }

    /// The postings of `journal` this picks out.
    #[must_use]
    pub fn apply(&self, journal: &Journal) -> Scope {
        Builder::new(journal, &self.query).build()
    }
}

/// The accounts a filter picks whole ([`Filter::whole_accounts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeAccounts {
    /// Every account posted to that the filter accepts, each by its full name.
    pub names: BTreeSet<String>,
    /// The postings the filter picks are not just all of theirs: single entries
    /// carry a tag it asks for, or lack one it asks for.
    pub differs: bool,
}

/// The holdings a filter picks whole ([`Filter::whole_holdings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeHoldings {
    /// Each commodity posted to an account that the filter accepts there.
    pub holdings: AccountCommodities,
    /// The postings the filter picks are not just all of theirs: single entries
    /// carry a tag it asks for, or lack one it asks for.
    pub differs: bool,
}

fn refused(term: ReportTerm) -> FilterError {
    let prefix = term.prefix();
    match term {
        ReportTerm::Date | ReportTerm::Date2 => FilterError::Dates { term: prefix },
        ReportTerm::Depth => FilterError::Detail { term: prefix },
        ReportTerm::Change | ReportTerm::Balance => FilterError::Totals { term: prefix },
        ReportTerm::InAcct | ReportTerm::InAcctOnly => FilterError::OpenAccount { term: prefix },
    }
}

/// How an entry's counted postings stand to the rest of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crossing {
    /// Every posting that balances the entry is counted, so nothing is left
    /// over. (Unbalanced virtual postings, `(account)`, are no part of that.)
    None,
    /// Some of it is not: the leftover came from, or went to, the rest of the
    /// books.
    Rest,
    /// The same, in a year-end closing entry: the leftover is profit.
    Closing,
    /// The same, in an entry that opens accounts: the leftover is what they
    /// held to begin with. Such an entry is between equity and assets or
    /// liabilities only, and is on the first day anything was posted to each
    /// of those. Money an owner puts in when an account is new looks the same
    /// and counts here; later, it is [`Self::Rest`].
    Opening,
}

/// A transaction a report reads, with the postings it counts.
#[derive(Debug, Clone)]
pub struct Entry<'j> {
    /// The whole transaction, whatever the filter left out of it: what decides
    /// its date, and what kind of entry it is.
    pub txn: &'j Transaction,
    /// Whether the postings counted leave part of it out.
    pub crossing: Crossing,
    postings: Postings<'j>,
}

impl<'j> Entry<'j> {
    /// The postings to count, in the transaction's order.
    #[must_use]
    pub fn postings(&self) -> Postings<'j> {
        self.postings.clone()
    }

    /// What `posting`, one of those counted, is part of the
    /// [leftover](Self::leftover) of, for a report that places each on its own
    /// date. An unbalanced virtual posting is part of none.
    #[must_use]
    pub fn crossing_of(&self, posting: &Posting) -> Crossing {
        if posting.ptype == PostingType::Virtual {
            Crossing::None
        } else {
            self.crossing
        }
    }

    /// What the postings counted add up to where they leave part of the entry
    /// out: at cost, per commodity, positive for money that came in. Empty for
    /// an entry counted whole, and where two sides of what is shown cancel.
    ///
    /// # Errors
    /// [`DecError`] on decimal overflow.
    pub fn leftover(&self) -> Result<MixedAmount, DecError> {
        let mut sum = MixedAmount::new();
        let crossing = self
            .postings()
            .filter(|posting| self.crossing_of(posting) != Crossing::None);
        for amount in crossing.flat_map(Posting::amounts_at_cost) {
            let (commodity, quantity) = amount.at_cost_basis()?;
            sum.accumulate(commodity, quantity)?;
        }
        sum.drop_zeros();
        Ok(sum)
    }
}

/// A transaction counted whole.
impl<'j> From<&'j Transaction> for Entry<'j> {
    fn from(txn: &'j Transaction) -> Self {
        Self {
            txn,
            crossing: Crossing::None,
            postings: Postings(Counted::All(txn.postings.iter())),
        }
    }
}

/// The postings of an [`Entry`].
#[derive(Debug, Clone)]
pub struct Postings<'j>(Counted<'j>);

#[derive(Debug, Clone)]
enum Counted<'j> {
    /// Every one of the transaction's.
    All(std::slice::Iter<'j, Posting>),
    /// Those a filter picked, out of the transaction's own or the scope's
    /// cut-down copies.
    Picked {
        own: &'j [Posting],
        narrowed: &'j [Posting],
        picks: std::slice::Iter<'j, Pick>,
    },
}

/// One posting a filter picked.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Pick {
    /// Its position in the transaction.
    Own(u32),
    /// Cut down: its copy's position among the scope's, and its own in the
    /// transaction.
    Narrowed { copy: u32, of: u32 },
}

impl<'j> Iterator for Postings<'j> {
    type Item = &'j Posting;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            Counted::All(postings) => postings.next(),
            Counted::Picked {
                own,
                narrowed,
                picks,
            } => picks.next().map(|pick| match pick {
                Pick::Own(at) => &own[*at as usize],
                Pick::Narrowed { copy, .. } => &narrowed[*copy as usize],
            }),
        }
    }
}

/// What a report reads: every transaction whole, or a [`Scope`] of them.
///
/// Made from a list of transactions by [`From`], so a report that takes
/// `impl Into<Entries>` is called with one as it always was.
#[derive(Debug, Clone, Copy)]
pub struct Entries<'j> {
    books: &'j [Transaction],
    scope: Option<&'j Scope>,
}

impl<'j> Entries<'j> {
    /// Every transaction there is, for what a report reads off the whole
    /// books whatever is counted.
    #[must_use]
    pub fn books(self) -> &'j [Transaction] {
        self.books
    }

    /// Whether a filter is on.
    #[must_use]
    pub fn is_filtered(self) -> bool {
        self.scope.is_some()
    }
}

impl<'j> From<&'j [Transaction]> for Entries<'j> {
    fn from(books: &'j [Transaction]) -> Self {
        Self { books, scope: None }
    }
}

impl<'j> From<&'j Vec<Transaction>> for Entries<'j> {
    fn from(books: &'j Vec<Transaction>) -> Self {
        books.as_slice().into()
    }
}

impl<'j, const N: usize> From<&'j [Transaction; N]> for Entries<'j> {
    fn from(books: &'j [Transaction; N]) -> Self {
        books.as_slice().into()
    }
}

impl<'j> IntoIterator for Entries<'j> {
    type Item = Entry<'j>;
    type IntoIter = EntryIter<'j>;

    fn into_iter(self) -> EntryIter<'j> {
        EntryIter(match self.scope {
            None => Listed::All(self.books.iter()),
            Some(scope) => Listed::Picked {
                books: self.books,
                scope,
                parts: scope.parts.iter(),
            },
        })
    }
}

/// The entries of an [`Entries`], in file order.
#[derive(Debug, Clone)]
pub struct EntryIter<'j>(Listed<'j>);

#[derive(Debug, Clone)]
enum Listed<'j> {
    All(std::slice::Iter<'j, Transaction>),
    Picked {
        books: &'j [Transaction],
        scope: &'j Scope,
        parts: std::slice::Iter<'j, Part>,
    },
}

impl<'j> Iterator for EntryIter<'j> {
    type Item = Entry<'j>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            Listed::All(books) => books.next().map(Entry::from),
            Listed::Picked {
                books,
                scope,
                parts,
            } => parts.next().map(|part| {
                let txn = &books[part.at as usize];
                Entry {
                    txn,
                    crossing: part.crossing,
                    postings: Postings(match &part.picks {
                        None => Counted::All(txn.postings.iter()),
                        Some(picks) => Counted::Picked {
                            own: &txn.postings,
                            narrowed: &scope.narrowed,
                            picks: scope.picks[picks.start as usize..picks.end as usize].iter(),
                        },
                    }),
                }
            }),
        }
    }
}

/// The part of a journal a [`Filter`] picks out.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// The transactions with a posting to count, in file order.
    parts: Vec<Part>,
    /// The postings picked, each part's in one run.
    picks: Vec<Pick>,
    /// The postings `cur:` or `amt:` cut down to some of their amounts.
    narrowed: Vec<Posting>,
    /// How many postings are counted, over every part.
    postings: usize,
}

/// One transaction of a [`Scope`].
#[derive(Debug, Clone)]
struct Part {
    /// Its position in the journal.
    at: u32,
    crossing: Crossing,
    /// Its run of [`Scope::picks`]; `None` when every posting is counted as
    /// it is.
    picks: Option<Range<u32>>,
}

impl Scope {
    /// What a report counts of `journal`, which must be the one this was made
    /// from ([`Filter::apply`]).
    ///
    /// # Panics
    /// Reading the entries can panic when `journal` is a different one:
    /// showing another journal's entries would be worse.
    #[must_use]
    pub fn entries<'j>(&'j self, journal: &'j Journal) -> Entries<'j> {
        Entries {
            books: &journal.transactions,
            scope: Some(self),
        }
    }

    /// What is counted of the transaction at position `at` of `journal`, for a
    /// view that goes through transactions in an order of its own. As
    /// [`Self::entries`], `journal` must be the one this was made from.
    #[must_use]
    pub(crate) fn at<'j>(&'j self, journal: &'j Journal, at: u32) -> Counting<'j> {
        let own = journal.transactions[at as usize].postings.as_slice();
        match self.parts.binary_search_by_key(&at, |part| part.at) {
            Err(_) => Counting::Nothing,
            Ok(part) => match &self.parts[part].picks {
                None => Counting::Everything(own),
                Some(picks) => Counting::Picked {
                    own,
                    narrowed: &self.narrowed,
                    picks: &self.picks[picks.start as usize..picks.end as usize],
                },
            },
        }
    }

    /// How many transactions have a posting that is counted.
    #[must_use]
    pub fn transactions(&self) -> usize {
        self.parts.len()
    }

    /// How many postings are counted.
    #[must_use]
    pub fn postings(&self) -> usize {
        self.postings
    }
}

/// Which of one transaction's postings are counted.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Counting<'j> {
    Nothing,
    Everything(&'j [Posting]),
    Picked {
        own: &'j [Posting],
        narrowed: &'j [Posting],
        picks: &'j [Pick],
    },
}

impl<'j> Counting<'j> {
    /// The transaction's `k`th posting as it is counted, cut down to the
    /// amounts that are; `None` when it isn't.
    pub(crate) fn posting(self, k: usize) -> Option<&'j Posting> {
        match self {
            Self::Nothing => None,
            Self::Everything(own) => own.get(k),
            Self::Picked {
                own,
                narrowed,
                picks,
            } => picks.iter().find_map(|pick| match *pick {
                Pick::Own(at) => (at as usize == k).then(|| &own[k]),
                Pick::Narrowed { copy, of } => (of as usize == k).then(|| &narrowed[copy as usize]),
            }),
        }
    }
}

/// `at` as a position; a journal holds far fewer than four billion of
/// anything.
fn position(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// One pass of a query over a journal.
struct Builder<'a> {
    journal: &'a Journal,
    query: &'a Query,
    types: AccountTypes,
    /// The first day anything was posted to each account, once asked for.
    first_days: Option<HashMap<&'a str, &'a str>>,
    scope: Scope,
}

impl<'a> Builder<'a> {
    fn new(journal: &'a Journal, query: &'a Query) -> Self {
        Self {
            journal,
            query,
            types: AccountTypes::new(&account_decls(journal)),
            first_days: None,
            scope: Scope::default(),
        }
    }

    fn build(mut self) -> Scope {
        let (query, journal) = (self.query, self.journal);
        let (account_tags, commodity_tags) = crate::wire::inherited_tag_maps(journal);
        let reads_tags = query.reads_tags();
        let tags_of = |posting: &Posting| {
            if reads_tags {
                crate::wire::posting_tags_for_query(posting, &account_tags, &commodity_tags)
            } else {
                Vec::new()
            }
        };
        let types = LazyTypes::of(journal);
        let styles = query.finds().then(|| canonical_styles(journal));
        let sight = Sight {
            inherited: &tags_of,
            names: &|_, posting| vec![posting.account.0.clone()],
            type_of: &|name, _| types.account_type(name),
            styles: styles.as_ref(),
        };
        let cuts_amounts = query.filters_amounts();
        for (at, txn) in journal.transactions.iter().enumerate() {
            let start = self.scope.picks.len();
            let copies = self.scope.narrowed.len();
            for (k, posting) in txn.postings.iter().enumerate() {
                let matched = query.matches_as(
                    txn,
                    posting,
                    &tags_of(posting),
                    &[&posting.account.0],
                    &sight,
                );
                if !matched {
                    continue;
                }
                if cuts_amounts {
                    self.pick_amounts(k, posting);
                } else {
                    self.scope.picks.push(Pick::Own(position(k)));
                }
            }
            self.finish(at, txn, start, copies);
        }
        self.scope
    }

    /// Pick `posting`, the transaction's `k`th, down to the amounts the query
    /// keeps: none of it when it keeps none.
    fn pick_amounts(&mut self, k: usize, posting: &Posting) {
        let kept = posting
            .amounts
            .iter()
            .filter(|amount| self.query.keeps_amount(amount))
            .count();
        if kept == 0 {
            return;
        }
        if kept == posting.amounts.len() {
            self.scope.picks.push(Pick::Own(position(k)));
            return;
        }
        let mut copy = posting.clone();
        copy.amounts
            .retain(|amount| self.query.keeps_amount(amount));
        if let Some(lot) = &mut copy.lot {
            // Its lots' parts, which are what it costs.
            Arc::make_mut(lot).fragments.retain(|fragment| {
                copy.amounts
                    .iter()
                    .any(|amount| amount.commodity == fragment.amount.commodity)
            });
        }
        self.scope.picks.push(Pick::Narrowed {
            copy: position(self.scope.narrowed.len()),
            of: position(k),
        });
        self.scope.narrowed.push(copy);
    }

    /// Note what was picked of `txn`, the journal's `at`th: the picks since
    /// `start` and the cut-down copies since `copies`.
    fn finish(&mut self, at: usize, txn: &'a Transaction, start: usize, copies: usize) {
        let scope = &mut self.scope;
        let picked = scope.picks.len() - start;
        if picked == 0 {
            return;
        }
        scope.postings += picked;
        let uncut = scope.narrowed.len() == copies;
        let picks = if picked == txn.postings.len() && uncut {
            scope.picks.truncate(start);
            None
        } else {
            Some(position(start)..position(scope.picks.len()))
        };
        let whole = picks.is_none() || (uncut && balances(txn, &scope.picks[start..]));
        let crossing = if whole {
            Crossing::None
        } else if is_closing_entry(txn, &self.types) {
            Crossing::Closing
        } else if self.opens_accounts(txn) {
            Crossing::Opening
        } else {
            Crossing::Rest
        };
        self.scope.parts.push(Part {
            at: position(at),
            crossing,
            picks,
        });
    }

    /// Whether `txn` gives accounts what they held when the books began
    /// ([`Crossing::Opening`]).
    fn opens_accounts(&mut self, txn: &'a Transaction) -> bool {
        let types = &self.types;
        let mut equity = false;
        let mut opened: Vec<&Posting> = Vec::new();
        for posting in txn.postings.iter().filter(|posting| moves(posting)) {
            let account = posting.account.0.as_str();
            if types.is_type(account, AccountType::Equity) {
                equity = true;
            } else if types.is_type(account, AccountType::Asset)
                || types.is_type(account, AccountType::Liability)
            {
                opened.push(posting);
            } else {
                return false;
            }
        }
        if !equity || opened.is_empty() {
            return false;
        }
        let journal = self.journal;
        let first_days = self.first_days.get_or_insert_with(|| {
            let mut first: HashMap<&str, &str> = HashMap::new();
            for (txn, posting) in journal
                .transactions
                .iter()
                .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
                .filter(|(_, posting)| moves(posting))
            {
                let day = effective_date(txn, posting);
                first
                    .entry(posting.account.0.as_str())
                    .and_modify(|first| *first = (*first).min(day))
                    .or_insert(day);
            }
            first
        });
        opened.iter().all(|posting| {
            first_days
                .get(posting.account.0.as_str())
                .is_some_and(|first| *first == effective_date(txn, posting))
        })
    }
}

/// Whether `posting` moves anything that balances its entry. One that only
/// asserts a balance doesn't.
fn moves(posting: &Posting) -> bool {
    posting.ptype != PostingType::Virtual
        && posting
            .amounts
            .iter()
            .any(|amount| !amount.quantity.is_zero())
}

/// Whether `picks` hold every posting that takes part in balancing `txn`: all
/// but unbalanced virtual ones and any with no amount.
fn balances(txn: &Transaction, picks: &[Pick]) -> bool {
    txn.postings.iter().enumerate().all(|(k, posting)| {
        posting.ptype == PostingType::Virtual
            || posting.amounts.is_empty()
            || picks
                .iter()
                .any(|pick| matches!(pick, Pick::Own(at) if *at as usize == k))
    })
}

#[cfg(test)]
mod tests;
