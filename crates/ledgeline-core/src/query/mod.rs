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
//! - `expr:`, `any:` and `all:` hold a boolean query: terms joined by `and`,
//!   `or` and `not` and grouped by parentheses ([`parse`]). `any:` matches a
//!   posting when one posting of its transaction (it or a sibling) matches
//!   the whole of it, `all:` when every one does. So a query is a tree, as
//!   hledger 2's is ([`tree`]), and each question below is the hledger
//!   function of the same name over it.
//! - `find:REGEX` (or `::REGEX`) — a case-insensitive pattern over a
//!   posting's texts (account names, comment, tags, its amount as hledger
//!   shows it on one line) and its transaction's (description, code,
//!   comment, tags). A pattern that also reads as a period matches a date in
//!   it too. Checked with hledger 2.0.99 `reg` and `print`.
//! - `change:` and `balance:` — amount tests on report rows, not postings:
//!   they match every posting, and [`Query::rows`] holds them for the report
//!   to apply after adding up ([`RowQuery`]). As in hledger, only top-level
//!   AND-ed terms (negated or not) are allowed.
//!
//! # What is refused, and how
//!
//! A period or depth inside a boolean query, hledger's
//! `inacct:`/`inacctonly:` register options, `change:`/`balance:` under an
//! OR, a negated group, `any:` or `all:`, relative dates (they need a
//! "today") and a regex the `regex` crate cannot compile are not guessed
//! at. The query
//! is [`Query::unsupported`] and says why; a rule holding one is kept, shown
//! and never fires — the same "still parsed, still carried, locked" contract
//! period expressions have. A query this module misread would
//! silently move money, which is worse than a rule that visibly does nothing.

mod parse;
mod rows;
mod tree;

use std::collections::BTreeSet;

use regex::Regex;

use crate::lots::config::AcctType;
use crate::model::{Amount, Journal, Posting, Transaction};

use parse::Reader;
pub(crate) use parse::{Names, PREFIXES, ReportTerm, pattern, report_term, tokens, words};
pub use rows::RowQuery;
pub(crate) use tree::Sight;
use tree::{Node, Seen, Term};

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
    /// The query without its `change:` and `balance:` terms, which are in
    /// `rows`.
    compiled: Result<Node, String>,
    rows: RowQuery,
}

impl PartialEq for Query {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for Query {}

/// The query of `terms`, each a word of it: hledger's `parseQueryList`; its
/// `change:` and `balance:` terms apart.
fn compile(terms: &[String], reader: Reader<'_>) -> (Result<Node, String>, RowQuery) {
    match compile_tree(terms, reader).and_then(rows::split) {
        Ok((rows, node)) => (Ok(node), rows),
        Err(why) => (Err(why), RowQuery::default()),
    }
}

fn compile_tree(terms: &[String], reader: Reader<'_>) -> Result<Node, String> {
    let nodes = terms
        .iter()
        .enumerate()
        .map(|(at, term)| {
            parse::term(term, reader).map_err(|why| parse::with_quote_hint(why, &terms[at..]))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(tree::combine_by_type(nodes))
}

impl Query {
    /// Parse `raw`. Infallible: a query this module cannot read is
    /// [`unsupported`](Self::unsupported), with the reason.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let raw = raw.trim().to_string();
        let (compiled, rows) = compile(&tokens(&raw), Reader::default());
        Self {
            raw,
            compiled,
            rows,
        }
    }

    /// A query from terms already split, as a command line's arguments are:
    /// each term is one word however many spaces it holds, and quotes in it
    /// are literal. Infallible, as [`Query::parse`].
    #[must_use]
    pub fn from_terms<S: AsRef<str>>(terms: &[S]) -> Self {
        Self::from_terms_with(terms, Reader::default())
    }

    /// [`Query::from_terms`] on `today`, which places a `find:` term's
    /// period when it names one relative to the day (`::lastmonth`).
    #[must_use]
    pub fn from_terms_on<S: AsRef<str>>(terms: &[S], today: &str) -> Self {
        let reader = Reader {
            today: Some(today),
            ..Reader::default()
        };
        Self::from_terms_with(terms, reader)
    }

    /// [`Query::from_terms_on`], where a bare word also picks the commodities
    /// `names` says it is the name of. Not hledger's reading, but it reads as
    /// the word's account term does everywhere else: several are ORed.
    #[must_use]
    pub(crate) fn from_terms_naming<S: AsRef<str>>(
        terms: &[S],
        today: &str,
        names: Names<'_>,
    ) -> Self {
        let reader = Reader {
            today: Some(today),
            names: Some(names),
        };
        Self::from_terms_with(terms, reader)
    }

    fn from_terms_with<S: AsRef<str>>(terms: &[S], reader: Reader<'_>) -> Self {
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
        let (compiled, rows) = compile(&terms, reader);
        Self {
            raw,
            compiled,
            rows,
        }
    }

    /// The query as written.
    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// The query's `change:` and `balance:` terms, which a report tests its
    /// rows by after adding them up; every other question here leaves them
    /// out, as hledger matches every posting by them.
    #[must_use]
    pub fn rows(&self) -> &RowQuery {
        &self.rows
    }

    /// Why this query cannot be evaluated, or `None` when it can.
    #[must_use]
    pub fn unsupported(&self) -> Option<&str> {
        self.compiled.as_ref().err().map(String::as_str)
    }

    /// Whether `commodity` passes this query's `cur:` terms (`not:cur:`
    /// negated) and its `amt:` terms that name a commodity (`amt:>$50`
    /// admits only `$`; negated, it narrows nothing), every other term
    /// passing. A query with neither, or one that can't be evaluated, passes
    /// everything: it is for reports that filter amounts by commodity after
    /// they are computed, as hledger shows only the matching commodity's
    /// amounts for both.
    #[must_use]
    pub fn admits_commodity(&self, commodity: &str) -> bool {
        fn go(node: &Node, commodity: &str) -> bool {
            match node {
                Node::Any | Node::None => true,
                Node::Term(Term::Cur(pattern)) => pattern.is_match(commodity),
                Node::Term(Term::Amt(test)) => test
                    .commodity
                    .as_ref()
                    .is_none_or(|symbol| symbol == commodity),
                Node::Term(_) => true,
                Node::Not(q) => match &**q {
                    Node::Term(Term::Cur(pattern)) => !pattern.is_match(commodity),
                    _ => true,
                },
                Node::Or(qs) => qs.iter().any(|q| go(q, commodity)),
                Node::And(qs) | Node::AnyPosting(qs) | Node::AllPostings(qs) => {
                    qs.iter().all(|q| go(q, commodity))
                }
            }
        }
        self.compiled
            .as_ref()
            .ok()
            .is_none_or(|node| go(node, commodity))
    }

    /// Whether every term of this query is a `cur:` term (or it is empty).
    #[must_use]
    pub fn only_commodities(&self) -> bool {
        fn go(node: &Node) -> bool {
            match node {
                Node::Any | Node::Term(Term::Cur(_)) => true,
                Node::Not(q) => go(q),
                Node::And(qs) | Node::Or(qs) => qs.iter().all(go),
                _ => false,
            }
        }
        self.compiled.as_ref().is_ok_and(go)
    }

    /// Whether every term of this query is an account, `type:` or `tag:` term.
    #[must_use]
    pub(crate) fn only_accounts(&self) -> bool {
        fn go(node: &Node) -> bool {
            match node {
                Node::Any
                | Node::None
                | Node::Term(Term::Acct(_) | Term::Type(_) | Term::Tag(..)) => true,
                Node::Not(q) => go(q),
                Node::And(qs) | Node::Or(qs) => qs.iter().all(go),
                Node::Term(_) | Node::AnyPosting(_) | Node::AllPostings(_) => false,
            }
        }
        self.compiled.as_ref().is_ok_and(go)
    }

    /// Whether the query picks an account by its name, when it names any one
    /// way: an `acct:` term or a bare word that every match has to pass, or
    /// several that are alternatives, as hledger reads them, less those it rules
    /// out (`not:acct:`). `None` when it names none, or asks for two at once
    /// (`expr:'acct:a AND acct:b'`).
    #[must_use]
    pub(crate) fn names_account(&self) -> Option<impl Fn(&str) -> bool> {
        fn names(node: &Node) -> bool {
            match node {
                Node::Term(Term::Acct(_)) => true,
                Node::Or(qs) => qs.iter().all(names),
                _ => false,
            }
        }
        let required = match self.compiled.as_ref().ok()? {
            Node::And(qs) => qs.as_slice(),
            node => std::slice::from_ref(node),
        };
        if required.iter().filter(|node| names(node)).count() != 1 {
            return None;
        }
        let terms: Vec<&Node> = required
            .iter()
            .filter(|node| names(node) || matches!(node, Node::Not(inner) if names(inner)))
            .collect();
        Some(move |account: &str| {
            terms
                .iter()
                .all(|node| tree::account_matches(node, account, &[], None))
        })
    }

    /// Whether every term of this query is an account, `type:`, `tag:` or
    /// `cur:` term: what an account and a commodity in it can be asked
    /// ([`Self::matches_commodity_of`]).
    #[must_use]
    pub(crate) fn only_accounts_and_commodities(&self) -> bool {
        fn go(node: &Node) -> bool {
            match node {
                Node::Any
                | Node::None
                | Node::Term(
                    Term::Acct(_) | Term::Named(..) | Term::Type(_) | Term::Tag(..) | Term::Cur(_),
                ) => true,
                Node::Not(q) => go(q),
                Node::And(qs) | Node::Or(qs) => qs.iter().all(go),
                Node::Term(_) | Node::AnyPosting(_) | Node::AllPostings(_) => false,
            }
        }
        self.compiled.as_ref().is_ok_and(go)
    }

    /// Whether this query asks a posting's commodity: it has a `cur:` term, or
    /// a bare word that names one.
    #[must_use]
    pub(crate) fn reads_commodities(&self) -> bool {
        self.compiled.as_ref().is_ok_and(|node| {
            tree::has_term(node, &|term| matches!(term, Term::Cur(_) | Term::Named(..)))
        })
    }

    /// The bare words of this query that name commodities, each with those it
    /// names ([`Self::from_terms_naming`]).
    pub(crate) fn named(&self) -> Vec<(&Regex, &BTreeSet<String>)> {
        fn go<'n>(node: &'n Node, found: &mut Vec<(&'n Regex, &'n BTreeSet<String>)>) {
            match node {
                Node::Term(Term::Named(word, commodities)) => found.push((word, commodities)),
                Node::Not(q) => go(q, found),
                Node::And(qs) | Node::Or(qs) | Node::AnyPosting(qs) | Node::AllPostings(qs) => {
                    qs.iter().for_each(|q| go(q, found));
                }
                Node::Any | Node::None | Node::Term(_) => {}
            }
        }
        let mut found = Vec::new();
        if let Ok(node) = &self.compiled {
            go(node, &mut found);
        }
        found
    }

    /// Whether this query has a `find:` term, which reads amounts as
    /// hledger shows them (so in the commodities' styles).
    #[must_use]
    pub fn finds(&self) -> bool {
        self.compiled
            .as_ref()
            .is_ok_and(|node| tree::has_term(node, &|term| matches!(term, Term::Find(..))))
    }

    /// Whether this query reads a posting's amounts (it holds a `cur:`,
    /// `amt:` or `find:` term).
    #[must_use]
    pub(crate) fn reads_amounts(&self) -> bool {
        self.compiled.as_ref().is_ok_and(|node| {
            tree::has_term(node, &|term| {
                matches!(
                    term,
                    Term::Cur(_) | Term::Named(..) | Term::Amt(_) | Term::Find(..)
                )
            })
        })
    }

    /// Whether this query reads the tags a posting inherits (it holds a
    /// `tag:` or `find:` term), so they are worth gathering.
    #[must_use]
    pub(crate) fn reads_tags(&self) -> bool {
        self.compiled.as_ref().is_ok_and(|node| {
            tree::has_term(node, &|term| matches!(term, Term::Tag(..) | Term::Find(..)))
        })
    }

    /// Whether this query reads a posting's siblings (it holds `any:` or
    /// `all:`), so matching one asks about the others of its transaction.
    #[must_use]
    pub fn reads_siblings(&self) -> bool {
        fn go(node: &Node) -> bool {
            match node {
                Node::AnyPosting(_) | Node::AllPostings(_) => true,
                Node::Not(q) => go(q),
                Node::And(qs) | Node::Or(qs) => qs.iter().any(go),
                Node::Any | Node::None | Node::Term(_) => false,
            }
        }
        self.compiled.as_ref().is_ok_and(go)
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
        let inherited = |posting: &Posting| {
            crate::wire::inherited_account_tags(&posting.account, &account_tags)
        };
        journal
            .transactions
            .iter()
            .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
            .filter(|(txn, posting)| {
                posting.generated.is_none() && self.matches(txn, posting, &inherited)
            })
            .collect()
    }

    /// Whether this query matches `posting` of `txn` (hledger's
    /// `matchesPostingExtra`). `inherited` gives the tags a posting inherits
    /// beyond its own and its transaction's (its account's and commodity's);
    /// a `type:` term finds the account's declared type there, so leaving
    /// them out reads every account's type from its name alone. It is asked
    /// for `posting` and, for `any:` and `all:`, for its siblings. An
    /// unsupported query matches nothing.
    #[must_use]
    pub fn matches(
        &self,
        txn: &Transaction,
        posting: &Posting,
        inherited: &dyn Fn(&Posting) -> Vec<(String, String)>,
    ) -> bool {
        let tags = inherited(posting);
        let sight = Sight {
            inherited,
            names: &|_, posting| vec![posting.account.0.clone()],
            type_of: &account_type,
            styles: None,
        };
        self.matches_as(txn, posting, &tags, &[&posting.account.0], &sight)
    }

    /// [`Self::matches`] for a posting that goes by several account names,
    /// `inherited` being its inherited tags; `sight` says how to read each
    /// sibling (for `any:` and `all:`) and every account's type. Account
    /// terms (bare words, `acct:`) and `type:` terms match when any of
    /// `accounts` does. This is how hledger 2.0.99 matches a posting under
    /// `--pivot` (its pivoted name, or its own account), checked 2026-12-19.
    #[must_use]
    pub(crate) fn matches_as(
        &self,
        txn: &Transaction,
        posting: &Posting,
        inherited: &[(String, String)],
        accounts: &[&str],
        sight: &Sight<'_>,
    ) -> bool {
        let Ok(node) = &self.compiled else {
            return false;
        };
        let seen = Seen {
            posting,
            inherited,
            names: accounts,
        };
        tree::posting_matches(node, txn, &seen, sight)
    }

    /// Whether the query's `status:` and `real:` terms keep `posting` of
    /// `txn`, every other term (and every negated one) set aside: hledger's
    /// `filterQuery queryIsReal/queryIsStatus`, as its `aregister` narrows
    /// the account's postings before picking the transactions that have
    /// one. An unsupported query keeps nothing.
    #[must_use]
    pub(crate) fn status_and_real_keep(&self, txn: &Transaction, posting: &Posting) -> bool {
        let Ok(node) = &self.compiled else {
            return false;
        };
        let kept = tree::filter_query(node, &|q| {
            matches!(q, Node::Term(Term::Status(_) | Term::Real(_)))
        });
        let sight = Sight {
            inherited: &|_| Vec::new(),
            names: &|_, posting| vec![posting.account.0.clone()],
            type_of: &|_, _| None,
            styles: None,
        };
        let seen = Seen {
            posting,
            inherited: &[],
            names: &[&posting.account.0],
        };
        tree::posting_matches(&kept, txn, &seen, &sight)
    }

    /// This query's `amt:` and `cur:` terms (hledger's `filterQuery
    /// queryIsAmtOrCur`): what keeps a matched posting's amounts.
    fn amount_terms(&self) -> Option<Node> {
        self.compiled.as_ref().ok().map(|node| {
            tree::filter_query(node, &|q| {
                matches!(q, Node::Term(Term::Amt(_) | Term::Cur(_)))
            })
        })
    }

    /// Whether `amount` is one a report keeps of a matched posting
    /// (hledger's `filterJournalAmounts` with the query's `amt:` and `cur:`
    /// terms): a negated one keeps everything here (it only selects
    /// postings), as does every other term. Checked on hledger 2.0.99
    /// `bal`, 2026-12-19: `cur:EUR` shows only the EUR part of a posting
    /// holding EUR and $, `not:cur:EUR` leaves that posting out.
    #[must_use]
    pub fn keeps_amount(&self, amount: &Amount) -> bool {
        self.amount_terms()
            .is_none_or(|terms| tree::amount_matches(&terms, amount))
    }

    /// The rest of this query once [`Self::keeps_amount`] has picked the
    /// amounts: its `amt:` and `cur:` terms match everything, a negated one
    /// stays (hledger's `filterQuery (not . queryIsAmtOrCur)`).
    #[must_use]
    pub(crate) fn without_amount_terms(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            compiled: self.compiled.clone().map(|node| {
                tree::filter_query(&node, &|q| {
                    !matches!(q, Node::Term(Term::Amt(_) | Term::Cur(_)))
                })
            }),
            rows: self.rows.clone(),
        }
    }

    /// Whether [`Self::keeps_amount`] can leave any amount out: the query's
    /// `amt:` and `cur:` terms don't match everything. hledger then also
    /// drops a posting left with no amounts (an amountless one included).
    #[must_use]
    pub fn filters_amounts(&self) -> bool {
        self.amount_terms()
            .is_some_and(|terms| !tree::is_null(&terms))
    }

    /// Whether `amount` passes this query's `cur:` and `amt:` terms (hledger's
    /// `filterQuery` of them, then `matchesAmount`): which of a matched
    /// posting's amounts an auto posting's `*N` multiplies. An `amt:` term
    /// naming a commodity admits only that commodity's amounts. An
    /// unsupported query admits nothing.
    #[must_use]
    pub fn matches_amount(&self, amount: &Amount) -> bool {
        self.amount_terms()
            .is_some_and(|terms| tree::amount_matches(&terms, amount))
    }

    /// The terms of this query that select `balance --budget`'s goal
    /// postings (hledger's `budgetGoalQuery`): account, `type:`, `cur:`,
    /// `depth:`, `date:` and `date2:` terms, negated or not. The others
    /// (`desc:`, `payee:`, `note:`, `code:`, `tag:`, `status:`, `real:`,
    /// `amt:`) describe actual transactions, which goal transactions are not.
    /// Checked on hledger 2.0.99, 2026-12-20. Its text is this query's.
    #[must_use]
    pub(crate) fn goal_terms(&self) -> Self {
        fn selects_account_or_period(node: &Node) -> bool {
            match node {
                Node::Term(
                    Term::Acct(_)
                    | Term::Depth(_)
                    | Term::Type(_)
                    | Term::Date(..)
                    | Term::Date2(..)
                    | Term::Cur(_),
                )
                | Node::None => true,
                Node::Not(q) => selects_account_or_period(q),
                _ => false,
            }
        }
        Self {
            raw: self.raw.clone(),
            compiled: self
                .compiled
                .as_ref()
                .map(|node| tree::filter_query(node, &selects_account_or_period))
                .map_err(Clone::clone),
            // Goals are not rows of the report.
            rows: RowQuery::default(),
        }
    }

    /// Whether the account `name` (whose declaration and ancestors' carry
    /// `tags`, most specific first; whose type is `ty`) passes this query's
    /// account, `type:` and `tag:` terms, negated ones included; every other
    /// term is ignored (hledger's `filterQueryOrNotQuery` of those terms,
    /// then `matchesAccountExtra`). `payee:` and `note:` count as tag terms,
    /// as in hledger, and no account passes one. hledger's `--declared` lists
    /// the declared accounts this accepts. An unsupported query matches
    /// nothing.
    #[must_use]
    pub(crate) fn matches_account(
        &self,
        name: &str,
        tags: &[(String, String)],
        ty: Option<AcctType>,
    ) -> bool {
        let Ok(node) = &self.compiled else {
            return false;
        };
        let kept = tree::filter_query_or_not(node, &|q| {
            matches!(
                q,
                Node::Term(
                    Term::Acct(_) | Term::Type(_) | Term::Tag(..) | Term::Payee(_) | Term::Note(_)
                )
            )
        });
        tree::account_matches(&kept, name, tags, ty)
    }

    /// Whether a posting of `commodity` to the account `name` passes this
    /// query by those two alone: [`Self::matches`] for a query that is
    /// [`only_accounts_and_commodities`](Self::only_accounts_and_commodities).
    /// `tags` are the ones such a posting inherits from its account and its
    /// commodity, and `ty` is the account's type.
    #[must_use]
    pub(crate) fn matches_commodity_of(
        &self,
        name: &str,
        commodity: &str,
        tags: &[(String, String)],
        ty: Option<AcctType>,
    ) -> bool {
        fn go(node: &Node, commodity: &str, account: &dyn Fn(&Node) -> bool) -> bool {
            let each = |q: &Node| go(q, commodity, account);
            match node {
                Node::Term(Term::Cur(pattern)) => pattern.is_match(commodity),
                Node::Term(Term::Named(_, commodities)) if commodities.contains(commodity) => true,
                Node::Not(q) => !each(q),
                Node::And(qs) => qs.iter().all(each),
                Node::Or(qs) => qs.iter().any(each),
                node => account(node),
            }
        }
        self.compiled.as_ref().is_ok_and(|node| {
            go(node, commodity, &|node| {
                tree::account_matches(node, name, tags, ty)
            })
        })
    }

    /// Whether this query matches `txn` as a whole, as hledger's `print`
    /// selects transactions (`matchesTransactionExtra`). Verified on hledger
    /// 2.0.99, 2026-12-19:
    ///
    /// - Account, `amt:`, `cur:` and `type:` terms match when ANY posting
    ///   does, so `not:assets` keeps only transactions with no posting in
    ///   `assets` (not the other postings of the rest).
    /// - `tag:` sees the transaction's tags and every posting's (with the
    ///   tags each inherits, from `sight`).
    /// - `status:` (and `-C`/`-P`/`-U`) is the transaction's own mark;
    ///   postings' marks don't count.
    /// - `real:` (and `-R`) asks whether the transaction has a real posting:
    ///   `real:0` keeps only all-virtual transactions.
    /// - `date:` and `date2:` are the transaction's dates (not a posting's
    ///   `date:` tag); `depth:` matches when some posting's account is that
    ///   shallow.
    /// - `any:` and `all:` ask whether one posting, or every one, matches.
    /// - `type:` reads each account's type, and `find:` each amount, as
    ///   `sight` says.
    ///
    /// An unsupported query matches nothing.
    #[must_use]
    pub(crate) fn matches_transaction(&self, txn: &Transaction, sight: &Sight<'_>) -> bool {
        self.compiled
            .as_ref()
            .is_ok_and(|node| tree::transaction_matches(node, txn, sight))
    }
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

#[cfg(test)]
mod tests;
