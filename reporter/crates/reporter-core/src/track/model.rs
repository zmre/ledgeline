//! Trackers: accounts whose `account` directive says
//! `track: sum|level|check|duration|score|money`, their subaccounts (each
//! tag inherited from the nearest ancestor that has it, as hledger inherits
//! account tags), and accounts with no tag whose postings say what they are:
//!
//! | Evidence (every posting virtual, or from a time file) | Kind |
//! | --- | --- |
//! | a balance assertion or assignment | `level` |
//! | timedot or timeclock postings | `duration`, or `check` when each is 1 or a dot (0.25) |
//! | virtual postings, every one `1` | `check` |
//! | other virtual postings | `sum` |
//!
//! An account with any real posting is money, and shows only when tagged.
//! `track: none` says an account, and those under it, are no trackers whatever
//! their postings are; one below it may still say otherwise.
//!
//! Tags read: `track:`, `unit:`, `better:` (up/down), `target:` (a number),
//! `tags:` (space-separated chip names), `file:`, `from:` and `scale:`
//! (`1-5`). An unreadable value is a warning and the tag is ignored.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ledgeline_core::Dec;
use ledgeline_core::model::{AccountName, Journal, Posting, PostingType, Transaction};
use ledgeline_core::wire::account_tag_map;

use super::TrackError;
use super::number::{Mark, Marks};
use super::quick::duration_unit;
use crate::Warning;
use crate::render::Better;
use crate::render::hints::leading_number;

/// The `track:` word for an account that is no tracker.
pub const NOT_TRACKED: &str = "none";

/// What a tracker counts, and so the entry it writes and how it aggregates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// A quantity summed per period (`(fitness:run)  3.1 mi`).
    Sum,
    /// A reading (`(body:weight)  = 181.0 lb`, a balance assignment).
    Level,
    /// Done or not (`(habits:meditate)  1`).
    Check,
    /// Hours (a timedot line, or a timeclock session).
    Duration,
    /// A rating averaged per period (`(mood)  4 pts`).
    Score,
    /// Money: a balanced two-leg transaction, the other leg from `from:`.
    Money,
}

impl Kind {
    /// Every kind.
    pub const ALL: [Self; 6] = [
        Self::Sum,
        Self::Level,
        Self::Check,
        Self::Duration,
        Self::Score,
        Self::Money,
    ];

    /// The `track:` word.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Level => "level",
            Self::Check => "check",
            Self::Duration => "duration",
            Self::Score => "score",
            Self::Money => "money",
        }
    }

    /// A `track:` word (any case).
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name().eq_ignore_ascii_case(word.trim()))
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Where a tracker's kind came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The account's own `track:` tag.
    Declared,
    /// An ancestor's `track:` tag.
    Inherited {
        /// The ancestor that carries it.
        from: String,
    },
    /// No tag: read from the account's postings.
    Inferred(Evidence),
}

impl Source {
    /// `declared`, `inherited` or `inferred`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Inherited { .. } => "inherited",
            Self::Inferred(_) => "inferred",
        }
    }
}

/// What an inferred tracker's kind was read from (the rows of the table in
/// the [module docs](self)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    /// Balance assertions or assignments.
    Assertions,
    /// Postings from a timedot or timeclock file.
    TimeFile,
    /// Virtual postings, every one `1`.
    AlwaysOne,
    /// Other virtual postings.
    VirtualOnly,
}

impl Evidence {
    /// A phrase for "inferred from …".
    #[must_use]
    pub fn phrase(self) -> &'static str {
        match self {
            Self::Assertions => "balance assertions",
            Self::TimeFile => "a time file",
            Self::AlwaysOne => "virtual postings of 1",
            Self::VirtualOnly => "virtual postings",
        }
    }
}

/// `scale: 1-5`: a score's bounds, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    /// The lowest score.
    pub min: Dec,
    /// The highest score.
    pub max: Dec,
}

impl Scale {
    /// `MIN-MAX` (`1-5`, `0-10`, `1.5-4`); `None` unless min < max.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (min, max) = text.trim().split_once('-')?;
        let min = Dec::parse(min.trim(), '.').ok()?;
        let max = Dec::parse(max.trim(), '.').ok()?;
        (min < max).then_some(Self { min, max })
    }

    /// Whether `value` is within the bounds.
    #[must_use]
    pub fn contains(&self, value: Dec) -> bool {
        self.min <= value && value <= self.max
    }
}

/// How much an account is used: postings, and the first and last dates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    /// Postings to the account (journal and time files).
    pub postings: usize,
    /// The earliest posting date.
    pub first: Option<String>,
    /// The latest posting date.
    pub last: Option<String>,
}

/// One tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracker {
    /// The account (full name).
    pub account: String,
    /// What it counts.
    pub kind: Kind,
    /// Where the kind came from.
    pub source: Source,
    /// `unit:`, else the commodity most of its amounts carry (`h` for
    /// timeclock); `None` for a bare number (timedot hours, check counts).
    /// A tagged check has only a `unit:` of its own ([`check_unit`]).
    pub unit: Option<String>,
    /// `better:`.
    pub better: Option<Better>,
    /// `target:` (a level's goal; hledger can't express it, Reporter reads it).
    pub target: Option<Dec>,
    /// `tags:`: the tag names to offer as chips, in order.
    pub chips: Vec<String>,
    /// `file:`, as written.
    pub file: Option<String>,
    /// `from:`: a money tracker's other leg.
    pub from: Option<String>,
    /// `scale:`.
    pub scale: Option<Scale>,
    /// Other names the account answers to (`alias:` tags and subdirectives).
    pub aliases: Vec<String>,
    /// Other spellings of the unit: plain `alias:` symbols on its `commodity`
    /// directive (not unit aliases like `alias: 60 min`, which scale).
    pub unit_aliases: Vec<String>,
    /// The decimal mark its numbers are typed and written with.
    pub mark: Mark,
    /// How much it is used.
    pub usage: Usage,
}

impl Tracker {
    /// The last segment of the account name (`run` for `fitness:run`).
    #[must_use]
    pub fn leaf(&self) -> &str {
        self.account.rsplit(':').next().unwrap_or(&self.account)
    }

    /// Whether an amount in `commodity` is in what the tracker counts: its
    /// unit, a plain alias of it, or a bare number.
    #[must_use]
    pub fn counts_in(&self, commodity: &str) -> bool {
        commodity.is_empty()
            || self.unit.as_deref().is_none_or(|unit| unit == commodity)
            || self.unit_aliases.iter().any(|alias| alias == commodity)
    }
}

/// Every tracker in a journal, sorted by account, and what couldn't be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trackers {
    /// The trackers.
    pub list: Vec<Tracker>,
    /// The decimal mark of every commodity in the books.
    pub marks: Marks,
    /// Unreadable tag values (each ignored), once per account and tag.
    pub warnings: Vec<Warning>,
}

/// What one account's postings show, for inference and [`Usage`].
#[derive(Debug, Default)]
struct Seen {
    usage: Usage,
    /// Any real or balanced-virtual posting (money).
    real: bool,
    assertions: bool,
    time: bool,
    /// Every quantity is exactly 1.
    all_one: bool,
    /// Every quantity is 1 or 0.25 (a timedot dot).
    one_or_dot: bool,
    /// The commodity of the latest posting, with its date.
    latest_commodity: Option<(String, String)>,
    /// How many amounts each (named) commodity carries.
    commodities: BTreeMap<String, usize>,
    /// The (named) commodities of its entries outside time files.
    outside_time_files: BTreeSet<String>,
}

impl Seen {
    /// The unit a tracker without a `unit:` tag counts in: the commodity most
    /// of its amounts carry, then the books' default commodity, then the
    /// latest one. Never simply the latest: one posting in another commodity
    /// must not flip the tracker (and drop its whole history).
    fn usual_commodity(&self, default: Option<&str>) -> Option<String> {
        let latest = self.latest_commodity.as_ref().map(|(c, _)| c.as_str());
        self.commodities
            .iter()
            .max_by_key(|(commodity, count)| {
                (
                    **count,
                    Some(commodity.as_str()) == default,
                    Some(commodity.as_str()) == latest,
                )
            })
            .map(|(commodity, _)| commodity.clone())
    }
}

impl Trackers {
    /// The trackers `journal` declares, inherits and implies.
    #[must_use]
    pub fn read(journal: &Journal) -> Self {
        let seen = seen_accounts(journal);
        let tag_map = account_tag_map(&journal.accounts);
        let marks = Marks::of(journal);
        let mut aliases: HashMap<&str, Vec<String>> = HashMap::new();
        for declaration in &journal.accounts {
            aliases
                .entry(declaration.name.0.as_str())
                .or_default()
                .extend(declaration.aliases.iter().cloned());
        }
        let mut names: Vec<&str> = journal
            .accounts
            .iter()
            .map(|d| d.name.0.as_str())
            .chain(seen.keys().map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();

        let mut warnings = Vec::new();
        let list = names
            .into_iter()
            .filter_map(|account| {
                let effective = effective_tags(account, &tag_map);
                let seen = seen.get(account);
                let (kind, source) = match effective.get("track") {
                    Some((value, _)) if value.trim().eq_ignore_ascii_case(NOT_TRACKED) => {
                        return None;
                    }
                    Some((value, carrier)) => match Kind::parse(value) {
                        Some(kind) => (kind, source_of(account, carrier)),
                        None => {
                            if carrier == account {
                                warnings.push(Warning::new(
                                    None,
                                    format!(
                                        "account {account}: `track: {value}` is not one of sum, \
                                         level, check, duration, score, money, none; ignored"
                                    ),
                                ));
                            }
                            infer(seen?)?
                        }
                    },
                    None => infer(seen?)?,
                };
                Some(tracker(
                    journal,
                    account,
                    kind,
                    source,
                    &effective,
                    seen,
                    aliases.get(account).cloned().unwrap_or_default(),
                    &marks,
                    &mut warnings,
                ))
            })
            .collect();
        Self {
            list,
            marks,
            warnings,
        }
    }

    /// The tracker for exactly `account`.
    #[must_use]
    pub fn get(&self, account: &str) -> Option<&Tracker> {
        self.list.iter().find(|t| t.account == account)
    }

    /// The one tracker `name` names: its full account name (any case), else
    /// an alias, else a `:`-boundary suffix of it (`run`, `fitness:run`).
    ///
    /// # Errors
    /// [`TrackError::Unknown`] or [`TrackError::Ambiguous`].
    pub fn find(&self, name: &str) -> Result<&Tracker, TrackError> {
        let name = name.trim();
        if let Some(exact) = self
            .list
            .iter()
            .find(|t| t.account.eq_ignore_ascii_case(name))
        {
            return Ok(exact);
        }
        let by = |test: &dyn Fn(&Tracker) -> bool| -> Vec<&Tracker> {
            self.list.iter().filter(|t| test(t)).collect()
        };
        let aliased = by(&|t| t.aliases.iter().any(|a| a.eq_ignore_ascii_case(name)));
        let matches = if aliased.is_empty() {
            by(&|t| is_suffix(&t.account, name))
        } else {
            aliased
        };
        match matches.as_slice() {
            [] => Err(TrackError::Unknown(name.to_string())),
            [one] => Ok(one),
            many => Err(TrackError::Ambiguous {
                name: name.to_string(),
                candidates: many.iter().map(|t| t.account.clone()).collect(),
            }),
        }
    }
}

/// Whether `name` is `account` from some `:` on (case-insensitive).
pub(crate) fn is_suffix(account: &str, name: &str) -> bool {
    let account = account.to_lowercase();
    let name = name.to_lowercase();
    account == name
        || account
            .strip_suffix(&name)
            .is_some_and(|head| head.ends_with(':'))
}

/// Each tag name's value for `account` and the account that carries it:
/// its own, else its nearest ancestor's (hledger's inheritance, per tag).
pub(crate) fn effective_tags<'a>(
    account: &'a str,
    map: &HashMap<&'a str, &'a [(String, String)]>,
) -> BTreeMap<String, (String, String)> {
    let mut out: BTreeMap<String, (String, String)> = BTreeMap::new();
    let name = AccountName(account.to_string());
    // Most specific first; the first value of each name wins.
    for carrier in name.self_and_ancestors() {
        for (tag, value) in map.get(carrier.as_str()).copied().unwrap_or_default() {
            out.entry(tag.clone())
                .or_insert_with(|| (value.trim().to_string(), carrier.clone()));
        }
    }
    out
}

/// What an account tagged `track: check` counts in, by its [`effective_tags`]:
/// a `unit:` from where the `track:` is or nearer, else nothing. `None` when
/// it isn't tagged a check. Never read from its entries: a check is done or
/// not, and one stray `1 glasses` must not name the ones after it. A `unit:`
/// from further up is about the accounts beside it.
pub(crate) fn check_unit(tags: &BTreeMap<String, (String, String)>) -> Option<Option<String>> {
    let (kind, tagged) = tags.get("track")?;
    (Kind::parse(kind)? == Kind::Check).then(|| {
        tags.get("unit")
            // Both are the account or above it: the longer name is nearer.
            .filter(|(unit, carrier)| !unit.is_empty() && carrier.len() >= tagged.len())
            .map(|(unit, _)| unit.clone())
    })
}

fn source_of(account: &str, carrier: &str) -> Source {
    if carrier == account {
        Source::Declared
    } else {
        Source::Inherited {
            from: carrier.to_string(),
        }
    }
}

/// The kind an untagged account's postings imply, or `None` for money and
/// accounts with no postings.
fn infer(seen: &Seen) -> Option<(Kind, Source)> {
    if seen.real || seen.usage.postings == 0 {
        return None;
    }
    let (kind, evidence) = if seen.assertions {
        (Kind::Level, Evidence::Assertions)
    } else if seen.time {
        let kind = if seen.one_or_dot {
            Kind::Check
        } else {
            Kind::Duration
        };
        (kind, Evidence::TimeFile)
    } else if seen.all_one {
        (Kind::Check, Evidence::AlwaysOne)
    } else {
        (Kind::Sum, Evidence::VirtualOnly)
    };
    Some((kind, Source::Inferred(evidence)))
}

#[allow(clippy::too_many_arguments)]
fn tracker(
    journal: &Journal,
    account: &str,
    kind: Kind,
    source: Source,
    tags: &BTreeMap<String, (String, String)>,
    seen: Option<&Seen>,
    aliases: Vec<String>,
    marks: &Marks,
    warnings: &mut Vec<Warning>,
) -> Tracker {
    // Warn once, on the account that carries the bad value.
    let mut warn = |tag: &str, value: &str, carrier: &str, why: &str| {
        if carrier == account {
            warnings.push(Warning::new(
                None,
                format!("account {account}: `{tag}: {value}` {why}; ignored"),
            ));
        }
    };
    let text = |tag: &str| {
        tags.get(tag)
            .map(|(value, _)| value.clone())
            .filter(|v| !v.is_empty())
    };
    let better = tags.get("better").and_then(|(value, carrier)| {
        let better = Better::parse(value);
        if better.is_none() {
            warn("better", value, carrier, "is not up or down");
        }
        better
    });
    let target = tags.get("target").and_then(|(value, carrier)| {
        let target = leading_number(value);
        if target.is_none() {
            warn("target", value, carrier, "is not a number");
        }
        target
    });
    let scale = tags.get("scale").and_then(|(value, carrier)| {
        let scale = Scale::parse(value);
        if scale.is_none() {
            warn("scale", value, carrier, "is not MIN-MAX (like 1-5)");
        }
        scale
    });
    let default = journal.default_commodity.as_ref().map(|c| c.0.as_str());
    let unit = match check_unit(tags) {
        Some(own) => own,
        None => text("unit").or_else(|| seen.and_then(|s| s.usual_commodity(default))),
    };
    let unit_aliases: Vec<String> = unit
        .as_deref()
        .map(|unit| {
            journal
                .commodity_aliases
                .iter()
                .filter(|alias| alias.commodity.0 == unit && alias.quantity.is_none())
                .map(|alias| alias.symbol.clone())
                .collect()
        })
        .unwrap_or_default();
    if let (Some(unit), Some(seen)) = (unit.as_deref(), seen) {
        let excluded: Vec<&str> = seen
            .commodities
            .keys()
            .map(String::as_str)
            .filter(|c| *c != unit && !unit_aliases.iter().any(|a| a == c))
            // A time file's hours are read in the tracker's unit of time.
            .filter(|c| {
                kind != Kind::Duration
                    || duration_unit(unit).is_none()
                    || seen.outside_time_files.contains(*c)
            })
            .collect();
        if !excluded.is_empty() {
            warnings.push(Warning::new(
                None,
                format!(
                    "account {account}: amounts in {} are not counted (the tracker counts {unit})",
                    excluded.join(", ")
                ),
            ));
        }
    }
    Tracker {
        mark: marks.of_commodity(unit.as_deref()),
        unit_aliases,
        account: account.to_string(),
        kind,
        source,
        unit,
        better,
        target,
        // A name listed twice is offered once: the chips are keyed by name.
        chips: text("tags")
            .map(|v| {
                let mut names: Vec<String> = Vec::new();
                for name in v.split_whitespace() {
                    if !names.iter().any(|n| n == name) {
                        names.push(name.to_string());
                    }
                }
                names
            })
            .unwrap_or_default(),
        file: text("file"),
        from: text("from"),
        scale,
        aliases,
        usage: seen.map(|s| s.usage.clone()).unwrap_or_default(),
    }
}

/// Every posted account's [`Seen`], over the journal's transactions and its
/// time files' (generated postings left out: no file writes them).
fn seen_accounts(journal: &Journal) -> HashMap<String, Seen> {
    let mut seen: HashMap<String, Seen> = HashMap::new();
    let one = Dec::new(1, 0);
    let dot = Dec::new(25, 2);
    let all = journal
        .transactions
        .iter()
        .map(|t| (t, false))
        .chain(journal.time_transactions.iter().map(|t| (t, true)));
    for (txn, time) in all {
        for posting in txn.postings.iter().filter(|p| p.generated.is_none()) {
            let entry = seen
                .entry(posting.account.0.clone())
                .or_insert_with(|| Seen {
                    all_one: true,
                    one_or_dot: true,
                    ..Seen::default()
                });
            let date = posting_date(txn, posting);
            note_usage(&mut entry.usage, date);
            entry.time |= time;
            entry.real |= !time && posting.ptype != PostingType::Virtual;
            entry.assertions |= posting.balance_assertion.is_some();
            let quantity = posting.amounts.first().map(|a| a.quantity);
            let is_one = quantity == Some(one) && posting.amounts.len() == 1;
            entry.all_one &= is_one;
            entry.one_or_dot &= is_one || (quantity == Some(dot) && posting.amounts.len() == 1);
            let commodity = posting
                .amounts
                .first()
                .map(|a| a.commodity.0.clone())
                .or_else(|| {
                    posting
                        .balance_assertion
                        .as_ref()
                        .map(|b| b.amount.commodity.0.clone())
                });
            let named = posting
                .amounts
                .iter()
                .map(|a| &a.commodity.0)
                .chain(
                    posting
                        .amounts
                        .is_empty()
                        .then_some(posting.balance_assertion.as_ref())
                        .flatten()
                        .map(|b| &b.amount.commodity.0),
                )
                .filter(|c| !c.is_empty());
            for commodity in named {
                if !time {
                    entry.outside_time_files.insert(commodity.clone());
                }
                *entry.commodities.entry(commodity.clone()).or_default() += 1;
            }
            if let Some(commodity) = commodity
                && entry
                    .latest_commodity
                    .as_ref()
                    .is_none_or(|(_, at)| at.as_str() <= date)
            {
                entry.latest_commodity = Some((commodity, date.to_string()));
            }
        }
    }
    seen
}

/// A posting's date: its own `date:` tag, else its transaction's.
pub(crate) fn posting_date<'a>(txn: &'a Transaction, posting: &'a Posting) -> &'a str {
    posting.date.as_deref().unwrap_or(&txn.date)
}

fn note_usage(usage: &mut Usage, date: &str) {
    usage.postings += 1;
    if usage.first.as_deref().is_none_or(|first| date < first) {
        usage.first = Some(date.to_string());
    }
    if usage.last.as_deref().is_none_or(|last| date > last) {
        usage.last = Some(date.to_string());
    }
}
