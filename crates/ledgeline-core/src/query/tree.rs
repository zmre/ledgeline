//! A query as hledger 2 holds it: a tree of terms joined by `not`, `and`,
//! `or`, `any:` and `all:` (hledger's `Query`), and what each of hledger's
//! matching functions makes of it. Every function here is named for the
//! hledger one it follows, in `Hledger.Query` (hledger 2.0.99).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use crate::decimal::Dec;
use crate::lots::config::AcctType;
use crate::model::{
    Amount, AmountStyle, Commodity, CostKind, Generated, Posting, PostingType, Status, Transaction,
};

/// One query: hledger's `Query`.
#[derive(Debug, Clone)]
pub(super) enum Node {
    /// Matches everything.
    Any,
    /// Matches nothing.
    None,
    Term(Term),
    Not(Box<Node>),
    And(Vec<Node>),
    Or(Vec<Node>),
    /// `any:`: one posting of the transaction matches every one of these.
    AnyPosting(Vec<Node>),
    /// `all:`: every posting of the transaction (one or more) matches every
    /// one of these.
    AllPostings(Vec<Node>),
}

/// One query term.
#[derive(Debug, Clone)]
pub(super) enum Term {
    Acct(Regex),
    /// A bare word that names commodities too, where it is read as doing so
    /// ([`super::Query::from_terms_naming`]; not hledger's): an account it is
    /// in the name of, or any of them.
    Named(Regex, BTreeSet<String>),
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
    /// `find:` (`::`): a pattern any text of a posting or its transaction
    /// may hold, and the period it also names, if it is one.
    Find(Regex, Option<Span>),
    /// `change:`: a report row's (or entry's) change, tested after adding
    /// up; it matches every posting ([`super::rows`]).
    Change(AmountTest),
    /// `balance:`: a report row's balance after it, likewise.
    Balance(AmountTest),
}

/// A period's `[start, end)`, either end open.
pub(super) type Span = (Option<String>, Option<String>);

/// Two queries are the same when they are written the same way: hledger's
/// derived `Eq`, a regex standing for its pattern.
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Any, Self::Any) | (Self::None, Self::None) => true,
            (Self::Term(a), Self::Term(b)) => a == b,
            (Self::Not(a), Self::Not(b)) => a == b,
            (Self::And(a), Self::And(b))
            | (Self::Or(a), Self::Or(b))
            | (Self::AnyPosting(a), Self::AnyPosting(b))
            | (Self::AllPostings(a), Self::AllPostings(b)) => a == b,
            _ => false,
        }
    }
}

impl PartialEq for Term {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Regex, b: &Regex| a.as_str() == b.as_str();
        match (self, other) {
            (Self::Acct(a), Self::Acct(b))
            | (Self::Desc(a), Self::Desc(b))
            | (Self::Payee(a), Self::Payee(b))
            | (Self::Note(a), Self::Note(b))
            | (Self::Code(a), Self::Code(b))
            | (Self::Cur(a), Self::Cur(b)) => same(a, b),
            (Self::Named(a, x), Self::Named(b, y)) => same(a, b) && x == y,
            (Self::Tag(a, x), Self::Tag(b, y)) => {
                same(a, b)
                    && match (x, y) {
                        (None, None) => true,
                        (Some(x), Some(y)) => same(x, y),
                        _ => false,
                    }
            }
            (Self::Amt(a), Self::Amt(b)) => a == b,
            (Self::Status(a), Self::Status(b)) => a == b,
            (Self::Real(a), Self::Real(b)) => a == b,
            (Self::Depth(a), Self::Depth(b)) => a == b,
            (Self::Date(a, x), Self::Date(b, y)) | (Self::Date2(a, x), Self::Date2(b, y)) => {
                a == b && x == y
            }
            (Self::Type(a), Self::Type(b)) => a == b,
            (Self::Find(a, x), Self::Find(b, y)) => same(a, b) && x == y,
            (Self::Change(a), Self::Change(b)) | (Self::Balance(a), Self::Balance(b)) => a == b,
            _ => false,
        }
    }
}

/// An `amt:` comparison.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AmountTest {
    /// The orderings of `quantity.cmp(n)` that pass (`<=` is two).
    pub(super) accept: (Ordering, Option<Ordering>),
    /// Signed, or by magnitude.
    pub(super) signed: bool,
    pub(super) n: Dec,
    /// Only amounts in this commodity are compared (`amt:>$50`).
    pub(super) commodity: Option<String>,
}

impl AmountTest {
    pub(super) fn accepts(&self, quantity: Dec) -> bool {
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

    /// hledger's `matchesAmount` for an `Amt` term: the amount is in the
    /// term's commodity (when it names one) and passes the comparison.
    fn admits(&self, amount: &Amount) -> bool {
        self.admits_quantity(&amount.commodity.0, amount.quantity)
    }

    /// [`Self::admits`] for `quantity` of `commodity`.
    pub(super) fn admits_quantity(&self, commodity: &str, quantity: Dec) -> bool {
        self.commodity
            .as_ref()
            .is_none_or(|symbol| symbol == commodity)
            && self.accepts(quantity)
    }
}

/// A set of hledger account type letters, as `type:` reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TypeMask(u16);

impl TypeMask {
    const LETTERS: &'static str = "alerxcvgum";

    pub(super) fn parse(value: &str) -> Option<Self> {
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
    pub(super) fn admits(self, ty: AcctType) -> bool {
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

// --- building and rewriting -------------------------------------------------

/// hledger's `combineQueriesByType`: the account terms ORed, the
/// description terms ORed, the status terms ORed, and those three groups
/// and every other term ANDed.
pub(super) fn combine_by_type(nodes: Vec<Node>) -> Node {
    let (mut accounts, mut descriptions, mut statuses, mut others) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for node in nodes {
        match node {
            Node::Term(Term::Acct(_) | Term::Named(..)) => accounts.push(node),
            Node::Term(Term::Desc(_)) => descriptions.push(node),
            Node::Term(Term::Status(_)) => statuses.push(node),
            other => others.push(other),
        }
    }
    let mut all = vec![
        Node::Or(accounts),
        Node::Or(descriptions),
        Node::Or(statuses),
    ];
    all.extend(others);
    simplify(Node::And(all))
}

/// hledger's `simplifyQuery`, applied until nothing changes.
pub(super) fn simplify(node: Node) -> Node {
    let mut node = node;
    loop {
        let next = simplify_once(node.clone());
        if next == node {
            return node;
        }
        node = next;
    }
}

fn simplify_once(node: Node) -> Node {
    match node {
        Node::And(qs) if qs.is_empty() => Node::Any,
        Node::And(mut qs) if qs.len() == 1 => simplify_once(qs.remove(0)),
        Node::And(qs) if all_same(&qs) => simplify_once(qs.into_iter().next().unwrap_or(Node::Any)),
        Node::And(qs) if qs.contains(&Node::None) => Node::None,
        Node::And(qs) if qs.iter().all(is_date) => intersect_dates(&qs),
        Node::And(qs) => {
            let (dates, others): (Vec<Node>, Vec<Node>) = qs
                .into_iter()
                .filter(|q| *q != Node::Any)
                .partition(is_date);
            Node::And(dates.into_iter().chain(others).map(simplify_once).collect())
        }
        Node::Or(qs) if qs.is_empty() => Node::Any,
        Node::Or(mut qs) if qs.len() == 1 => simplify(qs.remove(0)),
        Node::Or(qs) if all_same(&qs) => simplify_once(qs.into_iter().next().unwrap_or(Node::Any)),
        Node::Or(qs) if qs.contains(&Node::Any) => Node::Any,
        Node::Or(qs) => Node::Or(
            qs.into_iter()
                .filter(|q| *q != Node::None)
                .map(simplify_once)
                .collect(),
        ),
        Node::Term(Term::Date(None, None) | Term::Date2(None, None)) => Node::Any,
        other => other,
    }
}

fn all_same(qs: &[Node]) -> bool {
    qs.split_first()
        .is_none_or(|(first, rest)| rest.iter().all(|q| q == first))
}

fn is_date(node: &Node) -> bool {
    matches!(node, Node::Term(Term::Date(..)))
}

/// hledger's `spansIntersect` over date terms: the latest start, the earliest
/// end.
fn intersect_dates(qs: &[Node]) -> Node {
    let (mut start, mut end): (Option<String>, Option<String>) = (None, None);
    for q in qs {
        if let Node::Term(Term::Date(s, e)) = q {
            start = match (start, s) {
                (Some(a), Some(b)) => Some(a.max(b.clone())),
                (a, b) => a.or_else(|| b.clone()),
            };
            end = match (end, e) {
                (Some(a), Some(b)) => Some(a.min(b.clone())),
                (a, b) => a.or_else(|| b.clone()),
            };
        }
    }
    Node::Term(Term::Date(start, end))
}

/// hledger's `filterQuery`: the leaves (a negated term counts as one) that
/// pass `keep`, the others matching everything, inside the same `and`s and
/// `or`s; then simplified.
pub(super) fn filter_query(node: &Node, keep: &dyn Fn(&Node) -> bool) -> Node {
    fn go(node: &Node, keep: &dyn Fn(&Node) -> bool) -> Node {
        match node {
            Node::And(qs) => Node::And(qs.iter().map(|q| go(q, keep)).collect()),
            Node::Or(qs) => Node::Or(qs.iter().map(|q| go(q, keep)).collect()),
            q if keep(q) => q.clone(),
            _ => Node::Any,
        }
    }
    simplify(go(node, keep))
}

/// hledger's `filterQueryOrNotQuery`: as [`filter_query`], but a negated
/// term that passes `keep` is kept, negated.
pub(super) fn filter_query_or_not(node: &Node, keep: &dyn Fn(&Node) -> bool) -> Node {
    fn go(node: &Node, keep: &dyn Fn(&Node) -> bool) -> Node {
        match node {
            Node::And(qs) => Node::And(qs.iter().map(|q| simplify(go(q, keep))).collect()),
            Node::Or(qs) => Node::Or(qs.iter().map(|q| simplify(go(q, keep))).collect()),
            Node::Not(q) if keep(q) => Node::Not(Box::new(simplify(go(q, keep)))),
            q if keep(q) => q.clone(),
            _ => Node::Any,
        }
    }
    simplify(go(node, keep))
}

/// hledger's `queryIsNull`: whether this matches everything.
pub(super) fn is_null(node: &Node) -> bool {
    match node {
        Node::Any => true,
        Node::And(qs) => qs.is_empty(),
        Node::Not(q) => matches!(&**q, Node::Or(qs) if qs.is_empty()),
        _ => false,
    }
}

/// Whether some term anywhere in `node` passes `test`.
pub(super) fn has_term(node: &Node, test: &dyn Fn(&Term) -> bool) -> bool {
    match node {
        Node::Any | Node::None => false,
        Node::Term(term) => test(term),
        Node::Not(q) => has_term(q, test),
        Node::And(qs) | Node::Or(qs) | Node::AnyPosting(qs) | Node::AllPostings(qs) => {
            qs.iter().any(|q| has_term(q, test))
        }
    }
}

// --- matching -------------------------------------------------------------

/// A posting's tags beyond its own and its transaction's.
pub(crate) type Tags = [(String, String)];

/// How a query sees the postings of a transaction beyond what each holds:
/// what `any:` and `all:` read of a posting's siblings, and how every
/// posting's account type is found.
pub(crate) struct Sight<'a> {
    /// The tags a posting inherits beyond its own and its transaction's
    /// (its account's and its commodities').
    pub(crate) inherited: &'a dyn Fn(&Posting) -> Vec<(String, String)>,
    /// The account names a posting goes by: its pivoted name and its own
    /// under `--pivot`, else its own.
    pub(crate) names: &'a dyn Fn(&Transaction, &Posting) -> Vec<String>,
    /// An account's type, given the tags the posting inherits (its
    /// account's declared `type:` among them).
    pub(crate) type_of: &'a dyn Fn(&str, &Tags) -> Option<AcctType>,
    /// The commodities' display styles, as `find:` reads an amount (hledger
    /// styles every amount on reading); `None` reads each in its own.
    pub(crate) styles: Option<&'a BTreeMap<Commodity, AmountStyle>>,
}

/// One posting as a query reads it: the posting, the tags it inherits and
/// the names it goes by.
pub(super) struct Seen<'a> {
    pub(super) posting: &'a Posting,
    pub(super) inherited: &'a [(String, String)],
    pub(super) names: &'a [&'a str],
}

/// hledger's `matchesPostingExtra`: whether `node` matches `seen`, a
/// posting of `txn`.
pub(super) fn posting_matches(
    node: &Node,
    txn: &Transaction,
    seen: &Seen<'_>,
    sight: &Sight<'_>,
) -> bool {
    match node {
        Node::Any => true,
        Node::None => false,
        Node::Not(q) => !posting_matches(q, txn, seen, sight),
        Node::Or(qs) => qs.iter().any(|q| posting_matches(q, txn, seen, sight)),
        Node::And(qs) => qs.iter().all(|q| posting_matches(q, txn, seen, sight)),
        Node::AnyPosting(qs) => {
            siblings(txn, seen, sight, &mut |sibling| {
                qs.iter().all(|q| posting_matches(q, txn, sibling, sight))
            })
            .any
        }
        Node::AllPostings(qs) => {
            let tally = siblings(txn, seen, sight, &mut |sibling| {
                qs.iter().all(|q| posting_matches(q, txn, sibling, sight))
            });
            tally.seen > 0 && tally.all
        }
        Node::Term(term) => term_matches(term, txn, seen, sight),
    }
}

/// How the postings of a transaction fared against a test.
struct Tally {
    seen: usize,
    any: bool,
    all: bool,
}

/// `test` over every posting of `txn`: hledger's `matchesSiblingPostings`,
/// which reads the transaction a posting points back to. That is the one
/// hledger read, so a report's changed copy of a posting is matched as it was
/// written, and `--infer-equity`'s postings aren't there.
fn siblings(
    txn: &Transaction,
    seen: &Seen<'_>,
    sight: &Sight<'_>,
    test: &mut dyn FnMut(&Seen<'_>) -> bool,
) -> Tally {
    let mut tally = Tally {
        seen: 0,
        any: false,
        all: true,
    };
    let mut each = |sibling: &Seen<'_>| {
        let matched = test(sibling);
        tally.seen += 1;
        tally.any |= matched;
        tally.all &= matched;
    };
    for posting in &txn.postings {
        if matches!(posting.generated.as_deref(), Some(Generated::Conversion)) {
            continue;
        }
        if std::ptr::eq(posting, seen.posting) {
            each(seen);
            continue;
        }
        let inherited = (sight.inherited)(posting);
        let names = (sight.names)(txn, posting);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        each(&Seen {
            posting,
            inherited: &inherited,
            names: &names,
        });
    }
    tally
}

/// A posting's status, or its transaction's when it has none of its own.
pub(super) fn effective_status(txn: &Transaction, posting: &Posting) -> Status {
    if posting.status == Status::Unmarked {
        txn.status
    } else {
        posting.status
    }
}

/// hledger's `matchesPostingExtra` for one term.
fn term_matches(term: &Term, txn: &Transaction, seen: &Seen<'_>, sight: &Sight<'_>) -> bool {
    let posting = seen.posting;
    match term {
        Term::Acct(pattern) => seen.names.iter().any(|name| pattern.is_match(name)),
        Term::Named(pattern, commodities) => {
            seen.names.iter().any(|name| pattern.is_match(name))
                || posting
                    .amounts
                    .iter()
                    .any(|amount| commodities.contains(&amount.commodity.0))
        }
        Term::Desc(pattern) => pattern.is_match(&txn.description),
        Term::Payee(pattern) => pattern.is_match(payee(&txn.description)),
        Term::Note(pattern) => pattern.is_match(note(&txn.description)),
        Term::Code(pattern) => pattern.is_match(&txn.code),
        Term::Tag(name, value) => posting
            .tags
            .iter()
            .chain(&txn.tags)
            .chain(seen.inherited)
            .any(|(tag, tag_value)| {
                name.is_match(tag) && value.as_ref().is_none_or(|v| v.is_match(tag_value))
            }),
        Term::Amt(test) => posting_amount_matches(posting, test),
        Term::Cur(pattern) => posting
            .amounts
            .iter()
            .any(|amount| pattern.is_match(&amount.commodity.0)),
        Term::Status(status) => effective_status(txn, posting) == *status,
        Term::Real(real) => (posting.ptype == PostingType::Regular) == *real,
        Term::Depth(depth) => seen
            .names
            .first()
            .is_some_and(|name| name.split(':').count() <= *depth),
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
        Term::Type(mask) => seen
            .names
            .iter()
            .any(|name| (sight.type_of)(name, seen.inherited).is_some_and(|ty| mask.admits(ty))),
        // A report tests these after adding up ([`super::rows`]).
        Term::Change(_) | Term::Balance(_) => true,
        Term::Find(pattern, span) => {
            let date = posting.date.as_deref().unwrap_or(&txn.date);
            span.as_ref()
                .is_some_and(|(start, end)| in_bounds(date, start.as_deref(), end.as_deref()))
                || find_in_transaction(pattern, txn)
                || find_in_posting(pattern, posting, seen.names, seen.inherited, sight.styles)
        }
    }
}

/// hledger's `transactionFindTexts`: whether `pattern` is in `txn`'s
/// description, code or comment, or a name or value of its tags.
fn find_in_transaction(pattern: &Regex, txn: &Transaction) -> bool {
    [&txn.description, &txn.code, &txn.comment]
        .into_iter()
        .any(|text| pattern.is_match(text))
        || txn
            .tags
            .iter()
            .any(|(name, value)| pattern.is_match(name) || pattern.is_match(value))
}

/// hledger's `postingFindTexts`: whether `pattern` is in a name `posting`
/// goes by, its comment, a name or value of its tags (its own, and
/// `inherited`: its account's, its commodities', the hidden ones), or its
/// amount as hledger shows it on one line. The amount last: it costs most.
fn find_in_posting(
    pattern: &Regex,
    posting: &Posting,
    names: &[&str],
    inherited: &Tags,
    styles: Option<&BTreeMap<Commodity, AmountStyle>>,
) -> bool {
    names.iter().any(|name| pattern.is_match(name))
        || pattern.is_match(&posting.comment)
        || posting
            .tags
            .iter()
            .chain(inherited)
            .any(|(name, value)| pattern.is_match(name) || pattern.is_match(value))
        || pattern.is_match(&one_line(posting, styles))
}

/// A posting's amount as hledger's `showMixedAmountOneLine` shows it: each
/// amount in its commodity's style at its own precision (hledger styles
/// amounts without rounding them), with its cost, in commodity order,
/// joined by `, `; `0` for none.
fn one_line(posting: &Posting, styles: Option<&BTreeMap<Commodity, AmountStyle>>) -> String {
    let styled = |amount: &Amount| {
        let style = styles
            .and_then(|styles| styles.get(&amount.commodity))
            .map_or_else(
                || amount.style.clone(),
                |style| AmountStyle {
                    precision: amount.style.precision,
                    ..style.clone()
                },
            );
        crate::lots::show_amount(&Amount {
            style,
            ..amount.clone()
        })
    };
    let mut amounts: Vec<&Amount> = posting.amounts.iter().collect();
    if amounts.is_empty() {
        return "0".to_string();
    }
    let cost_commodity = |amount: &Amount| {
        amount
            .cost
            .as_ref()
            .map(|cost| cost.amount.commodity.clone())
    };
    amounts.sort_by(|a, b| {
        a.commodity
            .cmp(&b.commodity)
            .then_with(|| cost_commodity(a).cmp(&cost_commodity(b)))
    });
    amounts
        .iter()
        .map(|amount| match amount.cost.as_deref() {
            None => styled(amount),
            Some(cost) => {
                let at = match cost.kind {
                    CostKind::Unit => "@",
                    CostKind::Total => "@@",
                };
                format!("{} {at} {}", styled(amount), styled(&cost.amount))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// hledger's `matchesTransactionExtra`: whether `node` matches `txn` as a
/// whole, `sight` giving each posting's inherited tags, every account's type
/// and the commodities' styles. A posting goes by its own account here.
pub(super) fn transaction_matches(node: &Node, txn: &Transaction, sight: &Sight<'_>) -> bool {
    let inherited = sight.inherited;
    let any_posting = |test: &dyn Fn(&Seen<'_>) -> bool| {
        txn.postings.iter().any(|posting| {
            let tags = inherited(posting);
            test(&Seen {
                posting,
                inherited: &tags,
                names: &[&posting.account.0],
            })
        })
    };
    let each_posting = |qs: &[Node], needs_all: bool| {
        let matched = |posting: &Posting| {
            let tags = inherited(posting);
            let seen = Seen {
                posting,
                inherited: &tags,
                names: &[&posting.account.0],
            };
            qs.iter().all(|q| posting_matches(q, txn, &seen, sight))
        };
        if needs_all {
            !txn.postings.is_empty() && txn.postings.iter().all(matched)
        } else {
            txn.postings.iter().any(matched)
        }
    };
    match node {
        Node::Any => true,
        Node::None => false,
        Node::Not(q) => !transaction_matches(q, txn, sight),
        Node::Or(qs) => qs.iter().any(|q| transaction_matches(q, txn, sight)),
        Node::And(qs) => qs.iter().all(|q| transaction_matches(q, txn, sight)),
        Node::AnyPosting(qs) => each_posting(qs, false),
        Node::AllPostings(qs) => each_posting(qs, true),
        Node::Term(term) => match term {
            Term::Desc(pattern) => pattern.is_match(&txn.description),
            Term::Payee(pattern) => pattern.is_match(payee(&txn.description)),
            Term::Note(pattern) => pattern.is_match(note(&txn.description)),
            Term::Code(pattern) => pattern.is_match(&txn.code),
            Term::Status(status) => txn.status == *status,
            Term::Real(real) => {
                txn.postings
                    .iter()
                    .any(|posting| posting.ptype == PostingType::Regular)
                    == *real
            }
            Term::Date(start, end) => in_bounds(&txn.date, start.as_deref(), end.as_deref()),
            Term::Date2(start, end) => in_bounds(
                txn.date2.as_deref().unwrap_or(&txn.date),
                start.as_deref(),
                end.as_deref(),
            ),
            Term::Tag(name, value) => {
                let hit = |(tag, tag_value): &(String, String)| {
                    name.is_match(tag) && value.as_ref().is_none_or(|v| v.is_match(tag_value))
                };
                txn.tags.iter().any(hit)
                    || txn.postings.iter().any(|posting| {
                        posting.tags.iter().any(hit) || inherited(posting).iter().any(hit)
                    })
            }
            Term::Change(_) | Term::Balance(_) => true,
            // hledger's `findMatchesTransaction`: the transaction's date, its
            // texts, or any posting's.
            Term::Find(pattern, span) => {
                span.as_ref().is_some_and(|(start, end)| {
                    in_bounds(&txn.date, start.as_deref(), end.as_deref())
                }) || find_in_transaction(pattern, txn)
                    || any_posting(&|seen| {
                        find_in_posting(
                            pattern,
                            seen.posting,
                            seen.names,
                            seen.inherited,
                            sight.styles,
                        )
                    })
            }
            Term::Depth(_)
            | Term::Acct(_)
            | Term::Named(..)
            | Term::Amt(_)
            | Term::Cur(_)
            | Term::Type(_) => any_posting(&|seen| term_matches(term, txn, seen, sight)),
        },
    }
}

/// hledger's `matchesAccountExtra`: whether the account `name`, whose
/// declaration and ancestors' carry `tags` and whose type is `ty`, matches.
pub(super) fn account_matches(
    node: &Node,
    name: &str,
    tags: &[(String, String)],
    ty: Option<AcctType>,
) -> bool {
    let each = |q: &Node| account_matches(q, name, tags, ty);
    match node {
        Node::Any => true,
        Node::None => false,
        Node::Not(q) => !each(q),
        Node::Or(qs) => qs.iter().any(each),
        Node::And(qs) | Node::AnyPosting(qs) => qs.iter().all(each),
        Node::AllPostings(qs) => !qs.is_empty() && qs.iter().all(each),
        Node::Term(Term::Type(mask)) => ty.is_some_and(|ty| mask.admits(ty)),
        Node::Term(Term::Tag(tag_name, value)) => tags.iter().any(|(tag, tag_value)| {
            tag_name.is_match(tag) && value.as_ref().is_none_or(|v| v.is_match(tag_value))
        }),
        Node::Term(Term::Acct(pattern) | Term::Named(pattern, _)) => pattern.is_match(name),
        Node::Term(Term::Depth(depth)) => name.split(':').count() <= *depth,
        Node::Term(Term::Find(pattern, _)) => pattern.is_match(name),
        Node::Term(_) => false,
    }
}

/// hledger's `matchesAmount`: whether `amount` passes `node`'s `amt:` and
/// `cur:` terms; every other term passes.
pub(super) fn amount_matches(node: &Node, amount: &Amount) -> bool {
    let each = |q: &Node| amount_matches(q, amount);
    match node {
        Node::Any => true,
        Node::None => false,
        Node::Not(q) => !each(q),
        Node::Or(qs) => qs.iter().any(each),
        Node::And(qs) | Node::AnyPosting(qs) => qs.iter().all(each),
        Node::AllPostings(qs) => !qs.is_empty() && qs.iter().all(each),
        Node::Term(Term::Amt(test)) => test.admits(amount),
        Node::Term(Term::Cur(pattern)) => pattern.is_match(&amount.commodity.0),
        Node::Term(_) => true,
    }
}

pub(super) fn in_bounds(date: &str, start: Option<&str>, end: Option<&str>) -> bool {
    start.is_none_or(|s| date >= s) && end.is_none_or(|e| date < e)
}

/// `amt:` on a posting (hledger's `matchesMixedAmount`): each of its
/// amounts compared, the term matching when ANY is accepted. An amountless
/// posting compares as zero. (hledger's manual says a multi-commodity
/// posting always matches; hledger 1.52 does this instead.) With a
/// commodity, only that commodity's amounts are compared, and an amountless
/// posting has none.
fn posting_amount_matches(posting: &Posting, test: &AmountTest) -> bool {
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
