//! Money quick log: `cash $5 coffee` read into a balanced
//! two-posting entry, `expenses:coffee  $5` and `assets:cash` (the other leg
//! elided), for the logger's `+` box. The same box reads tracker lines
//! ([`super::quick`]); the host tries a tracker first and this second.
//!
//! Words, in any order:
//!
//! - **one amount**: a number with its commodity, attached or next
//!   (`$5`, `-$5`, `$-5`, `5$`, `€4.50`, `4.50 EUR`, `4.50EUR`, `1,200.00`,
//!   and `4,50 EUR` when the books write EUR so: [`super::number`]).
//!   A symbol (anything not a letter or digit: `$`, `€`, `US$`) is always a
//!   commodity; a word (`EUR`) only when the journal already has that
//!   commodity, so `5 coffee` never makes `coffee` a currency. A bare number
//!   takes [`Fixed::commodity`] (a favourite's), else the commodity of the
//!   latest posting to either account, else it is refused ("which
//!   currency?");
//! - **a date**: as in a tracker line (`yesterday`, `mon`, `12-03`, ISO);
//! - **tags**: `name:value`, when the word doesn't name an account;
//! - **a note**: anything after `;` (the transaction's description);
//! - **account words**: everything else. Each must name one account:
//!   [`find_account`] matches a full name, then a leaf, then a leaf's start,
//!   then a leaf containing it, then the leaf's letters in order (`cfe` →
//!   `coffee`); the best tier must hold exactly one account, or the word is
//!   [`MoneyError::Ambiguous`] with the candidates, for the caller to ask.
//!   Adjacent words that together name an account exactly (`dining out`) are
//!   one account word.
//!
//! **Which account is which.** With a favourite's pair ([`Fixed`]) no
//! account words are read. One account word that is a `money` tracker with
//! `from:` takes the tracker's `from:` as the other leg (the money
//! tracker). Two account words: an expense account (declared `type: X`, else
//! the name) receives the amount and the other pays it; else a revenue
//! account pays it; else the first word typed pays and the second receives
//! (`cash $5 coffee`: from cash, to coffee). Anything else is refused.
//!
//! **The accounts offered** are the journal's money accounts: declared, or
//! posted to with a real (balanced) posting, but not a tracker of another
//! kind (those take virtual postings only).
//!
//! No clock: the caller passes today's date.

use std::collections::{BTreeMap, BTreeSet};

use ledgeline_core::Dec;
use ledgeline_core::model::{Journal, PostingType};
use ledgeline_core::reports::{AccountType, AccountTypes, account_decls};

use super::model::{Kind, Trackers};
use super::number::leading;
use super::quick::date_word;
use crate::render::dates::Day;

/// A money entry, read: `amount` of `commodity` to `to`, paid from `from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoneyLog {
    /// The account receiving the amount (an expense, usually).
    pub to: String,
    /// The account paying it (the elided leg).
    pub from: String,
    /// The amount, as typed (its places kept).
    pub amount: Dec,
    /// Its commodity (`$`, `EUR`).
    pub commodity: String,
    /// ISO `YYYY-MM-DD`.
    pub date: String,
    /// Tags for the `to` posting, in the order typed.
    pub tags: Vec<(String, String)>,
    /// The note: the transaction's description (may be empty).
    pub note: String,
}

/// What a favourite (or the caller) has already decided.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fixed<'a> {
    /// The pair, when a money favourite is picked: no account words then.
    pub pair: Option<(&'a str, &'a str)>,
    /// The commodity a bare number is in.
    pub commodity: Option<&'a str>,
    /// The date when the line names none (already read); today when `None`.
    pub date: Option<&'a str>,
}

/// Why a money line can't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoneyError {
    /// A word matches several accounts equally well: ask which.
    #[error("`{word}` could be {}; pick one", .candidates.join(", "))]
    Ambiguous {
        /// The word as typed.
        word: String,
        /// The accounts it matches, best first.
        candidates: Vec<String>,
    },
    /// Anything else, in a sentence.
    #[error("{0}")]
    Invalid(String),
}

fn invalid(text: impl Into<String>) -> MoneyError {
    MoneyError::Invalid(text.into())
}

/// The journal's money accounts (see the [module docs](self)), sorted.
#[must_use]
pub fn money_accounts(journal: &Journal, trackers: &Trackers) -> Vec<String> {
    let non_money: BTreeSet<&str> = trackers
        .list
        .iter()
        .filter(|t| t.kind != Kind::Money)
        .map(|t| t.account.as_str())
        .collect();
    let declared = journal.accounts.iter().map(|d| d.name.0.as_str());
    let posted = journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .filter(|p| p.ptype == PostingType::Regular && p.generated.is_none())
        .map(|p| p.account.0.as_str());
    let set: BTreeSet<&str> = declared
        .chain(posted)
        .filter(|a| !non_money.contains(a))
        .collect();
    set.into_iter().map(str::to_string).collect()
}

/// How well `word` (lower case) names `account`: lower is better, `None` is
/// no match.
fn tier(word: &str, account: &str) -> Option<u8> {
    let full = account.to_lowercase();
    let leaf = full.rsplit(':').next().unwrap_or(&full);
    if full == word {
        return Some(0);
    }
    if leaf == word {
        return Some(1);
    }
    if word.contains(':') && full.ends_with(&format!(":{word}")) {
        return Some(2);
    }
    if full.split(':').any(|segment| segment == word) {
        return Some(3);
    }
    if leaf.starts_with(word) {
        return Some(4);
    }
    if word.chars().count() >= 2 && leaf.contains(word) {
        return Some(5);
    }
    if word.chars().count() >= 3 && in_order(word, leaf) {
        return Some(6);
    }
    None
}

/// Whether `word`'s letters appear in `text` in order.
fn in_order(word: &str, text: &str) -> bool {
    let mut letters = text.chars();
    word.chars().all(|c| letters.any(|t| t == c))
}

/// The one account `word` names among `accounts`.
///
/// # Errors
/// [`MoneyError::Ambiguous`] with the best tier's accounts when it holds
/// more than one; [`MoneyError::Invalid`] when nothing matches.
pub fn find_account(word: &str, accounts: &[String]) -> Result<String, MoneyError> {
    let lower = word.to_lowercase();
    let mut best: Option<u8> = None;
    let mut found: Vec<&String> = Vec::new();
    for account in accounts {
        let Some(t) = tier(&lower, account) else {
            continue;
        };
        match best {
            Some(b) if t > b => {}
            Some(b) if t == b => found.push(account),
            _ => {
                best = Some(t);
                found = vec![account];
            }
        }
    }
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(invalid(format!(
            "`{word}` is not an account, amount, tag or date (put a note after `;`)"
        ))),
        many => Err(MoneyError::Ambiguous {
            word: word.to_string(),
            candidates: many.iter().map(|a| (*a).clone()).collect(),
        }),
    }
}

/// The exact (full name or leaf) account `text` names, when exactly one.
fn exact_account(text: &str, accounts: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    let mut hits = accounts
        .iter()
        .filter(|a| tier(&lower, a).is_some_and(|t| t <= 1));
    let first = hits.next()?;
    hits.next().is_none().then(|| first.clone())
}

/// One word of a money line, classified.
#[derive(Debug, Clone, PartialEq)]
enum Word {
    Date(String),
    Tag(String, String),
    /// A number as typed and the commodity written with it.
    Amount(String, String),
    /// A number with nothing attached (it may take the next word as its
    /// commodity).
    Number(String),
    Text(String),
}

/// The commodities the journal knows: styled (declared or seen) or posted.
fn known_commodities(journal: &Journal) -> BTreeSet<String> {
    journal
        .commodity_styles
        .iter()
        .map(|(c, _)| c.0.clone())
        .chain(
            journal
                .transactions
                .iter()
                .flat_map(|t| &t.postings)
                .flat_map(|p| &p.amounts)
                .map(|a| a.commodity.0.clone()),
        )
        .filter(|c| !c.is_empty())
        .collect()
}

/// A commodity as written, if it is one: a symbol always, a word only when
/// the journal knows it (any case; the journal's spelling is returned).
fn commodity_named(text: &str, known: &BTreeSet<String>) -> Option<String> {
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if text
        .chars()
        .any(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | ';' | ':' | '"'))
    {
        return None;
    }
    if text.chars().any(|c| !c.is_alphanumeric()) {
        return Some(text.to_string());
    }
    known.iter().find(|k| k.eq_ignore_ascii_case(text)).cloned()
}

/// Whether `text` is a number, sign, digits and marks only.
fn is_number(text: &str) -> bool {
    leading(text).is_some_and(|(_, rest)| rest.is_empty())
}

/// A word as an amount: a number with a commodity before or after it
/// (`$5`, `-$5`, `$-5`, `5$`, `5EUR`), or a bare number.
fn amount_word(word: &str, known: &BTreeSet<String>) -> Option<Word> {
    if is_number(word) {
        return Some(Word::Number(word.to_string()));
    }
    // A sign before the commodity: `-$5`.
    let (sign, rest) = match word.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", word),
    };
    let first_digit = rest.find(|c: char| c.is_ascii_digit() || c == '.' || c == '-')?;
    let last_digit = rest.rfind(|c: char| c.is_ascii_digit())?;
    let (before, number, after) = (
        &rest[..first_digit],
        &rest[first_digit..=last_digit],
        &rest[last_digit + 1..],
    );
    let commodity = match (before.is_empty(), after.is_empty()) {
        (false, true) => commodity_named(before, known)?,
        (true, false) => commodity_named(after, known)?,
        _ => return None,
    };
    if !is_number(number) || (!sign.is_empty() && number.starts_with('-')) {
        return None;
    }
    Some(Word::Amount(format!("{sign}{number}"), commodity))
}

fn classify(word: &str, today: Day, known: &BTreeSet<String>, accounts: &[String]) -> Word {
    if let Some(date) = date_word(word, today) {
        return Word::Date(date);
    }
    if let Some(amount) = amount_word(word, known) {
        return amount;
    }
    // `name:value` is a tag unless it starts an account's name
    // (`expenses:dining` of `expenses:dining out`).
    let lower = word.to_lowercase();
    if let Some((name, value)) = word.split_once(':')
        && ledgeline_core::time::is_tag_name(name)
        && !value.is_empty()
        && !accounts
            .iter()
            .any(|a| a.to_lowercase().starts_with(&lower))
    {
        return Word::Tag(name.to_string(), value.to_string());
    }
    Word::Text(word.to_string())
}

/// Whether `line` holds an amount written with its currency (`$5`, `4.50
/// EUR`): the host's sign that a line meant as money should get the money
/// parser's word rather than the tracker parser's.
#[must_use]
pub fn looks_like_money(line: &str, journal: &Journal) -> bool {
    let known = known_commodities(journal);
    let words: Vec<&str> = line
        .split(';')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    words
        .iter()
        .enumerate()
        .any(|(at, word)| match amount_word(word, &known) {
            Some(Word::Amount(..)) => true,
            Some(Word::Number(_)) => words
                .get(at + 1)
                .is_some_and(|next| commodity_named(next, &known).is_some()),
            _ => false,
        })
}

/// The latest commodity posted to `account`.
fn latest_commodity(journal: &Journal, account: &str) -> Option<String> {
    journal
        .transactions
        .iter()
        .flat_map(|t| t.postings.iter().map(move |p| (t.date.as_str(), p)))
        .filter(|(_, p)| p.account.0 == account && p.generated.is_none())
        .flat_map(|(date, p)| p.amounts.iter().map(move |a| (date, a)))
        .filter(|(_, a)| !a.commodity.0.is_empty())
        .max_by(|x, y| x.0.cmp(y.0))
        .map(|(_, a)| a.commodity.0.clone())
}

/// Read `line` as a money entry against `journal` (and its `trackers`, for
/// money trackers' `from:` and to leave other trackers out).
///
/// # Errors
/// [`MoneyError::Ambiguous`] for a word naming several accounts;
/// [`MoneyError::Invalid`] for anything else (no amount, two amounts, two
/// dates, a word that names nothing, one account and no `from:`, three).
pub fn parse(
    line: &str,
    journal: &Journal,
    trackers: &Trackers,
    today: &str,
    fixed: Fixed<'_>,
) -> Result<MoneyLog, MoneyError> {
    let today_day = Day::parse(today).ok_or_else(|| invalid(format!("`{today}` is not a date")))?;
    let (words_part, note) = match line.split_once(';') {
        Some((words, note)) => (words, note.trim()),
        None => (line, ""),
    };
    let accounts = money_accounts(journal, trackers);
    let known = known_commodities(journal);
    let words: Vec<Word> = words_part
        .split_whitespace()
        .map(|w| classify(w, today_day, &known, &accounts))
        .collect();

    let mut amount: Option<(String, Option<String>)> = None;
    let mut date: Option<String> = None;
    let mut tags = Vec::new();
    // Runs of adjacent text words, in order.
    let mut runs: Vec<Vec<String>> = vec![Vec::new()];
    let mut at = 0;
    while at < words.len() {
        match &words[at] {
            Word::Text(text) => {
                if let Some(run) = runs.last_mut() {
                    run.push(text.clone());
                }
                at += 1;
                continue;
            }
            Word::Date(d) => {
                if date.replace(d.clone()).is_some() {
                    return Err(invalid("two dates; give one"));
                }
            }
            Word::Tag(name, value) => tags.push((name.clone(), value.clone())),
            Word::Amount(n, c) => {
                if amount.replace((n.clone(), Some(c.clone()))).is_some() {
                    return Err(invalid("two amounts; give one"));
                }
            }
            Word::Number(n) => {
                // The next word may be its commodity (`4.50 EUR`).
                let next = match words.get(at + 1) {
                    Some(Word::Text(t)) => commodity_named(t, &known),
                    _ => None,
                };
                if amount.replace((n.clone(), next.clone())).is_some() {
                    return Err(invalid("two amounts; give one"));
                }
                if next.is_some() {
                    at += 1;
                }
            }
        }
        runs.push(Vec::new());
        at += 1;
    }
    let (typed, written) =
        amount.ok_or_else(|| invalid("how much? write it with its currency: $5"))?;

    // Account words: the longest adjacent run naming one account exactly,
    // else each word on its own.
    let mut named: Vec<String> = Vec::new();
    for run in runs.iter().filter(|r| !r.is_empty()) {
        let mut start = 0;
        while start < run.len() {
            let mut taken = 1;
            let mut account = None;
            for end in (start + 2..=run.len()).rev() {
                if let Some(hit) = exact_account(&run[start..end].join(" "), &accounts) {
                    account = Some(hit);
                    taken = end - start;
                    break;
                }
            }
            let account = match account {
                Some(a) => a,
                None => find_account(&run[start], &accounts)?,
            };
            named.push(account);
            start += taken;
        }
    }

    let (to, from) = match (fixed.pair, named.as_slice()) {
        (Some((to, from)), []) => (to.to_string(), from.to_string()),
        (Some(_), [extra, ..]) => {
            return Err(invalid(format!(
                "the favourite names the accounts already; `{extra}` is extra (put a note after `;`)"
            )));
        }
        (None, [one]) => match trackers.get(one) {
            Some(t) if t.kind == Kind::Money && t.from.is_some() => {
                (one.clone(), t.from.clone().unwrap_or_default())
            }
            _ => {
                return Err(invalid(format!(
                    "name where the money came from too: cash $5 {}",
                    one.rsplit(':').next().unwrap_or(one)
                )));
            }
        },
        (None, [first, second]) => pair(journal, first, second),
        (None, []) => {
            return Err(invalid(
                "name the accounts: where the money came from and what it was for (cash $5 coffee)",
            ));
        }
        (None, _) => {
            return Err(invalid(
                "one entry names two accounts; put a note after `;`",
            ));
        }
    };
    if to == from {
        return Err(invalid(format!("{to} can't pay itself")));
    }
    let commodity = match written.or_else(|| fixed.commodity.map(str::to_string)) {
        Some(c) => c,
        None => latest_commodity(journal, &to)
            .or_else(|| latest_commodity(journal, &from))
            .ok_or_else(|| invalid("which currency? write it with the amount: $5"))?,
    };
    let mark = trackers.marks.of_commodity(Some(&commodity));
    let quantity = mark.read(&typed).map_err(MoneyError::Invalid)?;
    if quantity.is_zero() {
        return Err(invalid("an entry of 0 records nothing"));
    }
    let default_date = match fixed.date {
        Some(text) => Day::parse(text)
            .filter(|_| text.len() == 10)
            .ok_or_else(|| invalid(format!("`{text}` is not a date")))?
            .iso(),
        None => today_day.iso(),
    };
    Ok(MoneyLog {
        to,
        from,
        amount: quantity,
        commodity,
        date: date.unwrap_or(default_date),
        tags,
        note: note.to_string(),
    })
}

/// `(to, from)` for two accounts typed `first` then `second`. Either may be a
/// parent the user means as the group beneath it, so the group rule types
/// them.
fn pair(journal: &Journal, first: &str, second: &str) -> (String, String) {
    let types = AccountTypes::new(&account_decls(journal));
    let is = |account: &str, wanted: AccountType| {
        types.resolve_group(account).is_some_and(|t| match wanted {
            AccountType::Revenue => matches!(t, AccountType::Revenue | AccountType::Gain),
            other => t == other,
        })
    };
    let ordered = |to: &str, from: &str| (to.to_string(), from.to_string());
    match (
        is(first, AccountType::Expense),
        is(second, AccountType::Expense),
    ) {
        (true, false) => return ordered(first, second),
        (false, true) => return ordered(second, first),
        _ => {}
    }
    match (
        is(first, AccountType::Revenue),
        is(second, AccountType::Revenue),
    ) {
        (true, false) => ordered(second, first),
        (false, true) => ordered(first, second),
        _ => ordered(second, first),
    }
}

/// Every account a money line could name, by leaf, for the logger's hints
/// (`coffee` → `expenses:coffee`).
#[must_use]
pub fn leaves(accounts: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut by_leaf: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for account in accounts {
        let leaf = account.rsplit(':').next().unwrap_or(account).to_lowercase();
        by_leaf.entry(leaf).or_default().push(account.clone());
    }
    by_leaf
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::parse::parse_journal;

    const BOOKS: &str = "\
commodity $1,000.00
commodity 1.000,00 EUR
account expenses:coffee    ; type: X
account expenses:dining out  ; type: X
account expenses:food:groceries
account assets:cash        ; type: C
account assets:checking    ; type: A
account liabilities:card   ; type: L
account income:salary      ; type: R
account expenses:books     ; track: money, from: liabilities:card, unit: $
account fitness:run        ; track: sum, unit: mi
account assets:cashback    ; type: A

2026-12-01 Corner cafe
    expenses:coffee  $4.50
    assets:cash

2026-12-02 Bakery
    expenses:food:bakery  12 EUR
    assets:checking
";

    fn journal() -> Journal {
        parse_journal(BOOKS, "books.journal").expect("parses")
    }

    fn read(line: &str) -> Result<MoneyLog, MoneyError> {
        read_with(line, Fixed::default())
    }

    fn read_with(line: &str, fixed: Fixed<'_>) -> Result<MoneyLog, MoneyError> {
        let journal = journal();
        let trackers = Trackers::read(&journal);
        // 2026-12-07 is a Monday.
        parse(line, &journal, &trackers, "2026-12-07", fixed)
    }

    fn dec(text: &str) -> Dec {
        Dec::parse(text, '.').expect("number")
    }

    #[test]
    fn the_plan_example() {
        assert_eq!(
            read("cash $5 coffee").expect("reads"),
            MoneyLog {
                to: "expenses:coffee".into(),
                from: "assets:cash".into(),
                amount: dec("5"),
                commodity: "$".into(),
                date: "2026-12-07".into(),
                tags: vec![],
                note: String::new(),
            }
        );
    }

    #[test]
    fn the_expense_receives_whatever_the_order() {
        for line in ["coffee $5 cash", "$5 cash coffee", "coffee cash $5"] {
            let log = read(line).expect(line);
            assert_eq!(
                (log.to.as_str(), log.from.as_str()),
                ("expenses:coffee", "assets:cash"),
                "{line}"
            );
        }
    }

    #[test]
    fn revenue_pays_and_otherwise_the_first_word_pays() {
        let log = read("salary $100 checking").expect("reads");
        assert_eq!(
            (log.to.as_str(), log.from.as_str()),
            ("assets:checking", "income:salary")
        );
        let log = read("checking $100 salary").expect("reads");
        assert_eq!(
            (log.to.as_str(), log.from.as_str()),
            ("assets:checking", "income:salary")
        );
        // Two balance-sheet accounts: first pays, second receives.
        let log = read("checking $50 card").expect("reads");
        assert_eq!(
            (log.to.as_str(), log.from.as_str()),
            ("liabilities:card", "assets:checking")
        );
    }

    #[test]
    fn amounts_with_symbols_words_and_signs() {
        let amount = |line: &str| {
            let log = read(line).expect(line);
            (log.amount, log.commodity)
        };
        assert_eq!(amount("cash 5$ coffee"), (dec("5"), "$".into()));
        assert_eq!(amount("cash $4.50 coffee"), (dec("4.50"), "$".into()));
        assert_eq!(amount("cash -$2 coffee"), (dec("-2"), "$".into()));
        assert_eq!(amount("cash $-2 coffee"), (dec("-2"), "$".into()));
        assert_eq!(amount("cash 4.50 EUR coffee"), (dec("4.50"), "EUR".into()));
        assert_eq!(amount("cash 4.50eur coffee"), (dec("4.50"), "EUR".into()));
        assert_eq!(amount("cash €3 coffee"), (dec("3"), "€".into()));
        assert_eq!(
            amount("cash $1,200.50 coffee"),
            (dec("1200.50"), "$".into())
        );
        // A bare number: the to account's latest commodity…
        assert_eq!(amount("cash 3 coffee"), (dec("3"), "$".into()));
        // …else the from account's.
        assert_eq!(amount("checking 3 groceries"), (dec("3"), "EUR".into()));
        // An unknown word is never a commodity: `5 cofee` is not 5 "cofee".
        assert!(read("cash 5 zzz").is_err());
    }

    #[test]
    fn a_bare_number_with_no_currency_to_go_on_is_refused() {
        let error = read("card 5 dining out").expect_err("no commodity anywhere");
        assert!(error.to_string().contains("which currency"), "{error}");
        // The favourite's commodity answers it.
        let log = read_with(
            "card 5 dining out",
            Fixed {
                commodity: Some("$"),
                ..Fixed::default()
            },
        )
        .expect("reads");
        assert_eq!(log.commodity, "$");
    }

    #[test]
    fn dates_tags_and_a_note() {
        let log = read("cash $5 coffee yesterday for:me ; latte with Sam").expect("reads");
        assert_eq!(log.date, "2026-12-06");
        assert_eq!(log.tags, vec![("for".to_string(), "me".to_string())]);
        assert_eq!(log.note, "latte with Sam");
        assert_eq!(
            read("cash $5 coffee 12-03").expect("reads").date,
            "2026-12-03"
        );
        assert_eq!(
            read("cash $5 coffee fri").expect("reads").date,
            "2026-12-04"
        );
        assert_eq!(
            read("cash $5 coffee 2026-11-30").expect("reads").date,
            "2026-11-30"
        );
        assert!(read("cash $5 coffee mon tue").is_err());
        // The chip's date when the line names none.
        let log = read_with(
            "cash $5 coffee",
            Fixed {
                date: Some("2026-12-01"),
                ..Fixed::default()
            },
        )
        .expect("reads");
        assert_eq!(log.date, "2026-12-01");
    }

    #[test]
    fn fuzzy_words_and_full_names() {
        let to = |line: &str| read(line).expect(line).to;
        assert_eq!(to("cash $5 cof"), "expenses:coffee");
        assert_eq!(to("cash $5 cfe"), "expenses:coffee");
        assert_eq!(to("cash $5 groc"), "expenses:food:groceries");
        assert_eq!(to("assets:cash $5 expenses:coffee"), "expenses:coffee");
        // Words that together are an account's leaf.
        assert_eq!(to("cash $5 dining out"), "expenses:dining out");
        assert_eq!(to("cash $5 expenses:dining out"), "expenses:dining out");
        // A posted-only account counts.
        assert_eq!(to("cash $5 bakery"), "expenses:food:bakery");
    }

    #[test]
    fn an_exact_leaf_beats_a_longer_one() {
        // `cash` is assets:cash's leaf exactly; assets:cashback only starts with it.
        assert_eq!(read("cash $5 coffee").expect("reads").from, "assets:cash");
    }

    #[test]
    fn an_ambiguous_word_asks_with_its_candidates() {
        // `ca` starts cash, cashback and card's leaves.
        match read("ca $5 coffee") {
            Err(MoneyError::Ambiguous { word, candidates }) => {
                assert_eq!(word, "ca");
                assert_eq!(
                    candidates,
                    ["assets:cash", "assets:cashback", "liabilities:card"]
                );
            }
            other => panic!("{other:?}"),
        }
        // Answering with the full name reads.
        assert_eq!(
            read("assets:cashback $5 coffee").expect("reads").from,
            "assets:cashback"
        );
    }

    #[test]
    fn trackers_of_other_kinds_are_not_money_accounts() {
        let error = read("cash $5 run").expect_err("run is a sum tracker");
        assert!(
            error.to_string().contains("`run` is not an account"),
            "{error}"
        );
    }

    #[test]
    fn a_money_tracker_brings_its_from() {
        let log = read("books $12").expect("reads");
        assert_eq!(
            (log.to.as_str(), log.from.as_str()),
            ("expenses:books", "liabilities:card")
        );
        let error = read("coffee $12").expect_err("coffee has no from:");
        assert!(
            error.to_string().contains("name where the money came from"),
            "{error}"
        );
    }

    #[test]
    fn a_favourite_pair_takes_no_account_words() {
        let fixed = Fixed {
            pair: Some(("expenses:coffee", "assets:cash")),
            commodity: Some("$"),
            date: None,
        };
        let log = read_with("4.25", fixed).expect("reads");
        assert_eq!(
            (log.to.as_str(), log.from.as_str(), log.amount),
            ("expenses:coffee", "assets:cash", dec("4.25"))
        );
        assert!(read_with("4.25 cash", fixed).is_err());
    }

    #[test]
    fn refusals() {
        for (line, says) in [
            ("cash coffee", "how much"),
            ("cash $5 $6 coffee", "two amounts"),
            ("cash $0 coffee", "records nothing"),
            ("$5", "name the accounts"),
            ("cash $5 coffee checking", "two accounts"),
            ("cash $5 cash", "can't pay itself"),
            ("cash $5 zebra", "`zebra` is not an account"),
        ] {
            let error = read(line).expect_err(line).to_string();
            assert!(error.contains(says), "{line}: {error}");
        }
    }

    #[test]
    fn an_amount_is_read_with_its_currencys_decimal_mark() {
        // BOOKS writes dollars with a point and EUR with a comma.
        let amount = |line: &str| read(line).map(|log| (plain_text(log.amount), log.commodity));
        let is = |quantity: &str, commodity: &str| Ok((quantity.to_string(), commodity.into()));
        assert_eq!(amount("cash 4,50 EUR coffee"), is("4.50", "EUR"));
        assert_eq!(amount("cash 4,50EUR coffee"), is("4.50", "EUR"));
        assert_eq!(amount("cash EUR-4,50 coffee"), is("-4.50", "EUR"));
        assert_eq!(amount("cash 4.50 EUR coffee"), is("4.50", "EUR"));
        assert_eq!(amount("cash 1.234,50 EUR coffee"), is("1234.50", "EUR"));
        assert_eq!(amount("cash 1,234.50 EUR coffee"), is("1234.50", "EUR"));
        // A bare number takes the account's latest currency, and its mark.
        assert_eq!(amount("checking 3,20 groceries"), is("3.20", "EUR"));
        for line in ["cash $4,50 coffee", "cash 4,50 coffee"] {
            let error = read(line).expect_err(line).to_string();
            assert!(error.contains("write 4.50"), "{line}: {error}");
        }
        assert_eq!(amount("cash $1,234 coffee"), is("1234", "$"));
        assert!(looks_like_money("cash $4,50 zebra", &journal()));
    }

    fn plain_text(value: Dec) -> String {
        super::super::entry::plain(value)
    }

    #[test]
    fn money_looks_like_an_amount_with_its_currency() {
        let journal = journal();
        assert!(looks_like_money("cash $5 zebra", &journal));
        assert!(looks_like_money("cash 5 EUR zebra", &journal));
        assert!(!looks_like_money("swim 3", &journal));
        assert!(!looks_like_money("run 3 ; $5 shoes", &journal));
    }

    #[test]
    fn leaves_group_accounts_by_their_last_part() {
        let journal = journal();
        let accounts = money_accounts(&journal, &Trackers::read(&journal));
        assert!(!accounts.contains(&"fitness:run".to_string()));
        assert_eq!(leaves(&accounts)["cash"], ["assets:cash"]);
    }
}
