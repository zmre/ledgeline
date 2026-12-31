//! What an imported file calls each of the journal's accounts, and how that is
//! remembered.
//!
//! Every whole-book import ([`crate::book_import`]) names accounts its own way:
//! Quicken's `Checking` is the journal's `assets:bank:Checking`. The answer is
//! kept on the account it is about, as a tag on its declaration, one for each
//! name:
//!
//! ```text
//! account assets:bank:Checking      ; type: C, original: Checking
//! account expenses:Uncategorized    ; type: X, original: (null), original: ?
//! ```
//!
//! Unlike an `alias`, the tag is only read by an import. It never changes what
//! an entry in the journal says, wherever it is written, so it can't rename an
//! account of the user's own that happens to be spelled like a source's.
//!
//! # Which answer counts
//!
//! [`SourceNames`] looks a name up in this order:
//!
//! 1. what the user just answered, then an `original:` tag for that name;
//! 2. for the nearest name above it (`Auto` for `Auto:Fuel`) that has either, or
//!    that a plain alias maps: that account, and the rest of the name. The tag
//!    wins when both are as near;
//! 3. an account declared under that very name.
//!
//! Only an account's OWN tag counts. hledger passes a tag down to subaccounts,
//! where it would claim the same name again. A name two accounts claim has no
//! answer: which one was meant is the user's to say.
//!
//! # Commas
//!
//! A tag's value ends at a comma, so `Meals, Travel` is written `Meals Travel`
//! ([`journal_text::tag_value`]), and names are compared after the same change.
//! When that makes two names of a file the same and they belong to different
//! accounts, the one with the comma is written `Meals%2C Travel`.

pub mod alias_move;

use crate::accounts::tags::AccountChange;
use crate::accounts::{MAX_TAG_VALUE_BYTES, is_declared};
use crate::journal_text;
use crate::model::{AccountDeclaration, AliasDirective, Journal};
use crate::qb_accounts::{
    self, AccountList, NameMode, NewDeclaration, declaration_note, sanitize_name, type_letter,
};
use crate::qb_import::{self, CATEGORY_SUFFIX};
use crate::qb_journal::{QbJournal, SourceAccountKind, SourceRole};
use crate::reports::{AccountType, AccountTypes, account_decls, declared_types};
use crate::tax_lines;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The tag on an account's declaration that holds a name an imported file has
/// for it.
pub const ORIGINAL: &str = "original";

// ===========================================================================
// A name as a tag's value
// ===========================================================================

/// `raw` as the tag writes it.
fn written(raw: &str) -> String {
    if holds_escape(raw) {
        escaped(raw)
    } else {
        clipped(journal_text::tag_value(raw))
    }
}

/// The tag that remembers `raw`, unless nothing of it would be left.
#[must_use]
pub fn original_tag(raw: &str) -> Option<(String, String)> {
    Some(written(raw))
        .filter(|value| !value.is_empty())
        .map(|value| (ORIGINAL.to_string(), value))
}

/// `raw` with everything a tag's value can't hold written as `%2C` and the
/// like, so that no two names are written the same.
fn escaped(raw: &str) -> String {
    let last = raw.chars().count().saturating_sub(1);
    let mut after_space = true;
    let mut out = String::with_capacity(raw.len());
    for (at, c) in raw.chars().enumerate() {
        let is_plain = match c {
            ' ' => !after_space && at != last,
            '%' | ',' | ';' => false,
            c => !c.is_control() && !c.is_whitespace(),
        };
        if is_plain {
            out.push(c);
        } else {
            let mut bytes = [0; 4];
            for byte in c.encode_utf8(&mut bytes).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        after_space = c == ' ';
    }
    clipped(out)
}

/// Whether `raw` holds something [`escaped`] could have written.
fn holds_escape(raw: &str) -> bool {
    raw.match_indices('%').any(|(at, _)| {
        raw.as_bytes()
            .get(at + 1..at + 3)
            .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    })
}

/// `text`, no longer than a tag's value may be.
fn clipped(mut text: String) -> String {
    let mut end = text.len().min(MAX_TAG_VALUE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.trim_end().to_string()
}

// ===========================================================================
// Looking a name up
// ===========================================================================

/// How a source's name got its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnsweredBy {
    /// The user, just now.
    Chosen,
    /// An `original:` tag.
    Original,
    /// A plain `alias` in the journal.
    Alias,
    /// An account is declared under that very name.
    SameName,
    /// QuickBooks' names are being kept.
    Kept,
}

/// The journal account a source's name stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub account: String,
    pub by: AnsweredBy,
}

/// Every answer a journal, and the user, has for an imported file's names.
#[derive(Debug, Default)]
pub struct SourceNames<'a> {
    chosen: BTreeMap<String, String>,
    /// The accounts that claim each name, by the tag's value.
    claims: BTreeMap<String, BTreeSet<String>>,
    aliases: Vec<&'a AliasDirective>,
    declared: HashSet<String>,
    /// Which of the file's names are accounts there (`true`), and which are
    /// categories.
    roles: HashMap<&'a str, bool>,
    mode: Option<NameMode>,
    /// A file asks about the same few names thousands of times.
    memo: RefCell<HashMap<String, Option<Answer>>>,
}

impl<'a> SourceNames<'a> {
    /// The answers `journal` has for the names of `parsed`, in `mode`.
    #[must_use]
    pub fn of(journal: &'a Journal, parsed: &'a QbJournal, mode: NameMode) -> Self {
        Self {
            claims: claims(journal),
            aliases: qb_import::plain_aliases(journal),
            declared: journal
                .accounts
                .iter()
                .map(|decl| decl.name.0.clone())
                .collect(),
            roles: parsed
                .sources
                .iter()
                .map(|(name, source)| {
                    let is_account = matches!(
                        source.role,
                        SourceRole::Account | SourceRole::TransferTarget
                    );
                    (name.as_str(), is_account)
                })
                .collect(),
            mode: Some(mode),
            ..Self::default()
        }
    }

    /// With what the user answered, which outranks everything else.
    #[must_use]
    pub fn with_chosen(self, chosen: BTreeMap<String, String>) -> Self {
        Self {
            chosen,
            memo: RefCell::default(),
            ..self
        }
    }

    /// The journal account `raw` stands for, or `None` when nothing says.
    #[must_use]
    pub fn resolve(&self, raw: &str) -> Option<String> {
        self.answer(raw).map(|answer| answer.account)
    }

    /// [`Self::resolve`], and what said so.
    #[must_use]
    pub fn answer(&self, raw: &str) -> Option<Answer> {
        if let Some(known) = self.memo.borrow().get(raw) {
            return known.clone();
        }
        let answer = self.look_up(raw);
        self.memo
            .borrow_mut()
            .insert(raw.to_string(), answer.clone());
        answer
    }

    /// The accounts that each claim `raw`, when more than one does.
    #[must_use]
    pub fn contested(&self, raw: &str) -> Vec<String> {
        self.claim(raw)
            .filter(|claim| claim.len() > 1 && !self.chosen.contains_key(raw))
            .map(|claim| claim.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn look_up(&self, raw: &str) -> Option<Answer> {
        let kept = || {
            (self.mode == Some(NameMode::Keep)).then(|| Answer {
                account: sanitize_name(raw),
                by: AnsweredBy::Kept,
            })
        };
        let alias = qb_import::nearest_alias(raw, &self.aliases);
        let tagged = self.nearest_claim(raw);
        let depth = depth_of(raw);
        // A tag for a name further up is worth less than the account's own.
        let tag_wins = tagged
            .as_ref()
            .is_some_and(|(at, _)| alias.as_ref().is_none_or(|(theirs, _)| at >= theirs));
        match (tagged, alias) {
            (Some((at, _)), None) if at < depth && self.declared.contains(raw) => Some(Answer {
                account: raw.to_string(),
                by: AnsweredBy::SameName,
            }),
            (Some((_, claimed)), _) if tag_wins => claimed,
            (_, Some((_, account))) => Some(Answer {
                account,
                by: AnsweredBy::Alias,
            }),
            (_, None) if self.declared.contains(raw) => Some(Answer {
                account: raw.to_string(),
                by: AnsweredBy::SameName,
            }),
            _ => kept(),
        }
    }

    /// The nearest of `raw` and the names above it that the user or a tag
    /// answers for: how many parts it has, and the answer for `raw`. That is
    /// `None` when several accounts claim it.
    fn nearest_claim(&self, raw: &str) -> Option<(usize, Option<Answer>)> {
        let answer = |name: &str, rest: &str| -> Option<Option<Answer>> {
            let (account, by) = match (self.chosen.get(name), self.claim(name)) {
                (Some(account), _) => (account, AnsweredBy::Chosen),
                (None, Some(claim)) => match claim.iter().collect::<Vec<_>>()[..] {
                    [account] => (account, AnsweredBy::Original),
                    _ => return Some(None),
                },
                (None, None) => return None,
            };
            let account = if rest.is_empty() {
                account.clone()
            } else {
                journal_text::account_name(&format!("{account}:{rest}"))
            };
            Some(Some(Answer { account, by }))
        };
        if let Some(own) = answer(raw, "") {
            return Some((depth_of(raw), own));
        }
        let (name, suffix) = match raw.strip_suffix(CATEGORY_SUFFIX) {
            Some(name) => (name, CATEGORY_SUFFIX),
            None => (raw, ""),
        };
        let mut above = name;
        while let Some((parent, _)) = above.rsplit_once(':') {
            above = parent;
            let rest = &raw[parent.len() + 1..];
            let rest = rest.strip_suffix(suffix).unwrap_or(rest);
            // The category `Car` and the account `Car` are told apart by a
            // suffix, and only one of them has `Car:Fuel` below it.
            let found = [format!("{parent}{CATEGORY_SUFFIX}"), parent.to_string()]
                .iter()
                .filter(|parent| self.same_role(parent, raw))
                .find_map(|parent| answer(parent, rest));
            if let Some(found) = found {
                return Some((depth_of(parent), found));
            }
        }
        None
    }

    /// Whether `above` and `name` can be parent and child in the file: an
    /// account is never above a category, nor the other way round.
    fn same_role(&self, above: &str, name: &str) -> bool {
        match (self.roles.get(above), self.roles.get(name)) {
            (Some(above), Some(name)) => above == name,
            _ => true,
        }
    }

    fn claim(&self, raw: &str) -> Option<&BTreeSet<String>> {
        self.claims
            .get(&escaped(raw))
            .or_else(|| self.claims.get(&written(raw)))
            // A name that was an alias's first is tagged the way that was.
            .or_else(|| self.claims.get(&written(&qb_import::mapping_name(raw))))
    }
}

/// How many parts a name has.
fn depth_of(name: &str) -> usize {
    name.split(':').count()
}

/// Every name an `original:` tag of `journal` holds, and whose it is.
fn claims(journal: &Journal) -> BTreeMap<String, BTreeSet<String>> {
    let mut claims: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for decl in &journal.accounts {
        for name in originals(decl) {
            claims
                .entry(name.to_string())
                .or_default()
                .insert(decl.name.0.clone());
        }
    }
    claims
}

/// The names an account's own tags hold.
fn originals(decl: &AccountDeclaration) -> impl Iterator<Item = &str> {
    decl.tags
        .iter()
        .filter(|(name, value)| name == ORIGINAL && !value.is_empty())
        .map(|(_, value)| value.as_str())
}

// ===========================================================================
// What an import writes on the accounts it posts to
// ===========================================================================

/// What the user said about one of a file's names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// The journal account it is.
    pub account: String,
    /// What it is, when that isn't what the importer took it for.
    pub kind: Option<SourceAccountKind>,
    /// The type to declare a new account with, when that isn't what its kind
    /// and its name say.
    pub account_type: Option<AccountType>,
}

/// What an import writes on accounts, before its entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamePlan {
    /// New accounts, parents first.
    pub declare: Vec<NewDeclaration>,
    /// What accounts already declared gain, or lose to another account.
    pub changes: Vec<AccountChange>,
    /// Names that could not be remembered, because the tag for each reads the
    /// same as another name's.
    pub not_remembered: Vec<String>,
}

/// Work out what to write on `journal`'s accounts so that every name in
/// `mapping` stands for its account from then on.
///
/// - An account nothing declares is declared, with a type, `clearing:` if it is
///   where transfers pass through, and what the source says about it as its
///   note.
/// - A name gets an `original:` tag only when the journal, with those accounts
///   declared, would not already read it that way: not for a name that is the
///   account's own, nor for one that a parent's answer or an alias covers. A tag
///   for it on another account is taken off.
/// - An account already declared keeps what is written there, and gets the
///   source's note, and its tax tags, only when it has none.
#[must_use]
pub fn plan(
    journal: &Journal,
    parsed: &QbJournal,
    list: Option<&AccountList>,
    mode: NameMode,
    mapping: &BTreeMap<String, Choice>,
) -> NamePlan {
    if mapping.is_empty() {
        return NamePlan::default();
    }
    let chosen: BTreeMap<String, String> = mapping
        .iter()
        .map(|(name, choice)| (name.clone(), choice.account.clone()))
        .collect();
    // Everything `mapping` decides, whether it names it or a name above it.
    let decided = SourceNames::of(journal, parsed, mode).with_chosen(chosen);
    let mut answers: BTreeMap<String, String> = qb_accounts::export_accounts(parsed)
        .into_iter()
        .chain(mapping.keys().cloned())
        .filter_map(|name| {
            let answer = decided.answer(&name)?;
            (answer.by == AnsweredBy::Chosen).then_some((name, answer.account))
        })
        .collect();
    answers.retain(|name, _| !name.is_empty());

    let types = AccountTypes::from_declared(declared_types(&account_decls(journal)));
    let mut named: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, account) in &answers {
        named.entry(account).or_default().push(name);
    }
    let declare: Vec<NewDeclaration> = named
        .iter()
        .filter(|(account, _)| !is_declared(journal, account))
        .map(|(account, names)| NewDeclaration {
            name: (*account).to_string(),
            tags: tags_for(account, names, parsed, list, mapping, &types),
            note: note_for(names, parsed, list),
        })
        .collect();
    let mut declare = qb_accounts::without_inherited(journal, declare);

    let mut changes = said_of_accounts(journal, parsed, list, &named);
    let remembered = remember(SourceNames::of(journal, parsed, mode), &answers, &declare);
    remembered.write_on(&mut declare, &mut changes);
    NamePlan {
        declare,
        changes,
        not_remembered: remembered.left,
    }
}

/// What the source says about the accounts the journal already knows its names
/// by, and the journal doesn't: a note, and where it goes on a tax return.
#[must_use]
pub fn missing_details(
    journal: &Journal,
    parsed: &QbJournal,
    list: Option<&AccountList>,
    mode: NameMode,
) -> Vec<AccountChange> {
    let names = SourceNames::of(journal, parsed, mode);
    let mut named: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for name in parsed.sources.keys() {
        if let Some(account) = names.resolve(name) {
            named.entry(account).or_default().push(name);
        }
    }
    let named = named
        .iter()
        .map(|(account, names)| (account.as_str(), names.clone()))
        .collect();
    said_of_accounts(journal, parsed, list, &named)
}

/// [`missing_details`] of the declared accounts among `named`, which has the
/// source's names for each.
fn said_of_accounts(
    journal: &Journal,
    parsed: &QbJournal,
    list: Option<&AccountList>,
    named: &BTreeMap<&str, Vec<&str>>,
) -> Vec<AccountChange> {
    let mut changes: Vec<AccountChange> = Vec::new();
    for (account, names) in named {
        let Some(decl) = journal.accounts.iter().find(|decl| decl.name.0 == *account) else {
            continue;
        };
        let note = note_for(names, parsed, list);
        let has_tax = decl
            .tags
            .iter()
            .any(|(name, _)| [tax_lines::TAX, tax_lines::TAX_LINE].contains(&name.as_str()));
        let change = AccountChange {
            note: (!note.is_empty() && has_no_note(decl)).then_some(note),
            add: if has_tax {
                Vec::new()
            } else {
                tax_tags(names, parsed)
            },
            ..AccountChange::of(account)
        };
        if !change.is_empty() {
            changes.push(change);
        }
    }
    changes
}

/// What the source says each of `names` is for, as one account's note.
fn note_for(names: &[&str], parsed: &QbJournal, list: Option<&AccountList>) -> String {
    let mut seen = BTreeSet::new();
    let notes: Vec<&str> = names
        .iter()
        .filter_map(|name| description(parsed, list, name))
        .filter(|note| seen.insert(*note))
        .collect();
    declaration_note(&notes.join(" / "))
}

/// Where the source puts `names` on a tax return, each said once.
fn tax_tags(names: &[&str], parsed: &QbJournal) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    let sources = names.iter().filter_map(|name| parsed.sources.get(*name));
    for source in sources {
        for tag in tax_lines::tags(source.tax_related, source.tax_schedule.as_deref()) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

/// [`remember`]'s result.
struct Remembered {
    /// A name as the tag writes it, the account, and whether it gains the tag
    /// or loses it, in order.
    edits: Vec<(String, String, bool)>,
    left: Vec<String>,
}

impl Remembered {
    /// Put the edits on `declare`'s accounts, and the rest in `changes`, which
    /// is left in the accounts' order and with nothing empty in it.
    fn write_on(&self, declare: &mut [NewDeclaration], changes: &mut Vec<AccountChange>) {
        for (name, account, adds) in &self.edits {
            let tag = (ORIGINAL.to_string(), name.clone());
            if let Some(decl) = declare.iter_mut().find(|decl| decl.name == *account) {
                if *adds {
                    decl.tags.push(tag);
                } else {
                    decl.tags.retain(|have| *have != tag);
                }
                continue;
            }
            let at = changes
                .iter()
                .position(|change| change.account == *account)
                .unwrap_or_else(|| {
                    changes.push(AccountChange::of(account));
                    changes.len() - 1
                });
            let change = &mut changes[at];
            let (into, out_of) = if *adds {
                (&mut change.add, &mut change.remove)
            } else {
                (&mut change.remove, &mut change.add)
            };
            // Taken off and put back is left alone.
            match out_of.iter().position(|have| *have == tag) {
                Some(at) => {
                    out_of.remove(at);
                }
                None => into.push(tag),
            }
        }
        changes.retain(|change| !change.is_empty());
        changes.sort_by(|a, b| a.account.cmp(&b.account));
    }
}

/// The tags to write so that `names`, with `declare` in the journal, reads each
/// of `answers`.
fn remember(
    mut names: SourceNames<'_>,
    answers: &BTreeMap<String, String>,
    declare: &[NewDeclaration],
) -> Remembered {
    names
        .declared
        .extend(declare.iter().map(|decl| decl.name.clone()));
    let mut accounts_of: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for (name, account) in answers {
        accounts_of
            .entry(written(name))
            .or_default()
            .insert(account);
    }
    // Parents first: theirs may be the only answer needed.
    let mut order: Vec<(&String, &String)> = answers.iter().collect();
    order.sort_by_key(|(name, _)| depth_of(name));

    let mut edits = Vec::new();
    // One name's tag can take another's from it, which then needs its own.
    for _ in 0..3 {
        let mut settled = true;
        for (name, account) in &order {
            if names
                .look_up(name)
                .is_some_and(|answer| answer.account == **account)
            {
                continue;
            }
            settled = false;
            let clashes = accounts_of
                .get(&written(name))
                .is_some_and(|accounts| accounts.len() > 1);
            let value = if clashes {
                escaped(name)
            } else {
                written(name)
            };
            if value.is_empty() {
                continue;
            }
            let claim = names.claims.entry(value.clone()).or_default();
            let already = claim.contains(*account);
            let others = std::mem::replace(claim, BTreeSet::from([(*account).clone()]));
            edits.extend(
                others
                    .into_iter()
                    .filter(|other| other != *account)
                    .map(|other| (value.clone(), other, false)),
            );
            if !already {
                edits.push((value, (*account).clone(), true));
            }
        }
        if settled {
            break;
        }
    }
    let left = order
        .into_iter()
        .filter(|(name, account)| {
            names
                .look_up(name)
                .is_none_or(|answer| answer.account != **account)
        })
        .map(|(name, _)| name.clone())
        .collect();
    Remembered { edits, left }
}

/// What the source, or QuickBooks' Account List, says `name` is for.
fn description<'a>(
    parsed: &'a QbJournal,
    list: Option<&'a AccountList>,
    name: &str,
) -> Option<&'a str> {
    let of_source = parsed
        .sources
        .get(name)
        .and_then(|source| source.description.as_deref());
    of_source
        .or_else(|| list?.find(name)?.description.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// Whether a declaration says nothing but tags.
fn has_no_note(decl: &AccountDeclaration) -> bool {
    decl.directives().all(|decl| {
        decl.comment
            .lines()
            .flat_map(|line| line.split(','))
            .all(|part| part.trim().is_empty() || crate::parse::tag_in_segment(part).is_some())
    })
}

/// The tags a new `account`, which the source calls `names`, is declared with.
fn tags_for(
    account: &str,
    names: &[&str],
    parsed: &QbJournal,
    list: Option<&AccountList>,
    mapping: &BTreeMap<String, Choice>,
    types: &AccountTypes,
) -> Vec<(String, String)> {
    let choices = || names.iter().filter_map(|name| mapping.get(*name));
    let kinds: Vec<SourceAccountKind> = names
        .iter()
        .filter_map(|name| {
            let chosen = mapping.get(*name).and_then(|choice| choice.kind);
            chosen.or_else(|| parsed.sources.get(*name).map(|source| source.kind))
        })
        .collect();
    let listed = names.iter().find_map(|name| {
        let listed = list?.find(name)?;
        qb_accounts::classify(&listed.qb_type, listed.detail_type.as_deref())
    });
    let chosen = choices().find_map(|choice| choice.account_type);
    let account_type = chosen
        .or_else(|| listed.as_ref().map(|class| class.account_type))
        .or_else(|| fitting_type(types.resolve(account), kinds.first().copied()));
    let mut tags: Vec<(String, String)> = account_type
        .map(|account_type| ("type".to_string(), type_letter(account_type).to_string()))
        .into_iter()
        .collect();
    // The list's tags say where QuickBooks reports an account of its type.
    if let Some(class) = listed.filter(|class| Some(class.account_type) == account_type) {
        tags.extend(
            class
                .tags
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
        );
    }
    if !kinds.is_empty()
        && kinds
            .iter()
            .all(|kind| *kind == SourceAccountKind::Transfers)
    {
        tags.push((crate::matching::CLEARING_TAG.to_string(), String::new()));
    }
    tags.extend(tax_tags(names, parsed));
    tags
}

/// The type to declare an account with: what its `kind` says, unless its place
/// in the chart (`placed`) already says it is something else. The user chose
/// the place.
fn fitting_type(
    placed: Option<AccountType>,
    kind: Option<SourceAccountKind>,
) -> Option<AccountType> {
    let Some(of_kind) = kind.map(type_of_kind) else {
        return placed;
    };
    match placed {
        Some(AccountType::Asset) if of_kind == AccountType::Cash => Some(of_kind),
        Some(placed) => Some(placed),
        None => Some(of_kind),
    }
}

fn type_of_kind(kind: SourceAccountKind) -> AccountType {
    match kind {
        SourceAccountKind::Bank | SourceAccountKind::Cash => AccountType::Cash,
        SourceAccountKind::CreditCard | SourceAccountKind::OtherLiability => AccountType::Liability,
        SourceAccountKind::OtherAsset
        | SourceAccountKind::Investment
        | SourceAccountKind::Tracked => AccountType::Asset,
        SourceAccountKind::Income => AccountType::Revenue,
        SourceAccountKind::Expense | SourceAccountKind::NoCategory => AccountType::Expense,
        SourceAccountKind::Equity
        | SourceAccountKind::OpeningBalance
        | SourceAccountKind::Adjustment
        | SourceAccountKind::Transfers => AccountType::Equity,
    }
}

#[cfg(test)]
#[path = "source_names_tests.rs"]
mod tests;
