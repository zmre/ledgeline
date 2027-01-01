//! The journal filter and the display order (a port of the SPA's
//! `journal/rowModel.ts` `filterTxns` + `sortTxnsDesc`).
//!
//! # Semantics
//!
//! - The date range is inclusive on both ends, against the transaction's
//!   primary date (a posting date does not move it in or out).
//! - A transaction matches the account selection when ANY posting is in ANY
//!   selected subtree (`a` selects `a` and `a:…`); an empty selection is all.
//! - The search is plain text or an hledger query ([`is_query`]). Plain text
//!   is trimmed and lowercased, then matched as a substring of the
//!   transaction's [`haystack`](super::rows::haystack). A query keeps the
//!   transactions `hledger print QUERY` shows
//!   ([`Selector`](crate::commands::print::Selector)): in it a bare word is
//!   an account pattern, as in hledger, and relative dates are read against
//!   the caller's today.
//! - Display order is date descending, then `tindex` descending — newest
//!   first, and within a day the last-written first. Ascending is its exact
//!   reverse.
//!
//! Results are POSITIONS into `journal.transactions` (`u32`: a journal holds
//! far fewer than four billion transactions), so a cached result is 4 bytes a
//! row and borrows nothing.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use super::Classes;
use super::wire::js_trim;
use crate::assertions::PostingRef;
use crate::commands::print::Selector;
use crate::model::{Journal, Posting};
use crate::report_options::{Command, DateTerms, OptionsError, ReportOptions, interpret};
use crate::reports::{AccountType, account_matches};
use crate::scope::{Counting, Filter, Scope};

/// hledger's query prefixes (`queryprefixes` in its `Hledger.Query`), each
/// without its colon. `not:` and `::` make a query too.
const QUERY_PREFIXES: [&str; 22] = [
    "inacctonly",
    "inacct",
    "amt",
    "change",
    "balance",
    "code",
    "desc",
    "payee",
    "note",
    "acct",
    "date",
    "date2",
    "status",
    "cur",
    "real",
    "depth",
    "tag",
    "type",
    "expr",
    "any",
    "all",
    "find",
];

/// Whether the search `text` is an hledger query rather than plain text: some
/// word in it (a quote before it aside) starts with `not:`, `::` or one of
/// hledger's query prefixes and its colon (`amt:>200`, `'desc:team lunch'`).
/// An account name such as `assets:bank` is not one: it is found as text.
#[must_use]
pub fn is_query(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        let word = word.trim_start_matches(['\'', '"']);
        word.starts_with("not:")
            || word.starts_with("::")
            || word
                .split_once(':')
                .is_some_and(|(prefix, _)| QUERY_PREFIXES.contains(&prefix))
    })
}

/// Why a search that is a query can't be read: hledger would refuse it, or
/// this engine doesn't read it yet. The message says which part.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SearchError(String);

/// What the search box holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
enum Search {
    #[default]
    None,
    /// Plain text, trimmed and lowercased.
    Text(String),
    /// An hledger query.
    Query(QuerySearch),
}

/// A search that is an hledger query: as typed (trimmed), the today its
/// relative dates were read against, and what `print` makes of it. Two are
/// the same search when they were written the same way on the same day, and
/// both keep their date terms or neither does.
#[derive(Debug, Clone)]
struct QuerySearch {
    text: String,
    today: String,
    /// Its `date:` and `date2:` terms are set aside ([`JournalFilter::undated`]).
    undated: bool,
    options: Arc<ReportOptions>,
}

impl PartialEq for QuerySearch {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.today == other.today && self.undated == other.undated
    }
}

impl Eq for QuerySearch {}

impl Hash for QuerySearch {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        self.today.hash(state);
        self.undated.hash(state);
    }
}

/// What the journal view is filtered to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct JournalFilter {
    /// Inclusive lower bound on the primary date.
    pub from: Option<String>,
    /// Inclusive upper bound on the primary date.
    pub to: Option<String>,
    /// Selected account subtree roots; empty selects every account.
    pub accounts: Vec<String>,
    search: Search,
    /// A report's filter, which picks single postings.
    within: Option<Within>,
}

/// The filter of the report a view was opened from.
///
/// A search finds transactions (`hledger print`). This picks postings
/// (`hledger register`): a transaction is listed for the ones it picks, and
/// only those are in a total, so a figure clicked on a filtered report is the
/// total of the journal it opens. The two are applied one after the other.
#[derive(Debug, Clone)]
struct Within {
    filter: Filter,
    /// What it picks, once asked for.
    scope: Arc<OnceLock<Arc<Scope>>>,
}

impl Within {
    fn scope(&self, journal: &Journal) -> &Scope {
        self.scope
            .get_or_init(|| Arc::new(self.filter.apply(journal)))
    }
}

impl PartialEq for Within {
    fn eq(&self, other: &Self) -> bool {
        self.filter == other.filter
    }
}

impl Eq for Within {}

impl Hash for Within {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.filter.hash(state);
    }
}

/// Which postings of one transaction a [`JournalFilter`] counts.
#[derive(Clone, Copy)]
pub(crate) struct Counted<'a> {
    filter: &'a JournalFilter,
    own: &'a [Posting],
    /// `None` without a report's filter.
    within: Option<Counting<'a>>,
}

impl<'a> Counted<'a> {
    /// The transaction's `k`th posting as it is counted, with only the amounts
    /// that are; `None` when it isn't.
    pub(crate) fn posting(self, k: usize) -> Option<&'a Posting> {
        let posting = match self.within {
            None => self.own.get(k),
            Some(within) => within.posting(k),
        }?;
        self.filter
            .includes_account(&posting.account.0)
            .then_some(posting)
    }
}

impl JournalFilter {
    /// A filter over `[from, to]`, the subtrees `accounts` (blank entries
    /// dropped, order and duplicates irrelevant) and the raw `search`, whose
    /// relative dates, when it is a query, are read against `today` (ISO
    /// `YYYY-MM-DD`).
    ///
    /// # Errors
    /// [`SearchError`] when `search` is a query that can't be read.
    pub fn new(
        from: Option<String>,
        to: Option<String>,
        accounts: impl IntoIterator<Item = String>,
        search: &str,
        today: &str,
    ) -> Result<Self, SearchError> {
        let mut accounts: Vec<String> = accounts
            .into_iter()
            .filter(|account| !account.is_empty())
            .collect();
        accounts.sort();
        accounts.dedup();
        let text = js_trim(search);
        let search = if text.is_empty() {
            Search::None
        } else if is_query(text) {
            Search::Query(QuerySearch {
                text: text.to_string(),
                today: today.to_string(),
                undated: false,
                options: Arc::new(print_options(text, today)?),
            })
        } else {
            Search::Text(text.to_lowercase())
        };
        Ok(Self {
            from: from.filter(|date| !date.is_empty()),
            to: to.filter(|date| !date.is_empty()),
            accounts,
            search,
            within: None,
        })
    }

    /// This filter, over what a report's `filter` picks.
    #[must_use]
    pub fn within(self, filter: Option<Filter>) -> Self {
        Self {
            within: filter.map(|filter| Within {
                filter,
                scope: Arc::default(),
            }),
            ..self
        }
    }

    /// The report's filter this one is within.
    #[must_use]
    pub fn report_filter(&self) -> Option<&Filter> {
        self.within.as_ref().map(|within| &within.filter)
    }

    /// Use `scope`, which [`Self::report_filter`] picks of the journal this is
    /// asked about, rather than work it out.
    pub fn use_scope(&self, scope: Arc<Scope>) {
        if let Some(within) = &self.within {
            // Already set is already right.
            let _ = within.scope.set(scope);
        }
    }

    /// Whether this leaves out transactions by more than dates and accounts:
    /// what makes a balance over it another one than the journal's.
    #[must_use]
    pub fn is_selective(&self) -> bool {
        self.within.is_some() || !self.search().is_empty()
    }

    /// Which postings of the transaction at `position` count toward a figure:
    /// those of the selected accounts, and of the report's filter.
    pub(crate) fn counted<'a>(&'a self, journal: &'a Journal, position: u32) -> Counted<'a> {
        Counted {
            filter: self,
            own: &journal.transactions[position as usize].postings,
            within: self
                .within
                .as_ref()
                .map(|within| within.scope(journal).at(journal, position)),
        }
    }

    /// The posting at `at` as a balance over this filter reads it, whatever
    /// account is selected; `None` when the report's filter leaves it out.
    #[must_use]
    pub fn balance_posting<'a>(
        &'a self,
        journal: &'a Journal,
        at: PostingRef,
    ) -> Option<&'a Posting> {
        match &self.within {
            None => Some(at.resolve(journal).1),
            Some(within) => within
                .scope(journal)
                .at(journal, at.position)
                .posting(at.posting as usize),
        }
    }

    /// The search as this filter reads it: plain text lowercased, a query as
    /// typed; empty when the filter has none.
    #[must_use]
    pub fn search(&self) -> &str {
        match &self.search {
            Search::None => "",
            Search::Text(text) => text,
            Search::Query(query) => &query.text,
        }
    }

    /// Whether the search is plain text, which is found in the transactions'
    /// haystacks: the callers of [`filter_positions`] and [`kept_mask`] pass
    /// them only then.
    #[must_use]
    pub fn searches_text(&self) -> bool {
        matches!(self.search, Search::Text(_))
    }

    /// This filter without its dates, neither the range nor the search's
    /// `date:` and `date2:` terms (a negated one stays: hledger reads it as
    /// a term like any other): the transactions that match it, whenever they
    /// are. What a running balance over a search sums.
    #[must_use]
    pub fn undated(&self) -> Self {
        let search = match &self.search {
            Search::Query(query) => {
                let options = ReportOptions {
                    begin: None,
                    end: None,
                    dates: DateTerms::default(),
                    ..(*query.options).clone()
                };
                Search::Query(QuerySearch {
                    undated: true,
                    options: Arc::new(options),
                    ..query.clone()
                })
            }
            other => other.clone(),
        };
        Self {
            from: None,
            to: None,
            accounts: self.accounts.clone(),
            search,
            within: self.within.clone(),
        }
    }

    /// The account this is a register of: the one asset or liability account
    /// selected, or, with none selected, the one the search names. A parent
    /// stands for everything below it.
    ///
    /// `None` with several accounts, and for an account of any other type: a
    /// list of what went into `expenses:food` is read for the kinds of food.
    #[must_use]
    pub fn register_account(&self, classes: &Classes) -> Option<String> {
        let account = if self.accounts.is_empty() {
            self.searched_account(classes)?
        } else {
            let mut roots = self.accounts.iter().filter(|account| {
                !self
                    .accounts
                    .iter()
                    .any(|other| other != *account && account_matches(other, account))
            });
            let (root, None) = (roots.next()?, roots.next()) else {
                return None;
            };
            root.clone()
        };
        [AccountType::Asset, AccountType::Liability]
            .into_iter()
            .any(|category| classes.is_type(&account, category))
            .then_some(account)
    }

    /// The one account a query's account terms name: what all that they pick is
    /// in, when they pick it and everything below it. Plain text names none, as
    /// it is found in other accounts and in comments too.
    fn searched_account(&self, classes: &Classes) -> Option<String> {
        let Search::Query(query) = &self.search else {
            return None;
        };
        let named = query.options.query.names_account()?;
        let mut picked = classes.names().filter(|name| named(name));
        let first = picked.next()?.to_string();
        let shared = picked.try_fold(first, |shared, name| {
            let whole = shared
                .split(':')
                .zip(name.split(':'))
                .take_while(|(a, b)| a == b)
                .map(|(part, _)| part)
                .collect::<Vec<_>>();
            (!whole.is_empty()).then(|| whole.join(":"))
        })?;
        let whole = named(&shared)
            && classes
                .names()
                .filter(|name| account_matches(&shared, name))
                .all(|name| named(name));
        whole.then_some(shared)
    }

    /// Whether a posting on `account` counts under the account selection —
    /// the SPA's `postingIncluded` with no category.
    #[must_use]
    pub fn includes_account(&self, account: &str) -> bool {
        self.accounts.is_empty()
            || self
                .accounts
                .iter()
                .any(|selected| account_matches(selected, account))
    }
}

/// `hledger print QUERY` with `today` as today, for the query `text`.
fn print_options(text: &str, today: &str) -> Result<ReportOptions, SearchError> {
    let terms = crate::query::tokens(text);
    interpret::<String>(Command::Print, &[], &terms, today).map_err(|error| {
        SearchError(match error {
            OptionsError::Invalid(why) | OptionsError::Unsupported(why) => why,
        })
    })
}

/// How a filter's search tests one transaction, set up once per pass.
enum Matcher<'a> {
    /// No search: every transaction.
    Everything,
    /// Plain text inside each haystack (none given: nothing matches).
    Text {
        haystacks: Option<&'a [Box<str>]>,
        needle: &'a str,
    },
    /// The transactions `print` shows (boxed: it holds the tag maps).
    Query(Box<Selector<'a>>),
}

impl<'a> Matcher<'a> {
    fn of(
        journal: &'a Journal,
        haystacks: Option<&'a [Box<str>]>,
        filter: &'a JournalFilter,
    ) -> Self {
        match &filter.search {
            Search::None => Self::Everything,
            Search::Text(needle) => Self::Text { haystacks, needle },
            Search::Query(query) => Self::Query(Box::new(Selector::new(journal, &query.options))),
        }
    }

    fn matches(&self, journal: &Journal, position: u32) -> bool {
        match self {
            Self::Everything => true,
            Self::Text { haystacks, needle } => haystacks
                .and_then(|all| all.get(position as usize))
                .is_some_and(|text| text.contains(needle)),
            Self::Query(selector) => journal
                .transactions
                .get(position as usize)
                .is_some_and(|txn| selector.selects(txn)),
        }
    }
}

/// Every transaction position, in display order: date descending, then
/// `tindex` descending.
#[must_use]
pub fn display_order(journal: &Journal) -> Vec<u32> {
    let txns = &journal.transactions;
    let mut order: Vec<u32> = (0..txns.len())
        .map(|at| u32::try_from(at).unwrap_or(u32::MAX))
        .collect();
    order.sort_by(|a, b| {
        let (a, b) = (&txns[*a as usize], &txns[*b as usize]);
        b.date.cmp(&a.date).then_with(|| b.index.0.cmp(&a.index.0))
    });
    order
}

/// The positions in `order` that `filter` keeps, still in `order`'s order.
///
/// `haystacks` (one per transaction, indexed by position) is consulted only
/// when the search is plain text ([`JournalFilter::searches_text`]), so a
/// caller may build it lazily and pass `None` otherwise.
#[must_use]
pub fn filter_positions(
    journal: &Journal,
    order: &[u32],
    haystacks: Option<&[Box<str>]>,
    filter: &JournalFilter,
) -> Vec<u32> {
    let matcher = Matcher::of(journal, haystacks, filter);
    order
        .iter()
        .copied()
        .filter(|position| keeps(journal, &matcher, filter, *position))
        .collect()
}

/// Whether each transaction, by position, is kept by `filter` — the
/// predicate [`filter_positions`] applies, as a lookup table.
///
/// `haystacks` as for [`filter_positions`].
#[must_use]
pub fn kept_mask(
    journal: &Journal,
    haystacks: Option<&[Box<str>]>,
    filter: &JournalFilter,
) -> Vec<bool> {
    let matcher = Matcher::of(journal, haystacks, filter);
    (0..journal.transactions.len())
        .map(|at| {
            keeps(
                journal,
                &matcher,
                filter,
                u32::try_from(at).unwrap_or(u32::MAX),
            )
        })
        .collect()
}

fn keeps(journal: &Journal, matcher: &Matcher<'_>, filter: &JournalFilter, position: u32) -> bool {
    let txn = &journal.transactions[position as usize];
    filter
        .from
        .as_deref()
        .is_none_or(|from| txn.date.as_str() >= from)
        && filter
            .to
            .as_deref()
            .is_none_or(|to| txn.date.as_str() <= to)
        && (filter.accounts.is_empty() && filter.within.is_none() || {
            let counted = filter.counted(journal, position);
            (0..txn.postings.len()).any(|k| counted.posting(k).is_some())
        })
        && matcher.matches(journal, position)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOKS: &str = "\
2026-01-05 * Coffee Shop | latte
    expenses:food:coffee     $4.50
    assets:checking

2026-01-10 Rent
    expenses:rent      $1,200.00
    assets:checking

2026-02-01 Salary
    assets:checking    $3,000.00  ; project:alpha
    income:salary

2026-02-14 ! Dinner
    expenses:food     $250.00
    liabilities:card

2026-03-31 Closing  ; clopen:2026
    equity:closing   $10
    assets:checking
";

    const TODAY: &str = "2026-03-15";

    fn filter(search: &str) -> JournalFilter {
        JournalFilter::new(None, None, Vec::new(), search, TODAY)
            .unwrap_or_else(|e| panic!("{search}: {e}"))
    }

    /// The descriptions `search` keeps, in journal order.
    fn kept(search: &str) -> Vec<String> {
        let journal =
            crate::parse::parse_journal(BOOKS, "t.journal").unwrap_or_else(|e| panic!("{e}"));
        let order: Vec<u32> = (0..5).collect();
        filter_positions(&journal, &order, None, &filter(search))
            .into_iter()
            .map(|at| journal.transactions[at as usize].description.clone())
            .collect()
    }

    #[test]
    fn a_word_with_a_query_prefix_makes_a_query() {
        for (text, query) in [
            ("amt:>200", true),
            ("coffee amt:>5", true),
            ("not:tag:clopen", true),
            ("not:food", true),
            ("'desc:team lunch'", true),
            ("\"payee:coffee shop\"", true),
            ("::lunch", true),
            ("find:lunch", true),
            ("date:lastmonth", true),
            ("coffee", false),
            ("assets:bank", false),
            ("Re: invoice", false),
            ("https://example.com", false),
            ("$4.50", false),
            ("", false),
        ] {
            assert_eq!(is_query(text), query, "{text}");
        }
    }

    /// Each expectation is what `hledger print QUERY --today 2026-03-15`
    /// printed on these books (hledger 2.0.99, 2026-12-22).
    #[test]
    fn a_query_keeps_what_hledger_print_shows() {
        let checked: &[(&str, &[&str])] = &[
            ("amt:>200", &["Rent", "Salary", "Dinner"]),
            ("amt:<-1000", &["Rent", "Salary"]),
            ("amt:>+200", &["Rent", "Salary", "Dinner"]),
            (
                "amt:<+0",
                &["Coffee Shop | latte", "Rent", "Salary", "Dinner", "Closing"],
            ),
            ("desc:coffee amt:<10", &["Coffee Shop | latte"]),
            (
                "not:tag:clopen",
                &["Coffee Shop | latte", "Rent", "Salary", "Dinner"],
            ),
            ("food amt:>100", &["Dinner"]),
            ("not:food", &["Rent", "Salary", "Closing"]),
            ("desc:coffee", &["Coffee Shop | latte"]),
            ("payee:'coffee shop'", &["Coffee Shop | latte"]),
            ("'desc:coffee shop'", &["Coffee Shop | latte"]),
            ("not:desc:\"coffee shop\" food", &["Dinner"]),
            // A quote nothing closes is a character: no description holds it.
            ("desc:'coffee", &[]),
            ("status:*", &["Coffee Shop | latte"]),
            ("not:status:", &["Coffee Shop | latte", "Dinner"]),
            ("tag:project", &["Salary"]),
            ("date:2026-02", &["Salary", "Dinner"]),
            ("date:lastmonth", &["Salary", "Dinner"]),
            ("cur:\\$ date:2026-01", &["Coffee Shop | latte", "Rent"]),
            ("::1,200", &["Rent"]),
            ("::4.5", &["Coffee Shop | latte"]),
            ("::-4.50", &["Coffee Shop | latte"]),
            ("::\\$-1", &["Rent", "Closing"]),
            ("::lastmonth", &["Salary", "Dinner"]),
            ("find:feb", &["Salary", "Dinner"]),
            ("::alpha", &["Salary"]),
            ("::clopen", &["Closing"]),
            ("not:::food", &["Rent", "Salary", "Closing"]),
            (
                "expr:'food or rent'",
                &["Coffee Shop | latte", "Rent", "Dinner"],
            ),
            ("any:'checking and amt:>0'", &["Salary"]),
            (
                "all:'not equity'",
                &["Coffee Shop | latte", "Rent", "Salary", "Dinner"],
            ),
        ];
        for (search, descriptions) in checked {
            assert_eq!(kept(search), *descriptions, "{search}");
        }
    }

    #[test]
    fn plain_text_is_found_anywhere_without_haystacks_finding_nothing() {
        // Text needs the haystacks; without them nothing is found, while a
        // query never reads them.
        assert!(kept("coffee").is_empty());
        assert_eq!(filter("  Coffee ").search(), "coffee");
        assert!(filter("coffee").searches_text());
        assert!(!filter("desc:coffee").searches_text());
        assert_eq!(filter(" desc:Coffee ").search(), "desc:Coffee");
    }

    #[test]
    fn a_query_it_cant_read_says_why() {
        for (search, why) in [
            ("amt:>lots", "is not an amount"),
            ("inacct:assets", "not supported"),
            ("expr:'(food'", "never closed"),
            ("status:x", "not a status"),
        ] {
            let error = JournalFilter::new(None, None, Vec::new(), search, TODAY)
                .expect_err(search)
                .to_string();
            assert!(error.contains(why), "{search}: {error}");
        }
    }

    #[test]
    fn the_same_query_on_another_day_is_another_filter() {
        let other = JournalFilter::new(None, None, Vec::new(), "date:lastmonth", "2026-04-15")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(filter("date:lastmonth"), other);
        assert_eq!(filter("date:lastmonth"), filter("date:lastmonth"));
    }

    /// The account a view of `accounts` and `search` is a register of.
    fn register(accounts: &[&str], search: &str) -> Option<String> {
        let books = format!(
            "{BOOKS}
2026-04-01 Bike
    expenses:fun             $300
    assets:bank one:joint   $-200
    assets:bank one:own     $-100

2026-04-03 Petty cash
    assets:petty        $20
    assets:petty:tin    $30
    assets:checking

2026-04-02 Move
    assets:bank two:own      $500
    assets:checking
"
        );
        let journal =
            crate::parse::parse_journal(&books, "t.journal").unwrap_or_else(|e| panic!("{e}"));
        let accounts = accounts.iter().map(ToString::to_string);
        JournalFilter::new(None, None, accounts, search, TODAY)
            .unwrap_or_else(|e| panic!("{search}: {e}"))
            .register_account(&Classes::of(&journal))
    }

    #[test]
    fn a_view_of_one_asset_or_liability_account_is_its_register() {
        for (accounts, search, of) in [
            (&["assets:checking"][..], "", Some("assets:checking")),
            (&["liabilities:card"], "", Some("liabilities:card")),
            // With everything below it, chosen on its own or too.
            (&["assets:bank one"], "", Some("assets:bank one")),
            (
                &["assets:bank one:own", "assets:bank one"],
                "",
                Some("assets:bank one"),
            ),
            (&["assets"], "", Some("assets")),
            // What else the search asks for is no matter.
            (&["assets:checking"], "acct:food", Some("assets:checking")),
            (&["assets:checking"], "rent", Some("assets:checking")),
            (&["assets:checking", "liabilities:card"], "", None),
            (&["assets:bank one:own", "assets:bank one:joint"], "", None),
            // Categories are what such a list is read for.
            (&["expenses:food"], "", None),
            (&["income:salary"], "", None),
            (&["equity:closing"], "", None),
            (&[], "", None),
        ] {
            assert_eq!(
                register(accounts, search).as_deref(),
                of,
                "{accounts:?} {search}"
            );
        }
    }

    #[test]
    fn a_search_that_names_one_account_shows_its_register() {
        for (search, of) in [
            ("acct:checking", Some("assets:checking")),
            ("acct:^assets:checking(:|$)", Some("assets:checking")),
            ("checking amt:>200", Some("assets:checking")),
            ("acct:checking payee:rent", Some("assets:checking")),
            ("acct:'bank one'", Some("assets:bank one")),
            ("acct:one:own", Some("assets:bank one:own")),
            ("acct:assets", Some("assets")),
            ("'acct:^assets:bank one(:|$)'", Some("assets:bank one")),
            ("acct:^assets:petty(:|$)", Some("assets:petty")),
            ("acct:assets:petty:tin$", Some("assets:petty:tin")),
            (
                "acct:assets:checking not:acct:food",
                Some("assets:checking"),
            ),
            // Two accounts, though both are in `assets`.
            ("acct:bank", None),
            ("acct:own", None),
            ("acct:checking acct:card", None),
            ("expr:'acct:checking AND acct:food'", None),
            // The parent alone, or not all that is below it.
            ("acct:^assets:petty$", None),
            ("acct:assets:petty not:acct:tin", None),
            ("acct:food", None),
            ("acct:nosuch", None),
            ("not:acct:checking", None),
            ("expr:'acct:checking OR payee:rent'", None),
            ("payee:rent", None),
            ("amt:>200", None),
            // Found as text anywhere.
            ("checking", None),
            ("assets:checking", None),
        ] {
            assert_eq!(register(&[], search).as_deref(), of, "{search}");
        }
    }
}
