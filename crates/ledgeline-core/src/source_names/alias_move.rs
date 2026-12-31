//! Moving the names an earlier import left in `alias` lines onto the accounts
//! they stand for, as `original:` tags.
//!
//! An `alias` renames whatever the journal says after it, not only what an
//! import reads. So one is taken out only when nothing but a whole-book import
//! used it: every entry reads the same without it, and no rules file files a
//! bank's lines under that name (Ledgeline hands aliases to `hledger import`,
//! which knows nothing of the tag). The rest stay, each with its reason.

use super::{NamePlan, ORIGINAL, SourceNames, claims, fitting_type, remember};
use crate::accounts::is_declared;
use crate::accounts::tags::AccountChange;
use crate::model::{AliasDirective, Journal, Posting};
use crate::qb_accounts::{self, NewDeclaration, sanitize_name, type_letter};
use crate::reports::{AccountTypes, account_decls, declared_types};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Why an alias stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptAlias {
    /// It is a pattern, which a tag can't hold.
    Pattern,
    /// The journal's own entries or declarations are written with it.
    Entries,
    /// This rules file may file a bank's lines under it.
    Rules(String),
    /// It, or its account's declaration, is in a file outside the books' folder.
    Outside,
    /// The account it gives can't be declared under that name.
    Account,
    /// The tag for it would read the same as another name's.
    Clash,
}

/// What moving a journal's aliases onto its accounts does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AliasMove<'a> {
    /// The aliases taken out, and the account each name is.
    pub moved: Vec<(&'a AliasDirective, String)>,
    pub kept: Vec<(&'a AliasDirective, KeptAlias)>,
    /// What to write on accounts so that every moved name is still known.
    pub names: NamePlan,
}

/// Plan the move for `journal`. `may_write` says whether a file is one to edit,
/// and `reads_same` whether the journal reads the same with the aliases it is
/// given taken out.
///
/// # Errors
/// Whatever `reads_same` fails with.
pub fn plan<'a, E>(
    journal: &'a Journal,
    rules: &RulesNames,
    may_write: impl Fn(&Path) -> bool,
    mut reads_same: impl FnMut(&[&'a AliasDirective]) -> Result<bool, E>,
) -> Result<AliasMove<'a>, E> {
    let mut kept: Vec<(&AliasDirective, KeptAlias)> = Vec::new();
    let mut moving: Vec<&AliasDirective> = Vec::new();
    for alias in journal.aliases_in_force() {
        if alias.regex {
            kept.push((alias, KeptAlias::Pattern));
        } else {
            moving.push(alias);
        }
    }

    // What each name is today, whatever says so.
    let today = without_file(journal, crate::qb_import::plain_aliases(journal));
    let account_of = |alias: &AliasDirective| today.resolve(&alias.pattern);
    keep_where(&mut moving, &mut kept, |alias| {
        let declared = account_of(alias)
            .and_then(|account| journal.accounts.iter().find(|decl| decl.name.0 == account));
        let writable = may_write(&alias.source_file)
            && declared
                .is_none_or(|decl| decl.directives().all(|decl| may_write(&decl.source_file)));
        (!writable).then_some(KeptAlias::Outside)
    });
    keep_for_rules(rules, &mut moving, &mut kept);
    let written = names_as_written(journal);
    keep_where(&mut moving, &mut kept, |alias| {
        let used = written.iter().any(|name| covers(&alias.pattern, name));
        used.then_some(KeptAlias::Entries)
    });
    let removable = largest_removable(&moving, &mut reads_same)?;
    keep_where(&mut moving, &mut kept, |alias| {
        let removable = removable.iter().any(|one| std::ptr::eq(*one, alias));
        (!removable).then_some(KeptAlias::Entries)
    });

    keep_where(&mut moving, &mut kept, |alias| {
        let fits = account_of(alias).is_some_and(|account| {
            sanitize_name(&account) == account || is_declared(journal, &account)
        });
        (!fits).then_some(KeptAlias::Account)
    });

    loop {
        let answers: BTreeMap<String, String> = moving
            .iter()
            .filter_map(|alias| Some((alias.pattern.clone(), account_of(alias)?)))
            .collect();
        let staying = crate::qb_import::plain_aliases(journal)
            .into_iter()
            .filter(|alias| !moving.iter().any(|moved| std::ptr::eq(*moved, *alias)))
            .collect();
        let names = names_for(journal, without_file(journal, staying), &answers);
        if names.not_remembered.is_empty() {
            return Ok(AliasMove {
                moved: moving
                    .into_iter()
                    .filter_map(|alias| Some((alias, account_of(alias)?)))
                    .collect(),
                kept,
                names,
            });
        }
        keep_where(&mut moving, &mut kept, |alias| {
            names
                .not_remembered
                .contains(&alias.pattern)
                .then_some(KeptAlias::Clash)
        });
    }
}

/// The answers `journal` has with only `aliases`, for no file in particular.
fn without_file<'a>(journal: &'a Journal, aliases: Vec<&'a AliasDirective>) -> SourceNames<'a> {
    SourceNames {
        claims: claims(journal),
        aliases,
        declared: journal
            .accounts
            .iter()
            .map(|decl| decl.name.0.clone())
            .collect(),
        ..SourceNames::default()
    }
}

/// What to write on accounts so that `names` gives each of `answers`.
fn names_for(
    journal: &Journal,
    names: SourceNames<'_>,
    answers: &BTreeMap<String, String>,
) -> NamePlan {
    let types = AccountTypes::from_declared(declared_types(&account_decls(journal)));
    let accounts: BTreeSet<&String> = answers.values().collect();
    let undeclared: Vec<NewDeclaration> = accounts
        .into_iter()
        .filter(|account| !is_declared(journal, account))
        .map(|account| NewDeclaration {
            name: account.clone(),
            tags: fitting_type(types.resolve(account), None)
                .map(|account_type| ("type".to_string(), type_letter(account_type).to_string()))
                .into_iter()
                .collect(),
            note: String::new(),
        })
        .collect();
    let mut declare = qb_accounts::without_inherited(journal, undeclared);
    let remembered = remember(names, answers, &declare);
    let mut changes: Vec<AccountChange> = Vec::new();
    remembered.write_on(&mut declare, &mut changes);
    // An account is declared here only to hold a name.
    declare.retain(|decl| decl.tags.iter().any(|(name, _)| name == ORIGINAL));
    NamePlan {
        declare,
        changes,
        not_remembered: remembered.left,
    }
}

/// Move out of `moving`, into `kept`, each alias `why` has a reason for.
fn keep_where<'a>(
    moving: &mut Vec<&'a AliasDirective>,
    kept: &mut Vec<(&'a AliasDirective, KeptAlias)>,
    why: impl Fn(&AliasDirective) -> Option<KeptAlias>,
) {
    moving.retain(|alias| match why(alias) {
        Some(reason) => {
            kept.push((alias, reason));
            false
        }
        None => true,
    });
}

/// Keep what a rules file may need. hledger applies every alias in turn, so
/// what a kept one gives may be what another one renames.
fn keep_for_rules<'a>(
    rules: &RulesNames,
    moving: &mut Vec<&'a AliasDirective>,
    kept: &mut Vec<(&'a AliasDirective, KeptAlias)>,
) {
    if rules.is_empty() {
        return;
    }
    let mut feeding: Vec<(String, String)> = Vec::new();
    for (alias, _) in kept.iter() {
        // A pattern can rename any name, so any file may be behind it.
        feeding.push((alias.replacement.clone(), rules.first().to_string()));
    }
    loop {
        let before = kept.len();
        keep_where(moving, kept, |alias| {
            let fed = feeding
                .iter()
                .find(|(value, _)| may_give(value, &alias.pattern))
                .map(|(_, id)| id.as_str());
            rules
                .using(&alias.pattern)
                .or(fed)
                .map(|id| KeptAlias::Rules(id.to_string()))
        });
        if kept.len() == before {
            return;
        }
        for (alias, why) in &kept[before..] {
            if let KeptAlias::Rules(id) = why {
                feeding.push((alias.replacement.clone(), id.clone()));
            }
        }
    }
}

/// The names the journal's own text uses where an alias gave another.
fn names_as_written(journal: &Journal) -> BTreeSet<&str> {
    let postings = journal.transactions.iter().map(|txn| &txn.postings).chain(
        journal
            .periodic_transactions
            .iter()
            .map(|txn| &txn.postings),
    );
    postings
        .flatten()
        .filter_map(|posting: &Posting| posting.account_as_written.as_deref())
        .collect()
}

/// Whether the plain alias `pattern` applies to `name`: that account, or one
/// under it.
fn covers(pattern: &str, name: &str) -> bool {
    name.strip_prefix(pattern)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// All of `aliases` when the journal reads the same without them, else as many
/// as halving finds.
fn largest_removable<'a, E>(
    aliases: &[&'a AliasDirective],
    reads_same: &mut impl FnMut(&[&'a AliasDirective]) -> Result<bool, E>,
) -> Result<Vec<&'a AliasDirective>, E> {
    if aliases.is_empty() || reads_same(aliases)? {
        return Ok(aliases.to_vec());
    }
    if aliases.len() == 1 {
        return Ok(Vec::new());
    }
    let (first, second) = aliases.split_at(aliases.len() / 2);
    let mut both = largest_removable(first, reads_same)?;
    both.extend(largest_removable(second, reads_same)?);
    // Two that each make no difference alone can make one together.
    Ok(if reads_same(&both)? { both } else { Vec::new() })
}

// ===========================================================================
// The names rules files give
// ===========================================================================

/// The account names the journal's rules files can file a bank's lines under.
#[derive(Debug, Clone, Default)]
pub struct RulesNames {
    files: Vec<RulesFile>,
}

#[derive(Debug, Clone)]
struct RulesFile {
    id: String,
    /// What its account assignments say, or `None` when they can be anything.
    values: Option<Vec<String>>,
}

/// What hledger files a line under that no rule matches.
const DEFAULT_ACCOUNTS: [&str; 2] = ["expenses:unknown", "income:unknown"];

impl RulesNames {
    /// Read each file: its id, and its text when there is any to be had.
    #[must_use]
    pub fn read(files: &[(String, Option<String>)]) -> Self {
        let file_name = |id: &str| id.rsplit(['/', '\\']).next().unwrap_or(id).to_string();
        let known: BTreeSet<String> = files.iter().map(|(id, _)| file_name(id)).collect();
        let is_known = |included: &str| known.contains(&file_name(included));
        Self {
            files: files
                .iter()
                .map(|(id, text)| RulesFile {
                    id: id.clone(),
                    values: text
                        .as_deref()
                        .and_then(|text| account_values(text, is_known)),
                })
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    fn first(&self) -> &str {
        self.files.first().map_or("", |file| file.id.as_str())
    }

    /// The first file that may use `name`, or an account under it.
    fn using(&self, name: &str) -> Option<&str> {
        if DEFAULT_ACCOUNTS.iter().any(|account| covers(name, account)) && !self.is_empty() {
            return Some(self.first());
        }
        self.files
            .iter()
            .find(|file| match &file.values {
                None => true,
                Some(values) => values.iter().any(|value| may_give(value, name)),
            })
            .map(|file| file.id.as_str())
    }
}

/// Whether `value`, which may hold a CSV field (`%4`) or what a matcher found
/// (`\1`), can be `name` or an account under it.
fn may_give(value: &str, name: &str) -> bool {
    match value.find(['%', '\\']) {
        None => covers(name, value),
        Some(at) => {
            let known = &value[..at];
            name.starts_with(known) || covers(name, known)
        }
    }
}

/// Everything `text` assigns to an account, or `None` when that can't be told:
/// a column of the CSV is the account, or another file is included that
/// `is_known` doesn't know.
fn account_values(text: &str, is_known: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let is_account = |field: &str| {
        field
            .trim()
            .to_ascii_lowercase()
            .strip_prefix("account")
            .is_some_and(|number| number.chars().all(|c| c.is_ascii_digit()))
    };
    let mut values = Vec::new();
    // Inside an `if,FIELD,FIELD` table: its separator, and its columns.
    let mut table: Option<(char, Vec<bool>)> = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            table = None;
            continue;
        }
        if line.starts_with(['#', ';', '*']) {
            continue;
        }
        if let Some((separator, columns)) = &table {
            let cells = line.split(*separator).skip(1);
            values.extend(
                cells
                    .zip(columns)
                    .filter(|(_, is_account)| **is_account)
                    .map(|(cell, _)| cell.trim().to_string()),
            );
            continue;
        }
        let header = line
            .strip_prefix("if")
            .and_then(|rest| Some((rest.chars().next()?, rest)))
            .filter(|(separator, _)| !separator.is_alphanumeric() && !separator.is_whitespace());
        if let Some((separator, rest)) = header {
            table = Some((
                separator,
                rest.split(separator).skip(1).map(is_account).collect(),
            ));
            continue;
        }
        let (keyword, value) = line
            .split_once(|c: char| c.is_whitespace() || matches!(c, ':' | '='))
            .unwrap_or((line, ""));
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '='));
        match keyword {
            "include" if !is_known(value) => return None,
            "fields" if value.split(',').any(is_account) => return None,
            keyword if is_account(keyword) => values.push(value.to_string()),
            _ => {}
        }
    }
    Some(values)
}

#[cfg(test)]
#[path = "alias_move_tests.rs"]
mod tests;
